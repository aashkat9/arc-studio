//! Keeping a running engine in step with the project.

use super::Session;
use crate::engine::EngineHandle;
use crate::engine::devices;
use crate::error::CoreError;
use daw_model::{
    AudioOutputSettings, ChainId, DeviceId, DeviceKind, EditCommand, GroupId, ParamId, TrackId,
    get_param,
};

/// What the engine needs to hear about after an edit.
pub(super) enum EngineNotice {
    Param {
        device: DeviceId,
        param: ParamId,
    },
    TrackMixer(TrackId),
    ChainMixer(ChainId),
    GroupMixer(GroupId),
    MasterGain,
    /// Anything that changes the graph: the engine rebuilds from the project state.
    Resync,
}

impl EngineNotice {
    /// Gain, pan and parameter edits go straight to the running processors. Mute and solo
    /// change what is compiled, so they resync like every other edit.
    pub(super) fn for_command(command: &EditCommand) -> Self {
        match command {
            EditCommand::SetDeviceParam { device, param, .. } => Self::Param {
                device: *device,
                param: *param,
            },
            EditCommand::TrackSetMixer {
                track,
                mute: None,
                solo: None,
                ..
            } => Self::TrackMixer(*track),
            EditCommand::ChainSetMixer {
                chain,
                mute: None,
                solo: None,
                ..
            } => Self::ChainMixer(*chain),
            EditCommand::GroupSetMixer {
                group,
                mute: None,
                solo: None,
                ..
            } => Self::GroupMixer(*group),
            EditCommand::MasterSetMixer { mute: None, .. } => Self::MasterGain,
            _ => Self::Resync,
        }
    }
}

impl Session {
    /// Opens the sound card with an engine that knows which tracks are armed.
    fn start_engine(&self, settings: &AudioOutputSettings) -> Result<EngineHandle, CoreError> {
        let options = devices::live_options(settings);
        let mut engine = EngineHandle::start_live(&self.file, &self.state, &options)?;
        engine.set_armed(self.armed.clone(), &self.state)?;
        Ok(engine)
    }

    pub(super) fn start_audio(&mut self, settings: &AudioOutputSettings) -> Result<(), CoreError> {
        self.finish_recording_if_running()?;
        // Two streams on one device can fail, so the old engine stops first.
        let previous = self.audio_settings.take();
        self.engine = None;
        let started = self.start_engine(settings);
        match started {
            Ok(engine) => {
                self.set_engine(engine);
                self.audio_settings = Some(settings.clone());
                Ok(())
            }
            Err(error) => {
                // A bad choice should not silence the project: bring the old output back. It
                // restarts stopped at the beginning, and if it fails too there is no sound.
                if let Some(previous) = previous
                    && let Ok(engine) = self.start_engine(&previous)
                {
                    self.set_engine(engine);
                    self.audio_settings = Some(previous);
                }
                Err(error)
            }
        }
    }

    /// Connects an engine and sends it the whole project. From now on every edit reaches it.
    /// For tests and embedding: front ends start the sound card with `RuntimeAction::StartAudio`.
    ///
    /// # Errors
    ///
    /// Fails when the engine cannot be synced; the engine is not attached then.
    #[doc(hidden)]
    pub fn attach_engine(&mut self, mut engine: EngineHandle) -> Result<(), CoreError> {
        engine.set_armed(self.armed.clone(), &self.state)?;
        self.set_engine(engine);
        self.update_plugins()
    }

    fn set_engine(&mut self, engine: EngineHandle) {
        self.engine = Some(engine);
        self.plugins.engine_replaced();
    }

    #[doc(hidden)]
    pub fn detach_engine(&mut self) -> Option<EngineHandle> {
        self.engine.take()
    }

    #[doc(hidden)]
    pub fn engine(&mut self) -> Option<&mut EngineHandle> {
        self.engine.as_mut()
    }

    /// The edit is already in the project when this fails, so an error here means the engine
    /// could not follow, not that the edit was rejected.
    pub(super) fn notify_engine(&mut self, notice: &EngineNotice) -> Result<(), CoreError> {
        if matches!(notice, EngineNotice::Resync) {
            self.drop_stale_arms();
            self.plugins.note_sync();
        }
        if let EngineNotice::Param {
            device,
            param: ParamId::Plugin(id),
        } = notice
        {
            self.plugins.note_change(*device);
            self.plugins.forget_shown(*device, *id);
        }
        // A parameter change matters too: a reactivated plugin starts from these values.
        if matches!(
            notice,
            EngineNotice::Resync
                | EngineNotice::Param {
                    param: ParamId::Plugin(_),
                    ..
                }
        ) {
            self.plugins.mark_stale();
        }
        let Some(engine) = self.engine.as_mut() else {
            return Ok(());
        };
        match notice {
            EngineNotice::Param { device, param } => {
                let value =
                    self.state
                        .devices
                        .get(device)
                        .and_then(|instance| match &instance.kind {
                            DeviceKind::Stock(stock) => get_param(stock, *param),
                            DeviceKind::External(external) => match param {
                                ParamId::Plugin(id) => external.params.get(id)?.value,
                                _ => None,
                            },
                            DeviceKind::Container(_) => None,
                        });
                match value {
                    Some(value) => engine.controller().set_param(*device, *param, value),
                    None => engine.sync(&self.state)?,
                }
            }
            EngineNotice::TrackMixer(track) => match self.state.tracks.get(track) {
                Some(found) => {
                    engine
                        .controller()
                        .set_track_mixer(*track, found.gain_db, found.pan)
                }
                None => engine.sync(&self.state)?,
            },
            EngineNotice::ChainMixer(chain) => match self.state.chains.get(chain) {
                Some(found) => {
                    engine
                        .controller()
                        .set_chain_mixer(*chain, found.gain_db, found.pan)
                }
                None => engine.sync(&self.state)?,
            },
            EngineNotice::GroupMixer(group) => match self.state.groups.get(group) {
                Some(found) => {
                    engine
                        .controller()
                        .set_group_mixer(*group, found.gain_db, found.pan)
                }
                None => engine.sync(&self.state)?,
            },
            EngineNotice::MasterGain => engine
                .controller()
                .set_master_gain(self.state.master.gain_db),
            EngineNotice::Resync => engine.set_armed(self.armed.clone(), &self.state)?,
        }
        Ok(())
    }

    /// A track that was removed, or lost its input, cannot stay armed.
    fn drop_stale_arms(&mut self) {
        self.armed.retain(|track| {
            self.state
                .tracks
                .get(track)
                .is_some_and(|found| found.input.is_some())
        });
    }

    pub(super) fn resync_engine(&mut self) -> Result<(), CoreError> {
        self.plugins.forget_all_shown();
        // First, so that a plugin that is about to be replaced does not get the new values. It
        // saves its state on the way out, for when the project returns to it.
        self.plugins.mark_stale();
        self.update_plugins()?;
        self.notify_engine(&EngineNotice::Resync)
    }
}
