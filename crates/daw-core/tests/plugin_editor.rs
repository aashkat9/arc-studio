//! A plugin's own window, opened and closed through the session.

#[cfg(target_os = "linux")]
mod common;

#[cfg(target_os = "linux")]
mod linux {
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use daw_clap_test_plugin::display::run_tests;
    use daw_model::{EditorState, ExternalDeviceStatus, PluginFormat, RuntimeAction};
    use daw_test_plugins::{CLAP, TestPlugins, VST3};

    use super::common::live::{Setup, bundle, setup_editor};

    /// One entry per format, for each test.
    macro_rules! both {
        ($($name:ident),+) => {
            [$(
                (concat!(stringify!($name), "::clap"), (|| $name(&CLAP)) as fn()),
                (concat!(stringify!($name), "::vst3"), (|| $name(&VST3)) as fn()),
            )+]
        };
    }

    pub fn main() {
        run_tests(
            &both![
                actions_open_and_close_it,
                undoing_a_load_opens_it_again,
                stopping_audio_closes_it,
                a_change_nobody_was_told_of_counts
            ],
            &[],
        );
    }

    fn wait_for(setup: &mut Setup, wanted: EditorState) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            setup.session.poll_audio().unwrap();
            let status = setup.status();
            if matches!(&status, Some(ExternalDeviceStatus::Loaded { editor, .. }) if *editor == wanted)
            {
                return;
            }
            assert!(Instant::now() < deadline, "{status:?}, not {wanted:?}");
            sleep(Duration::from_millis(5));
        }
    }

    fn perform(plugins: &TestPlugins, commands: &str) {
        plugins.perform(&bundle(plugins), commands).unwrap();
    }

    fn open(setup: &mut Setup) {
        let device = setup.gain;
        let action = RuntimeAction::PluginOpenGui { device };
        setup.session.run(&action).unwrap();
        wait_for(setup, EditorState::Open);
    }

    fn actions_open_and_close_it(plugins: &'static TestPlugins) {
        let mut setup = setup_editor(plugins);
        let (_engine, _) = setup.start();
        let device = setup.gain;
        wait_for(&mut setup, EditorState::Closed);

        open(&mut setup);
        let action = RuntimeAction::PluginCloseGui { device };
        setup.session.run(&action).unwrap();
        wait_for(&mut setup, EditorState::Closed);

        // CLAP only: VST3 has no way to say that its window was closed.
        if plugins.format == PluginFormat::Clap {
            open(&mut setup);
            perform(plugins, "closed");
            wait_for(&mut setup, EditorState::Closed);
        }
    }

    fn undoing_a_load_opens_it_again(plugins: &'static TestPlugins) {
        let mut setup = setup_editor(plugins);
        let (mut engine, _) = setup.start();
        open(&mut setup);
        let opened = || {
            let calls = plugins.calls(&bundle(plugins)).into_iter();
            calls.filter(|call| call == "create embedded").count()
        };
        let before = opened();

        let device = setup.gain;
        let state = plugins.state(setup.gain_id, -3.0, 0, false);
        setup.session.load_state(device, state).unwrap();
        for times in 1..=2 {
            let deadline = Instant::now() + Duration::from_secs(20);
            while opened() < before + times {
                assert!(Instant::now() < deadline, "not opened again");
                // The old node leaves the engine while it runs.
                setup.session.poll_audio().unwrap();
                engine.fill(&mut [0.0; 512], 2);
                sleep(Duration::from_millis(5));
            }
            wait_for(&mut setup, EditorState::Open);
            if times == 1 {
                assert!(setup.session.undo().unwrap());
            }
        }
    }

    fn a_change_nobody_was_told_of_counts(plugins: &'static TestPlugins) {
        let mut setup = setup_editor(plugins);
        let (_engine, _) = setup.start();
        open(&mut setup);
        setup.session.save().unwrap();

        // Before the project is left, with the window still open.
        perform(plugins, &format!("silent {}", plugins.gain_value(-9.0)));
        setup.session.poll_audio().unwrap();
        assert!(!setup.session.is_dirty());
        setup.session.read_open_editors();
        assert!(setup.session.is_dirty());

        // And when the window closes.
        setup.session.save().unwrap();
        perform(plugins, &format!("silent {}", plugins.gain_value(-3.0)));
        let device = setup.gain;
        let action = RuntimeAction::PluginCloseGui { device };
        setup.session.run(&action).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !setup.session.is_dirty() {
            assert!(Instant::now() < deadline, "the change was not seen");
            setup.session.poll_audio().unwrap();
            sleep(Duration::from_millis(5));
        }
    }

    fn stopping_audio_closes_it(plugins: &'static TestPlugins) {
        let mut setup = setup_editor(plugins);
        let (_engine, _) = setup.start();
        open(&mut setup);
        let closed = || {
            let calls = plugins.calls(&bundle(plugins)).into_iter();
            calls.filter(|call| call == "destroy").count()
        };
        let before = closed();

        setup.session.run(&RuntimeAction::StopAudio).unwrap();

        let deadline = Instant::now() + Duration::from_secs(20);
        while closed() == before {
            assert!(Instant::now() < deadline, "the window is still there");
            sleep(Duration::from_millis(5));
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    linux::main();
}
