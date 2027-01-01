mod common;

use common::{
    FRAMES_PER_TICK, MidiLog, MidiRecorder, SAMPLE_RATE, TestProject, cc, constant_audio, control,
    note, off, on,
};
use daw_audio::{
    EngineError, Graph, RenderedAudio, compile, compile_with, offline_config, render, render_all,
};
use daw_dsp::{AudioBuffers, AudioProcessor, Event, ProcessConfig, ProcessContext};
use daw_math::gain_to_db;
use daw_model::{
    DeviceId, DeviceTarget, GainParams, GroupId, MidiNote, OutputTarget, ParametricEqParams,
    StockDevice, SubTrackId, SynthParams, Tick, TrackId,
};
use std::collections::{BTreeSet, VecDeque};

const TOLERANCE: f32 = 1e-5;

fn graph_of(project: &TestProject) -> Graph {
    compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap()
}

fn assert_close(actual: f32, expected: f32, frame: usize) {
    assert!(
        (actual - expected).abs() < TOLERANCE,
        "frame {frame}: got {actual}, expected {expected}"
    );
}

/// The index of the first and the count of the frames whose left channel is not silent.
fn audible_span(audio: &RenderedAudio) -> (usize, usize) {
    let audible: Vec<usize> = audio
        .left
        .iter()
        .enumerate()
        .filter(|(_, sample)| sample.abs() > TOLERANCE)
        .map(|(frame, _)| frame)
        .collect();
    (audible.first().copied().unwrap_or(0), audible.len())
}

#[test]
fn an_empty_project_renders_no_frames() {
    let project = TestProject::new();
    let mut graph = graph_of(&project);

    let audio = render_all(&mut graph);

    assert_eq!(graph.length_samples(), 0);
    assert_eq!(audio.frames(), 0);
}

#[test]
fn a_placement_shorter_than_its_clip_cuts_the_audio() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 1000), 0, 20);
    let mut graph = graph_of(&project);

    let audio = render_all(&mut graph);

    assert_eq!(audio.frames(), 20 * FRAMES_PER_TICK as usize);
    assert!(
        audio
            .left
            .iter()
            .all(|sample| (sample - 1.0).abs() < TOLERANCE)
    );
}

#[test]
fn a_placement_longer_than_its_clip_ends_in_silence() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 400), 0, 20);
    let mut graph = graph_of(&project);

    let audio = render(&mut graph, 0, 600);

    assert_eq!(graph.length_samples(), 400);
    assert_eq!(audible_span(&audio), (0, 400));
    assert_close(audio.left[599], 0.0, 599);
}

#[test]
fn a_tempo_change_moves_the_start_but_not_the_audio_length() {
    let placement_start_tick = 960;
    let render_frames = |bpm: f64| {
        let mut project = TestProject::new();
        project.state.tempo_map.set(Tick(0), bpm).unwrap();
        let track = project.add_track(OutputTarget::Parent);
        project.place_audio(track, constant_audio(1.0, 300), placement_start_tick, 1000);
        let mut graph = graph_of(&project);
        let end = graph.length_samples();
        audible_span(&render(&mut graph, 0, end))
    };

    let (slow_start, slow_length) = render_frames(120.0);
    let (fast_start, fast_length) = render_frames(240.0);

    assert_eq!(slow_start, 24_000);
    assert_eq!(fast_start, 12_000);
    assert_eq!(slow_length, 300);
    assert_eq!(fast_length, 300);
}

struct MuteSoloRig {
    project: TestProject,
    track_a: TrackId,
    track_b: TrackId,
    bus: TrackId,
}

/// Track A (level 1.0) feeds a bus that feeds the master. Track B (level 0.25) feeds the
/// master directly.
fn mute_solo_rig() -> MuteSoloRig {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let track_a = project.add_track(OutputTarget::Bus(bus));
    let track_b = project.add_track(OutputTarget::Parent);
    project.place_audio(track_a, constant_audio(1.0, 100), 0, 4);
    project.place_audio(track_b, constant_audio(0.25, 100), 0, 4);
    MuteSoloRig {
        project,
        track_a,
        track_b,
        bus,
    }
}

fn first_sample(project: &TestProject) -> f32 {
    render_all(&mut graph_of(project)).left[0]
}

#[test]
fn everything_plays_without_mute_or_solo() {
    let rig = mute_solo_rig();

    assert_close(first_sample(&rig.project), 1.25, 0);
}

#[test]
fn a_muted_track_is_silent() {
    let mut rig = mute_solo_rig();
    rig.project.state.tracks.get_mut(&rig.track_a).unwrap().mute = true;

    assert_close(first_sample(&rig.project), 0.25, 0);
}

#[test]
fn a_muted_bus_silences_what_it_carries() {
    let mut rig = mute_solo_rig();
    rig.project.state.tracks.get_mut(&rig.bus).unwrap().mute = true;

    assert_close(first_sample(&rig.project), 0.25, 0);
}

#[test]
fn solo_plays_the_soloed_track_and_the_bus_it_feeds() {
    let mut rig = mute_solo_rig();
    rig.project.state.tracks.get_mut(&rig.track_a).unwrap().solo = true;

    assert_close(first_sample(&rig.project), 1.0, 0);
}

#[test]
fn solo_on_a_track_that_feeds_the_master_silences_the_others() {
    let mut rig = mute_solo_rig();
    rig.project.state.tracks.get_mut(&rig.track_b).unwrap().solo = true;

    assert_close(first_sample(&rig.project), 0.25, 0);
}

#[test]
fn mute_wins_over_solo() {
    let mut rig = mute_solo_rig();
    let track = rig.project.state.tracks.get_mut(&rig.track_a).unwrap();
    track.solo = true;
    track.mute = true;

    assert_close(first_sample(&rig.project), 0.0, 0);
}

/// Track 1.0 with its fader at -6 dB sends to a bus. Returns the first output sample.
fn send_level(pre_fader: bool) -> f32 {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 100), 0, 4);
    project.state.tracks.get_mut(&track).unwrap().gain_db = gain_to_db(0.5);
    project.add_send(track, bus, pre_fader);
    first_sample(&project)
}

#[test]
fn a_pre_fader_send_ignores_the_fader() {
    // 0.5 straight to the master, and the full 1.0 through the bus.
    assert_close(send_level(true), 1.5, 0);
}

#[test]
fn a_post_fader_send_follows_the_fader() {
    assert_close(send_level(false), 1.0, 0);
}

/// A processor that reports and applies a fixed delay.
struct DelayProcessor {
    pending_left: VecDeque<f32>,
    pending_right: VecDeque<f32>,
    delay: u32,
}

impl DelayProcessor {
    fn new(delay: u32) -> Self {
        Self {
            pending_left: VecDeque::new(),
            pending_right: VecDeque::new(),
            delay,
        }
    }
}

impl AudioProcessor for DelayProcessor {
    fn prepare(&mut self, _config: ProcessConfig) {
        self.reset();
    }

    fn reset(&mut self) {
        self.pending_left = VecDeque::from(vec![0.0; self.delay as usize]);
        self.pending_right = VecDeque::from(vec![0.0; self.delay as usize]);
    }

    fn latency_samples(&self) -> u32 {
        self.delay
    }

    fn process(&mut self, _ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        for sample in buffers.left.iter_mut() {
            self.pending_left.push_back(*sample);
            *sample = self.pending_left.pop_front().unwrap_or(0.0);
        }
        for sample in buffers.right.iter_mut() {
            self.pending_right.push_back(*sample);
            *sample = self.pending_right.pop_front().unwrap_or(0.0);
        }
    }
}

#[test]
fn delay_compensation_lines_up_paths_with_different_latencies() {
    const LATENCY: u32 = 700;
    let mut project = TestProject::new();
    let delayed_track = project.add_track(OutputTarget::Parent);
    let plain_track = project.add_track(OutputTarget::Parent);
    // Gain devices get the delaying processor; EQs pass audio through untouched.
    project.add_device(delayed_track, StockDevice::Gain(GainParams::default()));
    project.add_device(
        plain_track,
        StockDevice::ParametricEq(daw_model::ParametricEqParams::default()),
    );
    let mut impulse = vec![0.0; 20];
    impulse[0] = 1.0;
    impulse[1] = 1.0;
    project.place_audio(delayed_track, impulse.clone(), 0, 4);
    project.place_audio(plain_track, impulse, 0, 4);

    let factory = |device: &StockDevice| -> Box<dyn AudioProcessor> {
        match device {
            StockDevice::Gain(_) => Box::new(DelayProcessor::new(LATENCY)),
            _ => Box::new(DelayProcessor::new(0)),
        }
    };
    let mut graph = compile_with(
        &project.state,
        &project.assets,
        offline_config(SAMPLE_RATE),
        &factory,
    )
    .unwrap();
    let audio = render_all(&mut graph);

    assert_eq!(graph.latency_samples(), u64::from(LATENCY));
    assert_close(audio.left[0], 2.0, 0);
    assert_close(audio.left[1], 0.0, 1);
}

#[test]
fn a_routing_cycle_is_an_error() {
    let mut project = TestProject::new();
    let first = project.add_track(OutputTarget::Parent);
    let second = project.add_track(OutputTarget::Bus(first));
    project.state.tracks.get_mut(&first).unwrap().output = OutputTarget::Bus(second);

    let result = compile(&project.state, &project.assets, offline_config(SAMPLE_RATE));

    assert!(matches!(result, Err(EngineError::RoutingCycle)));
}

#[test]
fn a_clip_whose_asset_was_not_loaded_is_an_error() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 10), 0, 4);
    project.assets = daw_audio::AssetCache::default();

    let result = compile(&project.state, &project.assets, offline_config(SAMPLE_RATE));

    assert!(matches!(result, Err(EngineError::MissingAsset(_))));
}

#[test]
fn a_device_gain_change_reaches_the_audio() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = project.add_device(track, StockDevice::Gain(GainParams::default()));
    project.place_audio(track, constant_audio(1.0, 4800), 0, 192);
    let mut graph = graph_of(&project);

    graph
        .set_param(
            device,
            daw_model::ParamId::Gain(daw_model::GainParam::Mute),
            1.0,
        )
        .unwrap();
    let audio = render(&mut graph, 0, 4800);

    assert_close(audio.left[4799], 0.0, 4799);
    assert!(matches!(
        graph.set_param(
            daw_model::DeviceId::new(999),
            daw_model::ParamId::Gain(daw_model::GainParam::Mute),
            1.0
        ),
        Err(EngineError::UnknownDevice(_))
    ));
}

#[test]
fn a_fader_move_glides_instead_of_jumping() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 4_800), 0, 192);
    let mut graph = graph_of(&project);
    let mut left = vec![0.0; 2_000];
    let mut right = vec![0.0; 2_000];

    graph.set_track_mixer(track, gain_to_db(0.5), -1.0).unwrap();
    graph.process(0, &mut left, &mut right);

    assert!(left[0] > 0.99, "starts at the old level: {}", left[0]);
    assert!(left[480] < 0.8 && left[480] > 0.7, "halfway: {}", left[480]);
    assert_close(left[1_999], 0.5, 1_999);
    let biggest_step = left
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(biggest_step < 0.001, "{biggest_step}");
}

#[test]
fn the_master_fader_glides_and_bad_mixer_values_are_refused() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 4_800), 0, 192);
    let mut graph = graph_of(&project);
    let mut left = vec![0.0; 2_000];
    let mut right = vec![0.0; 2_000];

    graph.set_master_gain(gain_to_db(0.25)).unwrap();
    graph.process(0, &mut left, &mut right);

    assert_close(left[1_999], 0.25, 1_999);
    assert!(matches!(
        graph.set_master_gain(f32::NAN),
        Err(EngineError::NotFinite)
    ));
    assert!(matches!(
        graph.set_track_mixer(track, 0.0, f32::INFINITY),
        Err(EngineError::NotFinite)
    ));
    assert!(matches!(
        graph.set_track_mixer(TrackId::new(999), 0.0, 0.0),
        Err(EngineError::UnknownTrack(_))
    ));
}

#[test]
fn a_long_clip_that_started_earlier_still_plays_past_later_short_clips() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(0.5, 20_000), 0, 1_000);
    for index in 0..20 {
        project.place_audio(track, constant_audio(0.25, 10), 40 + index * 2, 1);
    }
    let mut graph = graph_of(&project);

    let audio = render(&mut graph, 0, 20_000);

    assert_close(audio.left[19_999], 0.5, 19_999);
    assert_close(audio.left[1_000], 0.75, 1_000);
}

#[test]
fn devices_see_project_time_not_graph_time() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TickRecorder {
        latency: u32,
        last_tick: Arc<AtomicU64>,
    }
    impl AudioProcessor for TickRecorder {
        fn prepare(&mut self, _config: ProcessConfig) {}
        fn reset(&mut self) {}
        fn latency_samples(&self) -> u32 {
            self.latency
        }
        fn process(&mut self, ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
            self.last_tick
                .store(ctx.transport.tick_pos.0, Ordering::Relaxed);
        }
    }

    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, StockDevice::Gain(GainParams::default()));
    let last_tick = Arc::new(AtomicU64::new(u64::MAX));
    let recorder_tick = Arc::clone(&last_tick);
    let factory = move |_: &StockDevice| -> Box<dyn AudioProcessor> {
        Box::new(TickRecorder {
            latency: 2_400,
            last_tick: Arc::clone(&recorder_tick),
        })
    };
    let mut graph = compile_with(
        &project.state,
        &project.assets,
        offline_config(SAMPLE_RATE),
        &factory,
    )
    .unwrap();

    graph.process(4_800, &mut [0.0; 512], &mut [0.0; 512]);

    // 4 800 graph frames minus 2 400 frames of latency is 2 400 project frames: 96 ticks.
    assert_eq!(last_tick.load(Ordering::Relaxed), 96);
}

#[test]
fn a_project_that_names_a_missing_clip_or_asset_does_not_compile() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(0.5, 100), 0, 4);
    let config = daw_audio::offline_config(SAMPLE_RATE);

    let no_audio = compile(&project.state, &daw_audio::AssetCache::default(), config);
    assert!(no_audio.is_err());

    project.state.clips = Default::default();
    let no_clip = compile(&project.state, &project.assets, config);
    assert!(no_clip.is_err());
}

#[test]
fn a_mixdown_that_cannot_be_written_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let project = TestProject::new();
    let mut graph = compile(
        &project.state,
        &project.assets,
        daw_audio::offline_config(SAMPLE_RATE),
    )
    .unwrap();
    let audio = daw_audio::render(&mut graph, 0, 16);
    // A folder cannot be replaced by a file.
    let taken = dir.path().join("out.wav");
    std::fs::create_dir(&taken).unwrap();

    assert!(daw_audio::write_wav(&taken, &audio).is_err());
    assert!(daw_audio::write_wav(&dir.path().join("no/such/out.wav"), &audio).is_err());

    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_project_with_dangling_routing_or_devices_does_not_compile() {
    let config = daw_audio::offline_config(SAMPLE_RATE);
    let nowhere = daw_model::TrackId::new(999);

    let mut to_nowhere = TestProject::new();
    to_nowhere.add_track(OutputTarget::Bus(nowhere));
    assert!(compile(&to_nowhere.state, &to_nowhere.assets, config).is_err());

    let mut sends_nowhere = TestProject::new();
    let track = sends_nowhere.add_track(OutputTarget::Parent);
    sends_nowhere.add_send(track, nowhere, false);
    assert!(compile(&sends_nowhere.state, &sends_nowhere.assets, config).is_err());

    let mut lost_device = TestProject::new();
    let track = lost_device.add_track(OutputTarget::Parent);
    let chain = &mut lost_device
        .state
        .tracks
        .get_mut(&track)
        .unwrap()
        .device_chain;
    chain.push(daw_model::DeviceId::new(999));
    assert!(compile(&lost_device.state, &lost_device.assets, config).is_err());
}

/// A graph in which every EQ is a recorder with a latency of 100 frames, and every gain is one
/// without.
fn recording_graph(project: &TestProject, log: &MidiLog, receives_midi: bool) -> Graph {
    let config = offline_config(SAMPLE_RATE);
    compile_with(&project.state, &project.assets, config, &|device| {
        let latency = match device {
            StockDevice::ParametricEq(_) => 100,
            _ => 0,
        };
        Box::new(MidiRecorder {
            latency,
            receives_midi,
            ..MidiRecorder::new(log)
        })
    })
    .unwrap()
}

fn gain() -> StockDevice {
    StockDevice::Gain(GainParams::default())
}

fn eq() -> StockDevice {
    StockDevice::ParametricEq(ParametricEqParams::default())
}

fn midi_project(devices: &[StockDevice]) -> TestProject {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    for device in devices {
        project.add_device(track, device.clone());
    }
    let notes = [note(3, 4, 60), note(7, 2, 60), note(5, 5, 64)];
    project.place_midi(track, &notes, &[cc(7, 1, 9)], 10, 20);
    project
}

/// What `midi_project` plays, with every event `delay` frames late.
fn midi_project_events(delay: u64) -> Vec<(u64, daw_dsp::Event)> {
    [
        (13, on(60)),
        (15, on(64)),
        (17, control(1, 9)),
        (17, off(60)),
        (17, on(60)),
        (19, off(60)),
        (20, off(64)),
    ]
    .map(|(tick, event)| (tick * FRAMES_PER_TICK + delay, event))
    .to_vec()
}

#[test]
fn midi_events_reach_the_device_at_their_exact_frame_whatever_the_block_size() {
    let project = midi_project(&[gain()]);
    for block in [1, 64, 512] {
        let log = MidiLog::default();
        let mut graph = recording_graph(&project, &log, true);
        let mut left = vec![0.0; block];
        let mut right = vec![0.0; block];
        for position in (0..1_024).step_by(block) {
            graph.process(position as u64, &mut left, &mut right);
        }
        assert_eq!(
            *log.lock().unwrap(),
            midi_project_events(0),
            "block {block}"
        );
    }
}

#[test]
fn a_device_after_one_with_latency_gets_midi_that_much_later() {
    let project = midi_project(&[eq(), gain()]);
    let log = MidiLog::default();
    let mut graph = recording_graph(&project, &log, true);

    render(&mut graph, 0, 1_024);

    let mut expected = midi_project_events(0);
    expected.extend(midi_project_events(100));
    let sort_key = |entry: &(u64, daw_dsp::Event)| (entry.0, format!("{:?}", entry.1));
    expected.sort_by_key(sort_key);
    let mut events = log.lock().unwrap().clone();
    events.sort_by_key(sort_key);
    assert_eq!(events, expected);
}

#[test]
fn a_device_that_does_not_ask_for_midi_gets_none() {
    let project = midi_project(&[gain()]);
    let log = MidiLog::default();
    let mut graph = recording_graph(&project, &log, false);

    render_all(&mut graph);

    assert_eq!(*log.lock().unwrap(), []);
}

#[test]
fn a_project_with_only_midi_lasts_until_its_last_clip_ends() {
    let project = midi_project(&[]);
    let graph = graph_of(&project);
    assert_eq!(graph.length_samples(), 30 * FRAMES_PER_TICK);
}

#[test]
fn an_offline_render_counts_the_midi_it_had_no_room_for() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, gain());
    let notes: Vec<_> = (0..16_u8)
        .flat_map(|channel| {
            (0..128).map(move |key| MidiNote {
                channel,
                ..note(0, 10, key)
            })
        })
        .collect();
    project.place_midi(track, &notes, &[], 0, 10);
    let log = MidiLog::default();
    let mut graph = recording_graph(&project, &log, true);

    render_all(&mut graph);

    let started = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, event)| matches!(event, daw_dsp::Event::NoteOn { .. }))
        .count() as u64;
    assert!(started > 0);
    assert_eq!(
        graph.take_dropped_midi_events(),
        notes.len() as u64 - started
    );
}

/// One beat of a note on a synth track. At 120 BPM it is 24,000 frames.
fn synth_project(notes: &[daw_model::MidiNote]) -> (TestProject, TrackId, DeviceId) {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let synth = project.add_device(track, StockDevice::Synth(SynthParams::default()));
    project.place_midi(track, notes, &[], 0, 960);
    (project, track, synth)
}

/// The default release of 0.2 s, and the frame of margin the synth adds.
const SYNTH_TAIL_FRAMES: usize = 9_601;

#[test]
fn a_render_runs_on_for_the_synth_release() {
    let (project, ..) = synth_project(&[note(0, 960, 60)]);

    let audio = render_all(&mut graph_of(&project));

    assert_eq!(audio.frames(), 24_000 + SYNTH_TAIL_FRAMES);
    assert!(audio.left[24_100].abs() + audio.left[24_150].abs() > 0.0);
    assert_eq!(audio.left[audio.frames() - 1], 0.0);
}

#[test]
fn a_synth_that_does_not_play_adds_no_tail() {
    let (mut bypassed, _, synth) = synth_project(&[note(0, 960, 60)]);
    bypassed.state.devices.get_mut(&synth).unwrap().bypassed = true;
    let (mut muted, track, _) = synth_project(&[note(0, 960, 60)]);
    muted.state.tracks.get_mut(&track).unwrap().mute = true;
    let (silent, ..) = synth_project(&[]);

    for project in [bypassed, muted, silent] {
        let audio = render_all(&mut graph_of(&project));

        assert_eq!(audio.frames(), 24_000);
    }
}

/// (mute, solo) of each of two sub-tracks.
type RowSettings = [(bool, bool); 2];

/// Row settings, and which of the main row and the two sub-tracks are heard.
const ROW_CASES: [(RowSettings, [bool; 3]); 6] = [
    ([(false, false), (false, false)], [true, true, true]),
    ([(true, false), (false, false)], [true, false, true]),
    ([(false, true), (false, false)], [false, true, false]),
    ([(true, true), (false, false)], [false, false, false]),
    ([(false, true), (false, true)], [false, true, true]),
    ([(true, false), (true, false)], [true, false, false]),
];

fn set_rows(project: &mut TestProject, rows: [SubTrackId; 2], settings: RowSettings) {
    for (row, (mute, solo)) in rows.into_iter().zip(settings) {
        (project.row(row).mute, project.row(row).solo) = (mute, solo);
    }
}

#[test]
fn mute_and_solo_say_which_audio_rows_are_heard() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let rows = [(); 2].map(|()| project.add_sub_track(track));
    let levels = [0.125, 0.25, 0.5];
    for (index, level) in levels.into_iter().enumerate() {
        project.place_audio(track, constant_audio(level, 4_800), 0, 2_000);
        if index > 0 {
            project.move_last_to(rows[index - 1]);
        }
    }

    for (settings, heard) in ROW_CASES {
        set_rows(&mut project, rows, settings);
        let mut graph =
            compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap();
        assert_eq!(graph.length_samples(), 4_800, "{settings:?}");
        let out = render(&mut graph, 0, 4_800).left;
        let expected: f32 = levels
            .into_iter()
            .zip(heard)
            .filter_map(|(level, heard)| heard.then_some(level))
            .sum();
        for sample in out {
            assert!((sample - expected).abs() < 1e-6, "{settings:?}: {sample}");
        }
    }
}

#[test]
fn mute_and_solo_say_which_midi_rows_are_heard() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, StockDevice::Synth(Default::default()));
    let rows = [(); 2].map(|()| project.add_sub_track(track));
    let keys = [60, 61, 62];
    for (index, key) in keys.into_iter().enumerate() {
        project.place_midi(track, &[note(0, 100, key)], &[], 0, 200);
        if index > 0 {
            project.move_last_to(rows[index - 1]);
        }
    }

    for (settings, heard) in ROW_CASES {
        set_rows(&mut project, rows, settings);
        let log = MidiLog::default();
        let mut graph = compile_with(
            &project.state,
            &project.assets,
            offline_config(SAMPLE_RATE),
            &|_| Box::new(MidiRecorder::new(&log)),
        )
        .unwrap();
        assert_eq!(
            graph.length_samples(),
            200 * FRAMES_PER_TICK,
            "{settings:?}"
        );
        render(&mut graph, 0, 200 * FRAMES_PER_TICK);
        let expected: BTreeSet<u8> = keys
            .into_iter()
            .zip(heard)
            .filter_map(|(key, heard)| heard.then_some(key))
            .collect();
        let started: BTreeSet<u8> = log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(_, event)| match event {
                Event::NoteOn { key, .. } => Some(*key),
                _ => None,
            })
            .collect();
        assert_eq!(started, expected, "{settings:?}");
    }
}

/// A group of A (1.0) and B (0.1) with its fader at -6 dB, a loose track C (0.01), a reverb
/// bus that B sends to, and a plain bus outside the group.
struct GroupRig {
    project: TestProject,
    group: GroupId,
    a: TrackId,
    c: TrackId,
    outside: TrackId,
}

fn group_rig() -> GroupRig {
    let mut project = TestProject::new();
    let [a, b, c, reverb, outside] = [(); 5].map(|()| project.add_track(OutputTarget::Parent));
    for (track, level) in [(a, 1.0), (b, 0.1), (c, 0.01)] {
        project.place_audio(track, constant_audio(level, 100), 0, 4);
    }
    project.add_send(b, reverb, false);
    let group = project.add_group(&[a, b]);
    project.group(group).gain_db = gain_to_db(0.5);
    GroupRig {
        project,
        group,
        a,
        c,
        outside,
    }
}

#[test]
fn mute_and_solo_work_through_groups() {
    /// What is muted or soloed, and whether A outputs to the bus outside the group.
    #[derive(Debug, Default)]
    struct Set {
        group_mute: bool,
        group_solo: bool,
        a_solo: bool,
        c_solo: bool,
        a_outside: bool,
    }
    let set = Set::default;
    let (yes, no) = (true, false);
    let case = |group_mute, group_solo, a_solo, c_solo, a_outside| Set {
        group_mute,
        group_solo,
        a_solo,
        c_solo,
        a_outside,
    };
    let cases: [(Set, f32); 10] = [
        (set(), 0.5 + 0.05 + 0.1 + 0.01),
        (case(no, yes, no, no, no), 0.5 + 0.05 + 0.1),
        (case(no, no, yes, no, no), 0.5),
        (case(no, yes, yes, no, no), 0.5),
        (case(no, yes, no, yes, no), 0.5 + 0.05 + 0.1 + 0.01),
        (case(yes, no, no, no, no), 0.01 + 0.1),
        (case(yes, no, no, no, yes), 1.0 + 0.1 + 0.01),
        (case(yes, no, yes, no, no), 0.0),
        (case(yes, yes, no, no, no), 0.1),
        (case(no, yes, no, no, yes), 1.0 + 0.05 + 0.1),
    ];
    for (set, expected) in cases {
        let mut rig = group_rig();
        let group = rig.project.group(rig.group);
        (group.mute, group.solo) = (set.group_mute, set.group_solo);
        let tracks = &mut rig.project.state.tracks;
        tracks.get_mut(&rig.c).unwrap().solo = set.c_solo;
        let a = tracks.get_mut(&rig.a).unwrap();
        a.solo = set.a_solo;
        if set.a_outside {
            a.output = OutputTarget::Bus(rig.outside);
        }

        let heard = first_sample(&rig.project);

        assert!(
            (heard - expected).abs() < TOLERANCE,
            "{set:?}: heard {heard}, expected {expected}"
        );
    }
}

#[test]
fn a_default_group_changes_nothing_and_its_fader_and_pan_apply_once() {
    let mut project = TestProject::new();
    let tracks = [0.3, 0.2].map(|level| {
        let track = project.add_track(OutputTarget::Parent);
        project.state.tracks.get_mut(&track).unwrap().pan = 0.25;
        project.place_audio(track, constant_audio(level, 100), 0, 4);
        track
    });
    let plain = render_all(&mut graph_of(&project));

    let group = project.add_group(&tracks);
    let grouped = render_all(&mut graph_of(&project));

    for (frame, (got, want)) in grouped.left.iter().zip(&plain.left).enumerate() {
        assert!((got - want).abs() < 1e-6, "frame {frame}");
    }
    for (frame, (got, want)) in grouped.right.iter().zip(&plain.right).enumerate() {
        assert!((got - want).abs() < 1e-6, "frame {frame}");
    }

    let found = project.group(group);
    (found.gain_db, found.pan) = (gain_to_db(0.5), -1.0);
    let turned = render_all(&mut graph_of(&project));
    // Hard left doubles nothing and takes the right channel away.
    let (left, _) = daw_math::chain_pan_gains(-1.0);
    assert_close(turned.left[0], plain.left[0] * 0.5 * left, 0);
    assert_close(turned.right[0], 0.0, 0);
}

#[test]
fn latency_on_a_group_keeps_a_loose_track_aligned() {
    const LATENCY: u32 = 700;
    let mut project = TestProject::new();
    let [grouped, loose] = [(); 2].map(|()| project.add_track(OutputTarget::Parent));
    let mut impulse = vec![0.0; 20];
    impulse[0] = 1.0;
    impulse[1] = 1.0;
    project.place_audio(grouped, impulse.clone(), 0, 4);
    project.place_audio(loose, impulse, 0, 4);
    let group = project.add_group(&[grouped]);
    project.add_device_to(
        DeviceTarget::Group(group),
        StockDevice::Gain(GainParams::default()),
    );

    let mut graph = compile_with(
        &project.state,
        &project.assets,
        offline_config(SAMPLE_RATE),
        &|_| Box::new(DelayProcessor::new(LATENCY)),
    )
    .unwrap();
    let audio = render_all(&mut graph);

    assert_eq!(graph.latency_samples(), u64::from(LATENCY));
    assert_close(audio.left[0], 2.0, 0);
    assert_close(audio.left[1], 0.0, 1);
}

#[test]
fn a_group_send_is_taken_before_or_after_the_fader() {
    for (pre_fader, expected) in [(true, 1.5), (false, 1.0)] {
        let mut project = TestProject::new();
        let [track, bus] = [(); 2].map(|()| project.add_track(OutputTarget::Parent));
        project.place_audio(track, constant_audio(1.0, 100), 0, 4);
        let group = project.add_group(&[track]);
        project.group(group).gain_db = gain_to_db(0.5);
        project.state.routing.sends.push(daw_model::SendEdge {
            from: daw_model::MixerChannel::Group(group),
            to_bus: bus,
            gain_db: 0.0,
            pre_fader,
        });

        assert_close(first_sample(&project), expected, 0);
    }
}

#[test]
fn a_container_works_on_a_group() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.place_audio(track, constant_audio(1.0, 100), 0, 4);
    let group = project.add_group(&[track]);
    let target = DeviceTarget::Group(group);
    let gain = GainParams {
        gain_db: gain_to_db(0.5),
        pan: -1.0,
        ..GainParams::default()
    };
    project.add_device_to(target, StockDevice::Gain(gain));
    let straight = first_sample(&project);

    project.wrap(target, 0..1);

    assert_close(first_sample(&project), straight, 0);
    assert!(straight < 0.9, "the effect is heard: {straight}");
}
