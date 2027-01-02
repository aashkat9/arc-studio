//! Running edit commands on the session's project.

use super::Session;
use super::engine_sync::EngineNotice;
use crate::edit::{self, Applied, MAX_NOTE};
use crate::error::{CoreError, EntityKind};
use crate::integrity::{self, lost::LostConnection};
use crate::media::import::{self, ImportedAsset};
use crate::plugins::new_param;
use daw_model::{
    DeviceId, DeviceKind, EditCommand, ExternalParam, ModelError, ParamError, ParamId,
    PluginParamInfo, ProjectState, StockDevice,
};

/// A parameter's value as the running plugin has it, to be stored in the project.
#[derive(Clone)]
struct LiveValue {
    device: DeviceId,
    info: PluginParamInfo,
    value: f64,
}

impl LiveValue {
    pub(super) fn set_on(self, state: &mut ProjectState) {
        let Some(device) = state.devices.get_mut(&self.device) else {
            return;
        };
        if let DeviceKind::External(external) = &mut device.kind {
            let param = ExternalParam {
                info: self.info,
                value: Some(self.value),
            };
            external.params.insert(param.info.id, param);
        }
    }
}

/// Commands `Session::apply_live` runs in place. Each one validates before it writes, so a
/// failure leaves the state untouched. A mixer command qualifies only when it sets one field,
/// because two fields are written one after the other.
fn is_live_edit(command: &EditCommand) -> bool {
    match command {
        EditCommand::SetDeviceParam { .. }
        | EditCommand::ClipSetGain { .. }
        | EditCommand::ClipSetTrim { .. }
        | EditCommand::RoutingSetSend { .. }
        | EditCommand::PlacementMove { .. }
        | EditCommand::PlacementResize { .. }
        | EditCommand::MidiClipSetLength { .. }
        | EditCommand::MidiClipFit { .. }
        | EditCommand::MidiNoteAdd { .. }
        | EditCommand::MidiNoteSet { .. }
        | EditCommand::MidiNoteRemove { .. }
        | EditCommand::MidiControllerSet { .. }
        | EditCommand::SubTrackSetMixer {
            gain_db: Some(_),
            mute: None,
            solo: None,
            ..
        } => true,
        EditCommand::TrackSetMixer {
            gain_db,
            pan,
            mute: None,
            solo: None,
            ..
        }
        | EditCommand::ChainSetMixer {
            gain_db,
            pan,
            mute: None,
            solo: None,
            ..
        }
        | EditCommand::GroupSetMixer {
            gain_db,
            pan,
            mute: None,
            solo: None,
            ..
        } => gain_db.is_some() != pan.is_some(),
        EditCommand::MasterSetMixer {
            gain_db: Some(_),
            mute: None,
        } => true,
        _ => false,
    }
}

impl Session {
    /// The value the running plugin has for a parameter that `command` sets or pins and the
    /// project does not set yet.
    fn live_value(
        &self,
        command: &EditCommand,
        new_param: Option<&PluginParamInfo>,
    ) -> Option<LiveValue> {
        let (EditCommand::SetDeviceParam {
            device,
            param: ParamId::Plugin(id),
            ..
        }
        | EditCommand::DevicePinParam {
            device,
            param: ParamId::Plugin(id),
        }) = command
        else {
            return None;
        };
        let DeviceKind::External(external) = &self.state.devices.get(device)?.kind else {
            return None;
        };
        let info = match external.params.get(id) {
            Some(param) if param.value.is_some() => return None,
            Some(param) => param.info.clone(),
            None => new_param?.clone(),
        };
        let value = self.plugins.value(*device, &external.state, *id)?;
        Some(LiveValue {
            device: *device,
            value: value.clamp(info.min, info.max),
            info,
        })
    }

    /// A command may only name a state the session holds.
    fn check_named_state(&self, command: &EditCommand) -> Result<(), CoreError> {
        let named = match command {
            EditCommand::DeviceLoadState { sha256, .. } => Some(sha256),
            EditCommand::DeviceInsert {
                device: DeviceKind::External(external),
                ..
            }
            | EditCommand::GeneratorReplace {
                device: DeviceKind::External(external),
                ..
            }
            | EditCommand::ChainAdd {
                device: Some(DeviceKind::External(external)),
                ..
            } => external.state.sha256.as_ref(),
            _ => None,
        };
        match named {
            Some(sha256) if self.plugin_states.get(sha256).is_none() => {
                Err(CoreError::StateNotFound(sha256.clone()))
            }
            _ => Ok(()),
        }
    }

    /// What `commands` would disconnect from things that stay in the project, for a front end
    /// to ask about first. The session does not change.
    ///
    /// # Errors
    ///
    /// Fails when a command cannot run, as [`Session::apply`] would. Commands that import a
    /// file remove nothing and are not accepted.
    pub fn lost_connections(
        &self,
        commands: &[EditCommand],
    ) -> Result<Vec<LostConnection>, CoreError> {
        let mut after = self.state.clone();
        for command in commands {
            let new_param = new_param(&after, command);
            edit::execute(&mut after, command.clone(), None, new_param)?;
        }
        Ok(integrity::lost::lost_connections(&self.state, &after))
    }

    /// Applies one command. On error the project is left exactly as it was. A command that
    /// changes nothing does not dirty the project or add an undo step.
    ///
    /// # Errors
    ///
    /// Fails when a referenced entity does not exist, a value is out of range, the command
    /// would break a project rule (a routing cycle, removing a clip that is placed), or an
    /// import cannot read or decode its file.
    pub fn apply(&mut self, command: EditCommand) -> Result<Applied, CoreError> {
        self.ensure_writable()?;
        self.settle_editors();
        self.apply_settled(command)
    }

    /// [`Session::apply`], once nothing done in a plugin's editor is left to come before it.
    pub(super) fn apply_settled(&mut self, command: EditCommand) -> Result<Applied, CoreError> {
        self.check_named_state(&command)?;
        let new_param = new_param(&self.state, &command);
        let imported = self.import_if_needed(&command)?;
        if let Some(ImportedAsset::New {
            asset,
            stored: true,
        }) = &imported
        {
            self.stored_imports.push(asset.path.clone());
        }
        let notice = EngineNotice::for_command(&command);
        let live_value = self.live_value(&command, new_param.as_ref());
        let loaded_into = match &command {
            EditCommand::DeviceLoadState { device, .. } => Some(*device),
            _ => None,
        };
        let original = self.state.clone();
        if let Some(live_value) = live_value {
            // Before the undo snapshot, so that undo has a value to go back to.
            live_value.set_on(&mut self.state);
        }
        let before = self.state.clone();

        let result = edit::execute(&mut self.state, command, imported, new_param)
            .and_then(|applied| self.check_edit(&before).map(|()| applied));
        let applied = match result {
            Ok(applied) => applied,
            Err(error) => {
                self.state = original;
                return Err(error);
            }
        };
        if let Some(device) = loaded_into
            && let Some(DeviceKind::External(external)) =
                self.state.devices.get(&device).map(|device| &device.kind)
        {
            self.plugins.forget_capture(device, &external.state);
        }

        if self.state == before {
            return Ok(applied);
        }
        self.history.mark_changed();
        if self.history.transaction().is_none() {
            self.history.record(None, before);
        }
        self.notify_engine(&notice)?;
        Ok(applied)
    }

    /// Checks the project after an edit made on top of `before`. Live edits are not checked
    /// until their transaction commits, so while one holds some, `before` is not known to be
    /// valid and the whole project is checked.
    fn check_edit(&self, before: &ProjectState) -> Result<(), CoreError> {
        let holds_live_edits = self
            .history
            .transaction()
            .is_some_and(|transaction| transaction.live_edits);
        if holds_live_edits {
            return integrity::check(&self.state);
        }
        integrity::check_changes(before, &self.state)
    }

    fn import_if_needed(&self, command: &EditCommand) -> Result<Option<ImportedAsset>, CoreError> {
        let path = match command {
            EditCommand::ClipImport { path } => path,
            EditCommand::DrumPadSet {
                device, note, path, ..
            } => {
                // Refused before the file is stored.
                self.check_pad(*device, *note)?;
                crate::library::check_length(path)?;
                path
            }
            EditCommand::DrumLayerAdd {
                device,
                note,
                path,
                from,
            } => {
                self.check_pad(*device, *note)?;
                let found = self.state.devices.get(device).map(|found| &found.kind);
                let Some(DeviceKind::Stock(StockDevice::DrumKit(kit))) = found else {
                    return Err(CoreError::NotADrumKit(device.get()));
                };
                let pad = kit.pads.get(note).ok_or(ParamError::EmptyPad(*note))?;
                crate::edit::new_layer_start(pad, *note, *from)?;
                crate::library::check_length(path)?;
                path
            }
            _ => return Ok(None),
        };
        import::import_asset(&self.project, path, &self.state.assets).map(Some)
    }

    /// Whether `note` of `device` is a pad a sound can go on.
    fn check_pad(&self, device: DeviceId, note: u8) -> Result<(), CoreError> {
        let kind = self.state.devices.get(&device).map(|found| &found.kind);
        match kind {
            Some(DeviceKind::Stock(StockDevice::DrumKit(_))) => {}
            Some(_) => return Err(CoreError::NotADrumKit(device.get())),
            None => return Err(CoreError::not_found(EntityKind::Device, device.get())),
        }
        if note > MAX_NOTE {
            return Err(ModelError::MidiValueOutOfRange {
                field: "note",
                value: note,
                min: 0,
                max: MAX_NOTE,
            }
            .into());
        }
        Ok(())
    }

    /// Applies one step of a drag inside the open transaction, without the per-edit clone,
    /// project check and comparison that [`Session::apply`] does. Gain, pan and parameter
    /// steps reach the running engine at once. A step that changes what the engine compiles,
    /// such as moving a clip, reaches it when the transaction commits. The project is checked
    /// once, in [`Session::commit_transaction`].
    ///
    /// A command that is not safe to run in place goes through [`Session::apply`] instead.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::NoTransaction`] when no transaction is open, and the errors of
    /// [`Session::apply`] otherwise. A failed step changes nothing.
    pub fn apply_live(&mut self, command: EditCommand) -> Result<Applied, CoreError> {
        if !is_live_edit(&command) {
            return self.apply(command);
        }
        self.ensure_writable()?;
        self.settle_editors();
        let notice = EngineNotice::for_command(&command);
        let new_param = new_param(&self.state, &command);
        let applied = self.apply_in_place(command, new_param)?;
        if matches!(notice, EngineNotice::Resync) {
            if let Some(transaction) = self.history.transaction_mut() {
                transaction.resync_pending = true;
            }
            return Ok(applied);
        }
        self.notify_engine(&notice)?;
        Ok(applied)
    }

    /// Changes the project inside the open transaction, and tells nobody.
    pub(super) fn apply_in_place(
        &mut self,
        command: EditCommand,
        new_param: Option<PluginParamInfo>,
    ) -> Result<Applied, CoreError> {
        let live_value = self.live_value(&command, new_param.as_ref());
        let transaction = self
            .history
            .transaction_mut()
            .ok_or(CoreError::NoTransaction)?;
        if let Some(live_value) = live_value {
            live_value.clone().set_on(&mut self.state);
            live_value.set_on(&mut transaction.before);
        }
        let applied = edit::execute(&mut self.state, command, None, new_param)?;

        transaction.live_edits = true;
        self.history.mark_changed();
        Ok(applied)
    }
}
