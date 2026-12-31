//! A plugin that crashes while loading must not lock its project. The crash is real, so the
//! load runs in a child process. It has a test binary of its own, because it rewrites the
//! plugin catalog.

mod common;

use daw_test_plugins::{Fault, TestPlugins, both_formats};
use std::path::Path;
use std::time::{Duration, Instant};

use common::{Listed, STATE_DIR, project_path, state_dir, take_turn, test_plugin, write_catalog};
use daw_audio::offline_config;
use daw_core::{EngineHandle, ProcessKind, Session, owner_file_for};
use daw_model::{
    AudioEvent, DeviceId, DeviceTarget, EditCommand, ExternalDeviceStatus, RuntimeAction, TrackId,
    TrackKind,
};
use daw_vst3_test_plugin::CRASH_ENV;
use tempfile::TempDir;

/// The project the child process loads. Set only in the child.
const CRASH_PROJECT: &str = "ARC_TEST_CRASH_PROJECT";

fn play(session: &mut Session) -> Vec<AudioEvent> {
    let rate = session.state().project_sample_rate;
    let (handle, _engine) = EngineHandle::start_manual(
        session.file(),
        session.state(),
        offline_config(rate),
        rate,
        None,
    )
    .unwrap();
    session.attach_engine(handle).unwrap();
    session
        .wait_for_plugins(Instant::now() + Duration::from_secs(60))
        .unwrap()
}

fn status(session: &mut Session, device: DeviceId) -> Option<ExternalDeviceStatus> {
    session.telemetry().unwrap().plugins.remove(&device)
}

fn a_crash_while_loading_disables_the_device_next_time(plugins: &'static TestPlugins) {
    if let Some(project) = std::env::var_os(CRASH_PROJECT) {
        common::init_state_dir();
        let (mut session, _) = Session::open(Path::new(&project), ProcessKind::Cli).unwrap();
        play(&mut session);
        return;
    }
    let _turn = take_turn();
    let format = format!("{:?}", plugins.format).to_lowercase();
    // CLAP crashes by its file name, VST3 by its class, so both lists offer the same gain.
    let (stem, gain) = plugins.fault(Fault::CrashActivate);
    let dir = TempDir::new().unwrap();
    let good = plugins.install(dir.path(), "good/test").unwrap();
    let crashing = plugins
        .install(dir.path(), &format!("crash/{stem}"))
        .unwrap();
    let list = |bundle| {
        write_catalog(&[Listed {
            plugins,
            gain,
            bundle,
        }]);
    };
    let file = project_path(&dir, "crash.arc");
    let mut session = Session::create_default(&file, ProcessKind::Cli).unwrap();
    // A plugin that loads fine must not clear what is remembered about the one that does not.
    let add = EditCommand::TrackAdd {
        name: "Synth".to_owned(),
        output: Default::default(),
        kind: TrackKind::Instrument,
    };
    let track = TrackId::new(session.apply(add).unwrap().created.unwrap());
    let generator = EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(track),
        device: test_plugin(plugins, plugins.synth),
    };
    session.apply(generator).unwrap();
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Master,
        index: None,
        name: None,
        device: test_plugin(plugins, gain),
    };
    let device = DeviceId::new(session.apply(insert).unwrap().created.unwrap());
    session.save().unwrap();
    drop(session);
    list(&crashing);

    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(format!(
            "a_crash_while_loading_disables_the_device_next_time::{format}"
        ))
        .env(CRASH_ENV, "1")
        .env(CRASH_PROJECT, &file)
        .env(STATE_DIR, state_dir())
        .output()
        .unwrap();
    assert!(!child.status.success(), "the child did not crash");
    let marker = owner_file_for(&file).with_file_name("loading-plugin");
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        device.get().to_string()
    );

    list(&good);
    let (mut session, _) = Session::open(&file, ProcessKind::Cli).unwrap();
    let events = play(&mut session);
    assert!(
        matches!(&events[..], [AudioEvent::PluginFailed { reason, .. }] if reason.contains("crashed")),
        "{events:?}"
    );
    assert!(matches!(
        status(&mut session, device),
        Some(ExternalDeviceStatus::Disabled { crashed: true, .. })
    ));
    assert!(session.render_options().disabled.contains(&device));

    // Still off the time after that.
    drop(session);
    let (mut session, _) = Session::open(&file, ProcessKind::Cli).unwrap();
    play(&mut session);
    assert!(matches!(
        status(&mut session, device),
        Some(ExternalDeviceStatus::Disabled { crashed: true, .. })
    ));

    session.run(&RuntimeAction::PluginRetry { device }).unwrap();
    session
        .wait_for_plugins(Instant::now() + Duration::from_secs(60))
        .unwrap();

    assert!(matches!(
        status(&mut session, device),
        Some(ExternalDeviceStatus::Loaded { .. })
    ));
    assert!(!marker.exists());
    assert!(!marker.with_file_name("disabled-plugins").exists());
}

both_formats!(a_crash_while_loading_disables_the_device_next_time,);
