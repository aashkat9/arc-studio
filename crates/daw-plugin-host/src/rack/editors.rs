//! The editors of the rack's plugins, and what users do in them.

use std::time::{Duration, Instant};

use daw_model::{DeviceId, EditorState};

use crate::events::{PluginEdit, PluginEdits};
use crate::host::Message;

use super::PluginRack;

impl PluginRack {
    /// Opens the editor of a device's plugin in a window named `title`, now or once the plugin
    /// is loaded. [`PluginRack::state`] says when it is open.
    pub fn open_editor(&mut self, device: DeviceId, title: String) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        slot.editor_title = Some(title);
        self.send_editor(device);
        self.send_waiting();
    }

    pub fn close_editor(&mut self, device: DeviceId) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        slot.editor_title = None;
        self.outbox
            .push_back(Message::CloseEditor { key: slot.key });
        self.send_waiting();
    }

    pub fn close_editors(&mut self) {
        let devices: Vec<DeviceId> = self.slots.keys().copied().collect();
        for device in devices {
            self.close_editor(device);
        }
    }

    /// Asks for the editor the user wants open, if the plugin can show it.
    pub(super) fn send_editor(&mut self, device: DeviceId) {
        let Some(slot) = self.slots.get(&device) else {
            return;
        };
        if let Some(title) = &slot.editor_title
            && slot.editor == EditorState::Closed
        {
            self.outbox.push_back(Message::OpenEditor {
                key: slot.key,
                title: title.clone(),
            });
        }
    }

    /// What users did in the plugins' own editors since the last call, in order for each device.
    /// Left where it is until this is called.
    pub fn take_edits(&mut self) -> Vec<(DeviceId, PluginEdit)> {
        let mut taken = Vec::new();
        for (device, slot) in &mut self.slots {
            for queue in &mut slot.edits {
                while let Some(edit) = queue.next() {
                    taken.push((*device, edit));
                }
            }
            if !slot.rescanning && slot.edits.iter().any(PluginEdits::take_lost) {
                slot.rescanning = true;
                self.outbox.push_back(Message::Rescan { key: slot.key });
            }
            slot.edits.retain(|queue| !queue.is_finished());
        }
        self.send_waiting();
        taken
    }

    /// Has a device's values and state read. [`RackChange::Rescanned`](crate::RackChange::Rescanned) brings them.
    pub fn rescan(&mut self, device: DeviceId) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        if !slot.rescanning {
            slot.rescanning = true;
            self.outbox.push_back(Message::Rescan { key: slot.key });
            self.send_waiting();
        }
    }

    /// Has every device with an open editor read: not every plugin says what is done there.
    pub fn rescan_open_editors(&mut self) {
        let open: Vec<DeviceId> = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.editor == EditorState::Open)
            .map(|(device, _)| *device)
            .collect();
        for device in open {
            self.rescan(device);
        }
    }

    /// Whether a device asked to be read has not answered yet.
    #[must_use]
    pub fn is_rescanning(&self) -> bool {
        self.slots.values().any(|slot| slot.rescanning)
    }

    /// Waits until every device asked to be read has answered, or for `deadline`.
    pub fn wait_rescans(&mut self, deadline: Instant) {
        self.send_waiting();
        while self.is_rescanning() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }
            // A full queue is emptied by the plugin thread, so look again soon.
            if let Ok(reply) = self
                .answers
                .recv_timeout(remaining.min(Duration::from_millis(10)))
            {
                self.handle(reply);
            }
            self.send_waiting();
        }
    }
}
