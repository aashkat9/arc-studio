//! The control-thread half: it compiles projects, sends commands and collects what comes back.

mod maintain;
mod recording;
mod spectrum;
mod streaming;
mod sync;
mod transport;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use daw_dsp::{AudioProcessor, ProcessConfig};
use daw_math::db_to_gain;
use daw_model::{AuditionNote, PartNumber, StockDevice, TrackId};

use super::HeldNotes;
use rtrb::{Consumer, Producer};
use triple_buffer::Output;

use self::spectrum::Spectra;
use self::streaming::DiskStreaming;
use self::sync::{Committed, PluginNodes};
use self::transport::TransportQueue;
use super::command::EngineCommand;
use super::input::InputControl;
use super::readings::{EngineStats, TransportSnapshot};
use super::recorder::FinishedTake;
use crate::graph::SwapPacket;
use crate::media::{DecodeError, Decoded, resample};
use crate::status::AudioStatusEvent;

/// What a recording produced.
#[derive(Debug)]
pub struct Recorded {
    /// One file per armed track, at the project rate.
    pub takes: Vec<FinishedTake>,
    /// The project sample the first captured frame was rendered at, with delay compensation
    /// taken off.
    pub start_samples: u64,
    /// How far the captured audio trails what was heard. The first this many frames of every
    /// take belong before the start and are not on the timeline.
    pub round_trip_frames: u32,
    /// Frames the recorder had no room for. Zero for a clean take.
    pub lost_frames: u64,
    /// The first error the files hit. The takes hold what was written before it.
    pub error: Option<String>,
}

/// A [`AudioStatusEvent::StreamError`] with `message` when `counter` grew past `reported`.
fn newly_dropped(
    counter: &AtomicU64,
    reported: &mut u64,
    message: &str,
) -> Option<AudioStatusEvent> {
    let dropped = counter.load(Ordering::Relaxed);
    if dropped <= *reported {
        return None;
    }
    tracing::warn!(dropped, "{message}");
    *reported = dropped;
    Some(AudioStatusEvent::StreamError(message.to_owned()))
}

fn remove_takes(takes: &[FinishedTake]) {
    for take in takes {
        let _ = std::fs::remove_file(&take.path);
    }
}

/// A third-party plugin's node on its way into the engine.
pub struct PluginNode {
    /// The node, activated for the engine's configuration.
    pub processor: Box<dyn AudioProcessor>,
    /// Goes up with each node of a device.
    pub generation: u64,
    /// The parameter values the node already has, by parameter ID.
    pub params: BTreeMap<u32, f64>,
}

/// The control-thread half of the engine.
pub struct EngineController {
    config: ProcessConfig,
    output_rate: u32,
    commands: Producer<EngineCommand>,
    garbage: Consumer<Box<SwapPacket>>,
    status: Consumer<AudioStatusEvent>,
    stream_errors: Consumer<AudioStatusEvent>,
    snapshot: Output<TransportSnapshot>,
    stats: Arc<EngineStats>,
    committed: Committed,
    /// A parameter, mixer or swap command did not fit in the queue. The next
    /// [`EngineController::maintain`] sends one swap built from the whole project instead.
    needs_resync: bool,
    queue: TransportQueue,
    disk: DiskStreaming,
    spectra: Spectra,
    nodes: PluginNodes,
    /// The latest audition that did not fit in the queue.
    pending_audition: Option<Option<HeldNotes>>,
    /// A second `Arc` to every sound the audio thread may still hold, so it never frees one.
    previews: Vec<Arc<[f32]>>,
    /// The sound card input, when one is open.
    input: Option<InputControl>,
    /// The tracks armed for recording. The project does not store them.
    armed: BTreeSet<TrackId>,
    reported_dropped_params: u64,
    reported_dropped_midi: u64,
}

/// The ends of the queues that the controller holds.
pub(super) struct ControllerLinks {
    pub(super) commands: Producer<EngineCommand>,
    pub(super) garbage: Consumer<Box<SwapPacket>>,
    pub(super) status: Consumer<AudioStatusEvent>,
    pub(super) stream_errors: Consumer<AudioStatusEvent>,
    pub(super) snapshot: Output<TransportSnapshot>,
    pub(super) stats: Arc<EngineStats>,
    pub(super) playhead: Arc<AtomicU64>,
    pub(super) input: Option<InputControl>,
}

impl EngineController {
    pub(super) fn new(config: ProcessConfig, output_rate: u32, links: ControllerLinks) -> Self {
        Self {
            config,
            output_rate,
            commands: links.commands,
            garbage: links.garbage,
            status: links.status,
            stream_errors: links.stream_errors,
            snapshot: links.snapshot,
            stats: links.stats,
            committed: Committed::silent(),
            needs_resync: false,
            queue: TransportQueue::default(),
            disk: DiskStreaming::new(links.playhead),
            spectra: Spectra::new(),
            nodes: PluginNodes::default(),
            pending_audition: None,
            previews: Vec::new(),
            input: links.input,
            armed: BTreeSet::new(),
            reported_dropped_params: 0,
            reported_dropped_midi: 0,
        }
    }

    /// Replaces the stock processors with processors from `factory`, for tests. Devices
    /// compiled afterwards use it, and get no spectrum tap.
    pub fn set_processor_factory(
        &mut self,
        factory: impl FnMut(&StockDevice) -> Box<dyn AudioProcessor> + Send + 'static,
    ) {
        self.nodes.custom_factory = Some(Box::new(factory));
    }

    /// The end of the last clip in the engine's schedule, in project samples.
    pub fn length_samples(&self) -> u64 {
        self.committed.length_samples
    }

    /// How far the output trails project time, through delay compensation.
    pub fn latency_samples(&self) -> u64 {
        self.committed.latency_samples
    }

    /// The sound card's rate, in Hz.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Sounds `note` on the instruments of its track that play its part, in place of the last, or releases it. A full
    /// queue keeps the latest request for the next [`EngineController::maintain`].
    pub fn audition(&mut self, note: Option<AuditionNote>) {
        self.send_notes(note.map(|note| HeldNotes {
            track: note.track,
            part: note.part,
            keys: 1 << (note.pitch & 127),
            velocity: note.velocity,
        }));
    }

    /// Like [`EngineController::audition`] for several keys at once, one bit of `keys` for each
    /// MIDI key. They take the same place: no keys releases whatever was sounding.
    pub fn hold_keys(&mut self, track: TrackId, part: PartNumber, keys: u128, velocity: u8) {
        self.send_notes((keys != 0).then_some(HeldNotes {
            track,
            part,
            keys,
            velocity,
        }));
    }

    fn send_notes(&mut self, notes: Option<HeldNotes>) {
        self.pending_audition = Some(notes);
        self.flush_audition();
    }

    fn flush_audition(&mut self) {
        let Some(note) = self.pending_audition else {
            return;
        };
        if self.commands.push(EngineCommand::Audition(note)).is_ok() {
            self.pending_audition = None;
        }
    }

    /// Plays `audio` once, outside the song, in place of the last preview. A full queue drops
    /// the request.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::Resample`] when the audio cannot be brought to the output rate.
    pub fn preview(&mut self, audio: &Decoded, gain_db: f32) -> Result<(), DecodeError> {
        let audio = resample(audio.clone(), self.output_rate)?;
        let stereo = audio.to_stereo();
        self.release_previews();
        let command = EngineCommand::Preview {
            samples: Some(Arc::clone(&stereo)),
            gain: db_to_gain(gain_db),
        };
        if self.commands.push(command).is_ok() {
            self.previews.push(stereo);
        }
        Ok(())
    }

    /// Fades out the preview, if one is playing.
    pub fn stop_preview(&mut self) {
        let command = EngineCommand::Preview {
            samples: None,
            gain: 0.0,
        };
        // A full queue means the audio thread has stalled, and then nothing is heard anyway.
        let _ = self.commands.push(command);
    }

    /// Frees the sounds the audio thread has finished with.
    fn release_previews(&mut self) {
        self.previews
            .retain(|samples| Arc::strong_count(samples) > 1);
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{
        DeviceId, DeviceInstance, DeviceKind, GainParam, GainParams, MonitorMode, OutputTarget,
        ParamId, ProjectState, StockDevice, Track, TrackInput,
    };

    use super::*;
    use crate::engine::{QueueSizes, TakeSpec, engine_pair, engine_pair_with_input};
    use crate::error::EngineError;
    use crate::media::AssetCache;
    use crate::{InputFeed, offline_config, simulated_input};

    const RATE: u32 = 48_000;

    /// One track with a Gain device.
    fn project() -> (ProjectState, TrackId, DeviceId) {
        let mut state = ProjectState::new(RATE, 120.0).unwrap();
        let track = TrackId::new(state.allocate_id());
        let device = DeviceId::new(state.allocate_id());
        let mut added = Track::new("T".to_owned(), OutputTarget::Parent);
        added.device_chain.push(device);
        state.tracks.insert(track, added);
        state.layout.push(daw_model::LayoutItem::Track(track));
        state.devices.insert(
            device,
            DeviceInstance {
                id: device,
                name: "gain".to_owned(),
                bypassed: false,
                kind: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
            },
        );
        (state, track, device)
    }

    fn with_input() -> (EngineController, InputFeed) {
        let (feed, input) = simulated_input(1, 0, RATE);
        let (controller, _engine) = engine_pair_with_input(
            offline_config(RATE),
            RATE,
            QueueSizes::default(),
            Some(input),
        )
        .unwrap();
        (controller, feed)
    }

    #[test]
    fn a_value_the_model_rejects_is_never_queued() {
        let (state, _, device) = project();
        let (mut controller, _engine) =
            engine_pair(offline_config(RATE), RATE, QueueSizes::default()).unwrap();
        controller.sync(&state, &AssetCache::default()).unwrap();
        let free = controller.commands.slots();
        let before = controller.committed.mirror.slots[&device].device.clone();

        controller.set_param(device, ParamId::Gain(GainParam::GainDb), f64::NAN);

        assert_eq!(controller.commands.slots(), free);
        assert_eq!(controller.committed.mirror.slots[&device].device, before);

        controller.set_param(device, ParamId::Gain(GainParam::GainDb), -6.0);

        assert_eq!(controller.commands.slots(), free - 1);
        assert_ne!(controller.committed.mirror.slots[&device].device, before);
    }

    #[test]
    fn lost_take_frames_are_reported_once_each_time_they_grow() {
        let (mut controller, _feed) = with_input();
        let (state, ..) = project();
        let shared = Arc::clone(&controller.input.as_ref().unwrap().shared);

        shared.lost_frames.store(10, Ordering::Relaxed);
        assert_eq!(
            controller.input_events(&state),
            [AudioStatusEvent::RecordingDropout]
        );
        assert_eq!(controller.input_events(&state), []);
    }

    #[test]
    fn input_drift_matters_only_while_a_track_listens() {
        let (mut controller, _feed) = with_input();
        let (mut state, track, _) = project();
        let shared = Arc::clone(&controller.input.as_ref().unwrap().shared);

        shared.overruns.store(1, Ordering::Relaxed);
        assert_eq!(controller.input_events(&state), []);

        let listening = state.tracks.get_mut(&track).unwrap();
        listening.input = Some(TrackInput {
            first_channel: 0,
            stereo: false,
        });
        listening.monitor = MonitorMode::On;
        shared.overruns.store(2, Ordering::Relaxed);
        assert_eq!(
            controller.input_events(&state),
            [AudioStatusEvent::InputDropout]
        );
        shared.underruns.store(5, Ordering::Relaxed);
        assert_eq!(controller.input_events(&state), [], "warned just now");
    }

    #[test]
    fn an_input_gap_is_reported_only_while_a_track_listens() {
        let (_writer, mut errors, input) = crate::engine::input_link(1, 0, RATE, 64);
        let (mut controller, _engine) = engine_pair_with_input(
            offline_config(RATE),
            RATE,
            QueueSizes::default(),
            Some(input),
        )
        .unwrap();
        let (mut state, track, _) = project();

        errors.report(AudioStatusEvent::XrunDetected);
        assert_eq!(controller.input_events(&state), []);

        let listening = state.tracks.get_mut(&track).unwrap();
        listening.input = Some(TrackInput {
            first_channel: 0,
            stereo: false,
        });
        listening.monitor = MonitorMode::On;
        errors.report(AudioStatusEvent::XrunDetected);
        assert_eq!(
            controller.input_events(&state),
            [AudioStatusEvent::XrunDetected]
        );
    }

    fn take(track: TrackId, path: std::path::PathBuf) -> TakeSpec {
        TakeSpec {
            track,
            input: TrackInput {
                first_channel: 0,
                stereo: false,
            },
            path,
        }
    }

    #[test]
    fn a_recording_that_cannot_start_leaves_no_files_and_can_be_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let (_feed, input) = simulated_input(1, 0, RATE);
        let sizes = QueueSizes {
            commands: 1,
            ..QueueSizes::default()
        };
        let (mut controller, _engine) =
            engine_pair_with_input(offline_config(RATE), RATE, sizes, Some(input)).unwrap();
        let track = TrackId::new(1);
        assert!(matches!(
            controller.record_stop(),
            Err(EngineError::NotRecording)
        ));
        assert!(matches!(
            controller.record_start(Vec::new()),
            Err(EngineError::NothingToRecord)
        ));

        let missing = take(track, dir.path().join("no-folder/take.wav"));
        assert!(matches!(
            controller.record_start(vec![missing]),
            Err(EngineError::WriteWav { .. })
        ));

        // Nothing drains the queue, so one command fills it.
        controller.set_master_gain(0.0);
        let path = dir.path().join("take.wav");
        assert!(matches!(
            controller.record_start(vec![take(track, path.clone())]),
            Err(EngineError::CommandQueueFull)
        ));
        assert!(!path.exists());
        assert!(!controller.is_recording());
    }

    #[test]
    fn a_command_that_does_not_fit_is_made_up_for_by_a_resync() {
        let (state, track, _) = project();
        let sizes = QueueSizes {
            commands: 1,
            ..QueueSizes::default()
        };
        let resyncs: [fn(&mut EngineController, TrackId); 3] = [
            |controller, track| controller.set_track_mixer(track, 0.0, 0.0),
            |controller, _| controller.set_master_gain(0.0),
            |controller, _| controller.reset(),
        ];
        for send in resyncs {
            let (mut controller, _engine) = engine_pair(offline_config(RATE), RATE, sizes).unwrap();
            // The first swap fills the queue.
            controller.sync(&state, &AssetCache::default()).unwrap();
            assert!(!controller.needs_resync);

            send(&mut controller, track);

            assert!(controller.needs_resync);
        }
    }
}
