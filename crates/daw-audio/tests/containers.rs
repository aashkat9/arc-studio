//! How containers and their chains sound, rendered and while playing.

mod common;

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{
    MidiLog, MidiRecorder, SAMPLE_RATE, TestProject, constant_audio, note, off, on, sine_audio,
};
use daw_audio::{
    AudioEngine, EngineController, EngineError, QueueSizes, compile, compile_with, engine_pair,
    offline_config, render_all,
};
use daw_dsp::{
    AudioBuffers, AudioProcessor, Event, ProcessConfig, ProcessContext, create_processor,
};
use daw_math::gain_to_db;
use daw_model::{
    AuditionNote, ChainId, DeviceId, DeviceTarget, GainParams, NoteId, OutputTarget,
    ParametricEqParams, PartNumber, StockDevice, SynthParams, TrackId, TrackKind,
};

const BLOCK: usize = 128;
/// What [`Delay`] takes, in frames.
const DELAY: u32 = 480;

fn gain(gain_db: f32) -> StockDevice {
    StockDevice::Gain(GainParams {
        gain_db,
        ..GainParams::default()
    })
}

/// A device that the live tests and `rendered_with_delay` replace with a [`Delay`].
fn slow_device() -> StockDevice {
    StockDevice::ParametricEq(ParametricEqParams::default())
}

fn eq_boost() -> StockDevice {
    let mut params = ParametricEqParams::default();
    params.bands[0].enabled = true;
    params.bands[0].gain_db = 6.0;
    StockDevice::ParametricEq(params)
}

/// Delays the audio and reports it.
struct Delay {
    left: VecDeque<f32>,
    right: VecDeque<f32>,
}

impl Delay {
    fn new() -> Self {
        let silence = VecDeque::from(vec![0.0; DELAY as usize]);
        Self {
            left: silence.clone(),
            right: silence,
        }
    }
}

impl AudioProcessor for Delay {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn latency_samples(&self) -> u32 {
        DELAY
    }
    fn process(&mut self, _ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        for (line, samples) in [
            (&mut self.left, &mut *buffers.left),
            (&mut self.right, &mut *buffers.right),
        ] {
            for sample in samples.iter_mut() {
                line.push_back(*sample);
                *sample = line.pop_front().unwrap();
            }
        }
    }
}

fn make_processor(device: &StockDevice) -> Box<dyn AudioProcessor> {
    match device {
        StockDevice::ParametricEq(_) => Box::new(Delay::new()),
        other => create_processor(other, None),
    }
}

fn rendered(project: &TestProject) -> (Vec<f32>, Vec<f32>) {
    let config = offline_config(SAMPLE_RATE);
    let mut graph = compile(&project.state, &project.assets, config).unwrap();
    let audio = render_all(&mut graph);
    (audio.left, audio.right)
}

fn rendered_with_delay(project: &TestProject) -> Vec<f32> {
    let config = offline_config(SAMPLE_RATE);
    let mut graph = compile_with(&project.state, &project.assets, config, &make_processor).unwrap();
    render_all(&mut graph).left
}

/// A track that plays a constant 1.0, at full level on the left.
fn constant_track(project: &mut TestProject) -> TrackId {
    let track = project.add_track(OutputTarget::Master);
    project.place_audio(track, constant_audio(1.0, 96_000), 0, 4_000);
    track
}

fn play(project: &TestProject) -> (EngineController, AudioEngine) {
    play_with(project, make_processor)
}

fn play_with(
    project: &TestProject,
    factory: impl Fn(&StockDevice) -> Box<dyn AudioProcessor> + Send + 'static,
) -> (EngineController, AudioEngine) {
    let config = offline_config(SAMPLE_RATE);
    let (mut controller, engine) = engine_pair(config, SAMPLE_RATE, QueueSizes::default()).unwrap();
    controller.set_processor_factory(factory);
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    (controller, engine)
}

fn fill_left(engine: &mut AudioEngine, blocks: usize) -> Vec<f32> {
    let mut left = Vec::with_capacity(blocks * BLOCK);
    let mut block = vec![0.0; BLOCK * 2];
    for _ in 0..blocks {
        engine.fill(&mut block, 2);
        left.extend(block.as_chunks::<2>().0.iter().map(|frame| frame[0]));
    }
    left
}

#[track_caller]
fn assert_level(samples: &[f32], expected: f32) {
    for (frame, sample) in samples.iter().enumerate() {
        assert!(
            (sample - expected).abs() < 1e-4,
            "frame {frame}: got {sample}, expected {expected}"
        );
    }
}

#[test]
fn a_container_at_its_defaults_changes_no_sample() {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Master);
    let audio = project.add_track(OutputTarget::Bus(bus));
    project.state.tracks.get_mut(&audio).unwrap().pan = 0.3;
    project.place_audio(audio, sine_audio(440.0, 0.7, 20_000, SAMPLE_RATE), 0, 800);
    project.add_device(audio, eq_boost());
    project.add_device(audio, gain(-4.0));
    project.add_device(bus, eq_boost());
    project.add_device_to(DeviceTarget::Master, eq_boost());
    let keys = project.add_track(OutputTarget::Master);
    project.add_device(keys, StockDevice::Synth(SynthParams::default()));
    project.add_device(keys, gain(-2.0));
    project.add_send(audio, bus, true);
    project.place_midi(keys, &[note(0, 300, 60), note(200, 300, 67)], &[], 0, 800);
    let plain = rendered(&project);
    assert!(plain.0.iter().any(|sample| sample.abs() > 0.1));
    let on_audio = DeviceTarget::Track(audio);

    project.wrap(on_audio, 0..0);
    assert_eq!(rendered(&project), plain, "an empty chain");
    let (_, chain) = project.wrap(on_audio, 1..2);
    assert_eq!(rendered(&project), plain, "a wrapped effect");
    project.wrap(DeviceTarget::Chain(chain), 0..1);
    project.wrap(on_audio, 0..2);
    assert_eq!(rendered(&project), plain, "nested containers");
    project.wrap(DeviceTarget::Track(bus), 0..1);
    project.wrap(DeviceTarget::Master, 0..1);
    assert_eq!(rendered(&project), plain, "on a bus and the master");
    project.wrap(DeviceTarget::Track(keys), 0..1);
    assert_eq!(rendered(&project), plain, "a wrapped instrument");
}

#[test]
fn two_empty_chains_are_twice_as_loud_as_one() {
    let mut project = TestProject::new();
    let track = constant_track(&mut project);
    let (container, _) = project.wrap(DeviceTarget::Track(track), 0..0);
    project.add_chain(container);

    assert_level(&rendered(&project).0, 2.0);
}

#[test]
fn a_slow_chain_lines_up_with_the_one_beside_it() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Master);
    // One click, which would be heard twice if the chains were apart.
    let mut click = constant_audio(0.0, 2_000);
    click[1_000] = 1.0;
    project.place_audio(track, click, 0, 100);
    let (container, slow) = project.wrap(DeviceTarget::Track(track), 0..0);
    project.add_device_to(DeviceTarget::Chain(slow), slow_device());
    let dry = project.add_chain(container);
    let clicks = |samples: &[f32]| -> Vec<(usize, f32)> {
        let heard = samples.iter().copied().enumerate();
        heard.filter(|(_, sample)| *sample != 0.0).collect()
    };

    let both = clicks(&rendered_with_delay(&project));
    project.chain(slow).mute = true;
    let only_dry = clicks(&rendered_with_delay(&project));
    project.chain(slow).mute = false;
    project.chain(dry).mute = true;
    let only_slow = clicks(&rendered_with_delay(&project));

    assert_eq!(both, [(500, 2.0)]);
    assert_eq!(only_dry, [(500, 1.0)]);
    assert_eq!(only_slow, [(500, 1.0)]);
}

#[test]
fn a_bypassed_container_passes_audio_and_drops_its_latency() {
    let mut project = TestProject::new();
    let track = constant_track(&mut project);
    let (container, chain) = project.wrap(DeviceTarget::Track(track), 0..0);
    project.add_device_to(DeviceTarget::Chain(chain), slow_device());
    project.chain(chain).gain_db = gain_to_db(0.5);
    let (mut controller, mut engine) = play(&project);
    let made = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&made);
    controller.set_processor_factory(move |device| {
        counter.fetch_add(1, Ordering::Relaxed);
        make_processor(device)
    });
    assert_eq!(controller.latency_samples(), u64::from(DELAY));

    project.state.devices.get_mut(&container).unwrap().bypassed = true;
    controller.sync(&project.state, &project.assets).unwrap();
    assert_eq!(controller.latency_samples(), 0);
    fill_left(&mut engine, 8);
    assert_level(&fill_left(&mut engine, 2), 1.0);

    project.state.devices.get_mut(&container).unwrap().bypassed = false;
    controller.sync(&project.state, &project.assets).unwrap();
    assert_eq!(controller.latency_samples(), u64::from(DELAY));
    fill_left(&mut engine, 16);
    assert_level(&fill_left(&mut engine, 2), 0.5);
    assert_eq!(made.load(Ordering::Relaxed), 0, "the processor was kept");
}

#[test]
fn a_bypassed_instrument_container_is_silent() {
    let mut project = TestProject::new();
    let keys = project.add_track(OutputTarget::Master);
    project.add_device(keys, StockDevice::Synth(SynthParams::default()));
    project.place_midi(keys, &[note(0, 300, 60)], &[], 0, 400);
    let (container, _) = project.wrap(DeviceTarget::Track(keys), 0..1);
    let is_silent = |project: &TestProject| rendered(project).0.iter().all(|s| *s == 0.0);
    assert!(!is_silent(&project));

    project.state.devices.get_mut(&container).unwrap().bypassed = true;

    assert!(is_silent(&project));
}

#[test]
fn mute_and_solo_count_inside_their_container() {
    struct Chains {
        track: TrackId,
        a: ChainId,
        b: ChainId,
        c: ChainId,
        d: ChainId,
    }
    type Change = fn(&mut TestProject, &Chains);
    // Chain A (1.0) holds a container with C (1.0) and D (0.25). B (0.5) is beside A.
    let cases: [(&str, Change, f32); 9] = [
        ("nothing", |_, _| {}, 1.75),
        ("A muted", |p, c| p.chain(c.a).mute = true, 0.5),
        ("A soloed", |p, c| p.chain(c.a).solo = true, 1.25),
        (
            "A muted and soloed",
            |p, c| {
                p.chain(c.a).mute = true;
                p.chain(c.a).solo = true;
            },
            0.0,
        ),
        ("B soloed", |p, c| p.chain(c.b).solo = true, 0.5),
        ("C muted", |p, c| p.chain(c.c).mute = true, 0.75),
        ("D soloed", |p, c| p.chain(c.d).solo = true, 0.75),
        (
            "D soloed in a muted chain",
            |p, c| {
                p.chain(c.d).solo = true;
                p.chain(c.a).mute = true;
            },
            0.5,
        ),
        (
            "the track muted",
            |p, c| p.state.tracks.get_mut(&c.track).unwrap().mute = true,
            0.0,
        ),
    ];
    for (name, change, expected) in cases {
        let mut project = TestProject::new();
        let track = constant_track(&mut project);
        let (outer, a) = project.wrap(DeviceTarget::Track(track), 0..0);
        let b = project.add_chain(outer);
        let (inner, c) = project.wrap(DeviceTarget::Chain(a), 0..0);
        let d = project.add_chain(inner);
        project.chain(b).gain_db = gain_to_db(0.5);
        project.chain(d).gain_db = gain_to_db(0.25);
        change(&mut project, &Chains { track, a, b, c, d });

        let first = rendered(&project).0[0];
        assert!((first - expected).abs() < 1e-5, "{name}: {first}");
    }
}

#[test]
fn a_send_leaves_after_the_containers_and_before_the_fader() {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Master);
    let track = constant_track(&mut project);
    let (_, chain) = project.wrap(DeviceTarget::Track(track), 0..0);
    project.chain(chain).gain_db = gain_to_db(0.5);
    project.state.tracks.get_mut(&track).unwrap().gain_db = gain_to_db(0.5);
    project.add_send(track, bus, true);

    // 0.25 straight to the master, and 0.5 through the bus.
    assert_level(&rendered(&project).0, 0.75);
}

#[test]
fn wrapping_the_last_device_while_playing_does_not_jump() {
    let mut project = TestProject::new();
    // Another track is slow, so this one's output runs through a delay line.
    let slow = project.add_track(OutputTarget::Master);
    project.add_device(slow, slow_device());
    let track = constant_track(&mut project);
    project.state.tracks.get_mut(&track).unwrap().gain_db = -12.0;
    project.add_device(track, gain(-3.0));
    let target = DeviceTarget::Track(track);
    let (mut controller, mut engine) = play(&project);
    fill_left(&mut engine, 16);
    let level = fill_left(&mut engine, 1)[0];
    assert!(level > 0.05);

    let (container, chain) = project.wrap(target, 0..1);
    controller.sync(&project.state, &project.assets).unwrap();
    assert_level(&fill_left(&mut engine, 12), level);
    let (inner, _) = project.wrap(DeviceTarget::Chain(chain), 0..1);
    controller.sync(&project.state, &project.assets).unwrap();
    assert_level(&fill_left(&mut engine, 12), level);
    project.unwrap(DeviceTarget::Chain(chain), inner);
    project.unwrap(target, container);
    controller.sync(&project.state, &project.assets).unwrap();
    assert_level(&fill_left(&mut engine, 12), level);
}

#[test]
fn a_swap_keeps_the_audio_inside_the_delay_line_of_a_chain() {
    let mut project = TestProject::new();
    let track = constant_track(&mut project);
    let (container, slow) = project.wrap(DeviceTarget::Track(track), 0..0);
    project.add_device_to(DeviceTarget::Chain(slow), slow_device());
    project.add_chain(container);
    let (mut controller, mut engine) = play(&project);
    fill_left(&mut engine, 16);

    project.add_track(OutputTarget::Master);
    controller.sync(&project.state, &project.assets).unwrap();

    assert_level(&fill_left(&mut engine, 8), 2.0);
}

#[test]
fn a_chain_fader_glides_and_its_meters_follow() {
    let mut project = TestProject::new();
    let track = constant_track(&mut project);
    let (container, chain) = project.wrap(DeviceTarget::Track(track), 0..0);
    let dry = project.add_chain(container);
    let (mut controller, mut engine) = play(&project);
    fill_left(&mut engine, 4);

    controller.set_chain_mixer(chain, gain_to_db(0.5), 0.0);
    let moving = fill_left(&mut engine, 40);
    assert!((moving[0] - 2.0).abs() < 0.01, "it starts at {}", moving[0]);
    controller.meters();
    assert_level(&fill_left(&mut engine, 4), 1.5);

    let meters = controller.meters();
    let left = |level: daw_audio::Level| (level.left * 1_000.0).round() / 1_000.0;
    assert_eq!(left(meters.chains[&chain]), 0.5);
    assert_eq!(left(meters.chains[&dry]), 1.0);
    assert_eq!(left(meters.devices[&container]), 1.5);
    assert_eq!(left(meters.tracks[&track]), 1.5);
}

/// Records what each device gets. Devices are told apart by their gain in dB.
#[derive(Clone, Default)]
struct Recorders(Arc<Mutex<BTreeMap<i32, MidiLog>>>);

impl Recorders {
    fn log(&self, tag: i32) -> MidiLog {
        Arc::clone(self.0.lock().unwrap().entry(tag).or_default())
    }

    fn make(&self, device: &StockDevice) -> Box<dyn AudioProcessor> {
        let tag = match device {
            StockDevice::Gain(params) => params.gain_db,
            StockDevice::Synth(params) => params.gain_db,
            other => panic!("no tag in {other:?}"),
        };
        Box::new(MidiRecorder::new(&self.log(tag as i32)))
    }

    fn events(&self, tag: i32) -> Vec<Event> {
        let log = self.log(tag);
        let events = log.lock().unwrap();
        events.iter().map(|(_, event)| *event).collect()
    }

    /// The keys that started on a device, in order.
    fn keys(&self, tag: i32) -> Vec<u8> {
        let events = self.events(tag).into_iter();
        let started = events.filter_map(|event| match event {
            Event::NoteOn { key, .. } => Some(key),
            _ => None,
        });
        started.collect()
    }
}

fn synth(tag: i32) -> StockDevice {
    StockDevice::Synth(SynthParams {
        gain_db: tag as f32,
        ..SynthParams::default()
    })
}

fn part(number: u16) -> PartNumber {
    number.to_string().parse().unwrap()
}

/// Places a clip in which part 1 plays key 61, part 2 key 62 and part 3 key 63.
fn place_three_parts(project: &mut TestProject, track: TrackId) {
    let clip = project.place_midi(track, &[note(0, 900, 61)], &[], 0, 1_000);
    for number in [2, 3] {
        let id = NoteId::new(project.state.allocate_id());
        project.midi_clip(clip).edit_part(part(number), |part| {
            part.notes.insert(id, note(0, 900, 60 + number as u8));
        });
    }
}

/// An instrument track with a container of two synths: tag 1 plays part 1, tag 2 part 2.
fn two_instruments(project: &mut TestProject) -> (TrackId, DeviceId, [ChainId; 2]) {
    let track = project.add_track(OutputTarget::Master);
    project.add_device(track, synth(1));
    place_three_parts(project, track);
    let (container, first) = project.wrap(DeviceTarget::Track(track), 0..1);
    let second = project.add_chain(container);
    project.chain(second).part = Some(part(2));
    project.add_device_to(DeviceTarget::Chain(second), synth(2));
    (track, container, [first, second])
}

#[test]
fn every_device_gets_the_notes_of_its_place() {
    let mut project = TestProject::new();
    let (track, container, [first, second]) = two_instruments(&mut project);
    project.add_device_to(DeviceTarget::Chain(first), gain(3.0));
    project.wrap(DeviceTarget::Chain(second), 0..1);
    project.add_device_to(DeviceTarget::Chain(second), gain(4.0));
    let layer = project.add_chain(container);
    project.chain(layer).part = Some(part(1));
    project.add_device_to(DeviceTarget::Chain(layer), synth(5));
    project.add_device(track, gain(6.0));
    project.wrap(DeviceTarget::Track(track), 1..2);
    project.add_device(track, gain(7.0));

    let plain = project.add_track(OutputTarget::Master);
    project.add_device(plain, synth(8));
    project.add_device(plain, gain(9.0));
    project.wrap(DeviceTarget::Track(plain), 1..2);
    place_three_parts(&mut project, plain);
    let audio = project.add_track(OutputTarget::Master);
    project.add_device(audio, gain(10.0));
    place_three_parts(&mut project, audio);
    project.state.tracks.get_mut(&audio).unwrap().kind = TrackKind::Audio;

    let keys_with = |project: &TestProject| {
        let recorders = Recorders::default();
        let make = |device: &StockDevice| recorders.make(device);
        let config = offline_config(SAMPLE_RATE);
        let mut graph = compile_with(&project.state, &project.assets, config, &make).unwrap();
        render_all(&mut graph);
        move |tag| recorders.keys(tag)
    };

    let keys = keys_with(&project);
    let expected: [(i32, &[u8], &str); 10] = [
        (1, &[61], "an instrument in a chain"),
        (2, &[62], "an instrument in a nested container"),
        (3, &[61], "an effect in a chain"),
        (4, &[62], "an effect after a nested container"),
        (5, &[61], "a layer"),
        (6, &[61, 62], "in an effect container after the instruments"),
        (7, &[61, 62], "after the containers"),
        (8, &[61], "a plain instrument"),
        (9, &[61], "in an effect container after a plain instrument"),
        (10, &[], "on an audio track"),
    ];
    for (tag, wanted, place) in expected {
        assert_eq!(keys(tag), wanted, "{place}");
    }

    project.chain(second).mute = true;
    let keys = keys_with(&project);
    assert!(keys(2).is_empty(), "a muted chain does not run");
    assert_eq!(keys(7), [61, 62], "after a muted chain");
    project.state.devices.get_mut(&container).unwrap().bypassed = true;
    assert_eq!(keys_with(&project)(7), [61, 62], "after a bypassed one");
}

#[test]
fn a_chain_given_another_part_lets_go_of_the_old_notes() {
    let mut project = TestProject::new();
    let (_, _, [first, _]) = two_instruments(&mut project);
    let recorders = Recorders::default();
    let made = recorders.clone();
    let (mut controller, mut engine) = play_with(&project, move |device| made.make(device));
    fill_left(&mut engine, 2);

    project.chain(first).part = Some(part(2));
    controller.sync(&project.state, &project.assets).unwrap();
    fill_left(&mut engine, 2);

    assert_eq!(recorders.events(1), [on(61), off(61), on(62)]);
    assert_eq!(recorders.events(2), [on(62)]);
}

#[test]
fn a_previewed_key_reaches_only_the_instruments_of_its_part() {
    let mut project = TestProject::new();
    let (track, ..) = two_instruments(&mut project);
    let recorders = Recorders::default();
    let made = recorders.clone();
    let (mut controller, mut engine) = play_with(&project, move |device| made.make(device));
    controller.stop();

    for number in [2, 1] {
        controller.audition(Some(AuditionNote {
            track,
            part: part(number),
            pitch: 70 + number as u8,
            velocity: 100,
        }));
        fill_left(&mut engine, 2);
    }

    assert_eq!(recorders.events(1), [on(71)]);
    assert_eq!(recorders.events(2), [on(72), off(72)]);
}

#[test]
fn a_drum_hit_in_a_container_is_not_started_late_but_a_note_is() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Master);
    project.add_drum_kit(track, &[61], 48_000);
    place_three_parts(&mut project, track);
    let (container, drums) = project.wrap(DeviceTarget::Track(track), 0..1);
    let keys = project.add_chain(container);
    project.chain(keys).part = Some(part(2));
    project.add_device_to(DeviceTarget::Chain(keys), synth(0));
    let peak_from = |project: &TestProject, position| {
        let config = offline_config(SAMPLE_RATE);
        let mut graph = compile(&project.state, &project.assets, config).unwrap();
        let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
        graph.process(position, &mut left, &mut right);
        left.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()))
    };

    project.chain(drums).solo = true;
    assert!(peak_from(&project, 0) > 0.1);
    assert_eq!(peak_from(&project, 1_000), 0.0);
    project.chain(drums).solo = false;
    project.chain(keys).solo = true;
    assert!(peak_from(&project, 1_000) > 0.01);
}

#[test]
fn an_instrument_without_notes_adds_no_tail() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Master);
    project.add_device(track, synth(0));
    let clip = project.place_midi(track, &[note(0, 900, 60)], &[], 0, 1_000);
    let (container, _) = project.wrap(DeviceTarget::Track(track), 0..1);
    let length = |project: &TestProject| {
        let config = offline_config(SAMPLE_RATE);
        let graph = compile(&project.state, &project.assets, config).unwrap();
        graph.render_length_samples()
    };
    let alone = length(&project);

    let chain = project.add_chain(container);
    project.chain(chain).part = Some(part(2));
    let mut long = SynthParams::default();
    long.amp_envelope.release_s = 2.0;
    project.add_device_to(DeviceTarget::Chain(chain), StockDevice::Synth(long));
    assert_eq!(length(&project), alone);

    let id = NoteId::new(project.state.allocate_id());
    project.midi_clip(clip).edit_part(part(2), |part| {
        part.notes.insert(id, note(0, 10, 60));
    });
    assert!(length(&project) > alone + 48_000);
}

#[test]
fn a_container_inside_itself_is_an_error() {
    for bypassed in [false, true] {
        let mut project = TestProject::new();
        let track = constant_track(&mut project);
        let (container, chain) = project.wrap(DeviceTarget::Track(track), 0..0);
        project.chain(chain).devices.push(container);
        project.state.devices.get_mut(&container).unwrap().bypassed = bypassed;

        let config = offline_config(SAMPLE_RATE);
        let result = compile(&project.state, &project.assets, config);

        assert!(matches!(result, Err(EngineError::InvalidProject(_))));
    }
}
