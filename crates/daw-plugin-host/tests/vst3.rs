//! What a VST3 plugin in a rack needs that no other format does.

use std::path::Path;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use daw_dsp::{
    AudioBuffers, AudioProcessor, EventBuffer, ProcessConfig, ProcessContext, TransportInfo,
};
use daw_model::{DeviceCategory, DeviceId, PluginStateRef, Tick, TimeSignature};
use daw_plugin_host::{NodeRequest, PluginAudioNode, PluginHost, PluginRack, RackChange};
use daw_vst3_test_plugin as plugin;
use plugin::Probe;
use tempfile::TempDir;

const DEVICE: DeviceId = DeviceId::new(1);
const CONFIG: ProcessConfig = ProcessConfig {
    sample_rate: 48_000.0,
    max_block_size: 512,
    input_channels: 2,
    output_channels: 2,
};

struct Bundle {
    _dir: TempDir,
    path: std::path::PathBuf,
    probe: Probe,
}

fn bundle() -> Bundle {
    let dir = TempDir::new().unwrap();
    let path = plugin::install(dir.path(), "test").unwrap();
    let probe = Probe::open(&path).unwrap();
    Bundle {
        _dir: dir,
        path,
        probe,
    }
}

fn request(bundle: &Path, plugin_id: &str) -> NodeRequest {
    NodeRequest {
        device: DEVICE,
        name: "Test".to_owned(),
        bundle: bundle.to_path_buf(),
        plugin_id: plugin_id.to_owned(),
        category: DeviceCategory::Effect,
        state: None,
        origin: PluginStateRef::default(),
        params: Vec::new(),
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

fn ready(rack: &mut PluginRack) -> Box<PluginAudioNode> {
    wait_for(rack, |change| match change {
        RackChange::Ready { mut node, .. } => {
            node.prepare(CONFIG);
            Some(node)
        }
        RackChange::Failed { reason, .. } => panic!("{reason}"),
        _ => None,
    })
}

fn failure(request: NodeRequest) -> String {
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![request]);
    wait_for(&mut rack, |change| match change {
        RackChange::Failed { reason, .. } => Some(reason),
        _ => None,
    })
}

#[test]
fn a_saved_delay_is_reported_at_the_first_activation() {
    let bundle = bundle();
    let mut wanted = request(&bundle.path, plugin::TWIN_GAIN);
    wanted.params = vec![(1, plugin::latency_value(128))];
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![wanted]);

    let node = ready(&mut rack);

    assert_eq!(node.latency_samples(), 128);
    assert_eq!(bundle.probe.live_objects(), 1);
    // The plugin's request for a restart while it was set up does not reach the rack.
    let quiet_until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < quiet_until {
        assert!(rack.poll().is_empty());
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn more_saved_values_than_a_block_holds_all_arrive() {
    let bundle = bundle();
    let mut wanted = request(&bundle.path, plugin::TWIN_GAIN);
    // IDs the plugin does not have also take a place in the list, which holds 1,024.
    wanted.params = (100..3099).map(|id| (id, 0.5)).collect();
    wanted.params.push((0, plugin::gain_value(-6.0)));
    let origin = wanted.origin.clone();
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![wanted]);

    let _node = ready(&mut rack);

    assert_eq!(
        rack.value(DEVICE, &origin, 0),
        Some(plugin::gain_value(-6.0))
    );
}

#[test]
fn a_value_is_shown_with_its_unit() {
    let bundle = bundle();
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![request(&bundle.path, plugin::TWIN_GAIN)]);
    let _node = ready(&mut rack);

    rack.show_texts(DEVICE, &[(0, Some(plugin::gain_value(-6.0)))]);

    let deadline = Instant::now() + Duration::from_secs(20);
    while rack.texts(DEVICE).next().is_none() {
        assert!(Instant::now() < deadline, "no text");
        rack.poll();
        sleep(Duration::from_millis(5));
    }
    assert_eq!(rack.texts(DEVICE).collect::<Vec<_>>(), [(0, "-6.0 dB")]);
}

#[test]
fn what_cannot_be_opened_says_why() {
    let bundle = bundle();

    let unknown = failure(request(&bundle.path, "not a class"));
    assert_eq!(unknown, "the bundle no longer offers it");

    let mut damaged = request(&bundle.path, plugin::TWIN_GAIN);
    damaged.state = Some(Arc::from(&b"not a preset"[..]));
    let damaged = failure(damaged);
    assert!(
        damaged.starts_with("its saved state could not be restored"),
        "{damaged}"
    );
    PluginHost::global()
        .flush(Instant::now() + Duration::from_secs(20))
        .unwrap();
    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn closing_the_rack_destroys_the_plugin() {
    let bundle = bundle();
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![request(&bundle.path, plugin::TWIN_GAIN)]);
    let node = ready(&mut rack);

    rack.set_wanted(Vec::new());
    drop(node);
    drop(rack);
    PluginHost::global()
        .flush(Instant::now() + Duration::from_secs(20))
        .unwrap();

    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn a_restart_loop_is_cut_off_after_three() {
    let bundle = bundle();
    let mut rack = PluginRack::new(CONFIG, None);
    rack.set_wanted(vec![request(&bundle.path, plugin::TWIN_RESTART_LOOP)]);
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
            block(node);
        }
        sleep(Duration::from_millis(5));
        if nodes >= 4 && quiet_until.is_none() {
            quiet_until = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    assert_eq!(nodes, 4);
    assert!(held.is_some(), "the plugin keeps running");
}

fn block(node: &mut PluginAudioNode) {
    let mut left = [0.5; 512];
    let mut right = [0.5; 512];
    let events = EventBuffer::new(0);
    let mut events_out = EventBuffer::new(16);
    let mut context = ProcessContext {
        num_frames: 512,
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
        events_in: &events,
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
}
