//! Saving and loading a plugin's state, against the test plugin.

mod common;

use common::{Bundle, CONFIG};
use daw_vst3::{StateSource, Transport, Vst3Error, Vst3Processor};
use daw_vst3_test_plugin as plugin;

/// What the plugin puts out for a constant input of 0.5: its Gain value.
fn gain_of(processor: &mut Vst3Processor) -> f32 {
    let (mut left, mut right) = ([0.5; 64], [0.5; 64]);
    processor
        .process(
            &Transport::default(),
            &mut left,
            &mut right,
            std::iter::empty(),
        )
        .unwrap();
    left[63]
}

/// A preset of `class` with its Gain at 0.25.
fn quiet_preset(bundle: &mut Bundle, class: &str) -> Vec<u8> {
    let mut instance = bundle.instance(class);
    let mut processor = instance.activate(CONFIG, &[]).unwrap().processor;
    assert!(processor.set_param(0, 0, 0.25));
    gain_of(&mut processor);
    let preset = instance.save_state().unwrap().unwrap();
    drop(processor);
    drop(instance);
    let _ = bundle.probe.take_calls();
    preset
}

#[test]
fn a_state_survives_a_save_and_load() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::GAIN);
    let mut instance = bundle.instance(plugin::GAIN);

    instance.load_state(&preset, StateSource::Project).unwrap();

    let mut processor = instance.activate(CONFIG, &[]).unwrap().processor;
    assert_eq!(gain_of(&mut processor), 0.25);
    assert_eq!(instance.param_values()[0], (0, 0.25));
}

#[test]
fn a_separate_controller_gets_the_default_state() {
    let mut bundle = Bundle::new();
    let _gain = bundle.create(plugin::GAIN).unwrap();

    let calls = bundle.probe.take_calls();

    let connected = calls.iter().position(|call| call == "controller.connect");
    let copied = calls
        .iter()
        .position(|call| call == "controller.setComponentState 0.5");
    assert!(connected.is_some() && connected < copied, "{calls:?}");
}

#[test]
fn state_is_loaded_in_order() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::GAIN);
    let mut instance = bundle.instance(plugin::GAIN);
    drop(instance.activate(CONFIG, &[]).unwrap());
    let _ = bundle.probe.take_calls();

    instance.load_state(&preset, StateSource::Project).unwrap();

    assert_eq!(
        bundle.probe.take_calls(),
        [
            "component.setActive 0",
            "component.setState 0.25 Project",
            "controller.setComponentState 0.25",
            "controller.setState 0",
        ]
    );
}

#[test]
fn the_plugin_knows_where_its_state_comes_from() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::GAIN);
    let mut instance = bundle.instance(plugin::GAIN);

    instance.load_state(&preset, StateSource::Preset).unwrap();

    assert_eq!(
        bundle.probe.take_calls()[0],
        "component.setState 0.25 TrackPreset"
    );
}

#[test]
fn a_refused_state_is_an_error() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::REFUSES_STATE);
    let mut instance = bundle.instance(plugin::REFUSES_STATE);

    let result = instance.load_state(&preset, StateSource::Project);

    assert!(matches!(result, Err(Vst3Error::State(_))), "{result:?}");
    assert_eq!(
        bundle.probe.take_calls(),
        ["component.setState 0.25 Project"]
    );
}

#[test]
fn a_false_result_from_the_controller_is_ignored() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::FALSE_RESULTS);
    let mut instance = bundle.instance(plugin::FALSE_RESULTS);

    instance.load_state(&preset, StateSource::Project).unwrap();

    assert_eq!(instance.param_values()[0], (0, 0.25));
    let calls = bundle.probe.take_calls();
    assert!(
        calls.iter().any(|call| call == "controller.setState 0"),
        "a refused step must not stop the next: {calls:?}"
    );
}

#[test]
fn a_preset_of_another_class_is_refused() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::GAIN);
    let mut instance = bundle.instance(plugin::MONO);

    let result = instance.load_state(&preset, StateSource::Project);

    assert!(matches!(result, Err(Vst3Error::State(_))), "{result:?}");
    assert!(bundle.probe.take_calls().is_empty());
}

#[test]
fn state_is_saved_while_audio_runs() {
    let mut bundle = Bundle::new();
    let mut instance = bundle.instance(plugin::GAIN);
    let mut processor = instance.activate(CONFIG, &[]).unwrap().processor;
    gain_of(&mut processor);

    assert!(instance.save_state().unwrap().is_some());
}

#[test]
fn a_plugin_without_state_gives_none() {
    let mut bundle = Bundle::new();

    let state = bundle.instance(plugin::SYNTH).save_state().unwrap();

    assert_eq!(state, None);
}

#[test]
fn loading_needs_the_processor_back() {
    let mut bundle = Bundle::new();
    let preset = quiet_preset(&mut bundle, plugin::GAIN);
    let mut instance = bundle.instance(plugin::GAIN);
    let processor = instance.activate(CONFIG, &[]).unwrap().processor;
    let _ = bundle.probe.take_calls();

    let result = instance.load_state(&preset, StateSource::Project);

    assert!(matches!(result, Err(Vst3Error::InUse)), "{result:?}");
    assert!(bundle.probe.take_calls().is_empty());
    drop(processor);
}
