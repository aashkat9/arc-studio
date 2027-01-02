//! `daw-plugin-main`: the one thread that loads plugin libraries and owns their instances.

mod editors;
mod instances;
mod mailbox;
mod thread;

pub(crate) use mailbox::{Activate, Mailbox, Message, Open, Reply, next_key};
#[cfg(windows)]
pub(crate) use thread::work_while_dragging;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use daw_dsp::ProcessConfig;
use daw_model::{DeviceCategory, DeviceId, EditorState};

use crate::PluginHostError;
use crate::blame::{Blame, Mark, Running};
use crate::editor::Editor;
use crate::format::{Backend, Module, NodeRequest};
use crate::node::{NodeHealth, PluginAudioNode};
use crate::platform::Windows;
use crate::requests::{MainRequests, SharedRequests};

use mailbox::QUEUE_LENGTH;

/// The handle to `daw-plugin-main`.
pub struct PluginHost {
    /// The thread that new work goes to. Replaced when a plugin hangs it.
    current: Mutex<PluginThread>,
    /// The devices whose plugins hung the threads before it, oldest first.
    hung: Mutex<Vec<DeviceId>>,
    /// Set once the thread misses a deadline: a plugin has hung it.
    unresponsive: AtomicBool,
}

struct PluginThread {
    mailbox: Mailbox,
    busy: Busy,
}

/// Since when a thread has been in a call that must end, and for which device and bundle.
type Busy = Arc<Mutex<Option<Call>>>;

#[derive(Debug, Clone)]
struct Call {
    since: Instant,
    device: DeviceId,
    bundle: PathBuf,
}

/// How long loading, activating or reading one plugin may take before its thread is given up.
/// Editor and UI calls are not timed: a plugin may show a modal menu or dialog there.
static HANG_LIMIT_MS: AtomicU64 = AtomicU64::new(30_000);

/// For tests, which cannot wait that long.
#[doc(hidden)]
pub fn set_hang_limit(limit: Duration) {
    HANG_LIMIT_MS.store(limit.as_millis() as u64, Ordering::Relaxed);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the thread busy until dropped.
struct Timed {
    busy: Busy,
    previous: Option<Call>,
}

impl Timed {
    fn start(busy: &Busy, device: DeviceId, bundle: &Path) -> Self {
        let previous = lock(busy).replace(Call {
            since: Instant::now(),
            device,
            bundle: bundle.to_owned(),
        });
        Self {
            busy: Arc::clone(busy),
            previous,
        }
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        *lock(&self.busy) = self.previous.take();
    }
}

/// `hung` is the bundle that hung the thread this one replaces.
fn start_thread(hung: Option<PathBuf>) -> PluginThread {
    let (messages, receiver) = sync_channel(QUEUE_LENGTH);
    let own = messages.clone();
    let (started, waker) = channel();
    let busy = Busy::default();
    let own_busy = Arc::clone(&busy);
    let spawned = std::thread::Builder::new()
        .name("daw-plugin-main".to_owned())
        .spawn(move || thread::run(receiver, own, own_busy, &started, hung.as_deref()));
    // Without the thread every request reports that it does not respond.
    if let Err(error) = spawned {
        tracing::error!(%error, "could not start the plugin thread");
    }
    let mailbox = Mailbox {
        messages,
        waker: waker.recv().unwrap_or_default(),
    };
    PluginThread { mailbox, busy }
}

impl PluginHost {
    /// The process's plugin thread, started on first use. There is one, so two threads never
    /// run a library's initializers at the same time, until a plugin hangs it and another
    /// takes over.
    #[must_use]
    pub fn global() -> &'static PluginHost {
        static HOST: OnceLock<PluginHost> = OnceLock::new();
        HOST.get_or_init(|| PluginHost {
            current: Mutex::new(start_thread(None)),
            hung: Mutex::default(),
            unresponsive: AtomicBool::new(false),
        })
    }

    fn mailbox(&self) -> Mailbox {
        lock(&self.current).mailbox.clone()
    }

    /// Leaves a hung thread behind, with every instance on it, and starts another.
    pub(crate) fn replace_if_hung(&self) {
        let limit = Duration::from_millis(HANG_LIMIT_MS.load(Ordering::Relaxed));
        let mut current = lock(&self.current);
        let Some(call) = lock(&current.busy).clone() else {
            return;
        };
        let device = call.device;
        if call.since.elapsed() < limit {
            return;
        }
        tracing::error!(
            device = device.get(),
            "a plugin hangs, so its thread is left behind"
        );
        *current = start_thread(Some(call.bundle));
        lock(&self.hung).push(device);
        self.unresponsive.store(false, Ordering::Release);
    }

    /// How many threads have been left behind.
    pub(crate) fn replaced(&self) -> usize {
        lock(&self.hung).len()
    }

    /// The devices that hung the threads left behind after the first `seen`.
    pub(crate) fn hung_after(&self, seen: usize) -> Vec<DeviceId> {
        lock(&self.hung).iter().skip(seen).copied().collect()
    }

    /// Creates, restores and activates one instance for an offline render. It is destroyed
    /// when its node is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`PluginHostError`] when the plugin cannot be loaded or set up, and
    /// [`PluginHostError::NotResponding`] when the deadline passes.
    pub fn create(
        &self,
        request: NodeRequest,
        config: ProcessConfig,
        deadline: Instant,
    ) -> Result<(Box<PluginAudioNode>, NodeHealth), PluginHostError> {
        self.create_recorded(request, config, None, deadline)
    }

    /// [`PluginHost::create`], recording calls into the plugin beside the loading marker at
    /// `marker`, as [`crate::take_blame`] reads them.
    ///
    /// # Errors
    ///
    /// As [`PluginHost::create`].
    pub fn create_recorded(
        &self,
        request: NodeRequest,
        config: ProcessConfig,
        marker: Option<&Path>,
        deadline: Instant,
    ) -> Result<(Box<PluginAudioNode>, NodeHealth), PluginHostError> {
        let not_responding = PluginHostError::NotResponding {
            name: request.name.clone(),
        };
        self.replace_if_hung();
        if self.unresponsive.load(Ordering::Acquire) {
            return Err(not_responding);
        }
        let (replies, answer) = channel();
        let open = Open {
            key: next_key(),
            request,
            config,
            marker: None,
            blame: marker.and_then(Blame::beside),
            replies,
            offline: true,
        };
        if self.mailbox().send(Message::Open(Box::new(open))).is_err() {
            return Err(not_responding);
        }
        match self.wait(&answer, deadline) {
            Some(Reply::Node { node, health, .. }) => Ok((node, health)),
            Some(Reply::Failed { error, .. }) => Err(error),
            _ => Err(not_responding),
        }
    }

    /// Sends without waiting. Gives the message back when the queue has no room.
    pub(crate) fn try_send(&self, message: Message) -> Result<(), Message> {
        match self.mailbox().try_send(message) {
            Ok(()) => Ok(()),
            // Without the thread there is nothing to tell.
            Err(TrySendError::Disconnected(_)) => Ok(()),
            Err(TrySendError::Full(message)) => Err(message),
        }
    }

    /// Returns once every node dropped before this call has been destroyed.
    ///
    /// # Errors
    ///
    /// Returns [`PluginHostError::NotResponding`] when the deadline passes.
    pub fn flush(&self, deadline: Instant) -> Result<(), PluginHostError> {
        let not_responding = PluginHostError::NotResponding {
            name: "a plugin".to_owned(),
        };
        if self.unresponsive.load(Ordering::Acquire) {
            return Err(not_responding);
        }
        let (done, answer) = sync_channel(1);
        if self.mailbox().send(Message::Flush { done }).is_err() {
            return Err(not_responding);
        }
        // Running out of time here does not mean a plugin hangs: one may only be slow to load.
        let remaining = deadline.saturating_duration_since(Instant::now());
        answer.recv_timeout(remaining).map_err(|_| not_responding)
    }

    fn wait<T>(&self, answer: &Receiver<T>, deadline: Instant) -> Option<T> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match answer.recv_timeout(remaining) {
            Ok(value) => Some(value),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                self.unresponsive.store(true, Ordering::Release);
                None
            }
        }
    }
}

/// One plugin instance with what activating it again takes.
struct Instance {
    backend: Backend,
    /// What the plugin asks for. A format may mark its plugin `Send` whatever it holds, as
    /// clack does, so the `Rc` is sound only while the last reference to the plugin is dropped
    /// on `daw-plugin-main`: `retire` drops the processor before the instance.
    requests: Rc<MainRequests>,
    shared: Arc<SharedRequests>,
    device: DeviceId,
    bundle: PathBuf,
    category: DeviceCategory,
    editor: Option<Editor>,
    /// The same for the audio thread.
    editor_open: Arc<AtomicBool>,
    marker: Option<PathBuf>,
    /// Records this thread's calls.
    mark: Option<Mark>,
    /// Held while the editor is open.
    editor_record: Option<Running>,
    replies: Sender<Reply>,
    offline: bool,
    /// Whether a node holds the audio processor.
    active: bool,
    closing: bool,
}

impl Instance {
    /// Records a call into the plugin until the result is dropped.
    fn running(&self) -> Option<Running> {
        self.mark.as_ref().map(Mark::enter)
    }

    /// Held around a call into the plugin: the blame mark, and with `busy` also the hang timer.
    fn guard(&self, busy: Option<&Busy>) -> (Option<Timed>, Option<Running>) {
        let timed = busy.map(|busy| Timed::start(busy, self.device, &self.bundle));
        (timed, self.running())
    }

    fn editor_state(&self, has_windows: bool) -> EditorState {
        if !self.backend.has_editor() {
            return EditorState::Absent;
        }
        if !has_windows {
            return EditorState::Unavailable;
        }
        if self.editor.is_some() {
            EditorState::Open
        } else {
            EditorState::Closed
        }
    }
}

struct Instances {
    /// Never unloaded: unloading a C++ library mid-session is a common source of crashes.
    entries: HashMap<PathBuf, Module>,
    live: HashMap<u64, Instance>,
    mailbox: Mailbox,
    /// What the host watches for a hang.
    busy: Busy,
    /// Connected when the first plugin with an editor is loaded.
    windows: Option<Windows>,
}
