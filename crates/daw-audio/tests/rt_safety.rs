//! The audio thread must never allocate. Allocation checks only exist in debug builds, which
//! is what `cargo test` uses by default.
#![cfg(debug_assertions)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use common::{SAMPLE_RATE, SideProbe, TestProject, cc, note};
use daw_audio::{PluginNode, QueueSizes, compile, engine_pair, offline_config};
use daw_dsp::{AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext, create_processor};
use daw_model::{
    DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, DrumParam, EQ_BAND_COUNT,
    EqParam, ExternalDevice, GainParam, GainParams, NoteSupport, OutputTarget, ParamId,
    ParametricEqParams, PluginFormat, PluginStateRef, SidechainSource, StockDevice, SynthParam,
    SynthParams,
};
use daw_test_plugins::{TestPlugins, both_formats};

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const BLOCK_FRAMES: usize = 512;
const BLOCKS: usize = 2000;

fn sine(frames: usize) -> Vec<f32> {
    (0..frames)
        .flat_map(|frame| {
            let sample = (frame as f32 * 0.05).sin() * 0.5;
            [sample, sample]
        })
        .collect()
}

/// Counts the events it gets.
struct MidiCounter(Arc<AtomicUsize>);

impl AudioProcessor for MidiCounter {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn receives_midi(&self) -> bool {
        true
    }
    fn process(&mut self, ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
        self.0.fetch_add(ctx.events_in.len(), Ordering::Relaxed);
    }
}

#[test]
fn processing_and_parameter_changes_do_not_allocate() {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let first = project.add_track(OutputTarget::Bus(bus));
    let second = project.add_track(OutputTarget::Bus(bus));
    let gain = project.add_device(first, StockDevice::Gain(GainParams::default()));
    let eq = project.add_device(
        bus,
        StockDevice::ParametricEq(ParametricEqParams::default()),
    );
    project.add_send(second, bus, true);
    let frames = BLOCK_FRAMES * BLOCKS;
    project.place_audio(first, sine(frames), 0, 100_000);
    project.place_audio(second, sine(frames), 0, 100_000);
    let mut graph = compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap();
    let mut left = vec![0.0_f32; BLOCK_FRAMES];
    let mut right = vec![0.0_f32; BLOCK_FRAMES];

    assert_no_alloc(|| {
        for block in 0..BLOCKS {
            if block % 10 == 0 {
                let level = -((block % 40) as f64) * 0.5;
                graph
                    .set_param(gain, ParamId::Gain(GainParam::GainDb), level)
                    .unwrap();
                let band = (block % EQ_BAND_COUNT) as u8;
                graph
                    .set_param(
                        eq,
                        ParamId::Eq {
                            band,
                            param: EqParam::GainDb,
                        },
                        3.0,
                    )
                    .unwrap();
            }
            if block % 25 == 0 {
                let fader = -((block % 30) as f32);
                graph.set_track_mixer(first, fader, 0.25).unwrap();
                graph.set_master_gain(fader / 2.0).unwrap();
            }
            graph.process((block * BLOCK_FRAMES) as u64, &mut left, &mut right);
        }
    });

    assert!(left.iter().all(|sample| sample.is_finite()));
}

#[test]
fn the_live_callback_does_not_allocate_through_swaps_transport_and_resampling() {
    use daw_audio::{QueueSizes, engine_pair};
    use daw_model::{Tick, TickRange};

    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let first = project.add_track(OutputTarget::Bus(bus));
    let second = project.add_track(OutputTarget::Bus(bus));
    let gain = project.add_device(first, StockDevice::Gain(GainParams::default()));
    let eq = project.add_device(
        bus,
        StockDevice::ParametricEq(ParametricEqParams::default()),
    );
    project.add_send(second, bus, false);
    project.add_device(second, StockDevice::Gain(GainParams::default()));
    let frames = BLOCK_FRAMES * BLOCKS;
    project.place_audio(first, sine(frames), 0, 100_000);
    project.place_audio(second, sine(frames), 0, 100_000);
    let notes: Vec<_> = (0..2_000)
        .map(|i| note(i * 7, 50, (i % 128) as u8))
        .collect();
    let points: Vec<_> = (0..2_000).map(|i| cc(i * 7, 64, (i % 128) as u8)).collect();
    project.place_midi(second, &notes, &points, 0, 14_000);
    let row = project.add_sub_track(first);
    project.place_audio(first, sine(frames), 0, 100_000);
    project.move_last_to(row);

    // The sound card runs at 44.1 kHz, so the resampler is in the path.
    let (mut controller, mut engine) =
        engine_pair(offline_config(SAMPLE_RATE), 44_100, QueueSizes::default()).unwrap();
    let midi_events = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&midi_events);
    controller.set_processor_factory(move |device| match device {
        StockDevice::Gain(_) => Box::new(MidiCounter(Arc::clone(&counter))),
        other => create_processor(other, None),
    });
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; 256 * 2];
    let preview = daw_audio::Decoded {
        samples: sine(1_000),
        channels: 2,
        sample_rate: SAMPLE_RATE,
    };

    for call in 0..2_000_usize {
        // Everything on the control side may allocate, so it stays outside the guard.
        match call % 100 {
            0 if call > 0 => {
                project.add_track(OutputTarget::Parent);
                controller.sync(&project.state, &project.assets).unwrap();
            }
            10 => {
                controller.set_param(
                    gain,
                    ParamId::Gain(GainParam::GainDb),
                    -((call % 30) as f64),
                );
                controller.set_param(
                    eq,
                    ParamId::Eq {
                        band: 2,
                        param: EqParam::GainDb,
                    },
                    4.0,
                );
            }
            20 => controller.set_track_mixer(first, -6.0, 0.4),
            30 => controller.set_master_gain(-3.0),
            40 => controller.set_loop(Some(TickRange {
                start: Tick(0),
                end: Tick(200),
            })),
            50 => controller.seek(Tick(40)),
            60 => controller.pause(),
            65 => controller.play(),
            70 => controller.reset(),
            80 => controller.set_loop(None),
            90 => controller.stop(),
            95 => controller.play(),
            // Rows are muted, soloed and added while it plays.
            35 => {
                project.row(row).mute ^= true;
                controller.sync(&project.state, &project.assets).unwrap();
            }
            55 => {
                project.row(row).solo ^= true;
                controller.sync(&project.state, &project.assets).unwrap();
            }
            85 => {
                project.add_sub_track(first);
                controller.sync(&project.state, &project.assets).unwrap();
            }
            // Previews start, replace each other and stop, playing and stopped.
            5 | 15 | 91 => controller.preview(&preview, -6.0).unwrap(),
            25 | 93 => controller.stop_preview(),
            _ => {}
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();

        assert_no_alloc(|| engine.fill(&mut output, 2));
    }

    assert!(midi_events.load(Ordering::Relaxed) > 1_000);
    assert!(output.iter().all(|sample| sample.is_finite()));
}

#[test]
fn reading_streamed_audio_does_not_allocate() {
    use common::wav_bytes;
    use daw_audio::{AssetCache, QueueSizes, StreamConfig, StreamMode, engine_pair};
    use daw_model::Tick;
    use std::time::{Duration, Instant};

    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let frames = 4 * SAMPLE_RATE as usize;
    let samples = sine(frames);
    // At 120 BPM one tick is 25 frames.
    project.place_audio(track, samples.clone(), 0, frames as u64 / 25);
    project.set_asset_hashes("rt-safety");
    let dir = tempfile::tempdir().unwrap();
    let streaming = StreamConfig::new(dir.path().to_path_buf(), StreamMode::Live).with_threshold(0);
    let mut cache = AssetCache::new(streaming);
    let wav = wav_bytes(&samples, SAMPLE_RATE);
    cache.update(&project.state, |_| Ok(wav.clone())).unwrap();

    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    controller.sync(&project.state, &cache).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; 256 * 2];
    // Only for loading that never ends: a sleep can take many times its length on a busy machine.
    let deadline = Instant::now() + Duration::from_secs(60);

    for call in 0_usize.. {
        // Seeking while playing holds the Play until the new position has loaded.
        if call == 300 {
            controller.seek(Tick(2_000));
        }
        controller.maintain(&project.state, &cache).unwrap();

        assert_no_alloc(|| engine.fill(&mut output, 2));
        // Held audio is silent, so sound after the seek means both positions have loaded.
        if call >= 600 && output.iter().any(|sample| sample.abs() > 0.1) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the audio never finished loading"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    assert!(output.iter().any(|sample| sample.abs() > 0.1));
    assert!(output.iter().all(|sample| sample.is_finite()));
}

#[test]
fn monitoring_and_recording_the_input_do_not_allocate() {
    use std::collections::BTreeSet;

    use daw_audio::{QueueSizes, TakeSpec, engine_pair_with_input, simulated_input};
    use daw_model::{MonitorMode, Tick, TrackInput};

    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let input = TrackInput {
        first_channel: 0,
        stereo: false,
    };
    project.state.tracks.get_mut(&track).unwrap().input = Some(input);
    project.place_audio(track, sine(BLOCK_FRAMES * 100), 0, 100_000);

    let (mut feed, engine_input) = simulated_input(2, 256, SAMPLE_RATE);
    let (mut controller, mut engine) = engine_pair_with_input(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
        Some(engine_input),
    )
    .unwrap();
    controller.set_armed(BTreeSet::from([track]));
    controller.sync(&project.state, &project.assets).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut output = vec![0.0_f32; 256 * 2];
    let microphone = vec![0.25_f32; 256 * 2];

    for call in 0..1_200_usize {
        match call {
            200 => {
                let take = TakeSpec {
                    track,
                    input,
                    path: dir.path().join("take.wav"),
                };
                controller.record_start(vec![take]).unwrap();
            }
            500 => controller.seek(Tick(40)),
            600 => controller.play(),
            700 => {
                project.state.tracks.get_mut(&track).unwrap().monitor = MonitorMode::On;
                controller.sync(&project.state, &project.assets).unwrap();
            }
            800 => controller.stop(),
            _ => {}
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();

        // The input callback is a real-time thread too.
        assert_no_alloc(|| feed.write(&microphone));
        assert_no_alloc(|| engine.fill(&mut output, 2));
    }

    // The seek at call 500 ended the capture, so the recorder is still waiting to be closed.
    let recorded = controller.record_stop().unwrap();
    assert!(recorded.takes[0].frames > 0);
    assert!(output.iter().all(|sample| sample.is_finite()));
}

/// Dense notes and pedals take over voices while parameters change.
#[test]
fn playing_the_synth_does_not_allocate() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let synth = project.add_device(track, StockDevice::Synth(SynthParams::default()));
    let notes: Vec<_> = (0..2_000)
        .map(|i| note(i * 7, 200, (i % 100) as u8 + 20))
        .collect();
    let points: Vec<_> = (0..200)
        .map(|i| cc(i * 70, 64, if i % 2 == 0 { 127 } else { 0 }))
        .collect();
    project.place_midi(track, &notes, &points, 0, 14_200);
    let mut graph = compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap();
    let mut left = vec![0.0_f32; BLOCK_FRAMES];
    let mut right = vec![0.0_f32; BLOCK_FRAMES];
    let params: Vec<ParamId> = SynthParam::ALL.map(ParamId::Synth).to_vec();
    let mut loudest = 0.0_f32;

    assert_no_alloc(|| {
        for block in 0..600 {
            if block % 5 == 0 {
                let param = params[(block / 5) % params.len()];
                let spec = param.spec().unwrap();
                let value = if block % 10 == 0 {
                    spec.max
                } else {
                    spec.default
                };
                graph.set_param(synth, param, value).unwrap();
            }
            graph.process((block * BLOCK_FRAMES) as u64, &mut left, &mut right);
            loudest = left
                .iter()
                .fold(loudest, |peak, sample| peak.max(sample.abs()));
        }
    });

    assert!(loudest > 0.0 && loudest.is_finite());
}

/// Hits come faster than the sounds end, so voices are taken over while pads are retuned.
#[test]
fn playing_the_drum_kit_does_not_allocate() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let kit = project.add_drum_kit(track, &[36, 37, 38], 48_000);
    let notes: Vec<_> = (0..2_000)
        .map(|i| note(i * 7, 5, (i % 3) as u8 + 36))
        .collect();
    project.place_midi(track, &notes, &[], 0, 14_200);
    let mut graph = compile(&project.state, &project.assets, offline_config(SAMPLE_RATE)).unwrap();
    let mut left = vec![0.0_f32; BLOCK_FRAMES];
    let mut right = vec![0.0_f32; BLOCK_FRAMES];

    assert_no_alloc(|| {
        for block in 0..600 {
            if block % 7 == 0 {
                let note = (block % 3) as u8 + 36;
                let param = DrumParam::ALL[block % DrumParam::ALL.len()];
                let param = ParamId::Drum { note, param };
                graph.set_param(kit, param, 1.0).unwrap();
            }
            graph.process((block * BLOCK_FRAMES) as u64, &mut left, &mut right);
        }
    });

    assert!(left.iter().all(|sample| sample.is_finite()));
}

fn a_graph_with_plugin_nodes_does_not_allocate(plugins: &TestPlugins) {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use daw_audio::{NodeRequest, PluginHost, compile_with_nodes};
    use daw_model::{
        DeviceCategory, DeviceId, DeviceInstance, DeviceKind, ExternalDevice, PluginStateRef,
    };

    let dir = tempfile::TempDir::new().unwrap();
    let bundle = plugins.install(dir.path(), "test").unwrap();
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let config = offline_config(SAMPLE_RATE);
    let mut nodes: HashMap<DeviceId, Box<dyn AudioProcessor>> = HashMap::new();
    for (plugin_id, category) in [
        (plugins.synth, DeviceCategory::Generator),
        (plugins.gain, DeviceCategory::Effect),
    ] {
        let id = DeviceId::new(project.state.allocate_id());
        let external = ExternalDevice {
            format: plugins.format,
            plugin_id: plugin_id.to_owned(),
            plugin_name: plugin_id.to_owned(),
            vendor: String::new(),
            plugin_version: String::new(),
            category,
            bundle_hint: None,
            state: PluginStateRef::default(),
            params: Default::default(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        };
        project.state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: "plugin".to_owned(),
                bypassed: false,
                kind: DeviceKind::External(external),
            },
        );
        let chain = &mut project.state.tracks.get_mut(&track).unwrap().device_chain;
        chain.push(id);
        let request = NodeRequest {
            device: id,
            name: plugin_id.to_owned(),
            bundle: bundle.clone(),
            plugin_id: plugin_id.to_owned(),
            category,
            state: None,
            origin: Default::default(),
            params: Vec::new(),
            side_inputs: Vec::new(),
            has_editor: false,
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let (node, _) = PluginHost::global()
            .create(request, config, deadline)
            .unwrap();
        nodes.insert(id, node);
    }
    // "Side Input" on a second track, fed by the first.
    let (stem, plugin_id) = plugins.side_input(2);
    let side_bundle = plugins.install(&dir.path().join("side"), stem).unwrap();
    let receiver = project.add_track(OutputTarget::Parent);
    let id = DeviceId::new(project.state.allocate_id());
    let external = ExternalDevice {
        format: plugins.format,
        plugin_id: plugin_id.to_owned(),
        plugin_name: plugin_id.to_owned(),
        vendor: String::new(),
        plugin_version: String::new(),
        category: DeviceCategory::Effect,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: Default::default(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    };
    project.state.devices.insert(
        id,
        DeviceInstance {
            id,
            name: "side".to_owned(),
            bypassed: false,
            kind: DeviceKind::External(external),
        },
    );
    let chain = &mut project
        .state
        .tracks
        .get_mut(&receiver)
        .unwrap()
        .device_chain;
    chain.push(id);
    project.add_sidechain(SidechainSource::Track(track), false, id, 1);
    let request = NodeRequest {
        device: id,
        name: plugin_id.to_owned(),
        bundle: side_bundle,
        plugin_id: plugin_id.to_owned(),
        category: DeviceCategory::Effect,
        state: None,
        origin: Default::default(),
        params: Vec::new(),
        side_inputs: vec![1],
        has_editor: false,
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    let (node, _) = PluginHost::global()
        .create(request, config, deadline)
        .unwrap();
    nodes.insert(id, node);
    let notes: Vec<_> = (0..200)
        .map(|i| note(i * 70, 200, (i % 100) as u8 + 20))
        .collect();
    project.place_midi(track, &notes, &[cc(0, 64, 127)], 0, 14_200);
    let mut graph = compile_with_nodes(&project.state, &project.assets, config, nodes).unwrap();
    let mut left = vec![0.0_f32; BLOCK_FRAMES];
    let mut right = vec![0.0_f32; BLOCK_FRAMES];
    let mut loudest = 0.0_f32;

    assert_no_alloc(|| {
        for block in 0..600 {
            graph.process((block * BLOCK_FRAMES) as u64, &mut left, &mut right);
            loudest = left
                .iter()
                .fold(loudest, |peak, sample| peak.max(sample.abs()));
        }
    });

    assert!(loudest > 0.0 && loudest.is_finite());
}

#[test]
fn auditioning_does_not_allocate() {
    use daw_audio::{QueueSizes, engine_pair};
    use daw_model::AuditionNote;

    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    project.add_device(track, StockDevice::Synth(SynthParams::default()));
    // The clip holds the previewed key for the whole test.
    project.place_midi(track, &[note(0, 7_680, 60)], &[], 0, 7_680);
    let (mut controller, mut engine) =
        engine_pair(offline_config(SAMPLE_RATE), 44_100, QueueSizes::default()).unwrap();
    controller.sync(&project.state, &project.assets).unwrap();
    let mut output = vec![0.0_f32; BLOCK_FRAMES * 2];
    let mut loudest = 0.0_f32;

    for call in 0..600_usize {
        match call {
            10 | 200 => controller.audition(Some(AuditionNote {
                track,
                part: Default::default(),
                pitch: 60,
                velocity: 100,
            })),
            50 | 300 => controller.audition(None),
            150 => controller.play(),
            240 => controller.audition(Some(AuditionNote {
                track,
                part: Default::default(),
                pitch: 60,
                velocity: 100,
            })),
            220 => {
                project.add_track(OutputTarget::Parent);
                controller.sync(&project.state, &project.assets).unwrap();
            }
            _ => {}
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();
        assert_no_alloc(|| engine.fill(&mut output, 2));
        loudest = output
            .iter()
            .fold(loudest, |peak, sample| peak.max(sample.abs()));
    }

    assert!(loudest > 0.0 && loudest.is_finite());
}

fn flushing_and_swapping_plugins_does_not_allocate(plugins: &TestPlugins) {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use daw_audio::{NodeRequest, PluginHost, PluginNode, QueueSizes, engine_pair};
    use daw_model::{
        DeviceCategory, DeviceId, DeviceInstance, DeviceKind, ExternalDevice, ParamId,
        PluginStateRef,
    };

    let dir = tempfile::TempDir::new().unwrap();
    let bundle = plugins.install(dir.path(), "test").unwrap();
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = DeviceId::new(project.state.allocate_id());
    let external = ExternalDevice {
        format: plugins.format,
        plugin_id: plugins.gain.to_owned(),
        plugin_name: "Gain".to_owned(),
        vendor: String::new(),
        plugin_version: String::new(),
        category: DeviceCategory::Effect,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: Default::default(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    };
    project.state.devices.insert(
        device,
        DeviceInstance {
            id: device,
            name: "plugin".to_owned(),
            bypassed: false,
            kind: DeviceKind::External(external),
        },
    );
    let chain = &mut project.state.tracks.get_mut(&track).unwrap().device_chain;
    chain.push(device);
    let config = offline_config(SAMPLE_RATE);
    let node = |generation| {
        let request = NodeRequest {
            device,
            name: "Gain".to_owned(),
            bundle: bundle.clone(),
            plugin_id: plugins.gain.to_owned(),
            category: DeviceCategory::Effect,
            state: None,
            origin: Default::default(),
            params: Vec::new(),
            side_inputs: Vec::new(),
            has_editor: false,
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let (processor, _) = PluginHost::global()
            .create(request, config, deadline)
            .unwrap();
        PluginNode {
            processor,
            generation,
            params: BTreeMap::new(),
        }
    };
    let (mut controller, mut engine) =
        engine_pair(config, SAMPLE_RATE, QueueSizes::default()).unwrap();
    let mut output = vec![0.0_f32; BLOCK_FRAMES * 2];

    for call in 0..300_u32 {
        match call {
            0 => controller.offer_plugin_node(device, node(0)),
            100 => controller.play(),
            200 => controller.offer_plugin_node(device, node(1)),
            _ => {}
        }
        controller.sync(&project.state, &project.assets).unwrap();
        controller.set_param(
            device,
            ParamId::Plugin(0),
            plugins.gain_value(-f64::from(call % 10)),
        );
        // `fill` panics on any allocation.
        engine.fill(&mut output, 2);
    }
}

both_formats!(
    a_graph_with_plugin_nodes_does_not_allocate,
    flushing_and_swapping_plugins_does_not_allocate,
);

/// Takes notes and makes no sound, as an instrument that matches notes by ID.
struct NoteSink;

impl AudioProcessor for NoteSink {
    fn prepare(&mut self, _config: ProcessConfig) {}

    fn reset(&mut self) {}

    fn receives_midi(&self) -> bool {
        true
    }

    fn note_support(&self) -> NoteSupport {
        NoteSupport::Ids
    }

    fn process(&mut self, _ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {}
}

/// More overlapping notes than the list holds, live keys on top, and both mode changes while
/// they sound.
#[test]
fn a_full_note_list_and_a_mode_change_do_not_allocate() {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = DeviceId::new(project.state.allocate_id());
    let external = ExternalDevice {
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
        overlapping_notes: Some(true),
    };
    project.state.devices.insert(
        device,
        DeviceInstance {
            id: device,
            name: "plugin".to_owned(),
            bypassed: false,
            kind: DeviceKind::External(external),
        },
    );
    let chain = &mut project.state.tracks.get_mut(&track).unwrap().device_chain;
    chain.push(device);
    let notes: Vec<_> = (0..600)
        .map(|i| note(i, 2_000, (i % 4) as u8 + 60))
        .collect();
    project.place_midi(track, &notes, &[cc(0, 64, 127)], 0, 7_680);

    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    let node = PluginNode {
        processor: Box::new(NoteSink),
        generation: 1,
        params: BTreeMap::new(),
    };
    controller.offer_plugin_node(device, node);
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; BLOCK_FRAMES * 2];

    for call in 0..400_usize {
        match call {
            50 => controller.hold_keys(track, Default::default(), 0b111 << 60, 100),
            100 | 300 => controller.hold_keys(track, Default::default(), 0, 100),
            150 | 250 => {
                let kind = &mut project.state.devices.get_mut(&device).unwrap().kind;
                let DeviceKind::External(external) = kind else {
                    unreachable!("the device is a plugin");
                };
                external.overlapping_notes = Some(call == 250);
                controller.sync(&project.state, &project.assets).unwrap();
            }
            200 => controller.hold_keys(track, Default::default(), 0b1 << 62, 100),
            _ => {}
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();
        assert_no_alloc(|| engine.fill(&mut output, 2));
    }
}

#[test]
fn containers_play_and_change_without_allocating() {
    use daw_audio::{QueueSizes, engine_pair};
    use daw_model::{DeviceTarget, NoteId, PartNumber};

    let gain = || StockDevice::Gain(GainParams::default());
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let audio = project.add_track(OutputTarget::Bus(bus));
    let keys = project.add_track(OutputTarget::Bus(bus));
    project.add_send(audio, bus, true);
    let on_audio = DeviceTarget::Track(audio);
    for _ in 0..3 {
        project.add_device(audio, gain());
    }
    project.add_device(keys, StockDevice::Synth(SynthParams::default()));
    project.add_device(keys, gain());
    project.add_device_to(DeviceTarget::Master, gain());
    project.wrap(DeviceTarget::Master, 0..1);
    let (layers, _) = project.wrap(DeviceTarget::Track(keys), 0..1);
    let second = project.add_chain(layers);
    let synth = StockDevice::Synth(SynthParams::default());
    project.add_device_to(DeviceTarget::Chain(second), synth);
    let second_part = "2".parse().unwrap();
    project.chain(second).part = Some(second_part);
    project.wrap(DeviceTarget::Chain(second), 0..1);
    // A chain with latency, so the others get delay lines.
    let (parallel, dry) = project.wrap(on_audio, 0..1);
    let wet = project.add_chain(parallel);
    let eq = StockDevice::ParametricEq(ParametricEqParams::default());
    project.add_device_to(DeviceTarget::Chain(wet), eq);
    let frames = BLOCK_FRAMES * BLOCKS;
    project.place_audio(audio, sine(frames), 0, 100_000);
    let notes: Vec<_> = (0..2_000)
        .map(|i| note(i * 7, 50, (i % 128) as u8))
        .collect();
    let clip = project.place_midi(keys, &notes, &[], 0, 14_000);
    let ids: Vec<_> = (0..500)
        .map(|_| NoteId::new(project.state.allocate_id()))
        .collect();
    project.midi_clip(clip).edit_part(second_part, |part| {
        let notes = (0..).map(|i| note(i * 28, 100, 40 + (i % 40) as u8));
        part.notes.extend(ids.into_iter().zip(notes));
    });

    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    controller.set_processor_factory(|device| match device {
        StockDevice::ParametricEq(_) => Box::new(Late),
        other => create_processor(other, None),
    });
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; 256 * 2];
    let mut wrapped = None;
    let mut peak = 0.0_f32;

    for call in 0..1_000_usize {
        let changes_graph = match call % 100 {
            10 => {
                // The last device, so the track's fader moves to a new piece.
                wrapped = Some(project.wrap(on_audio, 2..3));
                true
            }
            20 => {
                let (_, chain) = wrapped.unwrap();
                project.wrap(DeviceTarget::Chain(chain), 0..1);
                true
            }
            30 | 40 => {
                project.state.devices.get_mut(&parallel).unwrap().bypassed ^= true;
                true
            }
            50 | 60 => {
                project.chain(second).mute ^= true;
                true
            }
            // Both layers play one part, and then their own again.
            65 | 68 => {
                let own = project.chain(second).part == Some(second_part);
                let part = if own { PartNumber::FIRST } else { second_part };
                project.chain(second).part = Some(part);
                true
            }
            70 => {
                controller.set_chain_mixer(dry, -((call % 30) as f32), 0.5);
                controller.set_track_mixer(audio, -3.0, 0.2);
                false
            }
            80 => {
                let (_, chain) = wrapped.unwrap();
                let nested = project.chain(chain).devices[0];
                project.unwrap(DeviceTarget::Chain(chain), nested);
                true
            }
            90 => {
                let (container, _) = wrapped.take().unwrap();
                project.unwrap(on_audio, container);
                true
            }
            95 => {
                controller.hold_keys(keys, second_part, 1 << 60, 100);
                false
            }
            99 => {
                controller.hold_keys(keys, second_part, 0, 0);
                false
            }
            _ => false,
        };
        if changes_graph {
            controller.sync(&project.state, &project.assets).unwrap();
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();

        assert_no_alloc(|| engine.fill(&mut output, 2));
        peak = output.iter().fold(peak, |peak, sample| {
            assert!(sample.is_finite());
            peak.max(sample.abs())
        });
    }

    assert!(peak > 0.0);
}

/// Reports latency, so the paths beside it are delayed.
struct Late;

impl AudioProcessor for Late {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn latency_samples(&self) -> u32 {
        300
    }
    fn process(&mut self, _ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {}
}

#[test]
fn groups_change_without_allocating() {
    let mut project = TestProject::new();
    let bus = project.add_track(OutputTarget::Parent);
    let [first, second] = [(); 2].map(|()| project.add_track(OutputTarget::Parent));
    let frames = BLOCK_FRAMES * BLOCKS;
    project.place_audio(first, sine(frames), 0, 100_000);
    project.place_audio(second, sine(frames), 0, 100_000);
    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let ungrouped = project.state.clone();
    let mut output = vec![0.0_f32; 256 * 2];
    let mut group = None;
    let mut peak = 0.0_f32;

    for call in 0..500_usize {
        match call % 50 {
            5 => {
                let id = project.add_group(&[first, second]);
                project.add_send(first, bus, true);
                group = Some(id);
                controller.sync(&project.state, &project.assets).unwrap();
            }
            15 => controller.set_group_mixer(group.unwrap(), -((call % 30) as f32), 0.5),
            25 | 35 => {
                project.group(group.unwrap()).solo ^= true;
                controller.sync(&project.state, &project.assets).unwrap();
            }
            45 => {
                let next_id = project.state.next_id;
                project.state = ungrouped.clone();
                project.state.next_id = next_id;
                controller.sync(&project.state, &project.assets).unwrap();
            }
            _ => {}
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();

        assert_no_alloc(|| engine.fill(&mut output, 2));
        peak = output
            .iter()
            .fold(peak, |peak, sample| peak.max(sample.abs()));
    }

    assert!(peak > 0.0);
}

#[test]
fn sidechains_play_and_change_without_allocating() {
    let mut project = TestProject::new();
    let [kick, snare, bass] = [(); 3].map(|()| project.add_track(OutputTarget::Parent));
    let frames = BLOCK_FRAMES * BLOCKS;
    for track in [kick, snare, bass] {
        project.place_audio(track, sine(frames), 0, 100_000);
    }
    let receiver = project.add_plugin(DeviceTarget::Track(bass));
    let (mut controller, mut engine) = engine_pair(
        offline_config(SAMPLE_RATE),
        SAMPLE_RATE,
        QueueSizes::default(),
    )
    .unwrap();
    let node = PluginNode {
        processor: Box::new(SideProbe::new(32)),
        generation: 0,
        params: BTreeMap::new(),
    };
    controller.offer_plugin_node(receiver, node);
    controller.sync(&project.state, &project.assets).unwrap();
    controller.play();
    let mut output = vec![0.0_f32; 256 * 2];
    let mut peak = 0.0_f32;

    for call in 0..500_usize {
        match call % 60 {
            5 => project.add_sidechain(SidechainSource::Track(kick), true, receiver, 1),
            15 => project.state.routing.sidechains[0].pre_fader = false,
            25 => project.state.routing.sidechains[0].from = SidechainSource::Track(snare),
            35 => project.state.tracks.get_mut(&snare).unwrap().mute ^= true,
            45 => project.state.routing.sidechains.clear(),
            _ => {}
        }
        if matches!(call % 60, 5 | 15 | 25 | 35 | 45) {
            controller.sync(&project.state, &project.assets).unwrap();
        }
        controller
            .maintain(&project.state, &project.assets)
            .unwrap();

        assert_no_alloc(|| engine.fill(&mut output, 2));
        peak = output
            .iter()
            .fold(peak, |peak, sample| peak.max(sample.abs()));
    }

    assert!(peak > 0.0);
}
