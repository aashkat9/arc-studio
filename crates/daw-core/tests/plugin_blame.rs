//! A plugin that crashes while playing or exporting is named the next time. The crash is real,
//! so it happens in a child process. It has a test binary of its own, because it rewrites the
//! plugin catalog.

mod common;

use daw_test_plugins::{Fault, TestPlugins, both_formats};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use common::{Listed, STATE_DIR, project_path, state_dir, take_turn, test_plugin, write_catalog};
use daw_audio::offline_config;
use daw_core::{EngineHandle, PluginSuspect, ProcessKind, Session, render_mixdown_cancellable};
use daw_model::{DeviceId, DeviceTarget, EditCommand, RuntimeAction, TrackKind};
use tempfile::TempDir;

/// The project a child process plays or exports until the plugin aborts.
const BLAME_PROJECT: &str = "ARC_TEST_BLAME_PROJECT";
/// Set when the child exports instead of playing.
const BLAME_EXPORT: &str = "ARC_TEST_BLAME_EXPORT";

fn a_crash_while_processing_names_the_device_next_time(plugins: &'static TestPlugins) {
    if let Some(project) = std::env::var_os(BLAME_PROJECT) {
        common::init_state_dir();
        let (mut session, _) = Session::open(Path::new(&project), ProcessKind::Cli).unwrap();
        if std::env::var_os(BLAME_EXPORT).is_some() {
            let options = session.render_options();
            let out = Path::new(&project).with_extension("wav");
            let cancel = AtomicBool::new(false);
            render_mixdown_cancellable(session.file(), session.state(), &out, &options, &cancel)
                .unwrap();
            return;
        }
        let rate = session.state().project_sample_rate;
        let (handle, mut engine) = EngineHandle::start_manual(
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
            .unwrap();
        session.run(&RuntimeAction::TransportPlay).unwrap();
        let mut out = [0.0; 128];
        for _ in 0..1000 {
            session.poll_audio().unwrap();
            engine.fill(&mut out, 2);
            std::thread::sleep(Duration::from_millis(1));
        }
        return;
    }
    let _turn = take_turn();
    let format = format!("{:?}", plugins.format).to_lowercase();
    let (stem, gain) = plugins.fault(Fault::CrashProcess);
    for export in [false, true] {
        let dir = TempDir::new().unwrap();
        let crashing = plugins.install(dir.path(), stem).unwrap();
        let file = project_path(&dir, "blame.arc");
        let mut session = Session::create_default(&file, ProcessKind::Cli).unwrap();
        let insert = EditCommand::DeviceInsert {
            target: DeviceTarget::Master,
            index: None,
            name: None,
            device: test_plugin(plugins, gain),
        };
        let device = DeviceId::new(session.apply(insert).unwrap().created.unwrap());
        // Something to render, so that an export runs the plugin.
        let add = EditCommand::TrackAdd {
            name: "Synth".to_owned(),
            output: Default::default(),
            kind: TrackKind::Instrument,
        };
        session.apply(add).unwrap();
        session.save().unwrap();
        drop(session);
        write_catalog(&[Listed {
            plugins,
            gain,
            bundle: &crashing,
        }]);

        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .arg("--exact")
            .arg(format!(
                "a_crash_while_processing_names_the_device_next_time::{format}"
            ))
            .env(BLAME_PROJECT, &file)
            .env(STATE_DIR, state_dir());
        if export {
            child.env(BLAME_EXPORT, "1");
        }
        let output = child.output().unwrap();
        assert!(!output.status.success(), "the child did not crash");

        let (mut session, report) = Session::open(&file, ProcessKind::Cli).unwrap();
        let expected = PluginSuspect {
            device,
            was_running: true,
        };
        assert_eq!(report.plugin_suspects, [expected], "export: {export}");
        session.turn_plugin_off(device).unwrap();
        assert!(session.render_options().disabled.contains(&device));
        drop(session);
        // Told once.
        let (_, report) = Session::open(&file, ProcessKind::Cli).unwrap();
        assert_eq!(report.plugin_suspects, []);
    }
}

both_formats!(a_crash_while_processing_names_the_device_next_time,);
