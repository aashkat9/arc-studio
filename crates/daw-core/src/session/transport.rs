//! Runtime actions, and what the engine reports back.

use super::Session;
use super::recording::RecordingReport;
use crate::engine::EngineHandle;
use crate::engine::render::{RenderOptions, RenderReport, render_mixdown_cancellable};
use crate::engine::telemetry;
use crate::error::CoreError;
use crate::library::Sample;
use daw_model::{
    AudioEvent, AudioOutputSettings, AuditionNote, ProjectState, RuntimeAction, Telemetry,
};
use std::sync::atomic::AtomicBool;

/// What [`Session::run`] hands back.
#[derive(Debug)]
pub enum ActionResult<'a> {
    /// The project, for `InspectState`.
    State(&'a ProjectState),
    /// The report of a finished export.
    Rendered(RenderReport),
    /// A transport action was sent to the engine.
    Done,
    /// A recording ended and its takes are in the project.
    Recorded(RecordingReport),
}

impl Session {
    /// Runs an engine action. `InspectState` and `RenderMixdown` always work; the transport
    /// actions need a running engine, which `StartAudio` starts.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::EngineUnavailable`] for a transport action without an engine, and
    /// the render errors of [`render_mixdown`](crate::render_mixdown) for `RenderMixdown`.
    pub fn run(&mut self, action: &RuntimeAction) -> Result<ActionResult<'_>, CoreError> {
        match action {
            RuntimeAction::InspectState => return Ok(ActionResult::State(&self.state)),
            RuntimeAction::RenderMixdown { out } => {
                let options = self.render_options();
                let cancel = AtomicBool::new(false);
                return render_mixdown_cancellable(&self.file, &self.state, out, &options, &cancel)
                    .map(ActionResult::Rendered);
            }
            RuntimeAction::PluginRetry { device } => {
                self.plugins.retry(*device);
                self.update_plugins()?;
                return Ok(ActionResult::Done);
            }
            RuntimeAction::PluginOpenGui { device } => {
                let title = self.editor_title(*device)?;
                self.plugins.open_editor(*device, title);
                return Ok(ActionResult::Done);
            }
            RuntimeAction::PluginCloseGui { device } => {
                self.plugins.close_editor(*device);
                return Ok(ActionResult::Done);
            }
            RuntimeAction::StartAudio(settings) => {
                self.start_audio(settings)?;
                self.plugins.reread_catalog();
                self.update_plugins()?;
                return Ok(ActionResult::Done);
            }
            RuntimeAction::StopAudio => {
                self.finish_recording_if_running()?;
                self.settle_editors();
                self.engine = None;
                self.plugins.close_editors();
                self.audio_settings = None;
                return Ok(ActionResult::Done);
            }
            RuntimeAction::TrackArm { track, armed } => {
                self.arm_track(*track, *armed)?;
                return Ok(ActionResult::Done);
            }
            RuntimeAction::RecordStart => {
                self.start_recording()?;
                return Ok(ActionResult::Done);
            }
            RuntimeAction::RecordStop => {
                return self.stop_recording().map(ActionResult::Recorded);
            }
            // Moving the transport leaves a gap in a take, so it ends the recording first.
            RuntimeAction::TransportPause
            | RuntimeAction::TransportStop
            | RuntimeAction::TransportSeek { .. } => self.finish_recording_if_running()?,
            RuntimeAction::AuditionNote { note: Some(note) } => note.check()?,
            RuntimeAction::HoldKeys {
                track,
                part,
                pitches,
                velocity,
            } => {
                for &pitch in pitches {
                    AuditionNote {
                        track: *track,
                        part: *part,
                        pitch,
                        velocity: *velocity,
                    }
                    .check()?;
                }
            }
            _ => {}
        }
        let engine = self
            .engine
            .as_mut()
            .ok_or(CoreError::EngineUnavailable(action.name()))?;
        let controller = engine.controller();
        match action {
            RuntimeAction::TransportPlay => controller.play(),
            RuntimeAction::TransportPause => controller.pause(),
            RuntimeAction::TransportStop => controller.stop(),
            RuntimeAction::TransportSeek { tick } => controller.seek(*tick),
            RuntimeAction::SetLoop { range } => controller.set_loop(*range),
            RuntimeAction::AuditionNote { note } => controller.audition(*note),
            RuntimeAction::HoldKeys {
                track,
                part,
                pitches,
                velocity,
            } => {
                let keys = pitches
                    .iter()
                    .fold(0, |keys, pitch| keys | (1u128 << pitch));
                controller.hold_keys(*track, *part, keys, *velocity);
            }
            RuntimeAction::InspectState
            | RuntimeAction::RenderMixdown { .. }
            | RuntimeAction::PluginRetry { .. }
            | RuntimeAction::PluginOpenGui { .. }
            | RuntimeAction::PluginCloseGui { .. }
            | RuntimeAction::StartAudio(_)
            | RuntimeAction::StopAudio
            | RuntimeAction::TrackArm { .. }
            | RuntimeAction::RecordStart
            | RuntimeAction::RecordStop => {}
        }
        Ok(ActionResult::Done)
    }

    /// Plays a library sound once, outside the song. It is not an edit and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::EngineUnavailable`] without an engine, and [`CoreError::Decode`]
    /// when the sound cannot be brought to the sound card's rate.
    pub fn preview_sample(&mut self, sample: &Sample, gain_db: f32) -> Result<(), CoreError> {
        let engine = self
            .engine
            .as_mut()
            .ok_or(CoreError::EngineUnavailable("preview"))?;
        engine.controller().preview(sample.audio(), gain_db)?;
        Ok(())
    }

    /// Fades out the preview, if one is playing.
    pub fn stop_preview(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.controller().stop_preview();
        }
    }

    /// What `RuntimeAction::StartAudio` last started, also after the device was lost.
    pub fn audio_settings(&self) -> Option<&AudioOutputSettings> {
        self.audio_settings.as_ref()
    }

    /// One reading of the running engine: transport, health, meters and EQ spectra. `None`
    /// without an engine. Reading resets the meter peaks, so call it once per screen update.
    pub fn telemetry(&mut self) -> Option<Telemetry> {
        let engine = self.engine.as_mut()?;
        let mut telemetry = telemetry::read_telemetry(engine, &self.state);
        telemetry.plugins = self.plugins.statuses(&self.state);
        telemetry.plugin_texts = self.plugins.texts(&self.state);
        Some(telemetry)
    }

    /// Housekeeping to run a few times a second while the engine runs: it frees what the audio
    /// thread let go, resends anything a full queue dropped, and returns what the stream
    /// reported. When the device is lost the engine is stopped, and the event is still
    /// returned. Returns nothing without an engine.
    ///
    /// # Errors
    ///
    /// Fails when a resync cannot compile the project.
    pub fn poll_audio(&mut self) -> Result<Vec<AudioEvent>, CoreError> {
        self.note_recording();
        let Some(engine) = self.engine.as_mut() else {
            return Ok(Vec::new());
        };
        let mut events: Vec<AudioEvent> = engine
            .maintain(&self.state)?
            .into_iter()
            .map(telemetry::audio_event)
            .collect();
        if events.contains(&AudioEvent::DeviceLost) {
            events.splice(0..0, self.keep_recording_after_device_loss());
            self.settle_editors();
            self.engine = None;
            self.plugins.close_editors();
        }
        self.handle_slow_audio(&mut events);
        self.update_plugins()?;
        self.follow_editors();
        events.extend(self.plugins.take_events());
        Ok(events)
    }

    /// Names the plugin that held up the audio callback, and gets the sound back: a stream that
    /// lost its realtime priority is opened again, and one that never returns is left behind.
    fn handle_slow_audio(&mut self, events: &mut Vec<AudioEvent>) {
        let Some(at) = events
            .iter()
            .position(|event| matches!(event, AudioEvent::AudioTooSlow { .. }))
        else {
            return;
        };
        let AudioEvent::AudioTooSlow { plugin, stuck } = &mut events[at] else {
            return;
        };
        // Asked before the engine goes, while its nodes still say how long they took.
        *plugin = self.plugins.slow_plugin();
        if *stuck {
            events.extend(self.keep_recording_after_device_loss());
            self.settle_editors();
            if let Some(engine) = self.engine.take() {
                engine.abandon();
            }
            self.audio_settings = None;
            self.plugins.close_editors();
            return;
        }
        let (Some(settings), Some(engine)) = (self.audio_settings.clone(), self.engine.as_mut())
        else {
            return;
        };
        let position = engine.controller().transport().position_samples;
        // Stopped, not playing: a plugin that is always this slow would stall it again at once.
        match self.start_audio(&settings) {
            Ok(()) => {
                if let Some(engine) = self.engine.as_mut() {
                    engine.controller().seek_samples(position);
                }
            }
            Err(error) => events.push(AudioEvent::StreamError(error.to_string())),
        }
    }

    /// How to render what the session holds: its unsaved plugin states, and no plugin that
    /// playback leaves out.
    #[must_use]
    pub fn render_options(&mut self) -> RenderOptions {
        self.capture_plugins();
        RenderOptions {
            captured: self.plugins.captured(&self.state),
            play_plugins: self.plugins.play(),
            states: self.plugin_states(),
            disabled: self.plugins.disabled().clone(),
            blame: self.plugins.blame_marker(),
            ..RenderOptions::default()
        }
    }

    /// Warnings from loading the audio, such as a project close to the memory limit.
    pub fn audio_warnings(&self) -> Vec<String> {
        self.engine
            .as_ref()
            .map_or_else(Vec::new, EngineHandle::asset_warnings)
    }
}
