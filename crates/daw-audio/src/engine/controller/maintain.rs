//! Housekeeping, and the readings the audio thread publishes.

use std::sync::atomic::Ordering;

use daw_model::{MonitorMode, ProjectState, sample_to_tick};

use super::{EngineController, newly_dropped};
use crate::engine::readings::{EngineHealth, TransportState};
use crate::error::EngineError;
use crate::media::AssetCache;
use crate::meter::MeterReading;
use crate::status::AudioStatusEvent;

impl EngineController {
    /// An event for each kind of change the audio thread had to drop. It reports them here
    /// because it must not log.
    fn dropped_events(&mut self) -> impl Iterator<Item = AudioStatusEvent> {
        let params = newly_dropped(
            &self.stats.dropped_param_events,
            &mut self.reported_dropped_params,
            "parameter changes were dropped",
        );
        let midi = newly_dropped(
            &self.stats.dropped_midi_events,
            &mut self.reported_dropped_midi,
            "MIDI events were dropped",
        );
        params.into_iter().chain(midi)
    }

    /// What the input reports, given whether a track is listening to it.
    pub(super) fn input_events(&mut self, state: &ProjectState) -> Vec<AudioStatusEvent> {
        let listening = !self.armed.is_empty()
            || state
                .tracks
                .values()
                .any(|track| track.input.is_some() && track.monitor == MonitorMode::On);
        self.input
            .as_mut()
            .map_or_else(Vec::new, |input| input.events(listening))
    }

    /// Housekeeping, to be called regularly (a GUI tick, or the CLI `play` loop). It drops
    /// what the audio thread retired, retries transport commands that did not fit, collects
    /// status events, and, if commands were lost to a full queue, sends one swap built from
    /// the project state.
    ///
    /// # Errors
    ///
    /// Returns an [`EngineError`] when the resync cannot compile the project.
    pub fn maintain(
        &mut self,
        state: &ProjectState,
        assets: &AssetCache,
    ) -> Result<Vec<AudioStatusEvent>, EngineError> {
        while self.garbage.pop().is_ok() {}
        self.release_previews();
        self.flush_transport();
        self.flush_audition();

        let mut events = Vec::new();
        while let Ok(event) = self.status.pop() {
            if event == AudioStatusEvent::XrunDetected {
                tracing::warn!("the audio callback overran its buffer");
            }
            events.push(event);
        }
        while let Ok(event) = self.stream_errors.pop() {
            events.push(event);
        }
        events.extend(self.disk.disk_event());
        events.extend(self.disk.read_error_event());
        events.extend(self.dropped_events());
        events.extend(self.input_events(state));

        if self.needs_resync {
            self.sync(state, assets)
                .inspect_err(|error| tracing::warn!(%error, "could not rebuild the engine"))?;
        }
        Ok(events)
    }

    /// The levels since the last reading. Reading resets the peaks, so a short transient is
    /// never lost between two readings.
    pub fn meters(&mut self) -> MeterReading {
        MeterReading::read(&self.committed.meters, &self.committed.layout)
    }

    /// The latest transport reading from the audio thread.
    pub fn transport(&mut self) -> TransportState {
        let snapshot = *self.snapshot.read();
        TransportState {
            playing: snapshot.playing,
            position_samples: snapshot.position_samples,
            position_tick: sample_to_tick(
                snapshot.position_samples,
                &self.committed.tempo_map,
                self.config.sample_rate as u32,
            ),
            looping: snapshot.looping,
        }
    }

    /// The dropout count and load so far.
    pub fn health(&self) -> EngineHealth {
        EngineHealth {
            xrun_count: self.stats.xruns.load(Ordering::Relaxed),
            cpu_load_pct: f32::from_bits(self.stats.cpu_load_bits.load(Ordering::Relaxed)) * 100.0,
        }
    }
}
