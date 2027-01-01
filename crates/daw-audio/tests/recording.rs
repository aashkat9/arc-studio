//! Monitoring and recording without a sound card: the test feeds the input the way the input
//! callback does and calls `AudioEngine::fill` itself.

mod common;

use std::collections::BTreeSet;
use std::thread;
use std::time::{Duration, Instant};

use common::{SAMPLE_RATE, TestProject, constant_audio};
use daw_audio::{
    AudioEngine, AudioStatusEvent, EngineController, EngineError, InputFeed, QueueSizes, TakeSpec,
    engine_pair, engine_pair_with_input, offline_config, simulated_input,
};
use daw_model::{MonitorMode, OutputTarget, TrackId, TrackInput};
use tempfile::TempDir;

const BLOCK: usize = 128;

/// A project with one track listening to `input`, and an engine with a sound card input of
/// `device_channels` channels and no cushion, so what goes in comes out in the same block.
struct Rig {
    project: TestProject,
    track: TrackId,
    controller: EngineController,
    engine: AudioEngine,
    feed: InputFeed,
    device_channels: usize,
}

impl Rig {
    fn new(device_channels: usize, input: TrackInput) -> Self {
        let mut project = TestProject::new();
        let track = project.add_track(OutputTarget::Parent);
        project.state.tracks.get_mut(&track).unwrap().input = Some(input);
        let (feed, engine_input) = simulated_input(device_channels, 0, SAMPLE_RATE);
        let (controller, engine) = engine_pair_with_input(
            offline_config(SAMPLE_RATE),
            SAMPLE_RATE,
            QueueSizes::default(),
            Some(engine_input),
        )
        .unwrap();
        Self {
            project,
            track,
            controller,
            engine,
            feed,
            device_channels,
        }
    }

    fn mono() -> Self {
        Self::new(
            1,
            TrackInput {
                first_channel: 0,
                stereo: false,
            },
        )
    }

    fn set_monitor(&mut self, mode: MonitorMode) {
        self.project
            .state
            .tracks
            .get_mut(&self.track)
            .unwrap()
            .monitor = mode;
    }

    fn arm(&mut self) {
        self.controller.set_armed(BTreeSet::from([self.track]));
    }

    fn sync(&mut self) {
        self.controller
            .sync(&self.project.state, &self.project.assets)
            .unwrap();
    }

    /// Feeds one block of `frames` frames, and renders it. Returns the left channel.
    fn run_block(&mut self, input: &[f32]) -> Vec<f32> {
        self.feed.write(input);
        let frames = input.len() / self.device_channels;
        let mut out = vec![0.0; frames * 2];
        self.engine.fill(&mut out, 2);
        out.as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect()
    }
}

fn ramp(frames: usize, start: usize) -> Vec<f32> {
    (0..frames)
        .map(|frame| (start + frame) as f32 / 4096.0)
        .collect()
}

fn assert_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (frame, (got, want)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (got - want).abs() < 1e-6,
            "frame {frame}: got {got}, expected {want}"
        );
    }
}

fn take_spec(rig: &Rig, dir: &TempDir) -> TakeSpec {
    TakeSpec {
        track: rig.track,
        input: rig.project.state.tracks[&rig.track].input.unwrap(),
        path: dir.path().join("take.wav"),
    }
}

fn read_take(path: &std::path::Path) -> Vec<f32> {
    let mut reader = hound::WavReader::open(path).unwrap();
    assert_eq!(reader.spec().bits_per_sample, 24);
    reader
        .samples::<i32>()
        .map(|sample| sample.unwrap() as f32 / 8_388_607.0)
        .collect()
}

#[test]
fn an_armed_track_plays_its_input_while_the_transport_is_stopped() {
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();

    let heard = rig.run_block(&ramp(BLOCK, 0));

    assert_close(&heard, &ramp(BLOCK, 0));
}

#[test]
fn a_track_that_is_not_armed_stays_silent_with_auto_monitoring() {
    let mut rig = Rig::mono();
    rig.sync();

    let heard = rig.run_block(&ramp(BLOCK, 0));

    assert_close(&heard, &[0.0; BLOCK]);
}

#[test]
fn monitoring_on_plays_the_input_without_arming() {
    let mut rig = Rig::mono();
    rig.set_monitor(MonitorMode::On);
    rig.sync();

    let heard = rig.run_block(&ramp(BLOCK, 0));

    assert_close(&heard, &ramp(BLOCK, 0));
}

#[test]
fn monitoring_off_plays_nothing_even_when_armed() {
    let mut rig = Rig::mono();
    rig.set_monitor(MonitorMode::Off);
    rig.arm();
    rig.sync();

    let heard = rig.run_block(&ramp(BLOCK, 0));

    assert_close(&heard, &[0.0; BLOCK]);
}

#[test]
fn a_track_listens_to_the_channel_it_was_given() {
    let mut rig = Rig::new(
        2,
        TrackInput {
            first_channel: 1,
            stereo: false,
        },
    );
    rig.arm();
    rig.sync();
    // Channel 0 carries a constant, channel 1 the ramp.
    let interleaved: Vec<f32> = ramp(BLOCK, 0)
        .into_iter()
        .flat_map(|sample| [0.9, sample])
        .collect();

    let heard = rig.run_block(&interleaved);

    assert_close(&heard, &ramp(BLOCK, 0));
}

#[test]
fn a_track_that_listens_past_the_device_channels_is_silent() {
    let mut rig = Rig::new(
        1,
        TrackInput {
            first_channel: 3,
            stereo: false,
        },
    );
    rig.arm();
    rig.sync();

    let heard = rig.run_block(&ramp(BLOCK, 0));

    assert_close(&heard, &[0.0; BLOCK]);
}

#[test]
fn a_playing_project_plays_the_clip_until_recording_starts() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.project
        .place_audio(rig.track, constant_audio(0.25, 48_000), 0, 1_920);
    rig.arm();
    rig.sync();
    rig.controller.play();
    let input = vec![0.5; BLOCK];

    let before = rig.run_block(&input);
    let spec = take_spec(&rig, &dir);
    rig.controller.record_start(vec![spec]).unwrap();
    let during = rig.run_block(&input);

    assert_close(&before, &[0.25; BLOCK]);
    assert_close(&during, &[0.5; BLOCK]);
}

#[test]
fn recording_writes_the_frames_rendered_while_recording() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    let spec = take_spec(&rig, &dir);
    let path = spec.path.clone();

    rig.controller.record_start(vec![spec]).unwrap();
    for block in 0..4 {
        rig.run_block(&ramp(BLOCK, block * BLOCK));
    }
    let recorded = stop_while_audio_runs(&mut rig);

    assert_eq!(recorded.start_samples, 0);
    assert_eq!(recorded.lost_frames, 0);
    assert_eq!(recorded.error, None);
    assert_eq!(recorded.takes.len(), 1);
    assert_eq!(recorded.takes[0].frames, 4 * BLOCK as u64);
    let written = read_take(&path);
    let expected = ramp(4 * BLOCK, 0);
    assert_eq!(written.len(), expected.len());
    for (got, want) in written.iter().zip(&expected) {
        assert!((got - want).abs() < 1e-6, "got {got}, expected {want}");
    }
}

/// `record_stop` waits for the audio callback to finish its last block, so the audio side has
/// to keep running while it waits.
fn stop_while_audio_runs(rig: &mut Rig) -> daw_audio::Recorded {
    let Rig {
        controller, engine, ..
    } = rig;
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(20));
            let mut out = vec![0.0; BLOCK * 2];
            engine.fill(&mut out, 2);
        });
        let started = Instant::now();
        let recorded = controller.record_stop().unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "the stop waited for the timeout instead of the callback"
        );
        recorded
    })
}

#[test]
fn a_take_starts_where_the_transport_was_when_recording_began() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    rig.controller.seek_samples(1_000);
    let spec = take_spec(&rig, &dir);

    rig.controller.record_start(vec![spec]).unwrap();
    rig.run_block(&ramp(BLOCK, 0));
    let recorded = stop_while_audio_runs(&mut rig);

    assert_eq!(recorded.start_samples, 1_000);
}

#[test]
fn seeking_during_a_recording_ends_the_capture() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    let spec = take_spec(&rig, &dir);

    rig.controller.record_start(vec![spec]).unwrap();
    rig.run_block(&ramp(BLOCK, 0));
    rig.controller.seek_samples(50_000);
    rig.run_block(&ramp(BLOCK, BLOCK));
    let recorded = stop_while_audio_runs(&mut rig);

    assert_eq!(recorded.takes[0].frames, BLOCK as u64);
}

#[test]
fn recording_twice_does_not_carry_frames_over() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    let first = take_spec(&rig, &dir);
    rig.controller.record_start(vec![first]).unwrap();
    rig.run_block(&ramp(BLOCK, 0));
    stop_while_audio_runs(&mut rig);

    let second = TakeSpec {
        path: dir.path().join("second.wav"),
        ..take_spec(&rig, &dir)
    };
    let path = second.path.clone();
    rig.controller.record_start(vec![second]).unwrap();
    rig.run_block(&vec![0.5; BLOCK]);
    let recorded = stop_while_audio_runs(&mut rig);

    assert_eq!(recorded.takes[0].frames, BLOCK as u64);
    assert!(
        read_take(&path)
            .iter()
            .all(|sample| (sample - 0.5).abs() < 1e-6)
    );
}

#[test]
fn recording_needs_an_armed_take_and_cannot_start_twice() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();

    let nothing = rig.controller.record_start(Vec::new());
    let spec = take_spec(&rig, &dir);
    rig.controller.record_start(vec![spec.clone()]).unwrap();
    let again = rig.controller.record_start(vec![spec]);
    let stopped = stop_while_audio_runs(&mut rig);
    let not_recording = rig.controller.record_stop();

    assert!(matches!(nothing, Err(EngineError::NothingToRecord)));
    assert!(matches!(again, Err(EngineError::AlreadyRecording)));
    assert_eq!(stopped.takes.len(), 1);
    assert!(matches!(not_recording, Err(EngineError::NotRecording)));
}

#[test]
fn an_engine_without_an_input_cannot_record() {
    let (mut controller, _engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();

    let result = controller.record_start(Vec::new());

    assert!(matches!(result, Err(EngineError::NoInput)));
}

#[test]
fn an_input_needs_the_output_to_run_at_the_project_rate() {
    let (_feed, input) = simulated_input(1, 0, SAMPLE_RATE);

    let result = engine_pair_with_input(
        offline_config(SAMPLE_RATE),
        44_100,
        QueueSizes::default(),
        Some(input),
    );

    assert!(matches!(
        result,
        Err(EngineError::InputRate {
            output: 44_100,
            project: SAMPLE_RATE
        })
    ));
}

#[test]
fn an_input_that_runs_dry_while_monitored_is_reported_and_stays_silent() {
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    let mut out = vec![1.0; BLOCK * 2];

    rig.engine.fill(&mut out, 2);
    let events = rig
        .controller
        .maintain(&rig.project.state, &rig.project.assets)
        .unwrap();

    assert!(out.iter().all(|sample| *sample == 0.0));
    assert!(events.contains(&AudioStatusEvent::InputDropout));
}

#[test]
fn an_input_that_runs_ahead_of_the_output_skips_back_to_its_cushion() {
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    // Twenty blocks arrive before the output asks for one.
    for block in 0..20 {
        rig.feed.write(&ramp(BLOCK, block * BLOCK));
    }
    let mut out = vec![0.0; BLOCK * 2];

    rig.engine.fill(&mut out, 2);
    let events = rig
        .controller
        .maintain(&rig.project.state, &rig.project.assets)
        .unwrap();

    assert!(events.contains(&AudioStatusEvent::InputDropout));
}

#[test]
fn the_input_levels_follow_the_channels() {
    let mut rig = Rig::new(
        2,
        TrackInput {
            first_channel: 0,
            stereo: false,
        },
    );
    rig.sync();
    let interleaved: Vec<f32> = (0..BLOCK).flat_map(|_| [0.8, 0.2]).collect();

    rig.run_block(&interleaved);
    let levels = rig.controller.input_levels();

    assert_eq!(levels.len(), 2);
    assert!((levels[0].peak() - 0.8).abs() < 1e-6);
    assert!((levels[1].peak() - 0.2).abs() < 1e-6);
}

#[test]
fn recording_progress_appears_with_the_first_block_and_grows() {
    let dir = TempDir::new().unwrap();
    let mut rig = Rig::mono();
    rig.arm();
    rig.sync();
    rig.controller.seek_samples(1_000);
    assert_eq!(rig.controller.recording_progress(), None);
    let spec = take_spec(&rig, &dir);

    rig.controller.record_start(vec![spec]).unwrap();
    assert_eq!(rig.controller.recording_progress(), None);

    rig.run_block(&ramp(BLOCK, 0));
    assert_eq!(
        rig.controller.recording_progress(),
        Some((1_000, BLOCK as u64))
    );
    rig.run_block(&ramp(BLOCK, BLOCK));
    assert_eq!(
        rig.controller.recording_progress(),
        Some((1_000, 2 * BLOCK as u64))
    );
    stop_while_audio_runs(&mut rig);
    assert_eq!(rig.controller.recording_progress(), None);
}
