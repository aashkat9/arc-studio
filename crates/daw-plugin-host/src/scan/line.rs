//! What a scanner child tells the parent.

use daw_model::PluginInfo;
use serde::{Deserialize, Serialize};

/// One line of the result file. The child adds lines as it goes, so what it read survives a
/// plugin that takes the child down.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum ScanLine {
    /// The plugin with this ID is about to be created.
    Reading(String),
    Plugin(Box<PluginInfo>),
    Done,
    Failed(String),
}

/// What the child reports: the plugins, or why the bundle could not be read.
pub(crate) type ChildResult = Result<Vec<PluginInfo>, String>;
