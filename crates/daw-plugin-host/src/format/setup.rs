//! What goes into creating an instance and comes out of activating it, in any format.

use std::path::PathBuf;
use std::sync::Arc;

use daw_model::{DeviceCategory, DeviceId, NoteSupport, PluginStateRef};

use crate::format::Processor;

/// Everything needed to create one instance. The bundle comes from the plugin catalog, never
/// from a project.
#[derive(Debug, Clone)]
pub struct NodeRequest {
    pub device: DeviceId,
    /// The plugin's name, for errors.
    pub name: String,
    pub bundle: PathBuf,
    pub plugin_id: String,
    pub category: DeviceCategory,
    /// The state to load, if the device has one.
    pub state: Option<Arc<[u8]>>,
    /// The state the device starts from. Only a change to it replaces a running instance:
    /// `state` may hold something newer that was captured from that instance.
    pub origin: PluginStateRef,
    /// Parameter values set after the state, by parameter ID.
    pub params: Vec<(u32, f64)>,
    /// The side inputs that have a source, in order.
    pub side_inputs: Vec<u32>,
    /// Whether the scan saw a window. A VST3 plugin is not asked again, as finding out may
    /// build the whole window; a CLAP plugin is.
    pub has_editor: bool,
}

/// What activating an instance gives.
pub(crate) struct Activation {
    pub(crate) processor: Processor,
    pub(crate) latency: u32,
    pub(crate) receives_midi: bool,
    pub(crate) note_support: NoteSupport,
    /// Whether the plugin replaces the block it processes.
    pub(crate) has_output: bool,
    /// Whether the plugin has to be restarted to switch a side input.
    pub(crate) switches_inputs: bool,
}

/// What kind of editor was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorKind {
    /// It goes into a window of ours, with [`Backend::attach_editor`](crate::format::Backend::attach_editor).
    Embedded,
    /// The plugin made a window of its own and shows it.
    Floating,
}
