//! A plugin that hangs while saving. It wedges the plugin thread for good, so this is a test
//! binary of its own.

mod common;

use std::time::{Duration, Instant};

use common::live::setup;
use daw_model::AudioEvent;
use daw_test_plugins::{Fault, TestPlugins, both_formats};

/// Set in the process that hangs.
const HANG_CHILD: &str = "ARC_TEST_HANG_CHILD";

fn save_gives_up_on_a_hung_plugin_and_does_not_wait_twice(plugins: &'static TestPlugins) {
    // In a process of its own, because the hung plugin keeps the only plugin thread.
    if std::env::var_os(HANG_CHILD).is_none() {
        let format = format!("{:?}", plugins.format).to_lowercase();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "save_gives_up_on_a_hung_plugin_and_does_not_wait_twice::{format}"
            ))
            .env(HANG_CHILD, "1")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        return;
    }
    let mut setup = setup(plugins, Some(Fault::HangSave));
    let (_engine, _) = setup.start();

    setup.session.save().unwrap();
    let events = setup.session.poll_audio().unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AudioEvent::PluginStateNotSaved { .. })),
        "{events:?}"
    );

    // Waiting again would take the 5 s capture deadline. The limit is close under that, since
    // the time also covers writing the file, which can be slow on a CI machine.
    let started = Instant::now();
    setup.session.save().unwrap();
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(4), "{waited:?}");
}

both_formats!(save_gives_up_on_a_hung_plugin_and_does_not_wait_twice,);
