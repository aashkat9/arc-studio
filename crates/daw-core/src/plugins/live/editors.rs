//! The plugins' own windows.

use super::LivePlugins;
use crate::engine::EngineHandle;
use daw_audio::{PluginEdit, PluginRack};
use daw_model::DeviceId;
use std::time::Instant;

impl LivePlugins {
    /// Opens the plugin's own editor in a window named `title`.
    pub(crate) fn open_editor(&mut self, device: DeviceId, title: String) {
        if let Some(rack) = self.rack.as_mut() {
            rack.open_editor(device, title);
        }
    }

    pub(crate) fn close_editor(&mut self, device: DeviceId) {
        if let Some(rack) = self.rack.as_mut() {
            rack.close_editor(device);
        }
    }

    /// Without an engine nothing carries what the user does in the editors.
    pub(crate) fn close_editors(&mut self) {
        if let Some(rack) = self.rack.as_mut() {
            rack.close_editors();
        }
    }

    pub(crate) fn take_edits(&mut self) -> Vec<(DeviceId, PluginEdit)> {
        self.rack
            .as_mut()
            .map_or_else(Vec::new, PluginRack::take_edits)
    }

    pub(crate) fn take_closed_editors(&mut self) -> Vec<DeviceId> {
        std::mem::take(&mut self.closed_editors)
    }

    /// Asks for every device with an open editor to be read.
    pub(crate) fn rescan_open_editors(&mut self) {
        if let Some(rack) = self.rack.as_mut() {
            rack.rescan_open_editors();
        }
    }

    pub(crate) fn rescan(&mut self, device: DeviceId) {
        if let Some(rack) = self.rack.as_mut() {
            rack.rescan(device);
        }
    }

    /// Waits for the reads asked for and takes them in. `false` when none was waited for.
    pub(crate) fn wait_rescans(
        &mut self,
        engine: Option<&mut EngineHandle>,
        deadline: Instant,
    ) -> bool {
        let Some(rack) = self.rack.as_mut().filter(|rack| rack.is_rescanning()) else {
            return false;
        };
        rack.wait_rescans(deadline);
        self.apply_changes(engine);
        true
    }
}
