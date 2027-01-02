//! Side signals: when they arrive, what still runs for them, and what mute and solo do.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{SAMPLE_RATE, SideProbe, TestProject};
use daw_audio::{compile_with_nodes, offline_config};
use daw_dsp::AudioProcessor;
use daw_model::{
    DeviceCategory, DeviceId, DeviceKind, DeviceTarget, GainParams, OutputTarget, SidechainSource,
    StockDevice, TrackId, TrackKind,
};

/// Where the click is in its audio.
const CLICK: usize = 100;
const FRAMES: usize = 4096;

/// Processors for the plugins of a project, by device.
type Nodes = HashMap<DeviceId, Box<dyn AudioProcessor>>;

/// One node for each `(device, latency)`.
fn probes(devices: &[(DeviceId, u32)]) -> Nodes {
    devices
        .iter()
        .map(|&(id, latency)| {
            let probe: Box<dyn AudioProcessor> = Box::new(SideProbe::new(latency));
            (id, probe)
        })
        .collect()
}

fn play(project: &TestProject, nodes: Nodes) -> (Vec<f32>, Vec<f32>) {
    let config = offline_config(SAMPLE_RATE);
    let mut graph = compile_with_nodes(&project.state, &project.assets, config, nodes).unwrap();
    let (mut left, mut right) = (vec![0.0; FRAMES], vec![0.0; FRAMES]);
    graph.process(0, &mut left, &mut right);
    (left, right)
}

/// The frames on which `samples` makes a sound.
fn sounds(samples: &[f32]) -> Vec<usize> {
    (0..samples.len())
        .filter(|&frame| samples[frame].abs() > 1e-6)
        .collect()
}

/// A track that plays one click at a time that every such track shares.
fn click_track(project: &mut TestProject, output: OutputTarget) -> TrackId {
    let track = project.add_track(output);
    let mut audio = vec![0.0; (CLICK + 1) * 2];
    audio[CLICK * 2] = 1.0;
    audio[CLICK * 2 + 1] = 1.0;
    project.place_audio(track, audio, 0, 100);
    track
}

/// Centres a track, so that both outputs of a probe on it are heard.
fn centre(project: &mut TestProject, track: TrackId) {
    project.state.tracks.get_mut(&track).unwrap().pan = 0.0;
}

fn mute(project: &mut TestProject, track: TrackId) {
    project.state.tracks.get_mut(&track).unwrap().mute = true;
}

/// A muted ghost kick, a bass that plays, and a plugin on the bass that the kick triggers. Only
/// the bass and the plugin are heard.
struct Duck {
    project: TestProject,
    kick: TrackId,
    bass: TrackId,
    receiver: DeviceId,
}

impl Duck {
    fn new() -> Self {
        let mut project = TestProject::new();
        let kick = click_track(&mut project, OutputTarget::Parent);
        let bass = click_track(&mut project, OutputTarget::Parent);
        mute(&mut project, kick);
        centre(&mut project, bass);
        let receiver = project.add_plugin(DeviceTarget::Track(bass));
        project.add_sidechain(SidechainSource::Track(kick), true, receiver, 1);
        Self {
            project,
            kick,
            bass,
            receiver,
        }
    }
}

/// Both signals of a probe arrive, on the same frame.
fn assert_meet(left: &[f32], right: &[f32], case: &str) {
    assert_eq!(sounds(right).len(), 1, "{case}: the side signal");
    assert_eq!(sounds(left), sounds(right), "{case}");
}

#[test]
fn the_signals_meet() {
    // No latency anywhere.
    let duck = Duck::new();
    let (left, right) = play(&duck.project, probes(&[(duck.receiver, 0)]));
    assert_meet(&left, &right, "no latency");

    // The source is late, the receiver's track is late before the receiver, and both.
    for (source, before) in [(300, 0), (0, 500), (300, 500)] {
        let mut duck = Duck::new();
        let on_kick = duck.project.add_plugin(DeviceTarget::Track(duck.kick));
        let first = duck.project.add_plugin(DeviceTarget::Track(duck.bass));
        duck.project
            .state
            .tracks
            .get_mut(&duck.bass)
            .unwrap()
            .device_chain
            .reverse();
        let nodes = probes(&[(on_kick, source), (first, before), (duck.receiver, 0)]);
        let (left, right) = play(&duck.project, nodes);
        assert_meet(&left, &right, &format!("source {source}, before {before}"));
    }

    // A receiver's own latency comes after the two have met.
    let duck = Duck::new();
    let (left, right) = play(&duck.project, probes(&[(duck.receiver, 700)]));
    assert_meet(&left, &right, "a slow receiver");
}

#[test]
fn a_chain_and_a_group_are_sources_and_the_master_receives() {
    // A chain of a container in front of the receiver, on the same track.
    let mut project = TestProject::new();
    let track = click_track(&mut project, OutputTarget::Parent);
    centre(&mut project, track);
    let first = project.add_plugin(DeviceTarget::Track(track));
    let (_, chain) = project.wrap(DeviceTarget::Track(track), 0..1);
    let receiver = project.add_plugin(DeviceTarget::Track(track));
    project.add_sidechain(SidechainSource::Chain(chain), true, receiver, 1);
    let (left, right) = play(&project, probes(&[(first, 0), (receiver, 0)]));
    assert_meet(&left, &right, "a chain on the same track");

    // A group.
    let mut duck = Duck::new();
    let member = click_track(&mut duck.project, OutputTarget::Parent);
    let group = duck.project.add_group(&[member]);
    duck.project.group(group).mute = true;
    duck.project.state.routing.sidechains[0].from = SidechainSource::Group(group);
    let (left, right) = play(&duck.project, probes(&[(duck.receiver, 0)]));
    assert_meet(&left, &right, "a group");

    // A receiver on the master, which has the bass in it.
    let mut duck = Duck::new();
    duck.project.state.routing.sidechains.clear();
    let on_master = duck.project.add_plugin(DeviceTarget::Master);
    duck.project
        .add_sidechain(SidechainSource::Track(duck.kick), true, on_master, 1);
    let (left, right) = play(&duck.project, probes(&[(on_master, 0)]));
    assert_meet(&left, &right, "on the master");
}

#[test]
fn a_lower_chain_triggers_an_upper_one() {
    let mut project = TestProject::new();
    let track = click_track(&mut project, OutputTarget::Parent);
    centre(&mut project, track);
    let upper_plugin = project.add_plugin(DeviceTarget::Track(track));
    let (container, upper) = project.wrap(DeviceTarget::Track(track), 0..1);
    let lower = project.add_chain(container);
    project.add_sidechain(SidechainSource::Chain(lower), true, upper_plugin, 1);
    assert_eq!(project.chain(upper).devices, [upper_plugin]);

    let (left, right) = play(&project, probes(&[(upper_plugin, 0)]));

    assert_meet(&left, &right, "a lower chain");
}

#[test]
fn a_post_fader_tap_follows_the_fader_and_a_pre_fader_tap_does_not() {
    let side_level = |pre_fader| {
        let mut duck = Duck::new();
        let kick = duck.project.state.tracks.get_mut(&duck.kick).unwrap();
        kick.mute = false;
        kick.gain_db = -6.0;
        duck.project.state.routing.sidechains[0].pre_fader = pre_fader;
        // Only the probe's right output is the side signal: the kick is panned left.
        let (_, right) = play(&duck.project, probes(&[(duck.receiver, 0)]));
        right.iter().fold(0.0_f32, |peak, sample| peak.max(*sample))
    };

    let before = side_level(true);
    let after = side_level(false);

    let quieter = daw_math::db_to_gain(-6.0);
    assert!((after - before * quieter).abs() < 1e-4, "{before} {after}");
}

#[test]
fn two_inputs_of_one_plugin() {
    /// Puts each side input on its own output.
    struct Ports;
    impl AudioProcessor for Ports {
        fn prepare(&mut self, _config: daw_dsp::ProcessConfig) {}
        fn reset(&mut self) {}
        fn process(
            &mut self,
            _ctx: &mut daw_dsp::ProcessContext,
            buffers: &mut daw_dsp::AudioBuffers,
        ) {
            for side in buffers.side {
                let output = match side.port {
                    1 => &mut *buffers.left,
                    _ => &mut *buffers.right,
                };
                let frames = output.len();
                output.copy_from_slice(&side.left[..frames]);
            }
        }
    }
    let mut duck = Duck::new();
    let snare = click_track(&mut duck.project, OutputTarget::Parent);
    duck.project.state.tracks.get_mut(&snare).unwrap().gain_db = -6.0;
    duck.project
        .add_sidechain(SidechainSource::Track(snare), false, duck.receiver, 2);
    // Solo keeps the snare out of the mix and leaves its sidechain alone.
    duck.project.state.tracks.get_mut(&snare).unwrap().mute = false;
    duck.project.state.tracks.get_mut(&duck.bass).unwrap().solo = true;
    // The bass itself is replaced by what the side inputs get.
    let nodes: Nodes = [(duck.receiver, Box::new(Ports) as Box<dyn AudioProcessor>)]
        .into_iter()
        .collect();

    let (left, right) = play(&duck.project, nodes);

    let (kick, snare) = (left[sounds(&left)[0]], right[sounds(&right)[0]]);
    assert!(
        (snare - kick * daw_math::db_to_gain(-6.0)).abs() < 1e-4,
        "{kick} {snare}"
    );
}

#[test]
fn an_instrument_takes_a_side_signal() {
    let mut duck = Duck::new();
    let keys = duck.project.add_track(OutputTarget::Parent);
    centre(&mut duck.project, keys);
    let synth = duck.project.add_plugin(DeviceTarget::Track(keys));
    duck.project.state.tracks.get_mut(&keys).unwrap().kind = TrackKind::Instrument;
    let kind = &mut duck.project.state.devices.get_mut(&synth).unwrap().kind;
    let DeviceKind::External(external) = kind else {
        unreachable!();
    };
    external.category = DeviceCategory::Generator;
    duck.project.state.routing.sidechains[0].to_device = synth;
    mute(&mut duck.project, duck.bass);

    let (_, right) = play(&duck.project, probes(&[(synth, 0)]));

    assert_eq!(sounds(&right).len(), 1);
}

/// What is muted in [`mute_and_solo`].
#[derive(Debug, Clone, Copy)]
enum Muted {
    Source,
    TrackInSourceGroup,
    ChainInSource,
    TrackAroundSourceChain,
    SiblingChain,
}

#[derive(Debug, Clone, Copy)]
enum Soloed {
    Nothing,
    Source,
    Receiver,
    Third,
}

/// Whether the trigger arrives, with one thing muted and one soloed.
fn triggers(pre_fader: bool, muted: Muted, soloed: Soloed) -> bool {
    let mut duck = Duck::new();
    let project = &mut duck.project;
    project.state.tracks.get_mut(&duck.kick).unwrap().mute = false;
    let third = click_track(project, OutputTarget::Parent);
    let (source, source_track) = match muted {
        Muted::Source => (SidechainSource::Track(duck.kick), duck.kick),
        Muted::TrackInSourceGroup => {
            let group = project.add_group(&[duck.kick]);
            (SidechainSource::Group(group), duck.kick)
        }
        Muted::ChainInSource | Muted::TrackAroundSourceChain | Muted::SiblingChain => {
            project.add_device(duck.kick, StockDevice::Gain(GainParams::default()));
            let (container, chain) = project.wrap(DeviceTarget::Track(duck.kick), 0..1);
            // An empty chain beside it would pass the click on, so only these cases have one.
            match muted {
                Muted::ChainInSource => project.chain(chain).mute = true,
                Muted::SiblingChain => {
                    let sibling = project.add_chain(container);
                    project.chain(sibling).mute = true;
                }
                _ => {}
            }
            // A chain in the source: the source is the track that holds it.
            if matches!(muted, Muted::ChainInSource) {
                (SidechainSource::Track(duck.kick), duck.kick)
            } else {
                (SidechainSource::Chain(chain), duck.kick)
            }
        }
    };
    if matches!(
        muted,
        Muted::Source | Muted::TrackInSourceGroup | Muted::TrackAroundSourceChain
    ) {
        mute(project, source_track);
    }
    match soloed {
        Soloed::Nothing => {}
        Soloed::Source => project.state.tracks.get_mut(&duck.kick).unwrap().solo = true,
        Soloed::Receiver => project.state.tracks.get_mut(&duck.bass).unwrap().solo = true,
        Soloed::Third => project.state.tracks.get_mut(&third).unwrap().solo = true,
    }
    project.state.routing.sidechains[0].from = source;
    project.state.routing.sidechains[0].pre_fader = pre_fader;
    // Solo silences the receiver too, and then nothing is there to hear the trigger.
    if matches!(soloed, Soloed::Source | Soloed::Third) {
        project.state.tracks.get_mut(&duck.bass).unwrap().solo = true;
    }

    let (_, right) = play(project, probes(&[(duck.receiver, 0)]));
    // The probe's right output is the side signal; the sources are panned left.
    !sounds(&right).is_empty()
}

#[test]
fn mute_and_solo() {
    use Muted::{ChainInSource, SiblingChain, Source, TrackAroundSourceChain, TrackInSourceGroup};
    // Before the fader, after the fader.
    let cases = [
        // The source's own fader.
        (Source, true, false),
        // Further back than the tap counts.
        (TrackInSourceGroup, false, false),
        // The chain inside the source is muted and is all it has, so nothing is left.
        (ChainInSource, false, false),
        // Further along than the tap makes no difference.
        (TrackAroundSourceChain, true, true),
        (SiblingChain, true, true),
    ];
    for (muted, before, after) in cases {
        for soloed in [
            Soloed::Nothing,
            Soloed::Source,
            Soloed::Receiver,
            Soloed::Third,
        ] {
            assert_eq!(
                triggers(true, muted, soloed),
                before,
                "pre {muted:?} {soloed:?}"
            );
            assert_eq!(
                triggers(false, muted, soloed),
                after,
                "post {muted:?} {soloed:?}"
            );
        }
    }
}

#[test]
fn only_the_soloed_part_of_a_heard_group_triggers() {
    let level = |solo_snare: bool| {
        let mut duck = Duck::new();
        let kick = duck.project.state.tracks.get_mut(&duck.kick).unwrap();
        kick.mute = false;
        let snare = click_track(&mut duck.project, OutputTarget::Parent);
        let group = duck.project.add_group(&[duck.kick, snare]);
        duck.project.state.routing.sidechains[0].from = SidechainSource::Group(group);
        if solo_snare {
            duck.project.state.tracks.get_mut(&snare).unwrap().solo = true;
            duck.project.state.tracks.get_mut(&duck.bass).unwrap().solo = true;
        }
        let (_, right) = play(&duck.project, probes(&[(duck.receiver, 0)]));
        right.iter().fold(0.0_f32, |peak, sample| peak.max(*sample))
    };

    assert!((level(true) - level(false) / 2.0).abs() < 1e-4);
}

#[test]
fn an_unheard_source_reaches_neither_the_master_nor_a_send() {
    let mut duck = Duck::new();
    duck.project.state.routing.sidechains.clear();
    mute(&mut duck.project, duck.bass);
    let bus = duck.project.add_track(OutputTarget::Parent);
    duck.project.add_send(duck.kick, bus, true);
    let receiver = duck.project.add_plugin(DeviceTarget::Track(bus));
    duck.project
        .add_sidechain(SidechainSource::Track(duck.kick), true, receiver, 1);

    // The bus's probe lets its main input through on the left and drops the side signal there.
    let (left, _) = play(&duck.project, probes(&[(receiver, 0)]));

    assert!(sounds(&left).is_empty());
}

#[test]
fn muting_the_source_does_not_shift_the_timing() {
    let arrival = |muted: bool| {
        let mut duck = Duck::new();
        duck.project.state.tracks.get_mut(&duck.kick).unwrap().mute = muted;
        let slow = duck.project.add_plugin(DeviceTarget::Track(duck.kick));
        let (left, _) = play(&duck.project, probes(&[(slow, 900), (duck.receiver, 0)]));
        sounds(&left)
    };

    assert_eq!(arrival(true), arrival(false));
}

/// How often a plugin on the source runs, with the source muted.
fn source_runs(change: impl FnOnce(&mut Duck), receiver_loaded: bool) -> usize {
    let mut duck = Duck::new();
    let on_kick = duck.project.add_plugin(DeviceTarget::Track(duck.kick));
    change(&mut duck);
    let probe = SideProbe::new(0);
    let runs: Arc<AtomicUsize> = Arc::clone(&probe.runs);
    let mut nodes: Nodes = [(on_kick, Box::new(probe) as Box<dyn AudioProcessor>)]
        .into_iter()
        .collect();
    if receiver_loaded {
        nodes.extend(probes(&[(duck.receiver, 0)]));
    }
    // A bypassed plugin has a processor that the graph does not ask for again.
    play(&duck.project, nodes);
    runs.load(Ordering::Relaxed)
}

#[test]
fn a_source_runs_only_for_a_receiver_that_plays() {
    assert!(source_runs(|_| {}, true) > 0);
    let bypass = |duck: &mut Duck| {
        let devices = &mut duck.project.state.devices;
        devices.get_mut(&duck.receiver).unwrap().bypassed = true;
    };
    assert_eq!(source_runs(bypass, true), 0);
    assert_eq!(
        source_runs(|duck| mute(&mut duck.project, duck.bass), true),
        0
    );
    assert_eq!(source_runs(|_| {}, false), 0);
}

#[test]
fn a_receiver_that_is_loading_hands_its_side_signal_to_nobody() {
    let mut duck = Duck::new();
    let behind = duck.project.add_plugin(DeviceTarget::Track(duck.bass));

    let (left, right) = play(&duck.project, probes(&[(behind, 0)]));

    assert_eq!(sounds(&left).len(), 1);
    assert!(sounds(&right).is_empty());
}

#[test]
fn unmuting_a_bus_plays_no_old_sound() {
    use daw_audio::{QueueSizes, engine_pair};

    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    click_track(&mut project, OutputTarget::Bus(bus));
    // A slow plugin beside it puts a delay line between the track and the bus.
    let other = project.add_track(OutputTarget::Bus(bus));
    project.add_device(other, StockDevice::Gain(GainParams::default()));
    let config = offline_config(SAMPLE_RATE);
    let (mut controller, mut engine) =
        engine_pair(config, SAMPLE_RATE, QueueSizes::default()).unwrap();
    controller.set_processor_factory(|_| Box::new(SideProbe::new(2_000)));
    project.state.tracks.get_mut(&bus).unwrap().mute = true;
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; 512 * 2];
    for _ in 0..40 {
        engine.fill(&mut output, 2);
    }

    project.state.tracks.get_mut(&bus).unwrap().mute = false;
    controller.sync(&project.state, &project.assets).unwrap();
    controller
        .maintain(&project.state, &project.assets)
        .unwrap();

    for _ in 0..40 {
        engine.fill(&mut output, 2);
        assert!(output.iter().all(|sample| sample.abs() < 1e-6));
    }
}
