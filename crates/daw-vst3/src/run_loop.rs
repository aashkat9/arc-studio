//! `IRunLoop`: the timers and file descriptors of plugins on Linux, which have no event loop of
//! their own. A list is filled by the plugin and run by one thread, the one that claimed it.
// A lock, as the plan has it: the audio thread never comes here, and it is held only to copy or
// change the list, never while a plugin is called.
#![allow(unsafe_code, clippy::disallowed_types)]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vst3::Steinberg::Linux::{
    IEventHandler, IEventHandlerTrait, ITimerHandler, ITimerHandlerTrait,
};
use vst3::Steinberg::{kInvalidArgument, kResultFalse, kResultOk, tresult};
use vst3::{ComPtr, ComRef};

use crate::main_thread::thread_mark;
use crate::shared::Wake;

/// As for CLAP plugins.
const SHORTEST_PERIOD: Duration = Duration::from_millis(10);
/// A plugin's number is not trusted to fit a clock.
const LONGEST_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

struct Timer {
    id: u64,
    handler: ComPtr<ITimerHandler>,
    period: Duration,
    due: Instant,
    /// The bundle that registered it, for the module's list.
    bundle: Option<PathBuf>,
}

struct Watch {
    id: u64,
    handler: ComPtr<IEventHandler>,
    fd: i32,
    bundle: Option<PathBuf>,
}

#[derive(Default)]
struct Entries {
    /// The mark of the thread that runs the list; zero for none.
    owner: usize,
    wake: Option<Wake>,
    /// A closed list takes nothing more.
    closed: bool,
    next_id: u64,
    timers: Vec<Timer>,
    watches: Vec<Watch>,
}

// SAFETY: the handlers are only called by the thread that owns the list. Plugins register them
// from any thread, and their reference counts are atomic.
unsafe impl Send for Entries {}

/// What plugins asked to be run.
#[derive(Default)]
pub struct RunLoop {
    entries: Mutex<Entries>,
}

impl RunLoop {
    /// The process's list for modules. A module's entries stay for the life of the process, and
    /// JUCE keeps every loop it was ever given, so all of them are this one.
    pub fn of_modules() -> &'static RunLoop {
        static MODULES: OnceLock<RunLoop> = OnceLock::new();
        MODULES.get_or_init(RunLoop::default)
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes this thread the one that runs the list, woken by `wake`. What the bundle `hung`
    /// registered is forgotten: it is never run or released, as that would call into it.
    pub fn claim(&self, wake: Wake, hung: Option<&Path>) {
        let mut entries = self.entries();
        entries.owner = thread_mark();
        entries.wake = Some(wake);
        if let Some(hung) = hung {
            let from_hung = |bundle: &Option<PathBuf>| bundle.as_deref() == Some(hung);
            let (dead, alive) = std::mem::take(&mut entries.timers)
                .into_iter()
                .partition::<Vec<_>, _>(|timer| from_hung(&timer.bundle));
            entries.timers = alive;
            std::mem::forget(dead);
            let (dead, alive) = std::mem::take(&mut entries.watches)
                .into_iter()
                .partition::<Vec<_>, _>(|watch| from_hung(&watch.bundle));
            entries.watches = alive;
            std::mem::forget(dead);
        }
    }

    /// Drops every entry and takes no new ones.
    pub(crate) fn close(&self) {
        let dropped = {
            let mut entries = self.entries();
            entries.closed = true;
            (
                std::mem::take(&mut entries.timers),
                std::mem::take(&mut entries.watches),
            )
        };
        // Released outside the lock, since releasing runs plugin code.
        drop(dropped);
    }

    /// Adds an entry, and wakes the owner when another thread did.
    fn add(&self, push: impl FnOnce(&mut Entries, u64)) -> tresult {
        let wake = {
            let mut entries = self.entries();
            if entries.closed {
                return kResultFalse;
            }
            let id = entries.next_id;
            entries.next_id += 1;
            push(&mut entries, id);
            let elsewhere = entries.owner != thread_mark();
            entries.wake.clone().filter(|_| elsewhere)
        };
        if let Some(wake) = wake {
            wake();
        }
        kResultOk
    }

    /// # Safety
    ///
    /// `handler` must be null or a live handler.
    pub(crate) unsafe fn register_timer(
        &self,
        handler: *mut ITimerHandler,
        milliseconds: u64,
        bundle: Option<&Path>,
    ) -> tresult {
        // SAFETY: the caller's promise.
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        let handler = handler.to_com_ptr();
        let period = Duration::from_millis(milliseconds).clamp(SHORTEST_PERIOD, LONGEST_PERIOD);
        self.add(|entries, id| {
            entries.timers.push(Timer {
                id,
                handler,
                period,
                due: Instant::now() + period,
                bundle: bundle.map(Path::to_owned),
            });
        })
    }

    pub(crate) fn unregister_timer(&self, handler: *mut ITimerHandler) -> tresult {
        let dropped = {
            let mut entries = self.entries();
            let (dropped, kept) = std::mem::take(&mut entries.timers)
                .into_iter()
                .partition::<Vec<_>, _>(|timer| timer.handler.as_ptr() == handler);
            entries.timers = kept;
            dropped
        };
        if dropped.is_empty() {
            kResultFalse
        } else {
            kResultOk
        }
    }

    /// # Safety
    ///
    /// As [`Self::register_timer`].
    pub(crate) unsafe fn register_fd(
        &self,
        handler: *mut IEventHandler,
        fd: i32,
        bundle: Option<&Path>,
    ) -> tresult {
        // SAFETY: the caller's promise.
        let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        if fd < 0 {
            return kInvalidArgument;
        }
        let handler = handler.to_com_ptr();
        self.add(|entries, id| {
            entries.watches.push(Watch {
                id,
                handler,
                fd,
                bundle: bundle.map(Path::to_owned),
            });
        })
    }

    /// Removes every descriptor of `handler`, as JUCE expects.
    pub(crate) fn unregister_fds(&self, handler: *mut IEventHandler) -> tresult {
        let dropped = {
            let mut entries = self.entries();
            let (dropped, kept) = std::mem::take(&mut entries.watches)
                .into_iter()
                .partition::<Vec<_>, _>(|watch| watch.handler.as_ptr() == handler);
            entries.watches = kept;
            dropped
        };
        if dropped.is_empty() {
            kResultFalse
        } else {
            kResultOk
        }
    }

    /// When the first timer is due, for the owner.
    pub fn next_due(&self) -> Option<Instant> {
        let entries = self.entries();
        let ours = entries.owner == thread_mark();
        entries
            .timers
            .iter()
            .filter(|_| ours)
            .map(|timer| timer.due)
            .min()
    }

    /// Runs the timers due at `now`, each set to its next time first.
    pub fn run_due(&self, now: Instant) {
        let due: Vec<(u64, ComPtr<ITimerHandler>)> = {
            let mut entries = self.entries();
            if entries.owner != thread_mark() {
                return;
            }
            entries
                .timers
                .iter_mut()
                .filter(|timer| timer.due <= now)
                .map(|timer| {
                    timer.due = now + timer.period;
                    (timer.id, timer.handler.clone())
                })
                .collect()
        };
        // No lock is held while a plugin is called: it may register or remove others.
        for (id, handler) in due {
            let still_ours = {
                let entries = self.entries();
                entries.owner == thread_mark() && entries.timers.iter().any(|one| one.id == id)
            };
            if still_ours {
                // SAFETY: we hold a reference to the handler.
                unsafe { handler.onTimer() };
            }
        }
    }

    /// The descriptors to watch for reading, each once, for the owner.
    pub fn fds(&self) -> Vec<i32> {
        let entries = self.entries();
        if entries.owner != thread_mark() {
            return Vec::new();
        }
        let mut fds: Vec<i32> = entries.watches.iter().map(|watch| watch.fd).collect();
        fds.sort_unstable();
        fds.dedup();
        fds
    }

    /// Tells every handler of `fd` that it can be read.
    pub fn fd_ready(&self, fd: i32) {
        let ready: Vec<(u64, ComPtr<IEventHandler>)> = {
            let entries = self.entries();
            entries
                .watches
                .iter()
                .filter(|watch| watch.fd == fd)
                .map(|watch| (watch.id, watch.handler.clone()))
                .collect()
        };
        for (id, handler) in ready {
            let still_ours = {
                let entries = self.entries();
                entries.owner == thread_mark() && entries.watches.iter().any(|one| one.id == id)
            };
            if still_ours {
                // SAFETY: we hold a reference to the handler.
                unsafe { handler.onFDIsSet(fd) };
            }
        }
    }

    /// Stops watching a descriptor that was closed under us.
    pub fn forget_fd(&self, fd: i32) {
        let dropped = {
            let mut entries = self.entries();
            let (dropped, kept) = std::mem::take(&mut entries.watches)
                .into_iter()
                .partition::<Vec<_>, _>(|watch| watch.fd == fd);
            entries.watches = kept;
            dropped
        };
        drop(dropped);
    }
}

/// Implements `IRunLoop` for `$host`, whose `$list` method gives the list and `$bundle` the
/// bundle to note.
macro_rules! run_loop_of {
    ($host:ty, $list:ident, $bundle:ident) => {
        impl vst3::Steinberg::Linux::IRunLoopTrait for $host {
            unsafe fn registerEventHandler(
                &self,
                handler: *mut vst3::Steinberg::Linux::IEventHandler,
                fd: std::ffi::c_int,
            ) -> vst3::Steinberg::tresult {
                // SAFETY: the plugin gives its handler, or null.
                unsafe { self.$list().register_fd(handler, fd, self.$bundle()) }
            }

            unsafe fn unregisterEventHandler(
                &self,
                handler: *mut vst3::Steinberg::Linux::IEventHandler,
            ) -> vst3::Steinberg::tresult {
                self.$list().unregister_fds(handler)
            }

            unsafe fn registerTimer(
                &self,
                handler: *mut vst3::Steinberg::Linux::ITimerHandler,
                milliseconds: u64,
            ) -> vst3::Steinberg::tresult {
                // SAFETY: the plugin gives its handler, or null.
                unsafe {
                    self.$list()
                        .register_timer(handler, milliseconds, self.$bundle())
                }
            }

            unsafe fn unregisterTimer(
                &self,
                handler: *mut vst3::Steinberg::Linux::ITimerHandler,
            ) -> vst3::Steinberg::tresult {
                self.$list().unregister_timer(handler)
            }
        }
    };
}
pub(crate) use run_loop_of;

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vst3::{Class, ComWrapper};

    use super::*;

    #[derive(Default)]
    struct Handler {
        calls: AtomicUsize,
        then: Mutex<Option<Box<dyn Fn() + Send>>>,
    }

    impl Handler {
        fn called(&self) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(then) = self.then.lock().unwrap().as_ref() {
                then();
            }
        }
    }

    impl Class for Handler {
        type Interfaces = (ITimerHandler, IEventHandler);
    }

    impl ITimerHandlerTrait for Handler {
        unsafe fn onTimer(&self) {
            self.called();
        }
    }

    impl IEventHandlerTrait for Handler {
        unsafe fn onFDIsSet(&self, _: i32) {
            self.called();
        }
    }

    struct Registered {
        handler: ComWrapper<Handler>,
        timer: usize,
        events: usize,
    }

    impl Registered {
        fn new() -> Self {
            let handler = ComWrapper::new(Handler::default());
            let timer = handler.as_com_ref::<ITimerHandler>().unwrap().as_ptr() as usize;
            let events = handler.as_com_ref::<IEventHandler>().unwrap().as_ptr() as usize;
            Self {
                handler,
                timer,
                events,
            }
        }

        fn every(&self, list: &RunLoop, milliseconds: u64, bundle: Option<&Path>) {
            let pointer = self.timer as *mut ITimerHandler;
            // SAFETY: the handler lives as long as `self`.
            let result = unsafe { list.register_timer(pointer, milliseconds, bundle) };
            assert_eq!(result, kResultOk);
        }

        fn watch(&self, list: &RunLoop, fd: i32) {
            let pointer = self.events as *mut IEventHandler;
            // SAFETY: as above.
            assert_eq!(unsafe { list.register_fd(pointer, fd, None) }, kResultOk);
        }

        fn calls(&self) -> usize {
            self.handler.calls.load(Ordering::SeqCst)
        }
    }

    fn claimed() -> Arc<RunLoop> {
        let list = Arc::new(RunLoop::default());
        list.claim(Arc::new(|| {}), None);
        list
    }

    fn later(by: u64) -> Instant {
        Instant::now() + Duration::from_millis(by)
    }

    #[test]
    fn a_timer_repeats_until_it_is_removed() {
        let list = claimed();
        let timer = Registered::new();
        timer.every(&list, 1, None);
        assert!(list.next_due().unwrap() <= later(10));

        // The shortest period is ten milliseconds.
        list.run_due(later(5));
        assert_eq!(timer.calls(), 0);
        list.run_due(later(20));
        list.run_due(later(40));
        assert_eq!(timer.calls(), 2);

        assert_eq!(
            list.unregister_timer(timer.timer as *mut ITimerHandler),
            kResultOk
        );
        list.run_due(later(60));
        assert_eq!(timer.calls(), 2);
        assert_eq!(list.next_due(), None);
    }

    #[test]
    fn a_handler_may_remove_itself_and_the_next_one() {
        let list = claimed();
        let (first, second) = (Registered::new(), Registered::new());
        first.every(&list, 10, None);
        second.every(&list, 10, None);
        let (inner, own, next) = (Arc::clone(&list), first.timer, second.timer);
        *first.handler.then.lock().unwrap() = Some(Box::new(move || {
            inner.unregister_timer(own as *mut ITimerHandler);
            inner.unregister_timer(next as *mut ITimerHandler);
        }));

        list.run_due(later(20));
        list.run_due(later(40));

        assert_eq!((first.calls(), second.calls()), (1, 0));
    }

    #[test]
    fn every_handler_of_a_descriptor_is_told_and_one_removal_takes_all() {
        let list = claimed();
        let (first, second) = (Registered::new(), Registered::new());
        first.watch(&list, 7);
        first.watch(&list, 8);
        second.watch(&list, 7);
        assert_eq!(list.fds(), [7, 8]);

        list.fd_ready(7);
        assert_eq!((first.calls(), second.calls()), (1, 1));

        list.unregister_fds(first.events as *mut IEventHandler);
        assert_eq!(list.fds(), [7]);
        list.forget_fd(7);
        assert!(list.fds().is_empty());
    }

    #[test]
    fn closing_drops_what_the_plugin_forgot() {
        let list = claimed();
        let handler = Registered::new();
        handler.every(&list, 10, None);
        handler.watch(&list, 7);

        list.close();

        assert_eq!(list.next_due(), None);
        assert!(list.fds().is_empty());
        // SAFETY: the handler is live.
        let again = unsafe { list.register_timer(handler.timer as *mut ITimerHandler, 10, None) };
        assert_eq!(again, kResultFalse);
    }

    #[test]
    fn a_new_claim_drops_only_what_the_hung_bundle_registered() {
        let list = claimed();
        let (hung, other) = (Registered::new(), Registered::new());
        hung.every(&list, 10, Some(Path::new("/hung.vst3")));
        other.every(&list, 10, Some(Path::new("/other.vst3")));

        list.claim(Arc::new(|| {}), Some(Path::new("/hung.vst3")));
        list.run_due(later(20));

        assert_eq!((hung.calls(), other.calls()), (0, 1));
    }

    #[test]
    fn a_thread_that_lost_the_claim_runs_nothing() {
        let list = claimed();
        let handler = Registered::new();
        handler.every(&list, 10, None);
        handler.watch(&list, 7);

        std::thread::scope(|scope| {
            scope.spawn(|| list.claim(Arc::new(|| {}), None));
        });
        list.run_due(later(20));
        list.fd_ready(7);

        assert_eq!(handler.calls(), 0);
        assert_eq!(list.next_due(), None);
        assert!(list.fds().is_empty());
    }

    #[test]
    fn a_registration_from_another_thread_wakes_the_owner() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let list = RunLoop::default();
        let counted = Arc::clone(&wakes);
        list.claim(
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
            None,
        );
        let handler = Registered::new();

        handler.every(&list, 10, None);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        std::thread::scope(|scope| {
            scope.spawn(|| handler.every(&list, 10, None));
        });
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }
}
