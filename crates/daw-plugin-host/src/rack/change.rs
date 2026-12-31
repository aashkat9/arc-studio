//! What the rack tells the engine and the session.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use daw_model::{DeviceId, EditorState, NoteSupport, PluginStateRef};

use crate::node::PluginAudioNode;

/// What a device's plugin is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RackState {
    Loading,
    Loaded {
        latency_samples: u32,
        note_support: NoteSupport,
        editor: EditorState,
    },
    Failed {
        reason: String,
    },
}

/// What the engine has to do about a device.
pub enum RackChange {
    /// Put this node in the engine.
    Ready {
        device: DeviceId,
        node: Box<PluginAudioNode>,
        /// Higher than that of every node before, so the engine tells them apart.
        generation: u64,
        /// The values the plugin had when it was activated.
        params: BTreeMap<u32, f64>,
    },
    /// A typing-keyboard key went down or up in the device's editor.
    Key {
        device: DeviceId,
        /// Its letter on a US layout.
        key: char,
        pressed: bool,
    },
    /// Take the device's node out of the engine and drop it.
    Withdraw { device: DeviceId },
    /// What a device's plugin saved, for the state it was opened from.
    Captured {
        device: DeviceId,
        name: String,
        origin: PluginStateRef,
        state: Arc<[u8]>,
    },
    /// A device's state could not be saved.
    CaptureFailed {
        device: DeviceId,
        name: String,
        reason: String,
    },
    /// The device's plugin now takes overlapping notes differently.
    NoteSupport {
        device: DeviceId,
        support: NoteSupport,
    },
    /// A plugin says its state changed.
    Dirty,
    /// The device's editor is closed, by whomever.
    EditorClosed { device: DeviceId },
    /// The device's values changed by themselves, as with a preset, or some of its edits were
    /// lost. This is what it has.
    Rescanned {
        device: DeviceId,
        /// The state it was opened from.
        origin: PluginStateRef,
        read_at: Instant,
        values: Vec<(u32, f64)>,
        /// `None` when it cannot save its state.
        state: Option<Arc<[u8]>>,
    },
    /// The plugin plays, but its own editor could not be opened.
    EditorFailed { name: String, reason: String },
    /// Plugins were lost with a thread that hung. [`PluginRack::set_wanted`](crate::PluginRack::set_wanted) opens them again.
    Lost,
    /// The device's plugin does not work. Reported once.
    Failed {
        device: DeviceId,
        name: String,
        reason: String,
    },
}
