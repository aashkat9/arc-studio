//! The third-party plugins of a playing session: which devices get one, what each is doing,
//! and handing their nodes to the engine. It also remembers which plugin crashed while it was
//! loading, so that project can still be opened.
//!
//! Files in the project's lock folder do that. The loading marker names the device being
//! loaded right now. The next session that finds one moves it to the list of disabled devices,
//! which stays until the user tries the device again.
//!
//! A crash later on is recorded too (see [`daw_audio::take_blame`]). A force quit looks the
//! same, so those devices are only reported, and the user decides.

mod blame;
mod captures;
mod editors;
mod rack;

pub use blame::PluginSuspect;
pub(crate) use captures::Reading;
pub(crate) use rack::{connected_inputs, node_request};

use blame::disabled_file;
use blame::read_devices;
use blame::remove_if_present;
use blame::write_devices;
use daw_audio::{PluginRack, take_blame};
use daw_model::{AudioEvent, DeviceId, ExternalDeviceStatus, PluginCatalog, PluginStateRef};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug)]
pub(crate) struct LivePlugins {
    /// Made when the first device needs one.
    rack: Option<PluginRack>,
    catalog: Option<PluginCatalog>,
    play: bool,
    marker: PathBuf,
    /// Only a session that holds the project's lock writes the marker.
    writes_marker: bool,
    /// Not yet reported.
    suspects: Vec<PluginSuspect>,
    /// Devices whose plugin crashed the program while loading, or that the user turned off.
    disabled: BTreeSet<DeviceId>,
    /// Whether the project may want other plugins than the rack was told.
    stale: bool,
    /// The devices the rack was not given, and why.
    left_out: BTreeMap<DeviceId, ExternalDeviceStatus>,
    events: Vec<AudioEvent>,
    /// The newest state each plugin saved, by the state it was opened from. Outside the
    /// project and undo: it is used when writing, rendering or opening that state again.
    captures: HashMap<(DeviceId, PluginStateRef), Arc<[u8]>>,
    /// A plugin said its state changed, and the project has not been saved since.
    dirty: bool,
    /// Not compared with the project yet, at most one for each device.
    readings: Vec<Reading>,
    closed_editors: Vec<DeviceId>,
    /// Values that plugins have but do not want recorded.
    shown: BTreeMap<(DeviceId, u32), f64>,
    /// When a value of the device, or anything in the project, last changed.
    changed: BTreeMap<DeviceId, Instant>,
    synced: Option<Instant>,
}

impl Drop for LivePlugins {
    fn drop(&mut self) {
        // First, so that a crash while the plugins are torn down is still recorded.
        self.rack = None;
        // A panic is a crash: the next open should say what was running.
        if !std::thread::panicking() {
            self.forget_blame();
        }
    }
}

impl LivePlugins {
    pub(crate) fn new(marker: &Path, writes_marker: bool) -> Self {
        let list = disabled_file(marker);
        let mut disabled = read_devices(&list);
        // A marker still there means the last load of that device never finished.
        let crashed = read_devices(marker);
        let blamed = if writes_marker {
            take_blame(marker)
        } else {
            Default::default()
        };
        let suspects = |devices: BTreeSet<DeviceId>, was_running| {
            devices.into_iter().map(move |device| PluginSuspect {
                device,
                was_running,
            })
        };
        let suspects = suspects(blamed.running, true)
            .chain(suspects(blamed.editing, false))
            .filter(|suspect| !crashed.contains(&suspect.device));
        let suspects: Vec<_> = suspects.collect();
        if !crashed.is_empty() {
            disabled.extend(crashed);
            if writes_marker
                && let Err(error) =
                    write_devices(&list, &disabled).and_then(|()| remove_if_present(marker))
            {
                tracing::warn!(%error, "could not remember the plugin that crashed");
            }
        }
        Self {
            rack: None,
            catalog: None,
            play: true,
            marker: marker.to_path_buf(),
            writes_marker,
            suspects,
            disabled,
            stale: true,
            left_out: BTreeMap::new(),
            events: Vec::new(),
            captures: HashMap::new(),
            dirty: false,
            readings: Vec::new(),
            closed_editors: Vec::new(),
            shown: BTreeMap::new(),
            changed: BTreeMap::new(),
            synced: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_forgets_what_was_recorded_as_running() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("loading-plugin");
        let record = dir.path().join("running-plugins");
        let plugins = LivePlugins::new(&marker, true);
        // What a hung call leaves in its slot for good.
        std::fs::write(&record, 4_u64.to_ne_bytes()).unwrap();

        drop(plugins);

        assert!(!record.exists());
    }
}
