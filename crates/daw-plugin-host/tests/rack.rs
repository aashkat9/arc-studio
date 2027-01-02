//! The rack: loading in the background, getting nodes back, restarts, markers and timers.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use daw_clap_test_plugin::perform;
use daw_dsp::{
    AudioBuffers, AudioProcessor, Event, EventBuffer, ProcessConfig, ProcessContext, TransportInfo,
};
use daw_model::{
    DeviceCategory, DeviceId, NoteSupport, ParamId, PluginStateRef, Tick, TimeSignature,
};
use daw_plugin_host::{
    NodeRequest, PluginAudioNode, PluginEdit, PluginHost, PluginRack, RackChange, RackState,
};
use daw_test_plugins::{CLAP, Fault, TestPlugins, VST3, both_formats};
use daw_vst3_test_plugin::{HandlerCall, Probe};
use tempfile::TempDir;

const FRAMES: usize = 512;
const DEVICE: DeviceId = DeviceId::new(1);
const CONFIG: ProcessConfig = ProcessConfig {
    sample_rate: 48_000.0,
    max_block_size: FRAMES,
    input_channels: 2,
    output_channels: 2,
};

fn request(plugins: &TestPlugins, dir: &Path, stem: &str) -> NodeRequest {
    request_of(plugins, dir, stem, plugins.gain)
}

/// The gain that has `fault`.
fn faulty(plugins: &TestPlugins, dir: &Path, fault: Fault) -> NodeRequest {
    let (stem, plugin_id) = plugins.fault(fault);
    request_of(plugins, dir, stem, plugin_id)
}

fn request_of(plugins: &TestPlugins, dir: &Path, stem: &str, plugin_id: &str) -> NodeRequest {
    NodeRequest {
        device: DEVICE,
        name: "Test".to_owned(),
        bundle: plugins.install(dir, stem).unwrap(),
        plugin_id: plugin_id.to_owned(),
        category: DeviceCategory::Effect,
        state: None,
        origin: PluginStateRef::default(),
        // No delay, so output is in the same block as its input.
        params: vec![(plugins.latency_param(), plugins.latency_value(0))],
        side_inputs: Vec::new(),
        has_editor: false,
    }
}

/// Polls until `pick` takes a change.
fn wait_for<T>(rack: &mut PluginRack, mut pick: impl FnMut(RackChange) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(found) = rack.poll().into_iter().find_map(&mut pick) {
            return found;
        }
        assert!(Instant::now() < deadline, "the rack did not answer");
        sleep(Duration::from_millis(5));
    }
}

fn ready(rack: &mut PluginRack) -> (Box<PluginAudioNode>, u64) {
    wait_for(rack, |change| match change {
        RackChange::Ready {
            mut node,
            generation,
            ..
        } => {
            node.prepare(CONFIG);
            Some((node, generation))
        }
        _ => None,
    })
}

fn process(node: &mut PluginAudioNode, events: &EventBuffer) -> f32 {
    let mut left = vec![0.5; FRAMES];
    let mut right = vec![0.5; FRAMES];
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
    node.process(
        &mut context,
        &mut AudioBuffers {
            side: &[],
            left: &mut left,
            right: &mut right,
        },
    );
    left[0]
}

fn rack() -> PluginRack {
    PluginRack::new(CONFIG, None)
}

fn a_slow_plugin_does_not_block_the_caller(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = faulty(plugins, dir.path(), Fault::Slow);
    let mut rack = rack();

    let started = Instant::now();
    rack.set_wanted(vec![request]);
    assert!(rack.poll().is_empty());
    assert!(started.elapsed() < Duration::from_millis(100));
    assert_eq!(rack.state(DEVICE), Some(RackState::Loading));

    let (mut node, _) = ready(&mut rack);
    assert_eq!(process(&mut node, &EventBuffer::new(0)), 0.5);
}

fn a_dropped_node_is_activated_again_with_the_same_instance(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut request = request(plugins, dir.path(), "test");
    request.state = Some(Arc::from(plugins.state(plugins.gain, 0.0, 0, true)));
    let mut rack = rack();
    rack.set_wanted(vec![request]);
    let (node, first) = ready(&mut rack);

    drop(node);
    let (mut node, second) = ready(&mut rack);

    assert!(second > first);
    let level = process(&mut node, &EventBuffer::new(0));
    assert!((level + 0.5).abs() < 1e-6, "{level}");
}

fn a_device_no_longer_wanted_is_withdrawn(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Slow)]);

    rack.set_wanted(Vec::new());

    assert_eq!(rack.state(DEVICE), None);
    let changes = rack.poll();
    assert!(matches!(
        changes[..],
        [RackChange::Withdraw { device: DEVICE }]
    ));
    // Whatever the plugin thread answers about it is ignored.
    sleep(Duration::from_millis(1500));
    assert!(rack.poll().is_empty());
}

fn a_latency_change_restarts_and_reports_the_new_latency(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = request(plugins, dir.path(), "test");
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (mut node, _) = ready(&mut rack);
    let mut events = EventBuffer::new(1);
    events
        .push(Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(1),
            value: plugins.latency_value(128),
        })
        .unwrap();
    // The rack's request is what the engine holds too.
    // Installing again would overwrite the loaded library.
    let mut changed = request.clone();
    changed.params = vec![(plugins.latency_param(), plugins.latency_value(128))];
    rack.set_wanted(vec![changed]);

    process(&mut node, &events);
    wait_for(&mut rack, |change| {
        matches!(change, RackChange::Withdraw { .. }).then_some(())
    });
    drop(node);
    let (node, _) = ready(&mut rack);

    assert_eq!(node.latency_samples(), 128);
}

fn a_restart_loop_is_cut_off_after_three(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::RestartLoop)]);
    let mut held = None;
    let mut nodes = 0;

    // Long enough for more restarts after the last allowed one, however busy the thread is.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut quiet_until = None;
    while quiet_until.is_none_or(|until| Instant::now() < until) {
        assert!(Instant::now() < deadline, "only {nodes} nodes");
        for change in rack.poll() {
            match change {
                RackChange::Ready { mut node, .. } => {
                    node.prepare(CONFIG);
                    nodes += 1;
                    held = Some(node);
                }
                RackChange::Withdraw { .. } => held = None,
                RackChange::Failed { reason, .. } => panic!("{reason}"),
                _ => {}
            }
        }
        if let Some(node) = held.as_mut() {
            process(node, &EventBuffer::new(0));
        }
        sleep(Duration::from_millis(5));
        if nodes >= 4 && quiet_until.is_none() {
            quiet_until = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    assert_eq!(nodes, 4);
    assert!(held.is_some(), "the plugin keeps running");
}

fn the_marker_is_written_during_a_load_and_removed_after(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let marker: PathBuf = dir.path().join("loading-plugin");
    let mut rack = PluginRack::new(CONFIG, Some(marker.clone()));
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Slow)]);

    let deadline = Instant::now() + Duration::from_secs(30);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "no marker");
        sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "1");
    ready(&mut rack);

    assert!(!marker.exists());
}

fn a_new_marker_file_also_names_an_instance_that_was_already_open(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let marker = dir.path().join("moved");
    let mut rack = PluginRack::new(CONFIG, Some(dir.path().join("first")));
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Slow)]);
    let (node, _) = ready(&mut rack);

    rack.set_marker(Some(marker.clone()));
    drop(node);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "no marker");
        rack.poll();
        sleep(Duration::from_millis(5));
    }
    ready(&mut rack);
}

fn a_plugin_that_cannot_load_is_reported_once_and_can_be_retried(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut broken = request(plugins, dir.path(), "test");
    broken.plugin_id = "arc.test.none".to_owned();
    let mut rack = rack();
    rack.set_wanted(vec![broken]);
    let failed = |change| matches!(change, RackChange::Failed { .. }).then_some(());

    wait_for(&mut rack, failed);
    assert!(rack.poll().is_empty());
    assert!(matches!(rack.state(DEVICE), Some(RackState::Failed { .. })));

    rack.retry(DEVICE);
    wait_for(&mut rack, failed);
}

/// Plays until the gain, which its timer turns down, is at -6 dB.
fn wait_until_turned_down(node: &mut PluginAudioNode, what: &str) {
    let turned_down = 0.5 * 10.0_f32.powf(-6.0 / 20.0);
    let deadline = Instant::now() + Duration::from_secs(30);
    while (process(node, &EventBuffer::new(0)) - turned_down).abs() > 1e-6 {
        assert!(Instant::now() < deadline, "{what}");
        sleep(Duration::from_millis(5));
    }
}

/// A CLAP plugin asks the host; a VST3 plugin without a window asks its factory's run loop.
fn a_plugin_timer_fires(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (stem, plugin_id) = plugins.timer();
    let mut rack = rack();
    rack.set_wanted(vec![request_of(plugins, dir.path(), stem, plugin_id)]);
    let (mut node, _) = ready(&mut rack);

    wait_until_turned_down(&mut node, "the timer never fired");
}

#[test]
fn a_clap_plugin_timer_fires() {
    a_plugin_timer_fires(&CLAP);
}

// On Windows, a VST3 plugin has Windows' own timers.
#[cfg(target_os = "linux")]
#[test]
fn a_vst3_plugin_timer_fires() {
    a_plugin_timer_fires(&VST3);
}

#[cfg(target_os = "linux")]
fn a_plugin_is_told_about_its_file_descriptor_until_it_unregisters_it(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (stem, plugin_id) = plugins.descriptor();
    let mut rack = rack();
    rack.set_wanted(vec![request_of(plugins, dir.path(), stem, plugin_id)]);
    let (mut node, _) = ready(&mut rack);

    wait_until_turned_down(&mut node, "the plugin was not told");
    // There is more to read, but the plugin no longer wants to know.
    sleep(Duration::from_millis(100));
    let turned_down = 0.5 * 10.0_f32.powf(-6.0 / 20.0);
    assert!((process(&mut node, &EventBuffer::new(0)) - turned_down).abs() < 1e-6);
}

#[cfg(target_os = "linux")]
both_formats!(a_plugin_is_told_about_its_file_descriptor_until_it_unregisters_it);

fn a_reopened_plugin_gets_a_new_generation(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut request = request(plugins, dir.path(), "test");
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (node, first) = ready(&mut rack);

    // Loading a state replaces the instance. The engine must not take the two for one node.
    request.origin.load += 1;
    rack.set_wanted(vec![request]);
    drop(node);
    let (_node, second) = ready(&mut rack);

    assert!(second > first, "{second} is not after {first}");
}

fn giving_up_on_a_flush_does_not_write_off_the_plugin_thread(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Slow)]);

    // The thread is busy loading, so it cannot answer in time.
    assert!(PluginHost::global().flush(Instant::now()).is_err());

    PluginHost::global()
        .flush(Instant::now() + Duration::from_secs(60))
        .unwrap();
}

fn loaded(rack: &mut PluginRack) {
    drop(ready(rack));
}

fn captured(rack: &mut PluginRack) -> Arc<[u8]> {
    wait_for(rack, |change| match change {
        RackChange::Captured { state, .. } => Some(state),
        _ => None,
    })
}

/// Sets the gain the way a playing engine does.
fn turn_gain(node: &mut PluginAudioNode, value: f64) {
    let mut events = EventBuffer::new(16);
    events
        .push(Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(0),
            value,
        })
        .unwrap();
    process(node, &events);
}

fn a_capture_holds_what_the_plugin_changed_itself(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::SelfEdit)]);
    let (mut node, _) = ready(&mut rack);

    turn_gain(&mut node, plugins.gain_value(-12.0));
    wait_for(&mut rack, |change| {
        matches!(change, RackChange::Dirty).then_some(())
    });
    rack.request_captures();

    assert_eq!(
        &*captured(&mut rack),
        plugins
            .state(plugins.fault(Fault::SelfEdit).1, -12.0, 0, true)
            .as_slice()
    );
}

fn closing_an_instance_captures_it_first(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![request(plugins, dir.path(), "test")]);
    let (mut node, _) = ready(&mut rack);
    turn_gain(&mut node, plugins.gain_value(-12.0));

    rack.set_wanted(Vec::new());
    drop(node);

    assert_eq!(
        &*captured(&mut rack),
        plugins.state(plugins.gain, -12.0, 0, false).as_slice()
    );
}

fn reopening_at_once_gets_the_captured_state(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = request(plugins, dir.path(), "test");
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (mut node, _) = ready(&mut rack);
    turn_gain(&mut node, plugins.gain_value(-12.0));
    drop(node);

    rack.set_wanted(Vec::new());
    rack.set_wanted(vec![request]);
    loaded(&mut rack);

    let gain = rack.value(DEVICE, &PluginStateRef::default(), 0);
    assert_eq!(gain, Some(plugins.gain_value(-12.0)));
}

fn new_state_bytes_alone_do_not_reload(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut request = request(plugins, dir.path(), "test");
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    loaded(&mut rack);

    request.state = Some(Arc::from(plugins.state(plugins.gain, -6.0, 0, false)));
    rack.set_wanted(vec![request]);

    assert!(matches!(rack.state(DEVICE), Some(RackState::Loaded { .. })));
}

fn parameter_values_are_known_after_activation(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut request = request(plugins, dir.path(), "test");
    request.state = Some(Arc::from(plugins.state(plugins.gain, -6.0, 32, false)));
    let mut rack = rack();
    rack.set_wanted(vec![request]);
    loaded(&mut rack);

    assert_eq!(
        rack.value(DEVICE, &PluginStateRef::default(), 0),
        Some(plugins.gain_value(-6.0))
    );
    assert_eq!(
        rack.value(DEVICE, &PluginStateRef::default(), 1),
        Some(0.0),
        "the set value, not the state's"
    );
}

fn opening_with_a_state_does_not_report_dirty(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut request = faulty(plugins, dir.path(), Fault::SelfEdit);
    request.state = Some(Arc::from(plugins.state(&request.plugin_id, -6.0, 0, false)));
    let mut rack = rack();
    rack.set_wanted(vec![request]);
    loaded(&mut rack);

    sleep(Duration::from_millis(100));

    assert!(rack.poll().is_empty());
}

// CLAP only: it is scripted through the CLAP library.
#[test]
fn edits_arrive_in_order_from_a_block_and_from_a_flush() {
    let dir = TempDir::new().unwrap();
    let request = request(&CLAP, dir.path(), "editor");
    let bundle = request.bundle.clone();
    let mut rack = rack();
    rack.set_wanted(vec![request]);
    let (mut node, _) = ready(&mut rack);
    let commands = "begin 0\nvalue 0 -3\nquiet 0 -4\nend 0";
    let value = |value, recorded| PluginEdit::Value {
        param: 0,
        value,
        recorded,
    };
    let expected = [
        PluginEdit::Begin { param: 0 },
        value(-3.0, true),
        value(-4.0, false),
        PluginEdit::End { param: 0 },
    ]
    .map(|edit| (DEVICE, edit));

    perform(&bundle, commands).unwrap();
    process(&mut node, &EventBuffer::new(0));
    assert_eq!(rack.take_edits(), expected);

    perform(&bundle, commands).unwrap();
    node.flush(&EventBuffer::new(0));
    assert_eq!(rack.take_edits(), expected);
    assert!(rack.take_edits().is_empty());
}

fn a_plugin_is_read_after_edits_were_lost(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Flood)]);
    let (mut node, _) = ready(&mut rack);

    // VST3 reports each parameter once a block, so it takes two to fill the queue.
    for _ in 0..3 {
        process(&mut node, &EventBuffer::new(0));
    }

    assert_eq!(rack.take_edits().len(), 1024);
    let values = wait_for(&mut rack, |change| match change {
        RackChange::Rescanned { values, .. } => Some(values),
        _ => None,
    });
    assert_eq!(values[0], (0, plugins.gain_value(0.0)));
}

fn a_plugin_that_takes_far_too_long_is_named(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![faulty(plugins, dir.path(), Fault::Burn)]);
    let (mut node, _) = ready(&mut rack);
    assert_eq!(rack.slow_plugin(), None);

    process(&mut node, &EventBuffer::new(1));

    assert_eq!(rack.slow_plugin().as_deref(), Some("Test"));
    assert_eq!(rack.slow_plugin(), None);
}

both_formats!(
    a_slow_plugin_does_not_block_the_caller,
    a_dropped_node_is_activated_again_with_the_same_instance,
    a_device_no_longer_wanted_is_withdrawn,
    a_latency_change_restarts_and_reports_the_new_latency,
    a_restart_loop_is_cut_off_after_three,
    the_marker_is_written_during_a_load_and_removed_after,
    a_new_marker_file_also_names_an_instance_that_was_already_open,
    a_plugin_that_cannot_load_is_reported_once_and_can_be_retried,
    a_reopened_plugin_gets_a_new_generation,
    giving_up_on_a_flush_does_not_write_off_the_plugin_thread,
    a_capture_holds_what_the_plugin_changed_itself,
    closing_an_instance_captures_it_first,
    reopening_at_once_gets_the_captured_state,
    new_state_bytes_alone_do_not_reload,
    parameter_values_are_known_after_activation,
    opening_with_a_state_does_not_report_dirty,
    a_plugin_is_read_after_edits_were_lost,
    a_plugin_that_takes_far_too_long_is_named,
);

// VST3 only: what its plugins tell the host through their handler.

/// A rack with the gain loaded, and the test's hand on the plugin's handler.
struct Handled {
    rack: PluginRack,
    node: Box<PluginAudioNode>,
    probe: Probe,
    _dir: TempDir,
}

/// Waits until the plugin thread has done everything asked so far.
fn settle() {
    PluginHost::global()
        .flush(Instant::now() + Duration::from_secs(20))
        .unwrap();
}

/// The handler is the newest plugin's, so these tests take turns.
static HANDLER: Mutex<()> = Mutex::new(());

fn handled() -> (MutexGuard<'static, ()>, Handled) {
    let turn = HANDLER.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = TempDir::new().unwrap();
    let mut request = request(&VST3, dir.path(), "test");
    // A restart must keep the delay the plugin's window set.
    request.params = Vec::new();
    let probe = Probe::open(&request.bundle).unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![request]);
    let (node, _) = ready(&mut rack);
    let handled = Handled {
        rack,
        node,
        probe,
        _dir: dir,
    };
    (turn, handled)
}

#[test]
fn a_gesture_in_a_vst3_window_reaches_the_rack_as_one() {
    let (_turn, mut plugin) = handled();
    let value = daw_vst3_test_plugin::GESTURE_VALUE;

    plugin.rack.show_texts(DEVICE, &[(0, Some(value))]);
    settle();
    process(&mut plugin.node, &EventBuffer::new(0));

    let expected = [
        PluginEdit::Begin { param: 0 },
        PluginEdit::Value {
            param: 0,
            value,
            recorded: true,
        },
        PluginEdit::End { param: 0 },
    ]
    .map(|edit| (DEVICE, edit));
    assert_eq!(plugin.rack.take_edits(), expected);
}

#[test]
fn a_dirty_vst3_plugin_marks_the_project() {
    let (_turn, mut plugin) = handled();

    plugin.probe.handler(HandlerCall::Dirty, 0, 0.0);

    wait_for(&mut plugin.rack, |change| {
        matches!(change, RackChange::Dirty).then_some(())
    });
}

#[test]
fn a_vst3_latency_change_restarts_once() {
    let (_turn, mut plugin) = handled();

    let latency = daw_vst3_test_plugin::latency_value(128);
    plugin.probe.handler(HandlerCall::Perform, 1, latency);
    settle();
    process(&mut plugin.node, &EventBuffer::new(0));
    wait_for(&mut plugin.rack, |change| {
        matches!(change, RackChange::Withdraw { .. }).then_some(())
    });
    drop(plugin.node);
    let (node, _) = ready(&mut plugin.rack);

    assert_eq!(node.latency_samples(), 128);
    sleep(Duration::from_millis(500));
    assert!(plugin.rack.poll().is_empty());
}

#[test]
fn changed_texts_of_a_vst3_plugin_are_read_again() {
    let (_turn, mut plugin) = handled();
    let shown = [(0, Some(0.25))];
    let asked = |plugin: &Handled| {
        let calls = plugin.probe.take_calls();
        calls.iter().filter(|call| *call == "twin.text").count()
    };

    plugin.rack.show_texts(DEVICE, &shown);
    settle();
    assert_eq!(asked(&plugin), 1);

    // `kParamTitlesChanged`
    plugin.probe.handler(HandlerCall::Restart, 1 << 4, 0.0);
    wait_for(&mut plugin.rack, |change| {
        matches!(change, RackChange::Rescanned { .. }).then_some(())
    });
    plugin.rack.show_texts(DEVICE, &shown);
    settle();

    assert_eq!(asked(&plugin), 1);
}

#[test]
fn a_plugin_that_changes_its_answer_is_heard() {
    let dir = TempDir::new().unwrap();
    let mut rack = rack();
    rack.set_wanted(vec![request_of(&CLAP, dir.path(), "overlap", CLAP.synth)]);
    let (mut node, _) = ready(&mut rack);
    assert_eq!(node.note_support(), NoteSupport::Overlapping);

    // The test synth gives up overlapping notes on controller 119.
    let mut events = EventBuffer::new(1);
    events
        .push(Event::MidiCc {
            offset: 0,
            channel: 0,
            controller: 119,
            value: 0,
        })
        .unwrap();
    process(&mut node, &events);

    let support = wait_for(&mut rack, |change| match change {
        RackChange::NoteSupport { support, .. } => Some(support),
        _ => None,
    });
    assert_eq!(support, NoteSupport::Ids);
    assert!(matches!(
        rack.state(DEVICE),
        Some(RackState::Loaded {
            note_support: NoteSupport::Ids,
            ..
        })
    ));
}

/// "Side Input" with a stereo side input and no delay.
fn side_request(plugins: &TestPlugins, dir: &Path) -> NodeRequest {
    let (stem, plugin_id) = plugins.side_input(2);
    request_of(plugins, dir, stem, plugin_id)
}

fn connected(request: &NodeRequest) -> NodeRequest {
    let mut request = request.clone();
    request.side_inputs = vec![1];
    request
}

/// The switches the plugin was told of, in order. An activation that is done twice, as VST3
/// ones may be, counts once.
fn switches(plugins: &TestPlugins, bundle: &Path) -> Vec<String> {
    let mut calls = plugins.calls(bundle);
    calls.retain(|call| call.starts_with("side "));
    calls.dedup();
    calls
}

fn withdrawn(rack: &mut PluginRack) {
    wait_for(rack, |change| {
        matches!(change, RackChange::Withdraw { .. }).then_some(())
    });
}

fn restarted(rack: &mut PluginRack, node: Box<PluginAudioNode>) -> Box<PluginAudioNode> {
    withdrawn(rack);
    drop(node);
    ready(rack).0
}

fn connecting_an_input_restarts_the_plugin_once_and_keeps_its_settings(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = side_request(plugins, dir.path());
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (node, _) = ready(&mut rack);
    assert_eq!(switches(plugins, &request.bundle), ["side off"]);
    let delay = (plugins.latency_param(), plugins.latency_value(0));

    rack.set_wanted(vec![connected(&request)]);
    let _node = restarted(&mut rack, node);

    assert_eq!(switches(plugins, &request.bundle), ["side off", "side on"]);
    assert_eq!(
        rack.value(DEVICE, &request.origin, delay.0),
        Some(delay.1),
        "its values stay"
    );
    assert!(
        !plugins
            .calls(&request.bundle)
            .iter()
            .any(|call| call == "plugin destroyed"),
        "the instance stays"
    );
}

fn another_source_does_not_restart_it(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = connected(&side_request(plugins, dir.path()));
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (_node, _) = ready(&mut rack);

    // Which track feeds it is the engine's business: the list is the same.
    rack.set_wanted(vec![request]);

    assert!(rack.poll().is_empty());
}

fn switching_often_is_not_limited(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = side_request(plugins, dir.path());
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (mut node, _) = ready(&mut rack);

    for _ in 0..5 {
        rack.set_wanted(vec![connected(&request)]);
        node = restarted(&mut rack, node);
        rack.set_wanted(vec![request.clone()]);
        node = restarted(&mut rack, node);
    }

    assert_eq!(switches(plugins, &request.bundle).len(), 11);
}

fn an_input_connected_while_loading_ends_up_on(plugins: &TestPlugins) {
    let dir = TempDir::new().unwrap();
    let request = side_request(plugins, dir.path());
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);

    rack.set_wanted(vec![connected(&request)]);
    // The node it was loading with and the withdrawal may come in one poll.
    let mut node = None;
    wait_for(&mut rack, |change| match change {
        RackChange::Ready { node: loaded, .. } => {
            node = Some(loaded);
            None
        }
        RackChange::Withdraw { .. } => Some(()),
        _ => None,
    });
    drop(node);
    let (node, _) = ready(&mut rack);
    assert_eq!(switches(plugins, &request.bundle), ["side off", "side on"]);

    // And while it restarts: the next activation is sent with what is wanted by then.
    rack.set_wanted(vec![request.clone()]);
    withdrawn(&mut rack);
    rack.set_wanted(vec![connected(&request)]);
    drop(node);
    let (_node, _) = ready(&mut rack);
    assert_eq!(switches(plugins, &request.bundle), ["side off", "side on"]);
    assert!(rack.poll().is_empty(), "no further restart");
}

#[test]
fn a_clap_plugin_without_switches_never_restarts() {
    let dir = TempDir::new().unwrap();
    let (stem, plugin_id) = CLAP.side_input_without_switch();
    let request = request_of(&CLAP, dir.path(), stem, plugin_id);
    let mut rack = rack();
    rack.set_wanted(vec![request.clone()]);
    let (_node, _) = ready(&mut rack);

    rack.set_wanted(vec![connected(&request)]);

    assert!(rack.poll().is_empty());
    assert!(switches(&CLAP, &request.bundle).is_empty());
}

both_formats!(
    connecting_an_input_restarts_the_plugin_once_and_keeps_its_settings,
    another_source_does_not_restart_it,
    switching_often_is_not_limited,
    an_input_connected_while_loading_ends_up_on,
);
