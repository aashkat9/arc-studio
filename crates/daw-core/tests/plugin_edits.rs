//! What a user does in a plugin's own editor: knobs, presets, and how both can be undone.

mod common;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::live::{Setup, bundle, setup_editor};
use daw_audio::AudioEngine;
use daw_core::{CoreError, Session};
use daw_model::{EditCommand, ParamId, PluginFormat};
use daw_test_plugins::{CLAP, TestPlugins, both_formats};

const GAIN: u32 = 0;
const DELAY: u32 = 1;
/// The track whose creation is the last step before a test begins.
const MARKER: &str = "Marker";

/// The plugins of all tests take their commands from one file, so only one test runs at a time.
struct Playing {
    setup: Setup,
    engine: AudioEngine,
    _alone: MutexGuard<'static, ()>,
}

fn playing(plugins: &'static TestPlugins) -> Playing {
    static ALONE: Mutex<()> = Mutex::new(());
    let alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut setup = setup_editor(plugins);
    let (engine, _) = setup.start();
    let mut playing = Playing {
        setup,
        engine,
        _alone: alone,
    };
    let marker = add_track(MARKER);
    playing.session().apply(marker).unwrap();
    // The project's own values reach the plugin before the test looks at what it gets.
    playing.run_for(Duration::from_millis(50));
    playing
}

impl Playing {
    /// The value the gain parameter takes for `db`.
    fn db(&self, db: f64) -> f64 {
        self.setup.plugins.gain_value(db)
    }

    fn perform(&self, commands: &str) {
        let plugins = self.setup.plugins;
        plugins.perform(&bundle(plugins), commands).unwrap();
    }

    /// How many calls of a kind the plugins got so far.
    fn count(&self, kind: &str) -> usize {
        let plugins = self.setup.plugins;
        let calls = plugins.calls(&bundle(plugins)).into_iter();
        calls.filter(|call| call.starts_with(kind)).count()
    }

    fn saved_state(&self, db: f64, inverted: bool) -> Vec<u8> {
        let plugins = self.setup.plugins;
        plugins.state(self.setup.gain_id, db, 0, inverted)
    }

    fn session(&mut self) -> &mut Session {
        &mut self.setup.session
    }

    /// One look at everything, as a front end does many times a second.
    fn step(&mut self) {
        self.engine.fill(&mut [0.0; 512], 2);
        self.setup.session.poll_audio().unwrap();
        sleep(Duration::from_millis(5));
    }

    fn run_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.step();
        }
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < deadline, "never happened: {what}");
            self.step();
        }
    }

    fn stored(&self, param: u32) -> Option<f64> {
        let device = &self.setup.session.state().devices[&self.setup.gain];
        let daw_model::DeviceKind::External(external) = &device.kind else {
            unreachable!()
        };
        external.params.get(&param)?.value
    }

    fn shown(&self, param: u32) -> Option<f64> {
        let device = self.setup.gain;
        self.setup.session.plugin_value(device, param)
    }

    fn edit(&mut self, value: f64) -> EditCommand {
        EditCommand::SetDeviceParam {
            device: self.setup.gain,
            param: ParamId::Plugin(GAIN),
            value,
        }
    }

    fn turn_in_editor(&mut self, db: f64) {
        let value = self.db(db);
        self.perform(&format!("begin 0\nvalue 0 {value}\nend 0"));
        self.wait_until("the edit arrives", |playing| {
            playing.stored(GAIN) == Some(value) && playing.is_idle()
        });
    }

    /// Whether the last step in an editor is finished: an undo step has its name.
    fn is_idle(&self) -> bool {
        self.setup.session.undo_label() == Some("Change gain")
    }

    /// How many steps there are since the test began. Undoes them and redoes them.
    fn undo_steps(&mut self) -> usize {
        let mut undone = 0;
        while self.has_marker() {
            assert!(self.session().undo().unwrap());
            undone += 1;
        }
        for _ in 0..undone {
            assert!(self.session().redo().unwrap());
        }
        undone - 1
    }

    fn has_marker(&self) -> bool {
        let tracks = &self.setup.session.state().tracks;
        tracks.values().any(|track| track.name == MARKER)
    }

    fn state_now(&mut self) -> Vec<u8> {
        let device = self.setup.gain;
        self.setup.settle();
        self.session().current_state(device).unwrap()
    }

    fn choose_preset(&mut self, db: f64) {
        let gain = self.db(db);
        self.perform(&format!("preset {gain}"));
        self.wait_until("the preset arrives", |playing| {
            playing.shown(GAIN) == Some(gain)
        });
    }

    /// Undo and redo load the plugin again, which takes a running engine.
    fn wait_for_state(&mut self, state: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.run_for(Duration::from_millis(50));
            let now = self.state_now();
            if now == state {
                return;
            }
            assert!(Instant::now() < deadline, "{now:?} is not {state:?}");
        }
    }
}

fn add_track(name: &str) -> EditCommand {
    EditCommand::TrackAdd {
        name: name.to_owned(),
        output: Default::default(),
        kind: Default::default(),
    }
}

fn a_gesture_is_one_undo_step(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    let [three, five, six] = [-3.0, -5.0, -6.0].map(|db| playing.db(db));
    playing.perform(&format!("begin 0\nvalue 0 {three}\nvalue 0 {five}"));
    playing.wait_until("the value arrives", |playing| {
        playing.stored(GAIN) == Some(five)
    });
    playing.perform(&format!("value 0 {six}\nend 0"));
    playing.wait_until("the gesture ends", |playing| {
        playing.stored(GAIN) == Some(six) && playing.is_idle()
    });
    assert!(playing.session().is_dirty());

    assert!(playing.session().undo().unwrap());
    let unity = playing.db(0.0);
    let set_back = format!("param 0 {unity}");
    playing.wait_until("the plugin is set back", |playing| {
        playing.count(&set_back) > 0
    });
    assert_eq!(playing.shown(GAIN), Some(unity));

    assert!(playing.session().redo().unwrap());
    assert_eq!(playing.stored(GAIN), Some(six));
    assert_eq!(playing.undo_steps(), 1);
}

fn two_knobs_held_together_are_one_step(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);

    let (gain, delay) = (playing.db(-4.0), plugins.latency_value(32));
    playing.perform(&format!(
        "begin 0\nbegin 1\nvalue 0 {gain}\nend 0\nvalue 1 {delay}\nend 1"
    ));
    playing.wait_until("the values arrive", |playing| {
        playing.stored(DELAY) == Some(delay) && playing.is_idle()
    });

    assert_eq!(playing.stored(GAIN), Some(gain));
    assert_eq!(playing.undo_steps(), 1);
}

/// Dexed puts a gesture around every step of a drag.
fn a_drag_sent_as_many_gestures_is_one_step(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);

    let [one, two, three] = [-1.0, -2.0, -3.0].map(|db| playing.db(db));
    playing.perform(&format!("begin 0\nvalue 0 {one}\nend 0"));
    playing.run_for(Duration::from_millis(100));
    playing.perform(&format!("begin 0\nvalue 0 {two}\nend 0"));
    playing.run_for(Duration::from_millis(100));
    playing.turn_in_editor(-3.0);

    assert_eq!(playing.stored(GAIN), Some(three));
    assert_eq!(playing.undo_steps(), 1);
}

fn gestures_on_two_knobs_one_after_the_other_are_two_steps(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);

    let (gain, delay) = (playing.db(-4.0), plugins.latency_value(32));
    playing.perform(&format!(
        "begin 0\nvalue 0 {gain}\nend 0\nbegin 1\nvalue 1 {delay}\nend 1"
    ));
    playing.wait_until("the values arrive", |playing| {
        playing.stored(DELAY) == Some(delay)
    });
    playing.run_for(Duration::from_millis(700));

    assert_eq!(playing.undo_steps(), 2);
}

fn values_without_a_gesture_join_until_there_is_a_pause(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);

    let [one, two, three] = [-1.0, -2.0, -3.0].map(|db| playing.db(db));
    playing.perform(&format!("value 0 {one}"));
    playing.run_for(Duration::from_millis(100));
    playing.perform(&format!("value 0 {two}"));
    playing.run_for(Duration::from_millis(700));
    playing.perform(&format!("value 0 {three}"));
    playing.run_for(Duration::from_millis(700));

    assert_eq!(playing.undo_steps(), 2);
}

fn the_plugin_is_not_sent_its_own_edit(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    let before = playing.count("param 0");
    playing.turn_in_editor(-7.0);

    // Anything else that changes what the engine plays.
    let add = add_track("Other");
    playing.session().apply(add).unwrap();
    playing.run_for(Duration::from_millis(100));

    // A VST3 window only tells the host, which has the processor to tell, once.
    let told = match plugins.format {
        PluginFormat::Clap => 0,
        PluginFormat::Vst3 => 1,
    };
    assert_eq!(playing.count("param 0"), before + told);
}

fn an_edit_waits_for_the_end_of_a_drag_in_arc(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.session().begin_transaction("Drag").unwrap();
    let [one, nine] = [-1.0, -9.0].map(|db| playing.db(db));
    let edit = playing.edit(one);
    playing.session().apply_live(edit).unwrap();

    playing.perform(&format!("begin 0\nvalue 0 {nine}\nend 0"));
    playing.run_for(Duration::from_millis(100));
    assert_eq!(playing.stored(GAIN), Some(one));

    playing.session().commit_transaction().unwrap();
    assert_eq!(playing.stored(GAIN), Some(nine));
    assert_eq!(playing.undo_steps(), 2);
}

fn a_gesture_left_open_stops_nothing(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    let [eight, one] = [-8.0, -1.0].map(|db| playing.db(db));
    playing.perform(&format!("begin 0\nvalue 0 {eight}"));
    playing.wait_until("the value arrives", |playing| {
        playing.stored(GAIN) == Some(eight)
    });
    assert!(playing.session().can_undo());
    let edit = playing.edit(one);
    assert!(matches!(
        playing.session().apply_live(edit),
        Err(CoreError::NoTransaction)
    ));

    playing.session().save().unwrap();

    assert!(!playing.session().is_dirty());
    assert_eq!(playing.undo_steps(), 1);
    playing.session().begin_transaction("Drag").unwrap();
    playing.session().commit_transaction().unwrap();
}

// CLAP only: VST3 has no values that are not to be recorded.
#[test]
fn a_value_not_to_be_recorded_is_only_shown() {
    let mut playing = playing(&CLAP);
    playing.session().save().unwrap();

    playing.perform("quiet 0 -2");
    playing.wait_until("the value is shown", |playing| {
        playing.shown(GAIN) == Some(-2.0)
    });
    assert_ne!(playing.stored(GAIN), Some(-2.0));
    assert!(!playing.session().is_dirty());

    let edit = playing.edit(-3.0);
    playing.session().apply(edit).unwrap();
    assert_eq!(playing.shown(GAIN), Some(-3.0));
}

fn a_value_that_cannot_be_set_is_dropped(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.session().save().unwrap();

    playing.perform("begin 99\nvalue 99 1\nend 99\nvalue 0 NaN");
    playing.run_for(Duration::from_millis(100));

    assert!(!playing.session().is_dirty());
}

fn a_preset_is_one_step_and_loads_nothing_again(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    let original = playing.state_now();
    playing.run_for(Duration::from_millis(300));
    let destroyed = playing.count("plugin destroyed");

    playing.choose_preset(-10.0);

    playing.run_for(Duration::from_millis(300));
    assert_eq!(playing.count("plugin destroyed"), destroyed);
    let preset = playing.state_now();
    assert_eq!(preset, playing.saved_state(-10.0, true));
    assert!(playing.session().undo().unwrap());
    playing.wait_for_state(&original);
    assert!(playing.session().redo().unwrap());
    playing.wait_for_state(&preset);
    assert_eq!(playing.undo_steps(), 1);
}

fn undoing_a_preset_does_not_change_what_redo_restores(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.turn_in_editor(-1.0);
    playing.run_for(Duration::from_millis(300));
    playing.choose_preset(-10.0);
    playing.run_for(Duration::from_millis(300));
    let preset = playing.state_now();

    // The plugin with the preset is still playing, and must not get the value before it.
    assert!(playing.session().undo().unwrap());
    playing.engine.fill(&mut [0.0; 512], 2);
    let before = playing.saved_state(-1.0, false);
    playing.wait_for_state(&before);

    assert!(playing.session().redo().unwrap());
    playing.wait_for_state(&preset);
}

fn a_rescan_without_a_change_is_no_step(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.session().save().unwrap();

    playing.perform("rescan");
    playing.run_for(Duration::from_millis(700));
    // The plugin says so about a change that Arc made or already knows.
    playing.turn_in_editor(-2.5);
    playing.perform("rescan");
    let last = playing.db(-3.5);
    let edit = playing.edit(last);
    playing.session().apply(edit).unwrap();
    playing.run_for(Duration::from_millis(700));

    assert_eq!(playing.undo_steps(), 2);
    assert_eq!(playing.stored(GAIN), Some(last));
}

fn a_capture_after_a_preset_does_not_replace_the_state_before_it(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.turn_in_editor(-1.0);
    let original = playing.state_now();
    playing.run_for(Duration::from_millis(300));

    let ten = playing.db(-10.0);
    playing.perform(&format!("preset {ten}"));
    // Asks for a capture while the plugin's own report is still waiting.
    playing.session().autosave().unwrap();
    playing.wait_until("the preset arrives", |playing| {
        playing.shown(GAIN) == Some(ten)
    });

    assert!(playing.session().undo().unwrap());
    playing.wait_for_state(&original);
}

fn saving_right_after_a_preset_writes_it(plugins: &'static TestPlugins) {
    let mut playing = playing(plugins);
    playing.run_for(Duration::from_millis(300));

    let eleven = playing.db(-11.0);
    playing.perform(&format!("preset {eleven}"));
    playing.session().save().unwrap();

    let device = playing.setup.gain;
    let reopened = Session::open_read_only(playing.setup.session.file()).unwrap();
    assert_eq!(
        reopened.device_state(device).unwrap(),
        playing.saved_state(-11.0, true)
    );
    assert_eq!(reopened.plugin_value(device, GAIN), None);
}

both_formats!(
    a_gesture_is_one_undo_step,
    two_knobs_held_together_are_one_step,
    values_without_a_gesture_join_until_there_is_a_pause,
    a_drag_sent_as_many_gestures_is_one_step,
    gestures_on_two_knobs_one_after_the_other_are_two_steps,
    the_plugin_is_not_sent_its_own_edit,
    an_edit_waits_for_the_end_of_a_drag_in_arc,
    a_gesture_left_open_stops_nothing,
    a_value_that_cannot_be_set_is_dropped,
    a_preset_is_one_step_and_loads_nothing_again,
    undoing_a_preset_does_not_change_what_redo_restores,
    a_rescan_without_a_change_is_no_step,
    a_capture_after_a_preset_does_not_replace_the_state_before_it,
    saving_right_after_a_preset_writes_it,
);
