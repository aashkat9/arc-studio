//! A plugin that hangs takes its thread with it, and another takes over. This test has a binary
//! of its own, because the plugin thread belongs to the whole process.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use daw_dsp::ProcessConfig;
use daw_model::{DeviceCategory, DeviceId, PluginStateRef};
use daw_plugin_host::{NodeRequest, PluginRack, RackChange, RackState, set_hang_limit};
#[cfg(target_os = "linux")]
use daw_test_plugins::VST3;
use daw_test_plugins::{Fault, TestPlugins, both_formats};
#[cfg(target_os = "linux")]
use daw_vst3_test_plugin::Probe;
use tempfile::TempDir;

const CONFIG: ProcessConfig = ProcessConfig {
    sample_rate: 48_000.0,
    max_block_size: 64,
    input_channels: 2,
    output_channels: 2,
};

/// Each device gets a copy of the library of its own, in a folder of its own.
fn request(
    plugins: &TestPlugins,
    dir: &Path,
    device: u64,
    (stem, plugin_id): (&str, &str),
) -> NodeRequest {
    NodeRequest {
        device: DeviceId::new(device),
        name: stem.to_owned(),
        bundle: plugins.install(dir, &format!("{device}/{stem}")).unwrap(),
        plugin_id: plugin_id.to_owned(),
        category: DeviceCategory::Effect,
        state: None,
        origin: PluginStateRef::default(),
        params: Vec::new(),
        side_inputs: Vec::new(),
        has_editor: false,
    }
}

/// Polls, telling the rack again what is wanted after a loss, until `done`.
fn run_until(rack: &mut PluginRack, wanted: &[NodeRequest], done: impl Fn(&PluginRack) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut nodes = Vec::new();
    while !done(rack) {
        assert!(Instant::now() < deadline, "the rack did not get there");
        for change in rack.poll() {
            match change {
                RackChange::Ready { node, .. } => nodes.push(node),
                RackChange::Lost => {
                    nodes.clear();
                    rack.set_wanted(wanted.to_vec());
                }
                _ => {}
            }
        }
        sleep(Duration::from_millis(5));
    }
}

fn failed(rack: &PluginRack, device: u64) -> bool {
    matches!(
        rack.state(DeviceId::new(device)),
        Some(RackState::Failed { .. })
    )
}

fn loaded(rack: &PluginRack, device: u64) -> bool {
    matches!(
        rack.state(DeviceId::new(device)),
        Some(RackState::Loaded { .. })
    )
}

/// Both formats share the plugin thread that hangs.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn a_hung_plugin_does_not_stop_others_loading(plugins: &TestPlugins) {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    set_hang_limit(Duration::from_secs(3));
    let dir = TempDir::new().unwrap();
    let mut rack = PluginRack::new(CONFIG, None);

    // Hangs while being created, ahead of a good one in the queue.
    let mut wanted = vec![
        request(plugins, dir.path(), 1, plugins.fault(Fault::HangCreate)),
        request(plugins, dir.path(), 2, ("test", plugins.gain)),
    ];
    rack.set_wanted(wanted.clone());
    run_until(&mut rack, &wanted, |rack| {
        failed(rack, 1) && loaded(rack, 2)
    });

    // Hangs while saving its state.
    wanted.push(request(
        plugins,
        dir.path(),
        3,
        plugins.fault(Fault::HangSave),
    ));
    rack.set_wanted(wanted.clone());
    run_until(&mut rack, &wanted, |rack| loaded(rack, 3));
    rack.request_captures();
    run_until(&mut rack, &wanted, |rack| {
        failed(rack, 3) && loaded(rack, 2)
    });
}

both_formats!(a_hung_plugin_does_not_stop_others_loading);

/// The timers of a module outlive the thread they ran on, unless its plugin is what hung.
#[cfg(target_os = "linux")]
#[test]
fn a_timer_of_another_module_fires_after_a_hang() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    set_hang_limit(Duration::from_secs(3));
    let dir = TempDir::new().unwrap();
    let mut rack = PluginRack::new(CONFIG, None);
    let other = request(&VST3, dir.path(), 4, ("test", VST3.gain));
    let mut wanted = vec![other.clone()];
    rack.set_wanted(wanted.clone());
    run_until(&mut rack, &wanted, |rack| loaded(rack, 4));
    let probe = Probe::open(&other.bundle).unwrap();
    assert_eq!(probe.module_timer(), 0);

    wanted.push(request(&VST3, dir.path(), 5, VST3.fault(Fault::HangCreate)));
    rack.set_wanted(wanted.clone());
    run_until(&mut rack, &wanted, |rack| {
        failed(rack, 5) && loaded(rack, 4)
    });

    let _ = probe.take_calls();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !probe.take_calls().iter().any(|call| call == "module.timer") {
        assert!(Instant::now() < deadline, "the timer no longer fires");
        sleep(Duration::from_millis(5));
    }
}
