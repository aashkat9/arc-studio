//! The loop of `daw-plugin-main`: what it waits for and what it does on waking.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::time::{Duration, Instant};

use crate::platform::{FdEvent, Waiter, Waker, WatchedFd, Windows};
use crate::thread_role;
use crate::vst3::loader as vst3_loader;
#[cfg(target_os = "linux")]
use crate::vst3::run_loop as module_loop;

use super::{Busy, Instances};
use super::{Mailbox, Message};

/// Whose a watched file descriptor is.
#[derive(Debug, Clone, Copy)]
pub(super) enum FdOwner {
    Windows,
    Instance(u64),
    /// The run loop of an instance's window.
    #[cfg(target_os = "linux")]
    Window(u64),
    /// The run loop of the modules' host objects, which belong to no instance.
    #[cfg(target_os = "linux")]
    Module,
}

thread_local! {
    /// What `daw-plugin-main` works on. Borrowed for one [`turn`], never while waiting.
    static MAIN: RefCell<Option<Main>> = const { RefCell::new(None) };
}

struct Main {
    receiver: Receiver<Message>,
    instances: Instances,
}

/// The body of `daw-plugin-main`. `started` gets the waker once the thread can be woken.
pub(super) fn run(
    receiver: Receiver<Message>,
    messages: SyncSender<Message>,
    busy: Busy,
    started: &Sender<Waker>,
    hung: Option<&Path>,
) {
    thread_role::mark_plugin_main();
    vst3_loader::offer_run_loop();
    let (mut waiter, waker) = match Waiter::new() {
        Ok(waiter) => waiter,
        Err(error) => {
            tracing::error!(%error, "the plugin thread cannot wait for anything");
            return;
        }
    };
    #[cfg(target_os = "linux")]
    module_loop::claim(waker.clone(), hung);
    #[cfg(not(target_os = "linux"))]
    let _ = hung;
    let instances = Instances {
        entries: HashMap::new(),
        live: HashMap::new(),
        mailbox: Mailbox {
            messages,
            waker: waker.clone(),
        },
        windows: None,
        busy,
    };
    MAIN.set(Some(Main {
        receiver,
        instances,
    }));
    let _ = started.send(waker);
    loop {
        let (timeout, keys, fds) = before_waiting();
        let events = waiter.wait(timeout, &fds);
        turn(|instances| {
            for (index, event) in events {
                // Every turn looks at the windows anyway.
                match keys[index] {
                    FdOwner::Windows => {}
                    FdOwner::Instance(key) => instances.fd_event(key, fds[index].fd, event),
                    #[cfg(target_os = "linux")]
                    FdOwner::Window(key) => instances.window_fd_event(key, fds[index].fd, event),
                    #[cfg(target_os = "linux")]
                    FdOwner::Module => module_fd_event(fds[index].fd, event),
                }
            }
        });
    }
}

/// How long the thread may sleep, and what else ends its sleep.
fn before_waiting() -> (Option<Duration>, Vec<FdOwner>, Vec<WatchedFd>) {
    MAIN.with_borrow(|main| {
        let Some(main) = main else {
            return (None, Vec::new(), Vec::new());
        };
        let timeout = main
            .instances
            .next_timer()
            .map(|due| due.saturating_duration_since(Instant::now()));
        let (keys, fds) = main.instances.watched_fds();
        (timeout, keys, fds)
    })
}

/// Does everything there is to do: `first`, then the messages and the timers. Does nothing when
/// a turn is already running, which happens when a plugin runs an event loop of its own.
fn turn(first: impl FnOnce(&mut Instances)) {
    MAIN.with(|main| {
        let Ok(mut main) = main.try_borrow_mut() else {
            return;
        };
        let Some(Main {
            receiver,
            instances,
        }) = main.as_mut()
        else {
            return;
        };
        first(instances);
        instances.report_changes();
        while let Ok(message) = receiver.try_recv() {
            instances.handle(message);
            instances.report_changes();
        }
        instances.run_timers();
        instances.run_rescans();
        instances.update_editors();
        instances.report_changes();
    });
}

/// Called while Windows runs a loop of its own because the user drags a window.
#[cfg(windows)]
pub(crate) fn work_while_dragging() {
    turn(|_| {});
}

impl Instances {
    pub(super) fn next_timer(&self) -> Option<Instant> {
        let windows = self.windows.as_ref().and_then(Windows::next_timer);
        let plugins = self
            .live
            .values()
            .filter_map(|instance| instance.requests.next_due())
            .chain(windows);
        #[cfg(target_os = "linux")]
        let plugins = plugins
            .chain(
                self.live
                    .values()
                    .filter_map(|instance| instance.backend.window_timer_due()),
            )
            .chain(module_loop::next_due());
        plugins.min()
    }

    /// What to watch while waiting, and the instance each descriptor belongs to. The windows
    /// belong to none.
    pub(super) fn watched_fds(&self) -> (Vec<FdOwner>, Vec<WatchedFd>) {
        let windows = self
            .windows
            .iter()
            .filter_map(|windows| Some((FdOwner::Windows, windows.watched_fd()?)));
        let plugins = self.live.iter().flat_map(|(&key, instance)| {
            let fds = instance.requests.watched_fds();
            fds.into_iter().map(move |fd| (FdOwner::Instance(key), fd))
        });
        let all = windows.chain(plugins);
        #[cfg(target_os = "linux")]
        let all = {
            // A run loop only says when there is something to read.
            let readable = |fd| WatchedFd {
                fd,
                read: true,
                write: false,
            };
            let windows_of_plugins = self.live.iter().flat_map(move |(&key, instance)| {
                let fds = instance.backend.window_fds().into_iter();
                fds.map(move |fd| (FdOwner::Window(key), readable(fd)))
            });
            let modules = module_loop::fds().into_iter();
            all.chain(windows_of_plugins)
                .chain(modules.map(move |fd| (FdOwner::Module, readable(fd))))
        };
        all.unzip()
    }

    pub(super) fn fd_event(&mut self, key: u64, fd: i32, event: FdEvent) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        let _running = instance.running();
        match event {
            FdEvent::Closed => {
                tracing::warn!("a plugin closed a file descriptor it had asked to watch");
                instance.requests.forget_fd(fd);
            }
            #[cfg(target_os = "linux")]
            FdEvent::Ready(ready) => {
                // Handling an earlier one may have unregistered it.
                let watched = instance
                    .requests
                    .watched_fds()
                    .iter()
                    .any(|one| one.fd == fd);
                if watched {
                    instance.backend.fd_ready(fd, ready);
                }
            }
            #[cfg(not(target_os = "linux"))]
            FdEvent::Ready(_) => {}
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn window_fd_event(&mut self, key: u64, fd: i32, event: FdEvent) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        let _running = instance.running();
        match event {
            FdEvent::Closed => instance.backend.forget_window_fd(fd),
            FdEvent::Ready(_) => instance.backend.window_fd_ready(fd),
        }
    }

    pub(super) fn run_timers(&mut self) {
        let now = Instant::now();
        for instance in self.live.values_mut() {
            // Also a plugin that cannot be told: a due time must not stay in the past.
            for id in instance.requests.take_due(now) {
                let _running = instance.running();
                instance.backend.timer_fired(id);
            }
            #[cfg(target_os = "linux")]
            if instance
                .backend
                .window_timer_due()
                .is_some_and(|due| due <= now)
            {
                let _running = instance.running();
                instance.backend.run_window_timers(now);
            }
        }
        // Without a blame mark: no single device is to blame for a module's timer.
        #[cfg(target_os = "linux")]
        module_loop::run_due(now);
    }
}

#[cfg(target_os = "linux")]
fn module_fd_event(fd: i32, event: FdEvent) {
    match event {
        FdEvent::Closed => module_loop::forget_fd(fd),
        FdEvent::Ready(_) => module_loop::fd_ready(fd),
    }
}
