//! Which plugin was loading or running when the program ended, and which are turned off.

use super::LivePlugins;
use daw_audio::take_blame;
use daw_model::DeviceId;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// A device whose plugin may have crashed an earlier session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginSuspect {
    /// The device.
    pub device: DeviceId,
    /// Whether it was being called when the program ended. Otherwise only its window was open.
    pub was_running: bool,
}

/// The list of disabled devices that goes with a loading marker.
pub(super) fn disabled_file(marker: &Path) -> PathBuf {
    marker.with_file_name("disabled-plugins")
}

/// The device IDs in `file`, one to a line. A missing file holds none.
pub(super) fn read_devices(file: &Path) -> BTreeSet<DeviceId> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .map(DeviceId::new)
        .collect()
}

pub(super) fn write_devices(file: &Path, devices: &BTreeSet<DeviceId>) -> std::io::Result<()> {
    if devices.is_empty() {
        return remove_if_present(file);
    }
    let lines: String = devices
        .iter()
        .map(|device| format!("{}\n", device.get()))
        .collect();
    fs::write(file, lines)
}

pub(super) fn remove_if_present(file: &Path) -> std::io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl LivePlugins {
    /// Removes the record of running plugins while this process is still fine. A hung call
    /// never clears its slot, and would look like a crash to the next open.
    pub(crate) fn forget_blame(&self) {
        if self.writes_marker {
            let _ = take_blame(&self.marker);
        }
    }

    pub(crate) fn disabled(&self) -> &BTreeSet<DeviceId> {
        &self.disabled
    }

    /// The name of a plugin that lately took far too long over a block of audio.
    pub(crate) fn slow_plugin(&mut self) -> Option<String> {
        self.rack.as_ref()?.slow_plugin()
    }

    pub(crate) fn take_suspects(&mut self) -> Vec<PluginSuspect> {
        std::mem::take(&mut self.suspects)
    }

    /// Where calls into the plugins of an export are recorded: beside the loading marker.
    pub(crate) fn blame_marker(&self) -> Option<PathBuf> {
        self.writes_marker.then(|| self.marker.clone())
    }

    /// Turns a device's plugin off until [`LivePlugins::retry`].
    pub(crate) fn disable(&mut self, device: DeviceId) {
        self.disabled.insert(device);
        self.save_disabled();
        self.stale = true;
    }

    /// The project moved to another file.
    pub(crate) fn set_marker(&mut self, marker: PathBuf) {
        self.marker = marker;
        self.save_disabled();
        if let Some(rack) = self.rack.as_mut() {
            rack.set_marker(self.writes_marker.then(|| self.marker.clone()));
        }
    }

    /// Tries a disabled or failed device again.
    pub(crate) fn retry(&mut self, device: DeviceId) {
        if self.disabled.remove(&device) {
            self.save_disabled();
        }
        if let Some(rack) = self.rack.as_mut() {
            rack.retry(device);
        }
        self.left_out.remove(&device);
        self.stale = true;
    }

    fn save_disabled(&self) {
        if !self.writes_marker {
            return;
        }
        if let Err(error) = write_devices(&disabled_file(&self.marker), &self.disabled) {
            tracing::warn!(%error, "could not update the list of disabled plugins");
        }
    }
}
