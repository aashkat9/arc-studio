//! Owns the canonical `ProjectState`: command execution with undo and redo, the project file
//! on disk with its lock, autosave and recovery, and asset import.

#![warn(missing_docs)]

mod app_dirs;
mod edit;
mod engine;
mod error;
mod integrity;
mod library;
mod media;
mod overlaps;
mod plugins;
mod project;
mod session;
#[cfg(test)]
mod test_support;

pub use app_dirs::{set_state_dir, use_test_state_dir};
pub use daw_audio::{InputDevice, OutputDevice};
pub use edit::Applied;
pub use engine::EngineHandle;
pub use engine::devices::{audio_devices, audio_hosts, audio_input_devices};
pub use engine::render::{
    PluginStates, RenderOptions, RenderReport, render_mixdown, render_mixdown_cancellable,
};
pub use error::{CoreError, EntityKind};
pub use integrity::lost::{LostConnection, lost_connections};
pub use integrity::routing::{bus_sources, can_join_group, routing_targets, sends_from};
pub use integrity::sidechain::{
    chains_within, channel_of_device, channel_of_source, device_place_name, sidechain_source_name,
    sidechain_sources, sidechains_from,
};
pub use library::{
    Added, Category, Folder, Kit, Library, Sample, Sound, SoundGroup, add_to_library, check_kit,
    create_folder, drum_kit_commands, library_dir, library_search_dirs, load_sample, scan_library,
    scan_user_library, sound_groups, user_library_dir,
};
pub use media::midi_file::export_midi;
pub use media::peaks::{PeakBucket, PeakLevel, Peaks, waveform_peaks, waveform_peaks_cached};
pub use overlaps::{OverlapSpread, SpreadRow, apply_overlap_spread, spread_overlaps};
pub use plugins::live::PluginSuspect;
pub use plugins::states::MAX_STATE_BYTES;
pub use plugins::{
    catalog_plugin, inspect_plugin, plugin_catalog, run_internal_plugin_scan, scan_plugins,
};
pub use project::file::{AutosaveId, read_project, stored_asset_paths};
pub use project::format::validate_asset_path;
pub use project::lock::{LockInfo, ProcessKind, owner_file_for, project_in_use};
pub use session::{ActionResult, OpenReport, RecordingReport, Session};
