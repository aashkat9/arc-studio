//! Runs the test plugins through the plugin thread.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use daw_dsp::{
    AudioBuffers, AudioProcessor, Event, EventBuffer, PlayedNoteId, ProcessConfig, ProcessContext,
    SideBuffer, TransportInfo,
};
use daw_model::{DeviceCategory, DeviceId, NoteSupport, ParamId, Tick, TimeSignature};
use daw_plugin_host::{NodeHealth, NodeRequest, PluginAudioNode, PluginHost, PluginHostError};
use daw_test_plugins::{CLAP, Fault, TestPlugins, VST3, both_formats};
use tempfile::TempDir;

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const FRAMES: usize = 512;

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

struct Bundle {
    path: PathBuf,
    _dir: TempDir,
}

/// The test plugins under `stem`, which for CLAP picks a fault.
fn bundle(plugins: &TestPlugins, stem: &str) -> Bundle {
    let dir = TempDir::new().unwrap();
    let path = plugins.install(dir.path(), stem).unwrap();
    Bundle { path, _dir: dir }
}

fn request(plugins: &TestPlugins, bundle: &Bundle, plugin_id: &str) -> NodeRequest {
    NodeRequest {
        device: DeviceId::new(1),
        name: "Test".to_owned(),
        bundle: bundle.path.clone(),
        plugin_id: plugin_id.to_owned(),
        category: if plugin_id == plugins.synth {
            DeviceCategory::Generator
        } else {
            DeviceCategory::Effect
        },
        state: None,
        origin: Default::default(),
        params: Vec::new(),
        side_inputs: Vec::new(),
        has_editor: false,
    }
}

fn create(request: NodeRequest) -> Result<(Box<PluginAudioNode>, NodeHealth), PluginHostError> {
    let config = ProcessConfig {
        sample_rate: 48_000.0,
        max_block_size: FRAMES,
        input_channels: 2,
        output_channels: 2,
    };
    let (mut node, health) = PluginHost::global().create(request, config, deadline())?;
    node.prepare(config);
    Ok((node, health))
}

/// A gain with no delay, so its output is in the same block as its input.
fn gain(plugins: &TestPlugins, bundle: &Bundle, plugin_id: &str) -> NodeRequest {
    let mut request = request(plugins, bundle, plugin_id);
    request.params = vec![(plugins.latency_param(), plugins.latency_value(0))];
    request
}

struct Block {
    left: Vec<f32>,
    right: Vec<f32>,
}

fn process(node: &mut PluginAudioNode, input: f32, events: &EventBuffer) -> Block {
    process_with(node, input, &[], events)
}

fn process_with(
    node: &mut PluginAudioNode,
    input: f32,
    side: &[SideBuffer],
    events: &EventBuffer,
) -> Block {
    let mut block = Block {
        left: vec![input; FRAMES],
        right: vec![input; FRAMES],
    };
    let mut events_out = EventBuffer::new(16);
    let mut context = ProcessContext {
        num_frames: FRAMES,
        sample_rate: 48_000.0,
        steady_time_samples: 0,
        transport: TransportInfo {
            playing: true,
            tempo_bpm: 120.0,
            tick_pos: Tick(0),
            seconds: 0.0,
            bar_start: Tick(0),
            bar_number: 0,
            time_signature: TimeSignature::new(4, 4).unwrap(),
            loop_range: None,
        },
        events_in: events,
        events_out: &mut events_out,
    };
    let mut buffers = AudioBuffers {
        side,
        left: &mut block.left,
        right: &mut block.right,
    };
    assert_no_alloc(|| node.process(&mut context, &mut buffers));
    block
}

fn silence() -> EventBuffer {
    EventBuffer::new(0)
}

fn processing_a_node_does_not_allocate(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let (mut node, health) = create(gain(plugins, &bundle, plugins.gain)).unwrap();
    let mut events = EventBuffer::new(4);
    events
        .push(Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(0),
            value: plugins.gain_value(-6.0),
        })
        .unwrap();

    let mut last = 0.0;
    for _ in 0..100 {
        last = process(&mut node, 0.5, &events).left[0];
    }

    assert!(
        (last - 0.5 * 10.0_f32.powf(-6.0 / 20.0)).abs() < 1e-6,
        "{last}"
    );
    assert!(!health.had_bad_block());
}

fn saved_values_reach_the_plugin_before_activation(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let mut request = request(plugins, &bundle, plugins.gain);
    request.params = vec![(plugins.latency_param(), plugins.latency_value(128))];

    let (node, _) = create(request).unwrap();

    assert_eq!(node.latency_samples(), 128);
    assert_eq!(node.tail_samples(), 1000);
}

fn a_state_is_loaded_and_bad_bytes_are_refused(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let mut inverted = request(plugins, &bundle, plugins.gain);
    inverted.state = Some(Arc::from(plugins.state(plugins.gain, 0.0, 0, true)));

    let (mut node, _) = create(inverted.clone()).unwrap();
    let level = process(&mut node, 0.5, &silence()).left[0];
    assert!((level + 0.5).abs() < 1e-6, "{level}");

    inverted.state = Some(Arc::from(&b"junk"[..]));
    assert!(matches!(create(inverted), Err(PluginHostError::State(_))));
}

fn a_plugin_the_bundle_does_not_offer_is_not_found(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    assert!(matches!(
        create(request(plugins, &bundle, "arc.test.none")),
        Err(PluginHostError::NotFound)
    ));
}

fn a_note_sounds_at_its_frame(plugins: &TestPlugins) {
    sounds_at_its_frame(plugins, "test");
}

/// CLAP only: a VST3 event input has no dialects to choose between.
#[test]
fn a_clap_port_that_takes_only_midi_gets_notes() {
    sounds_at_its_frame(&CLAP, "midionly");
}

fn sounds_at_its_frame(plugins: &TestPlugins, stem: &str) {
    let bundle = bundle(plugins, stem);
    let (mut node, _) = create(request(plugins, &bundle, plugins.synth)).unwrap();
    assert!(node.receives_midi());
    let mut events = EventBuffer::new(1);
    events
        .push(Event::NoteOn {
            offset: 100,
            channel: 0,
            key: 69,
            velocity: 127,
            id: PlayedNoteId::FIRST,
        })
        .unwrap();

    let block = process(&mut node, 0.0, &events);

    assert!(
        block.left[..100].iter().all(|&sample| sample == 0.0),
        "{stem}"
    );
    assert_eq!(block.left[100], 0.25, "{stem}");
    assert_eq!(block.right, block.left, "{stem}");
    assert_eq!(node.tail_samples(), 480);
}

fn nan_output_is_silenced_and_the_node_fails_after_ten_blocks(plugins: &TestPlugins) {
    let (stem, plugin_id) = plugins.fault(Fault::Nan);
    let bundle = bundle(plugins, stem);
    let (mut node, health) = create(gain(plugins, &bundle, plugin_id)).unwrap();

    for _ in 0..10 {
        let block = process(&mut node, 0.5, &silence());
        assert!(block.left.iter().all(|&sample| sample == 0.0));
    }

    assert!(health.had_bad_block());
    // Failed: an effect now passes its input on.
    assert_eq!(process(&mut node, 0.5, &silence()).left[0], 0.5);
}

fn a_flood_of_output_events_does_not_allocate(plugins: &TestPlugins) {
    let (stem, plugin_id) = plugins.fault(Fault::Flood);
    let bundle = bundle(plugins, stem);
    let (mut node, health) = create(gain(plugins, &bundle, plugin_id)).unwrap();

    for _ in 0..3 {
        process(&mut node, 0.5, &silence());
    }

    assert!(!health.had_bad_block());
}

fn dropping_a_node_destroys_the_instance(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let (node, _) = create(gain(plugins, &bundle, plugins.gain)).unwrap();
    drop(node);

    PluginHost::global().flush(deadline()).unwrap();
    let (mut node, _) = create(gain(plugins, &bundle, plugins.gain)).unwrap();

    assert_eq!(process(&mut node, 0.5, &silence()).left[0], 0.5);
}

fn a_flush_applies_parameter_changes_without_processing(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let (mut node, _) = create(gain(plugins, &bundle, plugins.gain)).unwrap();
    let mut events = EventBuffer::new(1);
    events
        .push(Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(0),
            value: plugins.gain_value(-6.0),
        })
        .unwrap();

    assert!(assert_no_alloc(|| node.flush(&silence())));
    assert!(assert_no_alloc(|| node.flush(&events)));

    let level = process(&mut node, 0.5, &silence()).left[0];
    assert!(
        (level - 0.5 * 10.0_f32.powf(-6.0 / 20.0)).abs() < 1e-6,
        "{level}"
    );
}

fn a_node_rings_until_its_plugin_has_been_quiet_for_a_second(plugins: &TestPlugins) {
    let bundle = bundle(plugins, "test");
    let (mut node, _) = create(gain(plugins, &bundle, plugins.gain)).unwrap();
    process(&mut node, 0.0, &silence());
    assert!(!node.is_ringing(), "silence in, nothing to use up");

    process(&mut node, 0.5, &silence());
    node.reset();
    assert!(node.is_ringing(), "it was just heard");

    // A second of audio is 94 blocks of 512.
    let mut blocks = 0;
    while node.is_ringing() && blocks < 1_000 {
        assert_no_alloc(|| node.drain());
        blocks += 1;
    }
    assert_eq!(blocks, 94);
}

both_formats!(
    processing_a_node_does_not_allocate,
    saved_values_reach_the_plugin_before_activation,
    a_state_is_loaded_and_bad_bytes_are_refused,
    a_plugin_the_bundle_does_not_offer_is_not_found,
    a_note_sounds_at_its_frame,
    nan_output_is_silenced_and_the_node_fails_after_ten_blocks,
    a_flood_of_output_events_does_not_allocate,
    dropping_a_node_destroys_the_instance,
    a_flush_applies_parameter_changes_without_processing,
    a_node_rings_until_its_plugin_has_been_quiet_for_a_second,
);

#[test]
fn a_plugin_says_how_it_takes_overlapping_notes() {
    for (plugins, stem, plugin_id, expected) in [
        (&CLAP, "test", CLAP.synth, NoteSupport::Ids),
        (&CLAP, "overlap", CLAP.synth, NoteSupport::Overlapping),
        (&CLAP, "midionly", CLAP.synth, NoteSupport::Midi),
        (&CLAP, "test", CLAP.gain, NoteSupport::None),
        (&VST3, "test", VST3.synth, NoteSupport::Ids),
        (&VST3, "test", VST3.gain, NoteSupport::None),
    ] {
        let bundle = bundle(plugins, stem);
        let (node, _) = create(request(plugins, &bundle, plugin_id)).unwrap();
        assert_eq!(node.note_support(), expected, "{stem} {plugin_id}");
    }
}

#[test]
fn the_overlapping_variant_ends_each_note_of_one_key_by_its_id() {
    let bundle = bundle(&CLAP, "overlap");
    let (mut node, _) = create(request(&CLAP, &bundle, CLAP.synth)).unwrap();
    let second = PlayedNoteId::FIRST.next();
    let note_on = |id| Event::NoteOn {
        offset: 0,
        channel: 0,
        key: 69,
        velocity: 127,
        id,
    };
    let note_off = |id| Event::NoteOff {
        offset: 0,
        channel: 0,
        key: 69,
        id,
    };
    let mut events = EventBuffer::new(2);
    events.push(note_on(PlayedNoteId::FIRST)).unwrap();
    events.push(note_on(second)).unwrap();
    assert_eq!(process(&mut node, 0.0, &events).left[0], 0.5);

    events.clear();
    events.push(note_off(PlayedNoteId::FIRST)).unwrap();
    process(&mut node, 0.0, &events);

    let left = process(&mut node, 0.0, &silence()).left;
    let peak = left.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
    assert!((0.2..=0.25).contains(&peak), "{peak}");
}

const SIDE_LEFT: f32 = 0.25;
const SIDE_RIGHT: f32 = -0.125;

fn side_buffer(port: u32) -> SideBuffer {
    SideBuffer {
        port,
        left: vec![SIDE_LEFT; FRAMES],
        right: vec![SIDE_RIGHT; FRAMES],
    }
}

/// "Side Input" with `channels`, `delay` frames and the inputs in `connected`.
fn side_request(
    plugins: &TestPlugins,
    channels: u32,
    delay: u32,
    connected: &[u32],
) -> (Bundle, NodeRequest) {
    let (stem, plugin_id) = plugins.side_input(channels);
    let bundle = bundle(plugins, stem);
    let mut request = request(plugins, &bundle, plugin_id);
    request.params = vec![(plugins.latency_param(), plugins.latency_value(delay))];
    request.side_inputs = connected.to_vec();
    (bundle, request)
}

fn the_side_signal_arrives(plugins: &TestPlugins) {
    let average = (SIDE_LEFT + SIDE_RIGHT) / 2.0;
    // The two channels past the second get silence, so four put out what two would.
    for (channels, left, right) in [
        (1, average, average),
        (2, SIDE_LEFT, SIDE_RIGHT),
        (4, SIDE_LEFT, SIDE_RIGHT),
    ] {
        let (_bundle, request) = side_request(plugins, channels, 0, &[1]);
        let (mut node, _) = create(request).unwrap();

        let block = process_with(&mut node, 0.5, &[side_buffer(1)], &silence());

        assert_eq!(block.left[FRAMES - 1], left, "{channels} channels");
        assert_eq!(block.right[FRAMES - 1], right, "{channels} channels");
    }
}

fn an_input_that_does_not_exist_is_ignored(plugins: &TestPlugins) {
    let (_bundle, request) = side_request(plugins, 2, 0, &[1, 7]);
    let (mut node, health) = create(request).unwrap();

    let sides = [side_buffer(1), side_buffer(7)];
    let block = process_with(&mut node, 0.5, &sides, &silence());

    assert_eq!(block.left[FRAMES - 1], SIDE_LEFT);
    assert!(!health.had_bad_block());
}

fn draining_sends_silence_to_the_side_input(plugins: &TestPlugins) {
    // One block of delay, so what a block is given comes out of the next.
    let delay = FRAMES as u32;
    let (_bundle, request) = side_request(plugins, 2, delay, &[1]);
    let (mut node, _) = create(request).unwrap();
    process_with(&mut node, 0.0, &[side_buffer(1)], &silence());
    let heard = process(&mut node, 0.0, &silence());
    assert_eq!(heard.left[FRAMES - 1], SIDE_LEFT);

    process_with(&mut node, 0.0, &[side_buffer(1)], &silence());
    node.drain();

    assert_eq!(process(&mut node, 0.0, &silence()).left[FRAMES - 1], 0.0);
}

both_formats!(
    the_side_signal_arrives,
    an_input_that_does_not_exist_is_ignored,
    draining_sends_silence_to_the_side_input,
);
