//! What users do in the plugins' own editors, turned into undo steps. The plugin already has
//! the value it reports, so it is stored without being sent back.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use daw_audio::PluginEdit;
use daw_model::{DeviceId, DeviceKind, EditCommand, ExternalDevice, ParamId, PluginParamInfo};

use super::Session;
use crate::error::CoreError;
use crate::plugins::live::Reading;

/// What a plugin reports is one step until there is a pause this long. That covers values without
/// a gesture around them, and plugins that put a gesture around every step of a drag.
const JOIN_WINDOW: Duration = Duration::from_millis(500);
/// How far apart, relative to their size, two values are that a plugin only rounded.
const ROUNDING: f64 = 1e-4;

/// The owner of the session's open transaction, when that is a plugin's editor.
#[derive(Debug)]
pub(super) struct EditorEdit {
    device: DeviceId,
    /// The parameters whose knobs the user holds.
    held: BTreeSet<u32>,
    /// The parameter whose knob was let go last.
    released: Option<u32>,
    last_value: Instant,
}

impl Session {
    /// The value of a plugin's parameter as the plugin has it, also when the project does not
    /// set it. `None` when nobody knows.
    #[must_use]
    pub fn plugin_value(&self, device: DeviceId, param: u32) -> Option<f64> {
        self.plugins
            .shown(device, param)
            .or_else(|| self.known_value(device, param))
    }

    fn known_value(&self, device: DeviceId, param: u32) -> Option<f64> {
        let external = self.external(device)?;
        let stored = external.params.get(&param).and_then(|param| param.value);
        stored.or_else(|| self.plugins.value(device, &external.state, param))
    }

    fn external(&self, device: DeviceId) -> Option<&ExternalDevice> {
        match &self.state.devices.get(&device)?.kind {
            DeviceKind::External(external) => Some(external),
            DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
        }
    }

    /// Whether the open transaction is one that the user made in Arc. What happens in the
    /// editors waits for its end, so that the two do not mix.
    fn is_user_editing(&self) -> bool {
        self.history.transaction().is_some() && self.editor_edit.is_none()
    }

    /// Brings in what users did in the editors since the last call.
    pub(super) fn follow_editors(&mut self) {
        if self.is_user_editing() {
            return;
        }
        self.follow_edits();
        let finished = self
            .editor_edit
            .as_ref()
            .is_some_and(|edit| edit.held.is_empty() && edit.last_value.elapsed() >= JOIN_WINDOW);
        if finished {
            self.commit_editor_edit();
        }
        self.follow_readings();
    }

    /// Ends whatever an editor has open, because something else is about to happen. A plugin
    /// that never ends a gesture must not keep the user from saving.
    pub(super) fn settle_editors(&mut self) {
        if self.is_user_editing() {
            return;
        }
        self.follow_edits();
        self.commit_editor_edit();
        self.follow_readings();
    }

    fn follow_edits(&mut self) {
        for (device, edit) in self.plugins.take_edits() {
            self.follow_edit(device, edit);
        }
        for device in self.plugins.take_closed_editors() {
            if self.is_editor_edit_of(device) {
                self.commit_editor_edit();
            }
            // Not every plugin says what was done in its window.
            self.plugins.rescan(device);
        }
    }

    fn is_editor_edit_of(&self, device: DeviceId) -> bool {
        self.editor_edit
            .as_ref()
            .is_some_and(|edit| edit.device == device)
    }

    fn follow_edit(&mut self, device: DeviceId, edit: PluginEdit) {
        self.plugins.note_change(device);
        match edit {
            PluginEdit::Begin { param } => {
                if self.is_read_only() {
                    return;
                }
                let Some(info) = self.settable_param(device, param) else {
                    return;
                };
                if self.turns_another_knob(device, param) {
                    self.commit_editor_edit();
                }
                self.open_editor_edit(device, &info).held.insert(param);
            }
            PluginEdit::Value {
                param,
                value,
                recorded,
            } => self.follow_value(device, param, value, recorded),
            // The step stays open for the pause, in case the drag goes on.
            PluginEdit::End { param } => {
                if let Some(edit) = self.editor_edit.as_mut()
                    && edit.device == device
                    && edit.held.remove(&param)
                {
                    edit.released = Some(param);
                    edit.last_value = Instant::now();
                }
            }
        }
    }

    /// Whether the open edit is finished with a knob other than `param`.
    fn turns_another_knob(&self, device: DeviceId, param: u32) -> bool {
        self.editor_edit.as_ref().is_some_and(|edit| {
            edit.device == device
                && edit.held.is_empty()
                && edit.released.is_some_and(|released| released != param)
        })
    }

    fn settable_param(&mut self, device: DeviceId, param: u32) -> Option<PluginParamInfo> {
        let DeviceKind::External(external) = &self.state.devices.get(&device)?.kind else {
            return None;
        };
        let info = self.plugins.param_info(external, param);
        if info.is_none() {
            tracing::debug!(param, "a plugin changed a parameter that cannot be set");
        }
        info
    }

    fn follow_value(&mut self, device: DeviceId, param: u32, value: f64, recorded: bool) {
        let Some(info) = self.settable_param(device, param) else {
            return;
        };
        if !value.is_finite() {
            return;
        }
        // Not `f64::clamp`, which panics on a range that is backwards or NaN.
        let value = value.max(info.min).min(info.max);
        if !recorded || self.is_read_only() {
            self.plugins.show_value(device, param, value);
            return;
        }
        self.plugins.forget_shown(device, param);
        if !self.is_editor_edit_of(device) && self.known_value(device, param) == Some(value) {
            return;
        }
        self.open_editor_edit(device, &info).last_value = Instant::now();
        let new_param = self
            .external(device)
            .is_some_and(|external| !external.params.contains_key(&param))
            .then_some(info);
        let command = EditCommand::SetDeviceParam {
            device,
            param: ParamId::Plugin(param),
            value,
        };
        if let Err(error) = self.apply_in_place(command, new_param) {
            tracing::warn!(%error, "could not follow a change made in a plugin's editor");
            return;
        }
        // A plugin that is activated again starts from the new value.
        self.plugins.mark_stale();
        if let Some(stored) = self.known_value(device, param)
            && let Some(engine) = self.engine.as_mut()
        {
            engine.controller().note_plugin_param(device, param, stored);
        }
    }

    /// The device's open edit. Opens one, named after `param`, if there is none.
    fn open_editor_edit(&mut self, device: DeviceId, param: &PluginParamInfo) -> &mut EditorEdit {
        if !self.is_editor_edit_of(device) {
            self.commit_editor_edit();
            self.open_transaction(format!("Change {}", param.name));
        }
        self.editor_edit.get_or_insert_with(|| EditorEdit {
            device,
            held: BTreeSet::new(),
            released: None,
            last_value: Instant::now(),
        })
    }

    fn commit_editor_edit(&mut self) {
        if self.editor_edit.take().is_none() {
            return;
        }
        if let Err(error) = self.close_transaction() {
            tracing::warn!(%error, "could not keep a change made in a plugin's editor");
        }
    }

    /// Looks at what plugins had when they said that their values changed, which they do when
    /// the user picks a preset.
    fn follow_readings(&mut self) {
        for reading in self.plugins.take_readings() {
            let is_current = self
                .external(reading.device)
                .is_some_and(|external| external.state == reading.origin);
            if !is_current {
                continue;
            }
            if !self.plugins.is_settled(&reading) {
                self.plugins.read_again(reading);
                continue;
            }
            // Some plugins say so for no reason, or after a change that is known already.
            if !self.differs(&reading) {
                self.plugins.keep_capture(reading);
                continue;
            }
            if self.is_read_only() {
                for (param, value) in reading.values {
                    self.follow_value(reading.device, param, value, false);
                }
                continue;
            }
            self.commit_editor_edit();
            if let Err(error) = self.follow_preset(reading) {
                tracing::warn!(%error, "could not keep a preset chosen in a plugin");
            }
        }
    }

    fn differs(&self, reading: &Reading) -> bool {
        reading.values.iter().any(|&(param, value)| {
            self.known_value(reading.device, param)
                .is_none_or(|known| !is_same(known, value))
        })
    }

    /// The plugin has the preset already, so the project takes its state without loading the
    /// plugin again.
    fn follow_preset(&mut self, reading: Reading) -> Result<(), CoreError> {
        let device = reading.device;
        let Some(state) = reading.state else {
            // A plugin that cannot save its state has nothing but its values.
            for (param, value) in reading.values {
                let known = self.known_value(device, param);
                if known.is_none_or(|known| !is_same(known, value)) {
                    self.follow_value(device, param, value, true);
                }
            }
            self.commit_editor_edit();
            return Ok(());
        };
        let sha256 = self.plugin_states.insert(state.to_vec())?;
        let result = self.apply_settled(EditCommand::DeviceLoadState { device, sha256 });
        // Also after an error, which is about the engine: the project has the preset. The next
        // look at the project must find that the plugin does too.
        if let Some(origin) = self.external(device).map(|external| external.state.clone())
            && origin != reading.origin
        {
            self.plugins.adopt(device, origin, reading.values);
        }
        result.map(|_| ())
    }
}

fn is_same(known: f64, value: f64) -> bool {
    (known - value).abs() <= ROUNDING * known.abs().max(value.abs()).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounded_value_is_the_same() {
        assert!(is_same(0.1, f64::from(0.1_f32)));
        assert!(is_same(18_123.456, f64::from(18_123.456_f32)));
        assert!(!is_same(0.5, 0.51));
        assert!(!is_same(0.0, f64::NAN));
    }
}
