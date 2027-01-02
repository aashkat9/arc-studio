//! Third-party plugins in a playing session. The engine has no sound card.

mod common;

use daw_test_plugins::{TestPlugins, both_formats};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use common::live::{NOTE, assert_level, centred, setup};
use common::test_plugin;
use daw_core::{Session, owner_file_for, render_mixdown_cancellable};
use daw_model::{
    AudioEvent, DeviceId, DeviceKind, DeviceTarget, EditCommand, EditorState, ExternalDeviceStatus,
    NoteSupport, ParamId, SidechainSource, TrackId,
};

fn plugins_load_and_follow_their_parameters(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (mut engine, events) = setup.start();
    assert_eq!(events, []);
    assert!(matches!(
        setup.status(),
        Some(ExternalDeviceStatus::Loaded {
            latency_samples: 0,
            note_support: NoteSupport::None,
            editor: EditorState::Absent,
        })
    ));
    let full = setup.peak(&mut engine);
    assert_level(full, centred(NOTE));

    let quieter = EditCommand::SetDeviceParam {
        device: setup.gain,
        param: ParamId::Plugin(plugins.gain_param()),
        value: plugins.gain_value(-6.0),
    };
    setup.session.apply(quieter).unwrap();

    assert_level(setup.peak(&mut engine), full * 0.501);
}

fn plugins_off_loads_nothing(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    setup.session.set_play_plugins(false).unwrap();

    let (mut engine, events) = setup.start();

    assert_eq!(events, []);
    assert!(matches!(
        setup.status(),
        Some(ExternalDeviceStatus::Disabled { .. })
    ));
    assert_eq!(setup.peak(&mut engine), 0.0);
    assert!(!setup.session.render_options().play_plugins);
}

fn a_new_engine_gets_the_plugins_again(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (mut engine, _) = setup.start();
    let full = setup.peak(&mut engine);

    drop(setup.session.detach_engine());
    drop(engine);
    let (mut engine, events) = setup.start();

    assert_eq!(events, []);
    assert_level(setup.peak(&mut engine), full);
}

fn plugins_count_as_loading_until_the_new_engine_has_them(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (old_engine, _) = setup.start();
    let old_handle = setup.session.detach_engine();

    // The old engine still holds the nodes, however fast the plugin thread is.
    let mut engine = setup.attach();
    assert_eq!(setup.status(), Some(ExternalDeviceStatus::Loading));

    drop(old_handle);
    drop(old_engine);
    setup.settle();
    assert_level(setup.peak(&mut engine), centred(NOTE));
}

fn removing_a_device_closes_its_plugin_and_undo_brings_it_back(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (mut engine, _) = setup.start();

    setup
        .session
        .apply(EditCommand::DeviceRemove { device: setup.gain })
        .unwrap();
    setup.settle();
    assert_eq!(setup.status(), None);

    setup.session.undo().unwrap();
    setup.settle();

    assert!(matches!(
        setup.status(),
        Some(ExternalDeviceStatus::Loaded { .. })
    ));
    assert_level(setup.peak(&mut engine), centred(NOTE));
}

fn a_missing_plugin_is_reported_once(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let missing = {
        let mut device = test_plugin(plugins, plugins.gain);
        if let daw_model::DeviceKind::External(external) = &mut device {
            external.plugin_id = "arc.test.absent".to_owned();
        }
        device
    };
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Master,
        index: None,
        name: None,
        device: missing,
    };
    setup.session.apply(insert).unwrap();

    let (_engine, events) = setup.start();

    assert!(
        matches!(&events[..], [AudioEvent::PluginFailed { .. }]),
        "{events:?}"
    );
    let other = EditCommand::DeviceRemove { device: setup.gain };
    setup.session.apply(other).unwrap();
    assert_eq!(setup.settle(), []);
}

fn export_skips_a_disabled_plugin(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    setup.session.save().unwrap();
    let file = setup.session.file().to_path_buf();
    let gain = setup.gain;
    drop(setup.session);
    let marker = owner_file_for(&file).with_file_name("loading-plugin");
    std::fs::write(&marker, gain.get().to_string()).unwrap();

    // A read-only session respects the marker too.
    let mut session = Session::open_read_only(&file).unwrap();
    let out = file.with_file_name("out.wav");
    let options = session.render_options();
    let report = render_mixdown_cancellable(
        &file,
        session.state(),
        &out,
        &options,
        &AtomicBool::new(false),
    )
    .unwrap();

    assert!(
        report.warnings.iter().any(|w| w.contains("crashed Arc")),
        "{:?}",
        report.warnings
    );
    assert!(marker.exists());
}

fn wrapping_while_playing_keeps_the_plugins(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let (mut engine, _) = setup.start();
    let full = setup.peak(&mut engine);
    let synth = setup.session.state().tracks[&setup.track].device_chain[0];
    let wrap = |devices| EditCommand::DeviceWrap {
        devices,
        name: None,
    };
    let created = |session: &mut Session, command| {
        DeviceId::new(session.apply(command).unwrap().created.unwrap())
    };
    let loaded = |status| matches!(status, Some(ExternalDeviceStatus::Loaded { .. }));

    let inner = created(&mut setup.session, wrap(vec![setup.gain]));
    created(&mut setup.session, wrap(vec![synth, inner]));
    assert_eq!(setup.settle(), []);
    assert!(loaded(setup.status()));
    assert_level(setup.peak(&mut engine), full);

    let DeviceKind::Container(container) = &setup.session.state().devices[&inner].kind else {
        panic!("not a container");
    };
    let quieter = EditCommand::ChainSetMixer {
        chain: container.chains[0],
        gain_db: Some(-6.0),
        pan: None,
        mute: None,
        solo: None,
    };
    setup.session.apply(quieter).unwrap();
    assert_level(setup.peak(&mut engine), full * 0.501);

    let switch = |bypassed| EditCommand::DeviceSetBypass {
        device: inner,
        bypassed,
    };
    setup.session.apply(switch(true)).unwrap();
    assert_level(setup.peak(&mut engine), full);
    setup.session.apply(switch(false)).unwrap();

    setup
        .session
        .apply(EditCommand::DeviceRemove { device: inner })
        .unwrap();
    setup.settle();
    assert_eq!(setup.status(), None);
    setup.session.undo().unwrap();
    setup.settle();
    assert!(loaded(setup.status()));
}

fn connecting_during_playback_is_heard(plugins: &'static TestPlugins) {
    let mut setup = setup(plugins, None);
    let add = EditCommand::TrackAdd {
        name: "Receiver".to_owned(),
        output: Default::default(),
        kind: Default::default(),
    };
    let receiver = TrackId::new(setup.session.apply(add).unwrap().created.unwrap());
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Track(receiver),
        index: None,
        name: None,
        device: test_plugin(plugins, plugins.side_input(2).1),
    };
    let device = DeviceId::new(setup.session.apply(insert).unwrap().created.unwrap());
    let delay = EditCommand::SetDeviceParam {
        device,
        param: ParamId::Plugin(plugins.latency_param()),
        value: plugins.latency_value(0),
    };
    setup.session.apply(delay).unwrap();
    // Only what goes through the receiver is heard.
    let mute = EditCommand::TrackSetMixer {
        track: setup.track,
        gain_db: None,
        pan: None,
        mute: Some(true),
        solo: None,
    };
    setup.session.apply(mute).unwrap();
    let (mut engine, _) = setup.start();
    assert_eq!(setup.peak(&mut engine), 0.0);

    let connect = EditCommand::RoutingSetSidechain {
        to_device: device,
        port: 1,
        from: SidechainSource::Track(setup.track),
        pre_fader: true,
    };
    setup.session.apply(connect).unwrap();

    // The engine has to run for the old node to be given back, so this plays until the
    // plugin is there again.
    let deadline = Instant::now() + Duration::from_secs(60);
    let heard = loop {
        let peak = setup.peak(&mut engine);
        if peak > 0.0 {
            break peak;
        }
        assert!(Instant::now() < deadline, "the side signal was not heard");
    };
    assert_level(heard, centred(NOTE));
}

both_formats!(
    connecting_during_playback_is_heard,
    wrapping_while_playing_keeps_the_plugins,
    plugins_load_and_follow_their_parameters,
    plugins_off_loads_nothing,
    a_new_engine_gets_the_plugins_again,
    plugins_count_as_loading_until_the_new_engine_has_them,
    removing_a_device_closes_its_plugin_and_undo_brings_it_back,
    a_missing_plugin_is_reported_once,
    export_skips_a_disabled_plugin,
);
