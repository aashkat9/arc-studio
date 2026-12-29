//! The sound card input and recording takes from it.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{EngineController, Recorded, remove_takes};
use crate::engine::RECORD_STOP_WAIT;
use crate::engine::command::EngineCommand;
use crate::engine::recorder::{Recorder, TakeSpec};
use crate::error::EngineError;
use crate::meter::{Level, level_at};

impl EngineController {
    /// How many channels the sound card input has, or 0 without an input.
    pub fn input_channels(&self) -> usize {
        self.input.as_ref().map_or(0, |input| input.channels)
    }

    /// The level of each input channel since the last reading. Empty without an input.
    pub fn input_levels(&mut self) -> Vec<Level> {
        let Some(input) = self.input.as_ref() else {
            return Vec::new();
        };
        (0..input.channels)
            .map(|channel| level_at(&input.meters, channel))
            .collect()
    }

    /// How far a recording trails what was heard, in project frames: the input cushion plus
    /// the delays the sound card reports. `None` without an input.
    pub fn round_trip_frames(&self) -> Option<u32> {
        let input = self.input.as_ref()?;
        Some(input.round_trip_frames(self.config.sample_rate as u32))
    }

    /// Whether a recording is running.
    pub fn is_recording(&self) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.recorder.is_some())
    }

    /// While recording and once audio has started to arrive: where the take starts in project
    /// samples, and the frames captured so far.
    pub fn recording_progress(&self) -> Option<(u64, u64)> {
        let input = self.input.as_ref()?;
        input.recorder.as_ref()?;
        if !input.shared.capturing.load(Ordering::Acquire) {
            return None;
        }
        let start = input.shared.record_start.load(Ordering::Relaxed);
        let frames = input.shared.captured_frames.load(Ordering::Relaxed);
        Some((start.saturating_sub(self.committed.latency_samples), frames))
    }

    /// Creates a file for each take and starts capturing from the current position, playing
    /// from there. The takes are written while the transport runs.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::NoInput`] without an input, [`EngineError::NothingToRecord`]
    /// for an empty list, [`EngineError::AlreadyRecording`] while one runs,
    /// [`EngineError::WriteWav`] when a file cannot be created, and
    /// [`EngineError::CommandQueueFull`] when the engine cannot take the command.
    pub fn record_start(&mut self, takes: Vec<TakeSpec>) -> Result<(), EngineError> {
        let sample_rate = self.config.sample_rate as u32;
        let Some(input) = self.input.as_mut() else {
            return Err(EngineError::NoInput);
        };
        if input.recorder.is_some() {
            return Err(EngineError::AlreadyRecording);
        }
        if takes.is_empty() {
            return Err(EngineError::NothingToRecord);
        }
        let mut capture = input
            .capture
            .take()
            .ok_or(EngineError::RecorderUnavailable)?;
        // Frames left over from an earlier recording must not start this one.
        let stale = capture.slots();
        if let Ok(chunk) = capture.read_chunk(stale) {
            chunk.commit_all();
        }
        input.shared.lost_frames.store(0, Ordering::Relaxed);
        input.reported_lost_frames = 0;

        let recorder = match Recorder::start(takes, sample_rate, input.channels, capture) {
            Ok(recorder) => recorder,
            Err((error, capture)) => {
                input.capture = Some(capture);
                return Err(error);
            }
        };
        if self.commands.push(EngineCommand::StartRecording).is_err() {
            let (written, capture) = recorder.stop();
            input.capture = capture;
            remove_takes(&written.takes);
            return Err(EngineError::CommandQueueFull);
        }
        input.recorder = Some(recorder);
        self.play();
        Ok(())
    }

    /// Ends the recording and finishes the files. The transport keeps playing. It waits a
    /// moment for the audio callback to write its last block, so call it from a thread that
    /// may block briefly.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::NotRecording`] when no recording runs.
    pub fn record_stop(&mut self) -> Result<Recorded, EngineError> {
        let latency_samples = self.committed.latency_samples;
        let sample_rate = self.config.sample_rate as u32;
        let Some(input) = self.input.as_mut() else {
            return Err(EngineError::NotRecording);
        };
        let recorder = input.recorder.take().ok_or(EngineError::NotRecording)?;

        // The command queue is only ever full when the audio thread is not running, in which
        // case there is nothing left to stop.
        let _ = self.commands.push(EngineCommand::StopRecording);
        let deadline = Instant::now() + RECORD_STOP_WAIT;
        while input.shared.capturing.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }

        let record_start = input.shared.record_start.load(Ordering::Relaxed);
        let lost_frames = input.shared.lost_frames.load(Ordering::Relaxed);
        let round_trip_frames = input.round_trip_frames(sample_rate);
        let (written, capture) = recorder.stop();
        input.capture = capture;
        Ok(Recorded {
            takes: written.takes,
            start_samples: record_start.saturating_sub(latency_samples),
            round_trip_frames,
            lost_frames,
            error: written.error,
        })
    }
}
