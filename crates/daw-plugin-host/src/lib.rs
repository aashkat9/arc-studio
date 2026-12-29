//! Finds and reads CLAP and VST3 plugins, and runs the CLAP ones.

mod blame;
mod clap;
mod editor;
mod error;
mod events;
mod format;
mod host;
mod node;
mod paths;
mod platform;
mod rack;
mod requests;
mod scan;
mod thread_role;
mod vst3;

pub use blame::{Blamed, take_blame};
pub use clap::read_entry;
pub use error::{PluginHostError, ScanError};
pub use events::PluginEdit;
pub use format::NodeRequest;
pub use host::{PluginHost, set_hang_limit};
pub use node::{NodeHealth, PluginAudioNode};
pub use paths::{find_bundles, search_paths};
pub use rack::{PluginRack, RackChange, RackState};
pub use scan::{SCAN_FLAG, ScanRequest, load_catalog, run_scan_child, scan};
