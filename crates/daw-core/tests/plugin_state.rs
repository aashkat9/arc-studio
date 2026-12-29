//! What a live plugin holds survives saving, loading states, undo and removal.

mod common;

use std::thread::sleep;
use std::time::Duration;

use common::live::{Setup, assert_level, setup};
use daw_audio::AudioEngine;
use daw_core::{ProcessKind, Session};
use daw_model::{EditCommand, ExternalDeviceStatus, ParamId};
use daw_test_plugins::{Fault, TestPlugins, both_formats};

fn start(plugins: &'static TestPlugins) -> (Setup, AudioEngine) {
    let mut setup = setup(plugins, Some(Fault::SelfEdit));
    let (engine, _) = setup.start();
    (setup, engine)
}

/// What the plugin holds after [`hide`], with its gain back at 0 dB.
fn hidden(setup: &Setup) -> Vec<u8> {
    state(setup, true)
}

/// A state of the gain at 0 dB with no delay.
fn state(setup: &Setup, inverted: bool) -> Vec<u8> {
    setup.plugins.state(setup.gain_id, 0.0, 0, inverted)
}

fn gain(setup: &Setup, db: f64) -> EditCommand {
    EditCommand::SetDeviceParam {
        device: setup.gain,
        param: ParamId::Plugin(setup.plugins.gain_param()),
        value: setup.plugins.gain_value(db),
    }
}

/// Lets the engine run, so the plugin gets what was sent to it and its timers fire.
fn run(setup: &mut Setup, engine: &mut AudioEngine) {
    let mut out = vec![0.0_f32; 4096];
    for _ in 0..5 {
        setup.session.poll_audio().unwrap();
        engine.fill(&mut out, 2);
        sleep(Duration::from_millis(20));
    }
}

fn turn(setup: &mut Setup, engine: &mut AudioEngine, value: f64) {
    let command = gain(setup, value);
    setup.session.apply(command).unwrap();
    run(setup, engine);
}

/// Makes the plugin change something no parameter shows.
fn hide(setup: &mut Setup, engine: &mut AudioEngine) {
    turn(setup, engine, -12.0);
    turn(setup, engine, 0.0);
}

fn state_in_file(setup: &Setup, session_file: &std::path::Path) -> Vec<u8> {
    Session::open_read_only(session_file)
        .unwrap()
        .device_state(setup.gain)
        .unwrap()
        .to_vec()
}

fn saved_state(setup: &mut Setup) -> Vec<u8> {
    setup.session.save().unwrap();
    let file = setup.session.file().to_path_buf();
    state_in_file(setup, &file)
}

fn undoing_a_knob_does_not_reload(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    turn(&mut setup, &mut engine, -6.0);

    setup.session.undo().unwrap();
    setup.session.poll_audio().unwrap();

    assert!(matches!(
        setup.status(),
        Some(ExternalDeviceStatus::Loaded { .. })
    ));
}

fn undoing_the_first_knob_move_restores_the_plugin(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    let full = setup.peak(&mut engine);
    turn(&mut setup, &mut engine, -6.0);
    assert_level(setup.peak(&mut engine), full * 0.501);

    setup.session.undo().unwrap();

    assert_level(setup.peak(&mut engine), full);
}

fn saving_keeps_what_the_plugin_changed(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);

    assert_eq!(saved_state(&mut setup), hidden(&setup));
}

fn save_as_keeps_what_the_plugin_changed(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);
    let copy = setup.dir.path().join("copy.arc");

    setup.session.save_as(&copy).unwrap();

    assert_eq!(state_in_file(&setup, &copy), hidden(&setup));
}

fn a_recovered_autosave_has_what_the_plugin_changed(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    setup.session.save().unwrap();
    hide(&mut setup, &mut engine);
    // The first asks for the state, the second writes it.
    setup.session.autosave().unwrap();
    run(&mut setup, &mut engine);
    setup.session.autosave().unwrap();
    let file = setup.session.file().to_path_buf();
    let expected = hidden(&setup);
    drop(setup.session.detach_engine());
    let Setup {
        session,
        gain: device,
        dir: _dir,
        ..
    } = setup;
    drop(session);

    let (mut session, _) = Session::open(&file, ProcessKind::Cli).unwrap();
    let autosave = session.pending_recovery().unwrap().unwrap();
    session.recover(autosave).unwrap();

    assert_eq!(session.device_state(device).unwrap(), expected);
}

fn undoing_a_load_brings_back_hidden_state(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);
    setup
        .session
        .load_state(setup.gain, state(&setup, false))
        .unwrap();
    setup.settle();

    setup.session.undo().unwrap();
    setup.settle();

    assert_eq!(saved_state(&mut setup), hidden(&setup));
}

fn loading_the_same_state_again_starts_clean(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    let clean = state(&setup, false);
    setup.session.load_state(setup.gain, clean.clone()).unwrap();
    setup.settle();
    hide(&mut setup, &mut engine);
    // Back past the two knob moves and the load.
    for _ in 0..3 {
        setup.session.undo().unwrap();
    }
    setup.settle();

    setup.session.load_state(setup.gain, clean.clone()).unwrap();
    setup.settle();

    assert_eq!(saved_state(&mut setup), clean);
}

fn undo_after_remove_brings_back_hidden_state(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);
    let remove = EditCommand::DeviceRemove { device: setup.gain };
    setup.session.apply(remove).unwrap();
    run(&mut setup, &mut engine);

    setup.session.undo().unwrap();
    setup.settle();

    assert_eq!(saved_state(&mut setup), hidden(&setup));
}

fn export_uses_the_current_state(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);

    let options = setup.session.render_options();

    assert_eq!(&*options.captured[&setup.gain], hidden(&setup).as_slice());
}

fn a_plugin_that_marks_itself_dirty_dirties_the_project(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    // The plugin has not been told yet when the project is saved.
    let command = gain(&setup, -12.0);
    setup.session.apply(command).unwrap();
    setup.session.save().unwrap();
    assert!(!setup.session.is_dirty());

    run(&mut setup, &mut engine);

    assert!(setup.session.is_dirty());
}

fn pinned_parameters_report_their_display_text(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    let pin = EditCommand::DevicePinParam {
        device: setup.gain,
        param: ParamId::Plugin(plugins.gain_param()),
    };
    setup.session.apply(pin).unwrap();
    turn(&mut setup, &mut engine, -6.0);

    let texts = setup.session.telemetry().unwrap().plugin_texts;

    assert_eq!(
        texts
            .get(&(setup.gain, plugins.gain_param()))
            .map(String::as_str),
        Some("-6.0 dB")
    );
    assert_eq!(texts.len(), 1, "only pinned parameters have a text");
}

fn current_state_holds_what_the_plugin_changed_itself(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);

    assert_eq!(
        setup.session.current_state(setup.gain).unwrap(),
        hidden(&setup)
    );
}

fn turning_plugins_off_unloads_them_and_keeps_their_settings(plugins: &'static TestPlugins) {
    let (mut setup, mut engine) = start(plugins);
    hide(&mut setup, &mut engine);

    setup.session.set_play_plugins(false).unwrap();

    assert!(matches!(
        setup.status(),
        Some(ExternalDeviceStatus::Disabled { crashed: false, .. })
    ));
    assert_eq!(saved_state(&mut setup), hidden(&setup));
}

both_formats!(
    undoing_a_knob_does_not_reload,
    undoing_the_first_knob_move_restores_the_plugin,
    saving_keeps_what_the_plugin_changed,
    save_as_keeps_what_the_plugin_changed,
    a_recovered_autosave_has_what_the_plugin_changed,
    undoing_a_load_brings_back_hidden_state,
    loading_the_same_state_again_starts_clean,
    undo_after_remove_brings_back_hidden_state,
    export_uses_the_current_state,
    a_plugin_that_marks_itself_dirty_dirties_the_project,
    pinned_parameters_report_their_display_text,
    current_state_holds_what_the_plugin_changed_itself,
    turning_plugins_off_unloads_them_and_keeps_their_settings,
);
