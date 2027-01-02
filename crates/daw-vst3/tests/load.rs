//! The host's public API against the test plugin.

mod common;

use common::{Bundle, CONFIG, id};
use daw_vst3::{BusDirection, BusKind, RenderMode, Tail, Transport, Vst3Error, Vst3Instance, Wake};
use daw_vst3_test_plugin as plugin;

#[test]
fn the_classes_of_a_bundle_are_listed() {
    let mut bundle = Bundle::new();

    let classes = bundle.module().classes();

    assert_eq!(classes.len(), 48, "controllers are not listed");
    let gain = &classes[0];
    assert_eq!(gain.id, id(plugin::GAIN));
    assert_eq!(gain.name, "Test Gain");
    assert_eq!(gain.vendor, "Arc Tests");
    assert_eq!(gain.version, "1.0.0");
    assert_eq!(gain.sub_categories, ["Fx", "Tools"]);
    assert_eq!(classes[9].id, id(plugin::WILD_COUNTS));
}

#[test]
fn two_paths_to_one_bundle_are_one_module() {
    let mut bundle = Bundle::new();
    let inner = std::fs::read_dir(bundle.path.join("Contents"))
        .unwrap()
        .flat_map(|folder| std::fs::read_dir(folder.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .next()
        .unwrap();

    bundle.module();
    bundle.modules.load(&inner).unwrap();

    assert_eq!(bundle.probe.take_calls(), ["factory.setHostContext"]);
}

fn no_wake() -> Wake {
    std::sync::Arc::new(|| {})
}

const CREATED: [&str; 7] = [
    "component.initialize",
    "controller.initialize",
    "controller.setComponentHandler",
    "component.connect",
    "controller.connect",
    "component.notify hello 42",
    "controller.setComponentState 0.5",
];
const CLOSED: [&str; 4] = [
    "component.disconnect",
    "controller.disconnect",
    "controller.terminate",
    "component.terminate",
];

#[test]
fn creating_and_closing_follow_the_standard() {
    let mut bundle = Bundle::new();
    let module = bundle.module();
    let _ = bundle.probe.take_calls();

    let gain = Vst3Instance::create(module, id(plugin::GAIN), RenderMode::Live, no_wake()).unwrap();
    assert!(gain.has_controller());
    assert_eq!(bundle.probe.take_calls(), CREATED);
    drop(gain);
    assert_eq!(bundle.probe.take_calls(), CLOSED);
    assert_eq!(bundle.probe.live_objects(), 0);

    drop(Vst3Instance::create(module, id(plugin::GAIN), RenderMode::Offline, no_wake()).unwrap());
    assert_eq!(bundle.probe.take_calls()[0], "component.setIoMode 2");
}

#[test]
fn one_object_is_terminated_once() {
    let mut bundle = Bundle::new();
    let module = bundle.module();
    let _ = bundle.probe.take_calls();

    let synth =
        Vst3Instance::create(module, id(plugin::SYNTH), RenderMode::Live, no_wake()).unwrap();
    assert!(synth.has_controller());
    drop(synth);

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "component.initialize",
            "controller.setComponentHandler",
            "component.terminate",
        ]
    );
    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn a_failed_initialize_is_never_terminated() {
    let mut bundle = Bundle::new();
    bundle.module();
    let _ = bundle.probe.take_calls();

    let error = bundle.create(plugin::FAILS_INIT).err().unwrap();

    assert!(matches!(error, Vst3Error::Create(_)), "{error}");
    assert_eq!(bundle.probe.take_calls(), ["component.initialize"]);
    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn a_controller_that_fails_to_initialize_is_left_out() {
    let mut bundle = Bundle::new();
    bundle.module();
    let _ = bundle.probe.take_calls();

    let instance = bundle.create(plugin::BROKEN_CONTROLLER).unwrap();
    assert!(!instance.has_controller());
    assert!(instance.params().is_empty());
    drop(instance);

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "component.initialize",
            "controller.initialize",
            "component.terminate",
        ]
    );
    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn a_plugin_without_a_controller_loads() {
    let mut bundle = Bundle::new();

    let instance = bundle.instance(plugin::NO_CONTROLLER);

    assert!(!instance.has_controller());
    assert!(instance.params().is_empty());
}

#[test]
fn an_unknown_class_is_an_error() {
    let mut bundle = Bundle::new();

    let error = bundle
        .create("00000000000000000000000000000000")
        .err()
        .unwrap();

    assert!(matches!(error, Vst3Error::UnknownClass(_)), "{error}");
}

#[test]
fn parameters_are_read() {
    let mut bundle = Bundle::new();

    let params = bundle.instance(plugin::GAIN).params();

    assert_eq!(params.len(), 4);
    let gain = &params[0];
    assert_eq!((gain.id, gain.name.as_str()), (0, "Gain"));
    assert_eq!(
        (gain.short_name.as_str(), gain.units.as_str()),
        ("Gain", "dB")
    );
    assert_eq!(gain.default, 0.5);
    assert!(gain.automatable && !gain.read_only && !gain.hidden && !gain.bypass);
    assert_eq!(params[1].step_count, 3);
    assert!(params[2].hidden && params[2].read_only && !params[2].automatable);
}

#[test]
fn buses_are_read() {
    let mut bundle = Bundle::new();

    let buses = bundle.instance(plugin::SYNTH).buses();

    let summary: Vec<_> = buses
        .iter()
        .map(|bus| {
            (
                bus.kind,
                bus.direction,
                bus.main,
                bus.name.as_str(),
                bus.channels,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (BusKind::Audio, BusDirection::Output, true, "Output", 2),
            (BusKind::Event, BusDirection::Input, true, "Notes", 16),
        ]
    );
}

#[test]
fn wild_counts_are_survived() {
    let mut bundle = Bundle::new();

    let instance = bundle.instance(plugin::WILD_COUNTS);

    let params = instance.params();
    assert_eq!(params.len(), 2);
    assert_eq!(params[0].name, "x".repeat(128));
    assert!(
        instance
            .buses()
            .iter()
            .all(|bus| bus.kind == BusKind::Audio)
    );
}

#[test]
fn activation_follows_the_diagram() {
    let mut bundle = Bundle::new();
    let mut gain = bundle.instance(plugin::GAIN);

    let activation = gain.activate(CONFIG, &[]).unwrap();

    assert_eq!(activation.latency, 64);
    assert_eq!(activation.tail, Tail::Samples(4800));
    assert_eq!(
        bundle.probe.take_calls(),
        [
            "processor.setBusArrangements",
            "processor.setupProcessing",
            "component.activateBus input 0 1",
            "component.activateBus output 0 1",
            "component.setActive 1",
        ]
    );
    drop(activation);
    drop(gain);
    assert_eq!(bundle.probe.take_calls()[0], "component.setActive 0");
}

#[test]
fn buses_are_activated_after_the_arrangement() {
    let mut bundle = Bundle::new();
    bundle
        .instance(plugin::RESETS_BUSES)
        .activate(CONFIG, &[])
        .unwrap();
}

#[test]
fn a_main_bus_without_the_default_flag_is_activated() {
    let mut bundle = Bundle::new();
    bundle
        .instance(plugin::QUIET_BUSES)
        .activate(CONFIG, &[])
        .unwrap();
}

#[test]
fn a_mono_plugin_stays_mono() {
    let mut bundle = Bundle::new();
    let mut mono = bundle.instance(plugin::MONO);

    mono.activate(CONFIG, &[]).unwrap();

    assert!(mono.buses().iter().all(|bus| bus.channels == 1));
}

#[test]
fn a_refused_activation_still_closes_in_order() {
    let mut bundle = Bundle::new();
    let mut instance = bundle.instance(plugin::REFUSES_ACTIVE);

    let error = instance.activate(CONFIG, &[]).unwrap_err();
    assert!(matches!(error, Vst3Error::Activate(_)), "{error}");
    let _ = bundle.probe.take_calls();
    drop(instance);

    assert_eq!(bundle.probe.take_calls(), CLOSED);
    assert_eq!(bundle.probe.live_objects(), 0);
}

#[test]
fn activating_again_after_deactivating_works() {
    let mut bundle = Bundle::new();
    let mut gain = bundle.instance(plugin::GAIN);

    gain.activate(CONFIG, &[]).unwrap();
    gain.deactivate().unwrap();
    let _ = bundle.probe.take_calls();
    gain.deactivate().unwrap();
    assert!(bundle.probe.take_calls().is_empty(), "it was not active");
    gain.activate(CONFIG, &[]).unwrap();
}

#[test]
fn an_instance_in_use_stays_active() {
    let mut bundle = Bundle::new();
    let mut gain = bundle.instance(plugin::GAIN);
    let processor = gain.activate(CONFIG, &[]).unwrap().processor;
    let _ = bundle.probe.take_calls();

    assert!(matches!(gain.deactivate(), Err(Vst3Error::InUse)));
    assert!(matches!(gain.activate(CONFIG, &[]), Err(Vst3Error::InUse)));
    assert!(bundle.probe.take_calls().is_empty());

    drop(processor);
    gain.deactivate().unwrap();
    assert_eq!(bundle.probe.take_calls(), ["component.setActive 0"]);
}

#[test]
fn dropping_an_instance_in_use_leaves_the_plugin_open() {
    let mut bundle = Bundle::new();
    let mut gain = bundle.instance(plugin::GAIN);
    let mut processor = gain.activate(CONFIG, &[]).unwrap().processor;
    let _ = bundle.probe.take_calls();

    drop(gain);

    assert!(bundle.probe.take_calls().is_empty());
    let (mut left, mut right) = ([0.5; 64], [0.5; 64]);
    processor
        .process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        )
        .unwrap();
    assert_eq!(left, [0.5; 64]);
}

#[test]
fn parameters_name_their_group() {
    let params = Bundle::new().instance(plugin::GAIN).params();

    let groups: Vec<&str> = params.iter().map(|param| param.group.as_str()).collect();

    assert_eq!(groups, ["", "Outer/Inner", "", ""]);
}

#[test]
fn midi_parameters_are_known() {
    let instance = Bundle::new().instance(plugin::GAIN);

    assert_eq!(instance.midi_params(), [0, 3].into());
}

#[test]
fn no_view_means_no_editor() {
    let mut bundle = Bundle::new();

    assert!(!bundle.instance(plugin::GAIN).has_editor());
}
