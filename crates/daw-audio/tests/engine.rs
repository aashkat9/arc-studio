//! The live engine, driven without a sound card: tests call `AudioEngine::fill` themselves,
//! or on a thread of their own when they need to tell the audio thread from the control thread.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use common::{
    AudioThread, FRAMES_PER_TICK, MidiLog, MidiRecorder, SAMPLE_RATE, TestProject, cc,
    constant_audio, control, held_keys, note, off, on, sine_audio,
};
use daw_audio::{
    AudioEngine, AudioStatusEvent, Decoded, EngineController, PluginNode, QueueSizes, compile,
    engine_pair, offline_config, render,
};
use daw_dsp::{AudioBuffers, AudioProcessor, Event, ProcessConfig, ProcessContext};
use daw_math::gain_to_db;
use daw_model::{
    AuditionNote, ClipId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EqParam,
    ExternalDevice, GainParam, GainParams, GroupId, MidiController, MidiNote, MonitorMode, NoteId,
    NoteSupport, OutputTarget, ParamId, ParametricEqParams, PluginFormat, PluginStateRef,
    StockDevice, SubTrackId, SynthParams, Tick, TickRange, TrackId, TrackInput, tick_to_sample,
};

const BLOCK: usize = 128;

fn start(project: &TestProject, sizes: QueueSizes) -> (EngineController, AudioEngine) {
    start_at(project, project.sample_rate(), sizes)
}

/// An engine that already has the project's graph queued.
fn start_synced(project: &TestProject, sizes: QueueSizes) -> (EngineController, AudioEngine) {
    let (mut controller, engine) = start(project, sizes);
    controller.sync(&project.state, &project.assets).unwrap();
    (controller, engine)
}

fn start_at(
    project: &TestProject,
    output_rate: u32,
    sizes: QueueSizes,
) -> (EngineController, AudioEngine) {
    let config = offline_config(project.sample_rate());
    engine_pair(config, output_rate, sizes).unwrap()
}

/// Calls `fill` for `blocks` blocks and returns the left channel.
fn fill_left(engine: &mut AudioEngine, blocks: usize) -> Vec<f32> {
    let mut left = Vec::with_capacity(blocks * BLOCK);
    let mut block = vec![0.0; BLOCK * 2];
    for _ in 0..blocks {
        engine.fill(&mut block, 2);
        left.extend(block.as_chunks::<2>().0.iter().map(|frame| frame[0]));
    }
    left
}

fn assert_all_close(actual: &[f32], expected: &[f32], tolerance: f32) {
    assert_eq!(actual.len(), expected.len());
    for (frame, (got, want)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (got - want).abs() <= tolerance,
            "frame {frame}: got {got}, expected {want}"
        );
    }
}

fn eq_boost() -> StockDevice {
    let mut params = ParametricEqParams::default();
    params.bands[0].enabled = true;
    params.bands[0].freq_hz = 1_000.0;
    params.bands[0].gain_db = 6.0;
    StockDevice::ParametricEq(params)
}

#[test]
fn a_swap_that_adds_an_unrelated_track_does_not_disturb_a_running_eq() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, eq_boost());
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.5, 48_000, SAMPLE_RATE),
        0,
        2_000,
    );
    let total_blocks = 40;
    let expected = {
        let mut graph =
            compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap();
        render(&mut graph, 0, (total_blocks * BLOCK) as u64).left
    };

    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    let mut live = fill_left(&mut engine, total_blocks / 2);
    project.add_track(OutputTarget::Parent);
    controller.sync(&project.state, &project.assets).unwrap();
    live.extend(fill_left(&mut engine, total_blocks / 2));

    assert_all_close(&live, &expected, 1e-6);
}

/// A processor that passes audio through and reports what happens to it.
struct Probe {
    created_on: ThreadId,
    dropped: Arc<AtomicUsize>,
    dropped_off_control_thread: Arc<AtomicBool>,
    processed_blocks: Arc<AtomicUsize>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
        if thread::current().id() != self.created_on {
            self.dropped_off_control_thread
                .store(true, Ordering::SeqCst);
        }
    }
}

impl AudioProcessor for Probe {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn process(&mut self, _ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
        self.processed_blocks.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Default)]
struct ProbeCounters {
    dropped: Arc<AtomicUsize>,
    dropped_off_control_thread: Arc<AtomicBool>,
    processed_blocks: Arc<AtomicUsize>,
}

impl ProbeCounters {
    fn factory(&self) -> impl FnMut(&StockDevice) -> Box<dyn AudioProcessor> + Send + 'static {
        let counters = self.clone();
        let created_on = thread::current().id();
        move |_| {
            Box::new(Probe {
                created_on,
                dropped: Arc::clone(&counters.dropped),
                dropped_off_control_thread: Arc::clone(&counters.dropped_off_control_thread),
                processed_blocks: Arc::clone(&counters.processed_blocks),
            })
        }
    }
}

fn gain_device() -> StockDevice {
    StockDevice::Gain(GainParams::default())
}

#[test]
fn a_removed_device_comes_back_through_the_garbage_queue_and_a_new_one_runs_next_block() {
    let counters = ProbeCounters::default();
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let first = project.add_device(track, gain_device());
    project.place_audio(track, constant_audio(1.0, 48_000), 0, 2_000);
    let (mut controller, engine) = start(&project, QueueSizes::default());
    controller.set_processor_factory(counters.factory());
    let audio = AudioThread::spawn(engine, BLOCK);

    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    audio.run(2);
    project.remove_device(track, first);
    controller.sync(&project.state, &project.assets).unwrap();
    audio.run(2);

    assert_eq!(
        counters.dropped.load(Ordering::SeqCst),
        0,
        "still in the garbage queue"
    );
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();
    assert_eq!(counters.dropped.load(Ordering::SeqCst), 1);
    assert!(!counters.dropped_off_control_thread.load(Ordering::SeqCst));

    let blocks_before = counters.processed_blocks.load(Ordering::SeqCst);
    project.add_device(track, gain_device());
    controller.sync(&project.state, &project.assets).unwrap();
    audio.run(1);
    assert!(counters.processed_blocks.load(Ordering::SeqCst) > blocks_before);
}

#[test]
fn a_swap_waits_while_the_garbage_queue_and_staging_are_full_and_nothing_is_dropped_early() {
    let counters = ProbeCounters::default();
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let mut device = project.add_device(track, gain_device());
    project.place_audio(track, constant_audio(1.0, 480_000), 0, 20_000);
    let sizes = QueueSizes {
        commands: 64,
        garbage: 2,
        staging: 1,
        status: 8,
    };
    let (mut controller, engine) = start(&project, sizes);
    controller.set_processor_factory(counters.factory());
    let audio = AudioThread::spawn(engine, BLOCK);
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    audio.run(1);

    // Every swap replaces the device, so each one retires a processor. Two fit in the
    // garbage queue, one in staging; the rest must wait in the command queue.
    let swaps = 6;
    for _ in 0..swaps {
        project.remove_device(track, device);
        device = project.add_device(track, gain_device());
        controller.sync(&project.state, &project.assets).unwrap();
        audio.run(1);
    }
    assert_eq!(counters.dropped.load(Ordering::SeqCst), 0);

    // Draining the control side lets the waiting swaps through, one callback at a time.
    for _ in 0..swaps * 2 {
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();
        audio.run(1);
    }
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();
    assert_eq!(counters.dropped.load(Ordering::SeqCst), swaps);
    assert!(!counters.dropped_off_control_thread.load(Ordering::SeqCst));
}

/// Plays one block so the queue empties, runs the owner's housekeeping, then plays on and
/// returns the last frame.
fn level_after_maintain(
    controller: &mut EngineController,
    engine: &mut AudioEngine,
    project: &TestProject,
) -> f32 {
    fill_left(engine, 1);
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();
    let left = fill_left(engine, 30);
    left[left.len() - 1]
}

#[test]
fn parameter_changes_lost_to_a_full_queue_are_restored_by_maintain() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = project.add_device(track, gain_device());
    project.place_audio(track, constant_audio(1.0, 480_000), 0, 20_000);
    let sizes = QueueSizes {
        commands: 8,
        ..QueueSizes::default()
    };
    let (mut controller, mut engine) = start_synced(&project, sizes);
    controller.play();
    fill_left(&mut engine, 1);

    let param = ParamId::Gain(GainParam::GainDb);
    for step in 1..=20 {
        let value = -f64::from(step);
        let DeviceKind::Stock(StockDevice::Gain(params)) =
            &mut project.state.devices.get_mut(&device).unwrap().kind
        else {
            unreachable!()
        };
        params.gain_db = value as f32;
        controller.set_param(device, param, value);
    }
    // The queue held a few of the 20 changes. Nothing has been consumed yet.
    let level = level_after_maintain(&mut controller, &mut engine, &project);

    // The Gain device's own pan is centred, which takes 3 dB off each side.
    let expected = daw_math::db_to_gain(-20.0) * std::f32::consts::FRAC_1_SQRT_2;
    assert!((level - expected).abs() < 1e-3, "{level} vs {expected}");
}

fn impulse_audio(frames: usize) -> Vec<f32> {
    let mut samples = vec![0.0; frames * 2];
    samples[0] = 1.0;
    samples[1] = 1.0;
    samples
}

#[test]
fn play_pause_and_seek_move_the_reported_position() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(0.5, 480_000), 0, 20_000);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());

    fill_left(&mut engine, 4);
    assert!(!controller.transport().playing);
    assert_eq!(controller.transport().position_samples, 0);

    controller.play();
    fill_left(&mut engine, 4);
    let playing = controller.transport();
    assert!(playing.playing);
    assert_eq!(playing.position_samples, 4 * BLOCK as u64);

    controller.pause();
    fill_left(&mut engine, 4);
    assert_eq!(controller.transport().position_samples, 4 * BLOCK as u64);
    assert!(!controller.transport().playing);

    controller.seek(Tick(960));
    controller.play();
    fill_left(&mut engine, 1);
    let seeked = controller.transport();
    assert_eq!(seeked.position_samples, 24_000 + BLOCK as u64);
    assert_eq!(seeked.position_tick, Tick(960 + BLOCK as u64 / 25));
}

#[test]
fn a_loop_repeats_sample_accurately_across_blocks() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, impulse_audio(5_000), 0, 200);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    // 1 000 frames is 40 ticks at 120 BPM.
    controller.set_loop(Some(TickRange {
        start: Tick(0),
        end: Tick(40),
    }));
    controller.play();

    let output = fill_left(&mut engine, 32);

    let hits: Vec<usize> = output
        .iter()
        .enumerate()
        .filter(|(_, sample)| **sample > 0.5)
        .map(|(frame, _)| frame)
        .collect();
    let expected: Vec<usize> = (0..output.len()).step_by(1_000).collect();
    assert_eq!(hits, expected);
    assert!(controller.transport().looping);
}

#[test]
fn stop_clears_processor_history_so_a_replay_matches_a_fresh_start() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let mut params = ParametricEqParams::default();
    params.bands[0].enabled = true;
    params.bands[0].freq_hz = 80.0;
    params.bands[0].gain_db = 12.0;
    project.add_device(track, StockDevice::ParametricEq(params));
    let mut burst = sine_audio(80.0, 0.8, 2_400, SAMPLE_RATE);
    burst.extend(vec![0.0; 2 * 100_000]);
    project.place_audio(track, burst, 0, 4_000);

    let (mut stopped_controller, mut stopped_engine) = start(&project, QueueSizes::default());
    stopped_controller
        .sync(&project.state, &project.assets)
        .unwrap();
    stopped_controller.play();
    // Stop while the EQ is still ringing from the burst.
    let before_stop = fill_left(&mut stopped_engine, 19);
    stopped_controller.stop();
    stopped_controller.play();
    let replay = fill_left(&mut stopped_engine, 60);

    let (mut fresh_controller, mut fresh_engine) = start(&project, QueueSizes::default());
    fresh_controller
        .sync(&project.state, &project.assets)
        .unwrap();
    fresh_controller.play();
    let fresh = fill_left(&mut fresh_engine, 60);

    assert!(
        before_stop[2_400..]
            .iter()
            .any(|sample| sample.abs() > 1e-3),
        "the EQ is ringing when stop arrives"
    );
    assert_all_close(&replay, &fresh, 1e-6);
}

#[test]
fn meters_report_the_peak_since_the_last_reading() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.state.tracks.get_mut(&track).unwrap().pan = 0.0;
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.5, 48_000, SAMPLE_RATE),
        0,
        2_000,
    );
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();

    fill_left(&mut engine, 8);
    let reading = controller.meters();

    let centre_gain = std::f32::consts::FRAC_1_SQRT_2;
    assert!((reading.tracks[&track].peak() - 0.5 * centre_gain).abs() < 0.01);
    assert!((reading.master.peak() - 0.5 * centre_gain).abs() < 0.01);
    assert_eq!(
        controller.meters().master.peak(),
        0.0,
        "reading resets the peak"
    );
}

#[test]
fn a_hard_left_pan_meters_only_the_left_channel() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.state.tracks.get_mut(&track).unwrap().pan = -1.0;
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.5, 48_000, SAMPLE_RATE),
        0,
        2_000,
    );
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();

    fill_left(&mut engine, 8);
    let reading = controller.meters();

    assert!(reading.master.left > 0.4, "left is {}", reading.master.left);
    assert!(
        reading.master.right < 0.01,
        "right is {}",
        reading.master.right
    );
    assert!(reading.tracks[&track].left > 0.4);
    assert!(reading.tracks[&track].right < 0.01);
}

#[test]
fn a_transient_survives_later_blocks_until_the_meters_are_read() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let mut audio = constant_audio(0.05, 4_000);
    audio[0] = 0.9;
    audio[1] = 0.9;
    project.place_audio(track, audio, 0, 160);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();

    fill_left(&mut engine, 4);

    assert!((controller.meters().master.peak() - 0.9).abs() < 1e-3);
}

#[test]
fn a_slow_callback_counts_as_an_xrun() {
    struct Slow;
    impl AudioProcessor for Slow {
        fn prepare(&mut self, _config: ProcessConfig) {}
        fn reset(&mut self) {}
        fn process(&mut self, _ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
            thread::sleep(Duration::from_millis(20));
        }
    }
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, gain_device());
    project.place_audio(track, constant_audio(0.5, 48_000), 0, 2_000);
    let (mut controller, mut engine) = start(&project, QueueSizes::default());
    controller.set_processor_factory(|_| Box::new(Slow));
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();

    fill_left(&mut engine, 2);

    assert_eq!(controller.health().xrun_count, 2);
    assert!(controller.health().cpu_load_pct > 0.0);
    let events = controller
        .maintain(&project.state, &project.assets)
        .unwrap();
    assert!(events.contains(&AudioStatusEvent::XrunDetected));
}

fn rising_zero_crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
        .count()
}

#[test]
fn a_44_1_khz_project_is_resampled_to_a_48_khz_output() {
    let project_rate = 44_100;
    let mut project = TestProject::with_rate(project_rate);
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.5, 88_200, project_rate),
        0,
        4_000,
    );
    let (mut controller, mut engine) = start_at(&project, 48_000, QueueSizes::default());
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();

    let output = fill_left(&mut engine, 375); // 48 000 frames, one second
    let steady = &output[4_800..];

    // One second of 1 kHz holds 1 000 cycles; the steady part is 0.9 s.
    let crossings = rising_zero_crossings(steady) as f64;
    let expected = steady.len() as f64 / 48.0;
    assert!(
        (crossings - expected).abs() / expected < 0.01,
        "{crossings} vs {expected}"
    );

    let consumed = controller.transport().position_samples as f64;
    assert!((consumed - 44_100.0).abs() < 100.0, "{consumed}");
}

#[test]
fn the_analyser_finds_a_sine_in_the_right_bin() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = project.add_device(
        track,
        StockDevice::ParametricEq(ParametricEqParams::default()),
    );
    project.place_audio(
        track,
        sine_audio(1_000.0, 0.5, 96_000, SAMPLE_RATE),
        0,
        4_000,
    );
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();

    fill_left(&mut engine, 60);

    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        if let Some(view) = controller.spectrum(device) {
            let (peak_bin, peak_db) =
                view.bins_db
                    .iter()
                    .enumerate()
                    .fold(
                        (0, f32::MIN),
                        |best, (bin, db)| {
                            if *db > best.1 { (bin, *db) } else { best }
                        },
                    );
            if peak_db > -40.0 {
                let expected_bin = 1_000.0 / view.bin_width_hz;
                assert!(
                    (peak_bin as f32 - expected_bin).abs() <= 1.0,
                    "bin {peak_bin}"
                );
                assert!(view.bins_db.len() == 1_025);
                return;
            }
        }
        assert!(Instant::now() < deadline, "no spectrum arrived in time");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn unknown_ids_in_commands_do_not_break_the_engine() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(0.5, 48_000), 0, 2_000);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();

    controller.set_param(DeviceId::new(404), ParamId::Gain(GainParam::Mute), 1.0);
    controller.set_track_mixer(TrackId::new(404), 0.0, 0.0);
    controller.set_track_mixer(track, gain_to_db(0.5), -1.0);
    controller.set_master_gain(0.0);
    let output = fill_left(&mut engine, 30);

    assert!((output[output.len() - 1] - 0.25).abs() < 1e-3);
    let _ = EqParam::Enabled;
}

#[test]
fn a_swap_during_a_fader_glide_continues_the_glide() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.state.tracks.get_mut(&track).unwrap().pan = 0.0;
    project.place_audio(track, constant_audio(1.0, 96_000), 0, 4_000);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    fill_left(&mut engine, 4);

    controller.set_track_mixer(track, -20.0, 0.0);
    project.state.tracks.get_mut(&track).unwrap().gain_db = -20.0;
    let before_swap = fill_left(&mut engine, 2);
    project.add_track(OutputTarget::Parent);
    controller.sync(&project.state, &project.assets).unwrap();
    let after_swap = fill_left(&mut engine, 2);

    let boundary_step = (after_swap[0] - before_swap[before_swap.len() - 1]).abs();
    assert!(boundary_step < 0.01, "the level jumped by {boundary_step}");
    let settled = *fill_left(&mut engine, 12).last().unwrap();
    let target = std::f32::consts::FRAC_1_SQRT_2 * daw_math::db_to_gain(-20.0);
    assert!((settled - target).abs() < 1e-3, "settled at {settled}");
}

/// Passes audio through and reports latency, so the other path gets a delay line.
struct Laggy;

impl AudioProcessor for Laggy {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn latency_samples(&self) -> u32 {
        480
    }
    fn process(&mut self, _ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {}
}

#[test]
fn a_swap_keeps_the_audio_inside_a_delay_compensation_line() {
    let mut project = TestProject::new();
    let laggy_track = project.add_track(OutputTarget::Parent);
    project.add_device(laggy_track, gain_device());
    let steady = project.add_track(OutputTarget::Parent);
    project.state.tracks.get_mut(&steady).unwrap().pan = 0.0;
    project.place_audio(steady, constant_audio(1.0, 96_000), 0, 4_000);
    let (mut controller, mut engine) = start(&project, QueueSizes::default());
    controller.set_processor_factory(|_| Box::new(Laggy));
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    fill_left(&mut engine, 8);

    project.add_track(OutputTarget::Parent);
    controller.sync(&project.state, &project.assets).unwrap();
    let after_swap = fill_left(&mut engine, 8);

    let level = std::f32::consts::FRAC_1_SQRT_2;
    assert_all_close(&after_swap, &vec![level; after_swap.len()], 1e-4);
}

#[test]
fn bypassing_a_device_keeps_its_processor_and_the_audio_passes_through() {
    let counters = ProbeCounters::default();
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.state.tracks.get_mut(&track).unwrap().pan = 0.0;
    project.place_audio(track, constant_audio(1.0, 96_000), 0, 4_000);
    let device = project.add_device(track, gain_device());
    let (mut controller, mut engine) = start(&project, QueueSizes::default());
    controller.set_processor_factory(counters.factory());
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    fill_left(&mut engine, 4);

    project.state.devices.get_mut(&device).unwrap().bypassed = true;
    controller.sync(&project.state, &project.assets).unwrap();
    fill_left(&mut engine, 4);
    let blocks_while_bypassed = counters.processed_blocks.load(Ordering::SeqCst);
    project.state.devices.get_mut(&device).unwrap().bypassed = false;
    controller.sync(&project.state, &project.assets).unwrap();
    fill_left(&mut engine, 4);
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();

    assert_eq!(counters.dropped.load(Ordering::SeqCst), 0);
    assert!(counters.processed_blocks.load(Ordering::SeqCst) > blocks_while_bypassed);
}

/// The level of a constant 1.0 through a gain device, after `change` ran while playing.
fn level_after(
    change: impl Fn(&mut TestProject, TrackId, DeviceId, &mut dyn FnMut(&TestProject)),
) -> f32 {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 96_000), 0, 4_000);
    let device = project.add_device(track, gain_device());
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    fill_left(&mut engine, 4);
    let mut sync_and_run = |project: &TestProject| {
        controller.sync(&project.state, &project.assets).unwrap();
        fill_left(&mut engine, 4);
    };
    change(&mut project, track, device, &mut sync_and_run);
    *fill_left(&mut engine, 40).last().unwrap()
}

fn set_gain(project: &mut TestProject, device: DeviceId, gain_db: f32) {
    let params = GainParams {
        gain_db,
        ..GainParams::default()
    };
    project.state.devices.get_mut(&device).unwrap().kind =
        DeviceKind::Stock(StockDevice::Gain(params));
}

#[test]
fn a_parameter_changed_while_its_device_does_not_run_applies_when_it_runs_again() {
    let expected = level_after(|project, _, device, sync_and_run| {
        set_gain(project, device, -12.0);
        sync_and_run(project);
    });
    let muted = level_after(|project, track, device, sync_and_run| {
        project.state.tracks.get_mut(&track).unwrap().mute = true;
        sync_and_run(project);
        set_gain(project, device, -12.0);
        sync_and_run(project);
        project.state.tracks.get_mut(&track).unwrap().mute = false;
        sync_and_run(project);
    });
    let bypassed = level_after(|project, _, device, sync_and_run| {
        project.state.devices.get_mut(&device).unwrap().bypassed = true;
        sync_and_run(project);
        set_gain(project, device, -12.0);
        sync_and_run(project);
        project.state.devices.get_mut(&device).unwrap().bypassed = false;
        sync_and_run(project);
    });

    assert!(expected < 0.3);
    assert_all_close(&[muted, bypassed], &[expected, expected], 1e-6);
}

#[test]
fn any_number_of_parameter_changes_before_a_block_ends_at_the_last_one() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 96_000), 0, 4_000);
    let gain = project.add_device(track, gain_device());
    let sizes = QueueSizes {
        commands: 4_096,
        ..QueueSizes::default()
    };
    let (mut controller, mut engine) = start_synced(&project, sizes);
    // The transport is stopped, so the device does not run yet.
    for step in 0..=2_000 {
        let gain_db = -12.0 * f64::from(step) / 2_000.0;
        controller.set_param(gain, ParamId::Gain(GainParam::GainDb), gain_db);
    }
    fill_left(&mut engine, 1);
    // A seek in the same buffer as the play must not lose them either.
    controller.seek(Tick(10));
    controller.play();

    let level = *fill_left(&mut engine, 40).last().unwrap();

    let expected = daw_math::db_to_gain(-12.0) * std::f32::consts::FRAC_1_SQRT_2;
    assert!((level - expected).abs() < 1e-4, "{level} vs {expected}");
}

#[test]
fn midi_that_overflows_a_device_is_reported() {
    let notes: Vec<_> = (0..16_u8)
        .flat_map(|channel| {
            (0..128).map(move |key| MidiNote {
                channel,
                ..note(0, 100, key)
            })
        })
        .collect();
    let mut rig = MidiRig::new(&notes, &[]);
    rig.controller.play();
    fill_left(&mut rig.engine, 1);

    let events = rig
        .controller
        .maintain(&rig.project.state, &rig.project.assets)
        .unwrap();

    let expected = AudioStatusEvent::StreamError("MIDI events were dropped".to_owned());
    assert!(events.contains(&expected), "{events:?}");
}

#[test]
fn a_mono_sound_card_gets_the_average_of_left_and_right() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(0.5, 4_800), 0, 100);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    let mut out = vec![9.0; BLOCK];

    engine.fill(&mut out, 1);

    // The track is panned hard left, so the average is half its level.
    assert!((out[BLOCK - 1] - 0.25).abs() < 1e-6, "{}", out[BLOCK - 1]);
    assert_eq!(engine.output_rate(), SAMPLE_RATE);
    assert_eq!(controller.latency_samples(), 0);
}

/// An engine playing one track with a MIDI clip at tick 0 and a device that records what it
/// gets.
struct MidiRig {
    project: TestProject,
    track: TrackId,
    device: DeviceId,
    clip: ClipId,
    log: MidiLog,
    controller: EngineController,
    engine: AudioEngine,
}

impl MidiRig {
    fn new(notes: &[MidiNote], controllers: &[MidiController]) -> Self {
        let mut project = TestProject::new();
        let track = project.add_track(OutputTarget::Parent);
        let device = project.add_device(track, gain_device());
        let clip = project.place_midi(track, notes, controllers, 0, 1_000);
        let (mut controller, engine) = start(&project, QueueSizes::default());
        let log = MidiLog::default();
        let recorder_log = Arc::clone(&log);
        controller.set_processor_factory(move |_: &StockDevice| {
            Box::new(MidiRecorder::new(&recorder_log))
        });
        let mut rig = Self {
            project,
            track,
            device,
            clip,
            log,
            controller,
            engine,
        };
        rig.sync();
        rig
    }

    fn sync(&mut self) {
        self.controller
            .sync(&self.project.state, &self.project.assets)
            .unwrap();
    }

    /// Runs `blocks` blocks and returns the events that arrived during them.
    fn run(&mut self, blocks: usize) -> Vec<(u64, Event)> {
        let before = self.log.lock().unwrap().len();
        fill_left(&mut self.engine, blocks);
        self.controller
            .maintain(&self.project.state, &self.project.assets)
            .unwrap();
        self.log.lock().unwrap()[before..].to_vec()
    }

    fn only_note(&mut self) -> &mut MidiNote {
        let notes = &mut self.project.midi_part(self.clip).notes;
        let id = *notes.keys().next().unwrap();
        notes.get_mut(&id).unwrap()
    }
}

const BLOCK_FRAMES: u64 = BLOCK as u64;

#[test]
fn a_loop_ends_notes_at_its_end_and_starts_the_ones_that_cross_its_start() {
    // The loop runs over frames 250 to 500. Note 60 crosses its end and note 62 its start.
    let mut rig = MidiRig::new(&[note(15, 100, 60), note(5, 7, 62)], &[]);
    rig.controller.set_loop(Some(TickRange {
        start: Tick(10),
        end: Tick(20),
    }));
    rig.controller.play();

    let events = rig.run(5);

    assert_eq!(
        events,
        [
            (125, on(62)),
            (300, off(62)),
            (375, on(60)),
            (250, off(60)),
            (250, on(62)),
            (300, off(62)),
            (375, on(60)),
        ]
    );
}

#[test]
fn a_seek_into_a_note_starts_it_there_and_releases_what_was_held() {
    let mut rig = MidiRig::new(&[note(0, 100, 60), note(200, 100, 64)], &[]);
    rig.controller.play();
    rig.run(1);
    rig.controller.seek(Tick(250));

    assert_eq!(rig.run(1), [(6_250, off(60)), (6_250, on(64))]);
}

#[test]
fn a_seek_to_the_end_of_a_note_does_not_start_it() {
    let mut rig = MidiRig::new(&[note(0, 100, 60), note(100, 100, 64)], &[]);
    rig.controller.seek(Tick(100));
    rig.controller.play();

    assert_eq!(rig.run(1), [(2_500, on(64))]);
}

#[test]
fn a_replay_after_stop_releases_and_restarts_but_a_pause_keeps_the_note() {
    let mut rig = MidiRig::new(&[note(0, 100, 60)], &[]);
    rig.controller.play();
    rig.run(1);
    rig.controller.pause();
    rig.run(1);
    rig.controller.play();
    assert_eq!(rig.run(1), []);

    rig.controller.stop();
    rig.run(1);
    rig.controller.play();
    assert_eq!(rig.run(1), [(0, off(60)), (0, on(60))]);
}

#[test]
fn a_jump_sets_the_controllers_of_the_new_position_and_lifts_the_pedal() {
    let points = [cc(0, 7, 10), cc(50, 7, 20), cc(60, 64, 127), cc(300, 64, 0)];
    let mut rig = MidiRig::new(&[], &points);
    rig.controller.seek(Tick(100));
    rig.controller.play();
    let mut events = rig.run(1);
    events.sort_by_key(|(_, event)| format!("{event:?}"));
    assert_eq!(events, [(2_500, control(64, 127)), (2_500, control(7, 20))]);

    // At tick 10 the pedal has not been pressed yet.
    rig.controller.seek(Tick(10));
    assert_eq!(rig.run(1), [(250, control(64, 0)), (250, control(7, 10))]);
}

#[test]
fn a_jump_lifts_every_kind_of_hold_pedal() {
    let points = [
        cc(50, 64, 127),
        cc(50, 66, 127),
        cc(50, 69, 127),
        cc(50, 67, 127),
    ];
    let mut rig = MidiRig::new(&[], &points);
    rig.controller.seek(Tick(100));
    rig.controller.play();
    rig.run(1);

    rig.controller.seek(Tick(10));

    // The soft pedal (67) holds no notes, so it is left alone.
    assert_eq!(
        rig.run(1),
        [64, 66, 69].map(|pedal| (250, control(pedal, 0)))
    );
}

#[test]
fn an_edit_releases_a_held_note_only_when_it_no_longer_covers_the_playhead() {
    let unrelated: fn(&mut MidiRig) = |rig| {
        rig.project.add_track(OutputTarget::Parent);
    };
    let delete: fn(&mut MidiRig) = |rig| rig.project.midi_part(rig.clip).notes.clear();
    let shorten: fn(&mut MidiRig) = |rig| rig.only_note().length = Tick(2);
    let move_away: fn(&mut MidiRig) = |rig| rig.only_note().start = Tick(500);
    let change_pitch: fn(&mut MidiRig) = |rig| rig.only_note().pitch = 72;

    for (name, edit, expected) in [
        ("unrelated", unrelated, vec![]),
        ("delete", delete, vec![off(60)]),
        ("shorten", shorten, vec![off(60)]),
        ("move", move_away, vec![off(60)]),
        ("pitch", change_pitch, vec![off(60), on(72)]),
    ] {
        let mut rig = MidiRig::new(&[note(0, 100, 60)], &[]);
        rig.controller.play();
        rig.run(1);
        edit(&mut rig);
        rig.sync();

        let events = rig.run(1);

        let expected: Vec<_> = expected.into_iter().map(|e| (BLOCK_FRAMES, e)).collect();
        assert_eq!(events, expected, "{name}");
    }
}

#[test]
fn deleting_the_pedal_point_lifts_the_pedal() {
    let mut rig = MidiRig::new(&[], &[cc(0, 64, 127)]);
    rig.controller.play();
    rig.run(1);
    rig.project.midi_part(rig.clip).controllers.clear();
    rig.sync();

    assert_eq!(rig.run(1), [(BLOCK_FRAMES, control(64, 0))]);
}

#[test]
fn a_note_held_through_mute_or_bypass_is_released_when_the_device_runs_again() {
    let mute: fn(&mut MidiRig, bool) = |rig, on| {
        rig.project.state.tracks.get_mut(&rig.track).unwrap().mute = on;
    };
    let bypass: fn(&mut MidiRig, bool) = |rig, on| {
        rig.project
            .state
            .devices
            .get_mut(&rig.device)
            .unwrap()
            .bypassed = on;
    };
    for silence in [mute, bypass] {
        // Note 60 ends while the device is out, in frame 250.
        let mut rig = MidiRig::new(&[note(0, 10, 60), note(5, 100, 64)], &[]);
        rig.controller.play();
        rig.run(2);
        silence(&mut rig, true);
        rig.sync();
        assert_eq!(rig.run(2), []);
        silence(&mut rig, false);
        rig.sync();

        rig.run(1);

        assert_eq!(held_keys(&rig.log).into_iter().collect::<Vec<_>>(), [64]);
    }
}

#[test]
fn notes_are_released_when_the_track_switches_to_its_live_input() {
    let mut rig = MidiRig::new(&[note(0, 100, 60)], &[]);
    rig.controller.play();
    rig.run(1);
    let track = rig.project.state.tracks.get_mut(&rig.track).unwrap();
    track.input = Some(TrackInput {
        first_channel: 0,
        stereo: false,
    });
    track.monitor = MonitorMode::On;
    rig.sync();

    assert_eq!(rig.run(2), [(BLOCK_FRAMES, off(60))]);
}

/// A small xorshift generator, so the test is the same on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }

    fn note(&mut self) -> MidiNote {
        note(self.roll(400), 1 + self.roll(80), 60 + self.roll(4) as u8)
    }
}

/// How many notes on each key cover `position`, worked out from the project alone.
fn keys_at(rig: &mut MidiRig, position: u64) -> BTreeMap<u8, usize> {
    let notes = rig.project.midi_part(rig.clip).notes.clone();
    let tempo = &rig.project.state.tempo_map;
    let sample = |tick: u64| tick_to_sample(Tick(tick), tempo, SAMPLE_RATE);
    let mut keys = BTreeMap::new();
    for note in notes.values() {
        let end = sample(note.start.0 + note.length.0);
        if sample(note.start.0) < position && end >= position {
            *keys.entry(note.pitch).or_default() += 1;
        }
    }
    keys
}

/// The voices still sounding after `log`, as an instrument that matches notes by ID sees them.
/// Panics when an ID comes back, or a note-off has no note-on with its key and ID.
fn voices(log: &MidiLog) -> BTreeMap<i32, u8> {
    let mut voices = BTreeMap::new();
    for (at, event) in log.lock().unwrap().iter() {
        match event {
            Event::NoteOn { key, id, .. } => {
                let old = voices.insert(id.get(), *key);
                assert_eq!(old, None, "an ID came back at {at}");
            }
            Event::NoteOff { key, id, .. } => {
                assert_eq!(voices.remove(&id.get()), Some(*key), "at {at}");
            }
            _ => {}
        }
    }
    voices
}

/// A rig whose instrument is a plugin that takes note IDs, so that the setting on the device
/// switches between the two modes.
fn plugin_rig(notes: &[MidiNote]) -> MidiRig {
    let mut rig = MidiRig::new(notes, &[]);
    let device = rig.project.state.devices.get_mut(&rig.device).unwrap();
    device.kind = DeviceKind::External(ExternalDevice {
        format: PluginFormat::Clap,
        plugin_id: "test".to_owned(),
        plugin_name: "Test".to_owned(),
        vendor: String::new(),
        plugin_version: String::new(),
        category: DeviceCategory::Generator,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: Default::default(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    });
    let recorder = MidiRecorder {
        keeps_ids: true,
        note_support: NoteSupport::Ids,
        ..MidiRecorder::new(&rig.log)
    };
    let node = PluginNode {
        processor: Box::new(recorder),
        generation: 1,
        params: BTreeMap::new(),
    };
    rig.controller.offer_plugin_node(rig.device, node);
    rig.sync();
    rig
}

fn set_overlapping(rig: &mut MidiRig, allowed: bool) {
    let device = rig.project.state.devices.get_mut(&rig.device).unwrap();
    let DeviceKind::External(external) = &mut device.kind else {
        panic!("the rig holds a plugin");
    };
    external.overlapping_notes = Some(allowed);
    rig.sync();
}

/// Random notes that overlap, under random jumps, loops, edits, pauses and mode changes.
#[test]
fn the_device_always_holds_the_notes_under_the_playhead() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let notes: Vec<_> = (0..24).map(|_| dice.note()).collect();
    let mut rig = plugin_rig(&notes);
    rig.controller.play();
    let mut position = 0;
    let mut loop_range: Option<(u64, u64)> = None;
    let mut overlapping = false;
    let mut overlaps_seen = [0, 0];

    for step in 0..20_000 {
        match dice.roll(24) {
            0 => {
                let tick = dice.roll(450);
                rig.controller.seek(Tick(tick));
                position = tick * FRAMES_PER_TICK;
            }
            1 => {
                let start = dice.roll(400);
                let end = start + 1 + dice.roll(50);
                rig.controller.set_loop(Some(TickRange {
                    start: Tick(start),
                    end: Tick(end),
                }));
                loop_range = Some((start * FRAMES_PER_TICK, end * FRAMES_PER_TICK));
            }
            2 => {
                rig.controller.set_loop(None);
                loop_range = None;
            }
            3 | 4 => {
                let id = NoteId::new(rig.project.state.allocate_id());
                let new_note = dice.note();
                let notes = &mut rig.project.midi_part(rig.clip).notes;
                let index = dice.roll(notes.len() as u64) as usize;
                let removed = *notes.keys().nth(index).unwrap();
                notes.remove(&removed);
                notes.insert(id, new_note);
                rig.sync();
            }
            5 => {
                rig.controller.stop();
                rig.controller.play();
                position = 0;
            }
            6 => {
                // Out for a while, in which it hears nothing.
                let blocks = 1 + dice.roll(3) as usize;
                rig.controller.pause();
                rig.run(blocks);
                rig.controller.play();
            }
            7 => {
                overlapping = !overlapping;
                set_overlapping(&mut rig, overlapping);
            }
            _ => {}
        }
        rig.run(1);

        let mut left = BLOCK_FRAMES;
        while left > 0 {
            let mut frames = left;
            if let Some((start, end)) = loop_range {
                if position >= end {
                    position = start;
                }
                frames = frames.min(end - position);
            }
            position += frames;
            left -= frames;
        }
        let mut expected = keys_at(&mut rig, position);
        overlaps_seen[usize::from(overlapping)] += expected.values().filter(|&&n| n > 1).count();
        // A held key has one voice however many notes hold it.
        if !overlapping {
            expected.values_mut().for_each(|count| *count = 1);
        }
        let sounding = voices(&rig.log);
        let mut held = BTreeMap::new();
        for key in sounding.values() {
            *held.entry(*key).or_insert(0) += 1;
        }
        assert_eq!(
            held, expected,
            "step {step}, frame {position}, {overlapping}"
        );
        // Keeps the log short: the sounding voices start the next one.
        let mut log = rig.log.lock().unwrap();
        log.retain(|(_, event)| {
            matches!(event, Event::NoteOn { id, .. } if sounding.contains_key(&id.get()))
        });
    }
    assert!(
        overlaps_seen.iter().all(|&seen| seen > 500),
        "{overlaps_seen:?}"
    );
}

fn audition_of(track: TrackId, pitch: u8) -> Option<AuditionNote> {
    Some(AuditionNote {
        track,
        part: Default::default(),
        pitch,
        velocity: 100,
    })
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// A project with one synth track, and a second track with no device.
fn synth_project() -> (TestProject, TrackId, TrackId) {
    let mut project = TestProject::new();
    let synth = project.add_track(OutputTarget::Parent);
    project.add_device(synth, StockDevice::Synth(SynthParams::default()));
    let plain = project.add_track(OutputTarget::Parent);
    (project, synth, plain)
}

#[test]
fn an_auditioned_note_sounds_while_stopped_and_is_silent_after_its_tail() {
    for output_rate in [SAMPLE_RATE, 44_100] {
        let (project, synth, _) = synth_project();
        let (mut controller, mut engine) = start_at(&project, output_rate, QueueSizes::default());
        controller.sync(&project.state, &project.assets).unwrap();
        assert_eq!(peak(&fill_left(&mut engine, 4)), 0.0);

        controller.audition(audition_of(synth, 60));
        assert!(peak(&fill_left(&mut engine, 40)) > 0.05, "{output_rate}");
        controller.audition(None);
        let after = fill_left(&mut engine, 2_000);

        assert_eq!(
            peak(&after[after.len() - BLOCK * 4..]),
            0.0,
            "{output_rate}"
        );
        assert_eq!(peak(&fill_left(&mut engine, 4)), 0.0);
    }
}

#[test]
fn a_paused_chord_stays_silent_during_an_audition_and_returns_on_play() {
    let (mut project, synth, plain) = synth_project();
    project.place_midi(synth, &[note(0, 3_000, 60)], &[], 0, 3_000);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    assert!(peak(&fill_left(&mut engine, 40)) > 0.05);
    controller.pause();
    fill_left(&mut engine, 1);

    // The audition goes to a track with no instrument, so anything heard is the chord.
    controller.audition(audition_of(plain, 72));
    assert_eq!(peak(&fill_left(&mut engine, 40)), 0.0);
    controller.audition(None);
    controller.play();

    assert!(peak(&fill_left(&mut engine, 40)) > 0.05);
}

#[test]
fn held_keys_sound_together_and_are_released_one_by_one() {
    let mut rig = MidiRig::new(&[], &[]);
    let keys = |pitches: &[u8]| pitches.iter().fold(0u128, |keys, &key| keys | 1 << key);

    rig.controller
        .hold_keys(rig.track, Default::default(), keys(&[60, 64]), 100);
    assert_eq!(rig.run(1), [(0, on(60)), (0, on(64))]);
    rig.controller
        .hold_keys(rig.track, Default::default(), keys(&[64, 67]), 100);
    assert_eq!(rig.run(1), [(0, off(60)), (0, on(67))]);
    rig.controller
        .hold_keys(rig.track, Default::default(), 0, 100);
    assert_eq!(rig.run(1), [(0, off(64)), (0, off(67))]);
    assert!(held_keys(&rig.log).is_empty());
}

/// Sounds on its own, as a plugin does when a key of its own window is pressed.
struct OwnKeys;

impl AudioProcessor for OwnKeys {
    fn prepare(&mut self, _config: ProcessConfig) {}

    fn reset(&mut self) {}

    fn wants_to_run(&self) -> bool {
        true
    }

    fn process(&mut self, _ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        buffers.left.fill(0.5);
        buffers.right.fill(0.5);
    }
}

#[test]
fn a_processor_that_wants_to_run_is_heard_while_stopped() {
    for output_rate in [SAMPLE_RATE, 44_100] {
        let (project, _, _) = synth_project();
        let (mut controller, mut engine) = start_at(&project, output_rate, QueueSizes::default());
        controller.set_processor_factory(|_| Box::new(OwnKeys));
        controller.sync(&project.state, &project.assets).unwrap();

        assert!(peak(&fill_left(&mut engine, 8)) > 0.05, "{output_rate}");
    }
}

#[test]
fn a_new_audition_releases_the_old_and_an_unknown_track_plays_nothing() {
    let mut rig = MidiRig::new(&[], &[]);
    rig.controller.audition(audition_of(rig.track, 60));
    assert_eq!(rig.run(2), [(0, on(60))]);
    rig.controller.audition(audition_of(rig.track, 64));
    assert_eq!(rig.run(1), [(0, off(60)), (0, on(64))]);
    rig.controller
        .audition(audition_of(TrackId::new(9_999), 67));
    assert_eq!(rig.run(1), [(0, off(64))]);
    assert!(held_keys(&rig.log).is_empty());
}

#[test]
fn an_audition_of_a_key_the_clip_holds_leaves_nothing_hung() {
    let mut rig = MidiRig::new(&[note(0, 100, 60)], &[]);
    rig.controller.play();
    rig.run(1);
    rig.controller.audition(audition_of(rig.track, 60));
    rig.run(1);
    rig.controller.audition(None);
    // A stock instrument gives each its own voice, so the preview ends on its own.
    assert_eq!(rig.run(1), [(2 * BLOCK_FRAMES, off(60))]);

    let ended = rig.run(30);

    assert_eq!(ended, [(2_500, off(60))]);
    assert!(rig.run(2).is_empty());
}

#[test]
fn a_swap_keeps_the_auditioned_note_held() {
    let mut rig = MidiRig::new(&[], &[]);
    rig.controller.audition(audition_of(rig.track, 60));
    rig.run(1);
    rig.project.add_track(OutputTarget::Parent);
    rig.sync();

    assert_eq!(rig.run(2), []);
    rig.controller.audition(None);
    assert_eq!(rig.run(1), [(0, off(60))]);
}

#[test]
fn a_muted_track_plays_no_late_audition_when_unmuted() {
    let mut rig = MidiRig::new(&[], &[]);
    rig.project.state.tracks.get_mut(&rig.track).unwrap().mute = true;
    rig.sync();
    rig.controller.audition(audition_of(rig.track, 60));
    rig.run(2);
    rig.controller.audition(None);
    rig.run(2);
    rig.project.state.tracks.get_mut(&rig.track).unwrap().mute = false;
    rig.sync();
    rig.controller.play();

    assert_eq!(rig.run(2), []);
}

#[test]
fn a_full_command_queue_still_delivers_the_release() {
    let (project, synth, _) = synth_project();
    let sizes = QueueSizes {
        commands: 1,
        ..QueueSizes::default()
    };
    let (mut controller, mut engine) = start_synced(&project, sizes);
    fill_left(&mut engine, 1);
    controller.audition(audition_of(synth, 60));
    assert!(peak(&fill_left(&mut engine, 40)) > 0.05);
    controller.set_master_gain(0.0); // fills the queue
    controller.audition(None);

    fill_left(&mut engine, 1);
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();
    let after = fill_left(&mut engine, 2_000);

    assert_eq!(peak(&after[after.len() - BLOCK * 4..]), 0.0);
}

#[test]
fn a_preview_plays_while_the_transport_is_stopped_and_stops_when_asked() {
    let project = TestProject::new();
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    let sound = Decoded {
        samples: vec![0.5; 100 * BLOCK],
        channels: 1,
        sample_rate: project.sample_rate(),
    };

    controller.preview(&sound, 0.0).unwrap();
    assert_all_close(&fill_left(&mut engine, 2), &[0.5; 2 * BLOCK], 1e-6);

    controller.stop_preview();
    let faded = fill_left(&mut engine, 4);
    assert!(faded[2 * BLOCK..].iter().all(|sample| *sample == 0.0));
    assert!(!controller.transport().playing);
}

/// Sounds for a while after it was last fed, and `reset` does not stop it, like a plugin
/// whose reverb outlives a reset.
struct Reverb {
    tail_blocks: u32,
    remaining: u32,
    /// How long each drained block takes.
    drain_cost: Duration,
}

impl Reverb {
    fn with(tail_blocks: u32, drain_cost: Duration) -> Self {
        Self {
            tail_blocks,
            remaining: 0,
            drain_cost,
        }
    }
}

impl AudioProcessor for Reverb {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn is_ringing(&self) -> bool {
        self.remaining > 0
    }
    fn drain(&mut self) {
        thread::sleep(self.drain_cost);
        self.remaining = self.remaining.saturating_sub(1);
    }
    fn process(&mut self, _ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        if buffers.left.iter().any(|sample| *sample != 0.0) {
            self.remaining = self.tail_blocks;
        } else if self.remaining > 0 {
            self.remaining -= 1;
            buffers.left.fill(0.25);
            buffers.right.fill(0.25);
        }
    }
}

/// An engine playing a short clip through a [`Reverb`], stopped in the middle of the clip and
/// moved far past it.
fn moved_past_a_ringing_reverb(
    drain_cost: Duration,
) -> (daw_audio::EngineController, daw_audio::AudioEngine) {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, gain_device());
    project.place_audio(track, constant_audio(0.5, 4_000), 0, 160);
    let (mut controller, mut engine) = start(&project, QueueSizes::default());
    controller.set_processor_factory(move |_| Box::new(Reverb::with(100, drain_cost)));
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    fill_left(&mut engine, 4);
    controller.pause();
    controller.seek_samples(48_000);
    controller.play();
    (controller, engine)
}

#[test]
fn a_jump_does_not_carry_a_tail_that_reset_left_sounding() {
    let (_controller, mut engine) = moved_past_a_ringing_reverb(Duration::ZERO);

    let output = fill_left(&mut engine, 200);

    let loudest = output.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
    assert_eq!(loudest, 0.0);
}

#[test]
fn playback_waits_while_a_long_tail_drains() {
    // 100 blocks at 1 ms each is far more than one callback has.
    let (mut controller, mut engine) = moved_past_a_ringing_reverb(Duration::from_millis(1));

    let first = fill_left(&mut engine, 1);
    assert_eq!(controller.transport().position_samples, 48_000);
    assert!(first.iter().all(|sample| *sample == 0.0));

    let rest = fill_left(&mut engine, 200);
    assert!(rest.iter().all(|sample| *sample == 0.0));
    assert!(controller.transport().position_samples > 48_000);
}

/// The frames a row takes to fade in or out, 20 ms.
const ROW_FADE: usize = 960;

/// One track with 0.25 on its main row and 0.5 on a sub-track, playing.
struct RowRig {
    project: TestProject,
    track: TrackId,
    row: SubTrackId,
    controller: EngineController,
    engine: AudioEngine,
}

impl RowRig {
    fn new() -> Self {
        let mut project = TestProject::new();
        let track = project.add_track(OutputTarget::Parent);
        let row = project.add_sub_track(track);
        project.place_audio(track, constant_audio(0.25, 48_000), 0, 2_000);
        project.place_audio(track, constant_audio(0.5, 48_000), 0, 2_000);
        project.move_last_to(row);
        let (controller, engine) = start_synced(&project, QueueSizes::default());
        Self {
            project,
            track,
            row,
            controller,
            engine,
        }
    }

    fn mute(&mut self, mute: bool) {
        self.project.row(self.row).mute = mute;
        self.sync();
    }

    fn sync(&mut self) {
        self.controller
            .sync(&self.project.state, &self.project.assets)
            .unwrap();
    }

    fn fill(&mut self, blocks: usize) -> Vec<f32> {
        let out = fill_left(&mut self.engine, blocks);
        self.controller
            .maintain(&self.project.state, &self.project.assets)
            .unwrap();
        out
    }
}

/// Fails on a step between samples that a fade of 0.5 over 20 ms cannot make.
fn assert_no_click(samples: &[f32]) {
    for (frame, pair) in samples.windows(2).enumerate() {
        let step = (pair[1] - pair[0]).abs();
        assert!(step < 0.6 / ROW_FADE as f32, "a step of {step} at {frame}");
    }
}

#[test]
fn a_row_fades_out_and_in_without_touching_the_others() {
    let mut rig = RowRig::new();
    rig.controller.play();
    let mut out = rig.fill(4);
    assert_all_close(&out, &[0.75; 4 * BLOCK], 1e-6);

    rig.mute(true);
    let muted = rig.fill(10);
    assert_all_close(&muted[ROW_FADE..], &[0.25; 10 * BLOCK - ROW_FADE], 1e-6);
    out.extend(muted);

    rig.mute(false);
    let back = rig.fill(10);
    assert_all_close(&back[ROW_FADE..], &[0.75; 10 * BLOCK - ROW_FADE], 1e-6);
    out.extend(back);
    assert_no_click(&out);
}

#[test]
fn a_row_plays_at_its_volume_and_glides_to_a_new_one() {
    let mut rig = RowRig::new();
    rig.controller.play();
    let mut out = rig.fill(4);
    // -6.0206 dB is half.
    rig.project.row(rig.row).gain_db = -6.020_6;
    rig.sync();
    let quieter = rig.fill(10);
    assert_all_close(&quieter[ROW_FADE..], &[0.5; 10 * BLOCK - ROW_FADE], 1e-5);
    out.extend(quieter);
    assert_no_click(&out);
}

#[test]
fn a_second_swap_continues_a_row_fade() {
    let mut rig = RowRig::new();
    rig.controller.play();
    let mut out = rig.fill(4);
    rig.mute(true);
    out.extend(rig.fill(2));
    rig.project.add_track(OutputTarget::Parent);
    rig.sync();
    out.extend(rig.fill(10));

    assert_no_click(&out);
    assert!(out.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6));
    assert!((out[out.len() - 1] - 0.25).abs() < 1e-6);
}

#[test]
fn removing_a_container_continues_a_row_fade() {
    let mut rig = RowRig::new();
    let target = DeviceTarget::Track(rig.track);
    rig.project.add_device(rig.track, gain_device());
    let (container, _) = rig.project.wrap(target, 0..1);
    rig.sync();
    rig.controller.play();
    let mut out = rig.fill(4);
    rig.mute(true);
    out.extend(rig.fill(2));
    rig.project.unwrap(target, container);
    rig.sync();
    out.extend(rig.fill(10));

    assert_no_click(&out);
    // The Gain device left on the track takes 3 dB off with its centred pan.
    let rest = 0.25 * std::f32::consts::FRAC_1_SQRT_2;
    assert!((out[out.len() - 1] - rest).abs() < 1e-6);
}

#[test]
fn clips_of_one_row_follow_the_same_fade() {
    let mut rig = RowRig::new();
    // Starts at frame 1500, inside the twelfth block.
    rig.project
        .place_audio(rig.track, constant_audio(0.25, 48_000), 60, 2_000);
    rig.project.move_last_to(rig.row);
    rig.sync();
    rig.controller.play();
    rig.fill(10);
    rig.mute(true);
    let out = rig.fill(10);

    let expected: Vec<f32> = (0..10 * BLOCK)
        .map(|frame| {
            let gain = 1.0 - ((frame + 1) as f32 / ROW_FADE as f32).min(1.0);
            let row = if 10 * BLOCK + frame < 1_500 {
                0.5
            } else {
                0.75
            };
            0.25 + row * gain
        })
        .collect();
    assert_all_close(&out, &expected, 1e-4);
}

#[test]
fn a_row_muted_while_paused_is_silent_from_the_first_sample() {
    let mut rig = RowRig::new();
    rig.controller.play();
    rig.fill(2);
    rig.controller.pause();
    rig.fill(2);
    rig.mute(true);
    rig.controller.play();

    assert_all_close(&rig.fill(2), &[0.25; 2 * BLOCK], 1e-6);
}

#[test]
fn muting_a_midi_row_releases_it_and_unmuting_starts_its_notes_but_no_drum_hit() {
    let mut project = TestProject::new();
    let keys = project.add_track(OutputTarget::Parent);
    project.add_device(keys, StockDevice::Synth(Default::default()));
    let drums = project.add_track(OutputTarget::Parent);
    project.add_drum_kit(drums, &[36], 100);
    let rows = [keys, drums].map(|track| project.add_sub_track(track));
    project.place_midi(keys, &[note(0, 4_000, 60)], &[cc(0, 64, 127)], 0, 4_000);
    project.move_last_to(rows[0]);
    project.place_midi(drums, &[note(0, 4_000, 36)], &[], 0, 4_000);
    project.move_last_to(rows[1]);

    let (mut controller, mut engine) = start(&project, QueueSizes::default());
    let synth_log = MidiLog::default();
    let drum_log = MidiLog::default();
    let (synth, drum) = (Arc::clone(&synth_log), Arc::clone(&drum_log));
    controller.set_processor_factory(move |device| match device {
        StockDevice::DrumKit(_) => Box::new(MidiRecorder::new(&drum)),
        _ => Box::new(MidiRecorder::new(&synth)),
    });
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    fill_left(&mut engine, 2);
    let mut run = |project: &TestProject| {
        controller.sync(&project.state, &project.assets).unwrap();
        let before = synth_log.lock().unwrap().len();
        fill_left(&mut engine, 2);
        let events = synth_log.lock().unwrap()[before..].to_vec();
        events
            .into_iter()
            .map(|(_, event)| event)
            .collect::<Vec<_>>()
    };

    for row in rows {
        project.row(row).mute = true;
    }
    let muted = run(&project);
    assert!(muted.contains(&off(60)), "{muted:?}");
    assert!(muted.contains(&control(64, 0)), "{muted:?}");

    let hits = drum_log.lock().unwrap().len();
    for row in rows {
        project.row(row).mute = false;
    }
    let unmuted = run(&project);
    assert!(unmuted.contains(&on(60)), "{unmuted:?}");
    let new_hits = drum_log.lock().unwrap()[hits..]
        .iter()
        .any(|(_, event)| matches!(event, Event::NoteOn { .. }));
    assert!(!new_hits, "a drum hit started again");
}

/// A loose track at 0.25 and a group holding one track at 0.5, both playing.
fn playing_group() -> (TestProject, GroupId, EngineController, AudioEngine) {
    let mut project = TestProject::new();
    let [loose, grouped] = [(); 2].map(|()| project.add_track(OutputTarget::Parent));
    project.place_audio(loose, constant_audio(0.25, 96_000), 0, 4_000);
    project.place_audio(grouped, constant_audio(0.5, 96_000), 0, 4_000);
    let group = project.add_group(&[grouped]);
    let (mut controller, mut engine) = start_synced(&project, QueueSizes::default());
    controller.play();
    fill_left(&mut engine, 8);
    (project, group, controller, engine)
}

#[test]
fn a_group_fader_glides_and_stays_through_an_edit_elsewhere() {
    let (mut project, group, mut controller, mut engine) = playing_group();

    controller.set_group_mixer(group, -100.0, 0.0);
    let moving = fill_left(&mut engine, 40);

    assert!(
        (moving[0] - 0.75).abs() < 0.01,
        "it starts at {}",
        moving[0]
    );
    assert!(moving.windows(2).all(|two| (two[0] - two[1]).abs() < 0.01));
    assert!((moving[moving.len() - 1] - 0.25).abs() < 1e-4);

    project.group(group).gain_db = -100.0;
    project.add_track(OutputTarget::Parent);
    controller.sync(&project.state, &project.assets).unwrap();
    let after = fill_left(&mut engine, 8);
    assert!(after.iter().all(|sample| (sample - 0.25).abs() < 1e-4));
    assert!(controller.meters().groups.contains_key(&group));
}

#[test]
fn muting_a_group_during_playback_leaves_other_tracks_alone() {
    let (mut project, group, mut controller, mut engine) = playing_group();
    assert!((controller.meters().groups[&group].left - 0.5).abs() < 1e-3);

    project.group(group).mute = true;
    controller.sync(&project.state, &project.assets).unwrap();
    let out = fill_left(&mut engine, 40);

    assert!(out.iter().all(|sample| *sample > 0.249));
    assert!((out[out.len() - 1] - 0.25).abs() < 1e-4);
}
