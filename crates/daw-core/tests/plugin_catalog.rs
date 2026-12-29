//! A scan made while a project is open. Its own binary: the catalog is shared by all the
//! tests of one.

mod common;

use common::Listed;
use daw_test_plugins::{TestPlugins, both_formats};
use std::time::{Duration, Instant};

use daw_core::{EngineHandle, ProcessKind, Session};
use daw_model::{
    DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDeviceStatus, PluginFormat,
};
use tempfile::TempDir;

fn rereading_the_catalog_finds_a_newly_scanned_plugin(plugins: &'static TestPlugins) {
    common::init_state_dir();
    let _turn = common::take_turn();
    common::write_catalog(&[]);
    let dir = TempDir::new().unwrap();
    let bundle = plugins.install(dir.path(), "plain").unwrap();
    let file = common::project_path(&dir, "catalog.arc");
    let mut session = Session::create(&file, 48_000, 120.0, ProcessKind::Cli).unwrap();
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Master,
        index: None,
        name: None,
        device: common::test_plugin(plugins, plugins.gain),
    };
    let device = DeviceId::new(session.apply(insert).unwrap().created.unwrap());
    let (handle, _engine) = EngineHandle::start_manual(
        session.file(),
        session.state(),
        daw_audio::offline_config(48_000),
        48_000,
        None,
    )
    .unwrap();
    session.attach_engine(handle).unwrap();
    let status = |session: &mut Session| session.telemetry().unwrap().plugins.remove(&device);
    assert_eq!(status(&mut session), Some(ExternalDeviceStatus::Missing));

    common::write_catalog(&[Listed {
        plugins,
        gain: plugins.gain,
        bundle: &bundle,
    }]);
    session.reread_plugin_catalog().unwrap();
    session
        .wait_for_plugins(Instant::now() + Duration::from_secs(60))
        .unwrap();

    assert!(matches!(
        status(&mut session),
        Some(ExternalDeviceStatus::Loaded { .. })
    ));

    // The same ID in another format is another plugin, which is not listed.
    let mut kind = common::test_plugin(plugins, plugins.gain);
    if let DeviceKind::External(external) = &mut kind {
        external.format = match plugins.format {
            PluginFormat::Clap => PluginFormat::Vst3,
            PluginFormat::Vst3 => PluginFormat::Clap,
        };
    }
    let insert = EditCommand::DeviceInsert {
        target: DeviceTarget::Master,
        index: None,
        name: None,
        device: kind,
    };
    let other = DeviceId::new(session.apply(insert).unwrap().created.unwrap());
    session
        .wait_for_plugins(Instant::now() + Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        session.telemetry().unwrap().plugins.remove(&other),
        Some(ExternalDeviceStatus::Missing)
    );
}

both_formats!(rereading_the_catalog_finds_a_newly_scanned_plugin,);
