//! What goes to `daw-plugin-main` and what comes back.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SendError, Sender, SyncSender, TrySendError};
use std::time::Instant;

use daw_dsp::ProcessConfig;
use daw_model::EditorState;

use crate::PluginHostError;
use crate::blame::Blame;
use crate::events::PluginEdits;
use crate::format::NodeRequest;
use crate::format::Processor;
use crate::node::{NodeHealth, PluginAudioNode};
use crate::platform::Waker;

/// Messages that can wait before a sender blocks. Sending never allocates.
pub(super) const QUEUE_LENGTH: usize = 1024;

/// What `daw-plugin-main` answers, on the channel an instance was opened with.
pub(crate) enum Reply {
    Node {
        key: u64,
        node: Box<PluginAudioNode>,
        health: NodeHealth,
        /// The values the plugin had when it was activated.
        params: Vec<(u32, f64)>,
        /// Every parameter's value after activation.
        values: Vec<(u32, f64)>,
        editor: EditorState,
        edits: PluginEdits,
        /// Whether the plugin has to be restarted to switch a side input.
        switches_inputs: bool,
    },
    /// What an instance has now that its values changed by themselves.
    Rescanned {
        key: u64,
        read_at: Instant,
        values: Vec<(u32, f64)>,
        /// `None` when it cannot save its state.
        state: Option<Vec<u8>>,
        /// Whether the texts asked for before are out of date.
        texts_changed: bool,
    },
    /// The editor was opened or closed, by whomever.
    Editor {
        key: u64,
        state: EditorState,
    },
    EditorFailed {
        key: u64,
        reason: String,
    },
    /// A typing-keyboard key in the instance's editor went down or up.
    #[cfg_attr(
        windows,
        expect(dead_code, reason = "plugin-window keys are read on X11 only")
    )]
    Key {
        key: u64,
        typed: char,
        pressed: bool,
    },
    /// What the plugin saved, `None` when it cannot save its state.
    Captured {
        key: u64,
        state: Result<Option<Vec<u8>>, String>,
    },
    /// The parameter values asked about, in the plugin's words.
    Texts {
        key: u64,
        texts: Vec<(u32, Option<String>)>,
    },
    /// The plugin now takes overlapping notes differently.
    NoteSupport {
        key: u64,
        support: daw_model::NoteSupport,
    },
    /// The plugin says its state changed.
    Dirty {
        key: u64,
    },
    Failed {
        key: u64,
        error: PluginHostError,
    },
    /// The node of an instance that stays open was dropped.
    Retired {
        key: u64,
    },
    RestartRequested {
        key: u64,
    },
}

pub(crate) struct Activate {
    pub(crate) key: u64,
    pub(crate) config: ProcessConfig,
    pub(crate) params: Vec<(u32, f64)>,
    /// The ports of the side inputs to switch on.
    pub(crate) side_inputs: Vec<u32>,
    /// The session may have moved to another file since the instance was opened.
    pub(crate) marker: Option<PathBuf>,
    pub(crate) blame: Option<Arc<Blame>>,
}

pub(crate) struct Open {
    pub(crate) key: u64,
    pub(crate) request: NodeRequest,
    pub(crate) config: ProcessConfig,
    /// Written while the plugin is being set up, so a crash names it.
    pub(crate) marker: Option<PathBuf>,
    /// Where calls into the plugin are recorded.
    pub(crate) blame: Option<Arc<Blame>>,
    pub(crate) replies: Sender<Reply>,
    /// An offline instance renders offline and closes when its node is dropped.
    pub(crate) offline: bool,
}

pub(crate) enum Message {
    Open(Box<Open>),
    /// Makes a new node for an instance whose last one was dropped.
    Activate(Box<Activate>),
    /// Saves an instance's state. Answered even when the instance is gone.
    Capture {
        key: u64,
        replies: Sender<Reply>,
    },
    /// Asks for parameter values in the plugin's words.
    Texts {
        key: u64,
        values: Vec<(u32, f64)>,
        replies: Sender<Reply>,
    },
    /// Asks for a [`Reply::Rescanned`].
    Rescan {
        key: u64,
    },
    /// Opens an instance's own editor. Does nothing when it is open.
    OpenEditor {
        key: u64,
        title: String,
    },
    CloseEditor {
        key: u64,
    },
    /// Destroys an instance, at once or when its node is dropped.
    Close {
        key: u64,
    },
    Retire {
        key: u64,
        processor: Box<Processor>,
    },
    RestartRequested {
        key: u64,
    },
    Callback {
        key: u64,
    },
    Flush {
        done: SyncSender<()>,
    },
}

impl Message {
    /// The instance whose plugin handling this may call. `Open` records its own.
    pub(super) fn key(&self) -> Option<u64> {
        match self {
            Self::Activate(activate) => Some(activate.key),
            Self::Capture { key, .. }
            | Self::Texts { key, .. }
            | Self::Rescan { key }
            | Self::OpenEditor { key, .. }
            | Self::CloseEditor { key }
            | Self::Close { key }
            | Self::Retire { key, .. }
            | Self::RestartRequested { key }
            | Self::Callback { key } => Some(*key),
            Self::Open(_) | Self::Flush { .. } => None,
        }
    }
}

/// Sends to `daw-plugin-main` and wakes it.
#[derive(Clone)]
pub(crate) struct Mailbox {
    pub(super) messages: SyncSender<Message>,
    pub(super) waker: Waker,
}

impl Mailbox {
    /// Waits for room in the queue.
    pub(crate) fn send(&self, message: Message) -> Result<(), SendError<Message>> {
        self.messages.send(message)?;
        self.waker.wake();
        Ok(())
    }

    /// Has the thread look around without a message.
    pub(crate) fn wake(&self) {
        self.waker.wake();
    }

    /// Never blocks or allocates, so it is fine from the audio thread.
    pub(crate) fn try_send(&self, message: Message) -> Result<(), TrySendError<Message>> {
        self.messages.try_send(message)?;
        self.waker.wake();
        Ok(())
    }
}

/// A number no other instance has, chosen by the caller so it can close an instance that is
/// still being opened.
pub(crate) fn next_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
