//! Plugin nodes in the live engine: flushing while idle, swapping in, and latency. A stand-in
//! node records what reaches it, so no plugin library is needed.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{SAMPLE_RATE, TestProject};
use daw_audio::{
    AudioEngine, EngineController, PluginNode, QueueSizes, engine_pair, offline_config,
};
use daw_dsp::{AudioBuffers, AudioProcessor, Event, EventBuffer, ProcessConfig, ProcessContext};
use daw_model::{
    DeviceCategory, DeviceId, DeviceInstance, DeviceKind, ExternalDevice, ExternalParam,
    OutputTarget, ParamId, PluginParamInfo, PluginStateRef, TrackId,
};

#[derive(Default)]
struct Seen {
    processed: Vec<f64>,
    flushed: Vec<f64>,
}

struct Recording {
    seen: Arc<Mutex<Seen>>,
    latency: u32,
}

fn values(events: &EventBuffer) -> impl Iterator<Item = f64> + '_ {
    events.as_slice().iter().filter_map(|event| match event {
        Event::ParamChange { value, .. } => Some(*value),
        _ => None,
    })
}

impl AudioProcessor for Recording {
    fn prepare(&mut self, _config: ProcessConfig) {}

    fn reset(&mut self) {}

    fn latency_samples(&self) -> u32 {
        self.latency
    }

    fn flush(&mut self, events_in: &EventBuffer) -> bool {
        self.seen.lock().unwrap().flushed.extend(values(events_in));
        true
    }

    fn process(&mut self, ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
        self.seen
            .lock()
            .unwrap()
            .processed
            .extend(values(ctx.events_in));
    }
}

struct Setup {
    project: TestProject,
    track: TrackId,
    device: DeviceId,
    controller: EngineController,
    engine: AudioEngine,
    seen: Arc<Mutex<Seen>>,
}

/// An effect from a plugin, with a parameter 0 stored as `value`.
fn add_plugin(project: &mut TestProject, track: TrackId, value: f64) -> DeviceId {
    let id = DeviceId::new(project.state.allocate_id());
    let info = PluginParamInfo {
        id: 0,
        name: "gain".to_owned(),
        module: String::new(),
        min: -100.0,
        max: 100.0,
        default: 0.0,
        step: None,
        read_only: false,
        hidden: false,
        automatable: true,
        modulatable: false,
    };
    let external = ExternalDevice {
        format: daw_model::PluginFormat::Clap,
        plugin_id: "test".to_owned(),
        plugin_name: "Test".to_owned(),
        vendor: String::new(),
        plugin_version: String::new(),
        category: DeviceCategory::Effect,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: [(
            0_u32,
            ExternalParam {
                info,
                value: Some(value),
            },
        )]
        .into_iter()
        .collect(),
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
    project
        .state
        .tracks
        .get_mut(&track)
        .unwrap()
        .device_chain
        .push(id);
    id
}

fn node(seen: &Arc<Mutex<Seen>>, latency: u32, generation: u64, value: f64) -> PluginNode {
    PluginNode {
        processor: Box::new(Recording {
            seen: Arc::clone(seen),
            latency,
        }),
        generation,
        params: BTreeMap::from([(0, value)]),
    }
}

fn setup(output_rate: u32, sizes: QueueSizes) -> Setup {
    let mut project = TestProject::new();
    let track = project.add_track(OutputTarget::Parent);
    let device = add_plugin(&mut project, track, 1.0);
    let (controller, engine) =
        engine_pair(offline_config(SAMPLE_RATE), output_rate, sizes).unwrap();
    Setup {
        project,
        track,
        device,
        controller,
        engine,
        seen: Arc::default(),
    }
}

impl Setup {
    fn sync(&mut self) {
        self.controller
            .sync(&self.project.state, &self.project.assets)
            .unwrap();
    }

    fn fill(&mut self) {
        self.engine.fill(&mut [0.0; 512], 2);
    }

    fn set(&mut self, value: f64) {
        self.controller
            .set_param(self.device, ParamId::Plugin(0), value);
    }
}

#[test]
fn a_value_changed_while_stopped_reaches_the_plugin() {
    for output_rate in [SAMPLE_RATE, 44_100] {
        let mut setup = setup(output_rate, QueueSizes::default());
        setup
            .controller
            .offer_plugin_node(setup.device, node(&setup.seen, 0, 0, 1.0));
        setup.sync();
        setup.set(2.0);

        setup.fill();

        let seen = setup.seen.lock().unwrap();
        assert_eq!(seen.flushed, [2.0], "{output_rate} Hz");
        assert!(seen.processed.is_empty());
    }
}

#[test]
fn a_bypassed_or_muted_plugin_is_flushed_while_playing() {
    for bypassed in [true, false] {
        let mut setup = setup(SAMPLE_RATE, QueueSizes::default());
        if bypassed {
            setup
                .project
                .state
                .devices
                .get_mut(&setup.device)
                .unwrap()
                .bypassed = true;
        } else {
            setup
                .project
                .state
                .tracks
                .get_mut(&setup.track)
                .unwrap()
                .mute = true;
        }
        setup
            .controller
            .offer_plugin_node(setup.device, node(&setup.seen, 0, 0, 1.0));
        setup.sync();
        setup.controller.play();
        setup.set(3.0);

        setup.fill();

        assert_eq!(
            setup.seen.lock().unwrap().flushed,
            [3.0],
            "bypassed {bypassed}"
        );
    }
}

#[test]
fn a_value_changed_before_the_node_arrived_is_sent_to_it() {
    let mut setup = setup(SAMPLE_RATE, QueueSizes::default());
    // The node was activated with an older value than the project has now.
    setup
        .controller
        .offer_plugin_node(setup.device, node(&setup.seen, 0, 0, -5.0));
    setup.sync();

    setup.fill();

    assert_eq!(setup.seen.lock().unwrap().flushed, [1.0]);
}

#[test]
fn a_node_swaps_in_and_its_latency_updates_compensation() {
    let mut setup = setup(SAMPLE_RATE, QueueSizes::default());
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 0);

    setup
        .controller
        .offer_plugin_node(setup.device, node(&setup.seen, 64, 0, 1.0));
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 64);

    // Another sync keeps the node, and a newer one replaces it.
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 64);
    setup
        .controller
        .offer_plugin_node(setup.device, node(&setup.seen, 32, 1, 1.0));
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 32);

    setup.controller.withdraw_plugin_node(setup.device);
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 0);
}

#[test]
fn a_full_queue_keeps_the_offered_node() {
    let mut setup = setup(
        SAMPLE_RATE,
        QueueSizes {
            commands: 1,
            ..QueueSizes::default()
        },
    );
    // Fills the only place.
    setup.controller.set_master_gain(0.0);
    setup
        .controller
        .offer_plugin_node(setup.device, node(&setup.seen, 64, 0, 1.0));
    setup.sync();
    assert_eq!(setup.controller.latency_samples(), 0);
    assert_eq!(Arc::strong_count(&setup.seen), 2, "the node was dropped");

    setup.fill();
    let assets = &setup.project.assets;
    setup
        .controller
        .maintain(&setup.project.state, assets)
        .unwrap();

    assert_eq!(setup.controller.latency_samples(), 64);
}
