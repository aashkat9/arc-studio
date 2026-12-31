//! Third-party devices in a session: editing, state storage and export. No plugin is loaded.

use std::path::{Path, PathBuf};

use daw_core::{CoreError, ProcessKind, Session, render_mixdown};
use daw_model::{
    DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDevice, ExternalParam,
    MAX_PINNED_PARAMS, ParamError, ParamId, PartNumber, PluginParamInfo, PluginStateRef, TrackId,
    TrackKind,
};
use daw_test_plugins::{TestPlugins, both_formats};
use rusqlite::Connection;
use tempfile::TempDir;

fn param(id: u32) -> ExternalParam {
    ExternalParam {
        info: PluginParamInfo {
            id,
            name: format!("P{id}"),
            module: String::new(),
            min: 0.0,
            max: 1.0,
            default: 0.5,
            step: None,
            read_only: false,
            hidden: false,
            automatable: true,
            modulatable: false,
        },
        value: None,
    }
}

fn plugin(plugins: &TestPlugins, category: DeviceCategory) -> DeviceKind {
    DeviceKind::External(ExternalDevice {
        format: plugins.format,
        plugin_id: "test.plugin".to_owned(),
        plugin_name: "Test Plugin".to_owned(),
        vendor: String::new(),
        plugin_version: "1.0".to_owned(),
        category,
        bundle_hint: None,
        state: PluginStateRef::default(),
        params: (0..=MAX_PINNED_PARAMS as u32)
            .map(|id| (id, param(id)))
            .collect(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    })
}

fn new_session(dir: &TempDir) -> (Session, PathBuf) {
    let file = dir.path().join("plugins.arc");
    let session = Session::create_default(&file, ProcessKind::Cli).unwrap();
    (session, file)
}

fn open(file: &Path) -> Session {
    Session::open(file, ProcessKind::Cli).unwrap().0
}

fn add_track(session: &mut Session, kind: TrackKind) -> TrackId {
    let command = EditCommand::TrackAdd {
        name: "Track".to_owned(),
        output: Default::default(),
        kind,
    };
    TrackId::new(session.apply(command).unwrap().created.unwrap())
}

fn insert(session: &mut Session, target: DeviceTarget, device: DeviceKind) -> DeviceId {
    let command = EditCommand::DeviceInsert {
        target,
        index: None,
        name: None,
        device,
    };
    DeviceId::new(session.apply(command).unwrap().created.unwrap())
}

fn insert_effect(plugins: &TestPlugins, session: &mut Session) -> DeviceId {
    insert(
        session,
        DeviceTarget::Master,
        plugin(plugins, DeviceCategory::Effect),
    )
}

fn external(session: &Session, device: DeviceId) -> ExternalDevice {
    match &session.state().devices[&device].kind {
        DeviceKind::External(external) => external.clone(),
        DeviceKind::Stock(_) | DeviceKind::Container(_) => panic!("not a plugin"),
    }
}

fn set(session: &mut Session, device: DeviceId, id: u32, value: f64) -> Result<(), CoreError> {
    let command = EditCommand::SetDeviceParam {
        device,
        param: ParamId::Plugin(id),
        value,
    };
    session.apply(command).map(drop)
}

fn pin(session: &mut Session, device: DeviceId, id: u32) -> Result<(), CoreError> {
    let command = EditCommand::DevicePinParam {
        device,
        param: ParamId::Plugin(id),
    };
    session.apply(command).map(drop)
}

fn allow_overlap(
    session: &mut Session,
    device: DeviceId,
    allowed: Option<bool>,
) -> Result<(), CoreError> {
    let command = EditCommand::DeviceSetOverlappingNotes { device, allowed };
    session.apply(command).map(|_| ())
}

fn stored_states(file: &Path) -> i64 {
    Connection::open(file)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM plugin_states", [], |row| row.get(0))
        .unwrap()
}

fn sql(file: &Path, statement: &str) {
    Connection::open(file)
        .unwrap()
        .execute_batch(statement)
        .unwrap();
}

fn parameters_are_set_pinned_and_cleared_by_a_state_load(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, _) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);

    set(&mut session, device, 0, 5.0).unwrap();
    pin(&mut session, device, 1).unwrap();
    pin(&mut session, device, 1).unwrap();
    assert_eq!(external(&session, device).params[&0].value, Some(1.0));
    assert_eq!(external(&session, device).params[&1].value, None);
    assert_eq!(external(&session, device).pinned_params, [1]);

    let before_load = session.state().clone();
    session.load_state(device, vec![1, 2, 3]).unwrap();
    assert_eq!(external(&session, device).state.load, 1);
    assert_eq!(external(&session, device).params[&0].value, None);
    assert!(session.undo().unwrap());
    assert_eq!(*session.state(), before_load);

    let unpin = EditCommand::DeviceUnpinParam {
        device,
        param: ParamId::Plugin(1),
    };
    session.apply(unpin).unwrap();
    assert!(external(&session, device).pinned_params.is_empty());
}

fn refused_plugin_commands_change_nothing(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, _) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    for id in 0..MAX_PINNED_PARAMS as u32 {
        pin(&mut session, device, id).unwrap();
    }
    let before = session.state().clone();

    assert!(matches!(
        pin(&mut session, device, MAX_PINNED_PARAMS as u32),
        Err(CoreError::TooManyPinned(_))
    ));
    // Not stored on the device, and no catalog lists the plugin.
    assert!(matches!(
        set(&mut session, device, 99, 0.0),
        Err(CoreError::Param(ParamError::Unknown(_)))
    ));
    let unknown_state = EditCommand::DeviceLoadState {
        device,
        sha256: "a".repeat(64),
    };
    assert!(matches!(
        session.apply(unknown_state),
        Err(CoreError::StateNotFound(_))
    ));
    assert!(matches!(
        session.device_state(device),
        Err(CoreError::NoState(_))
    ));
    assert_eq!(*session.state(), before);

    let track = add_track(&mut session, TrackKind::Audio);
    let gain = daw_model::StockDevice::Gain(Default::default());
    let stock = insert(
        &mut session,
        DeviceTarget::Track(track),
        DeviceKind::Stock(gain),
    );
    assert!(matches!(
        pin(&mut session, stock, 0),
        Err(CoreError::NotAPlugin(_))
    ));
    assert!(matches!(
        allow_overlap(&mut session, stock, Some(true)),
        Err(CoreError::NotAPlugin(_))
    ));
}

fn the_overlapping_notes_setting_survives_saving_and_is_undone(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    assert_eq!(external(&session, device).overlapping_notes, None);

    allow_overlap(&mut session, device, Some(false)).unwrap();
    session.save().unwrap();
    drop(session);
    let mut session = open(&file);
    assert_eq!(external(&session, device).overlapping_notes, Some(false));

    allow_overlap(&mut session, device, None).unwrap();
    assert_eq!(external(&session, device).overlapping_notes, None);
    session.undo().unwrap();
    assert_eq!(external(&session, device).overlapping_notes, Some(false));
}

fn a_plugin_generator_follows_the_instrument_track_rules(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, _) = new_session(&dir);
    let track = add_track(&mut session, TrackKind::Instrument);

    let second = EditCommand::DeviceInsert {
        target: DeviceTarget::Track(track),
        index: None,
        name: None,
        device: plugin(plugins, DeviceCategory::Generator),
    };
    assert!(session.apply(second).is_err());

    let replace = EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(track),
        device: plugin(plugins, DeviceCategory::Generator),
    };
    session.apply(replace).unwrap();
}

fn a_state_survives_save_save_as_and_recovery(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    session.load_state(device, b"first".to_vec()).unwrap();
    session.save().unwrap();

    let copy = dir.path().join("copy.arc");
    session.save_as(&copy).unwrap();
    session.load_state(device, b"second".to_vec()).unwrap();
    let autosave = session.autosave().unwrap().unwrap();
    drop(session);

    assert_eq!(open(&file).device_state(device).unwrap(), b"first");
    let mut session = open(&copy);
    assert_eq!(session.device_state(device).unwrap(), b"first");
    session.recover(autosave).unwrap();
    assert_eq!(session.device_state(device).unwrap(), b"second");
}

fn a_state_is_dropped_once_the_file_no_longer_names_it(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    session.load_state(device, b"first".to_vec()).unwrap();
    session.save().unwrap();
    session.load_state(device, b"second".to_vec()).unwrap();
    session.save().unwrap();
    // The history still names the first state.
    assert_eq!(stored_states(&file), 2);

    for round in 0..10 {
        set(&mut session, device, 0, f64::from(round) / 10.0).unwrap();
        session.save().unwrap();
    }
    assert_eq!(stored_states(&file), 1);

    // Undo still has it, and the next save writes it again.
    for _ in 0..11 {
        assert!(session.undo().unwrap());
    }
    session.save().unwrap();
    assert_eq!(session.device_state(device).unwrap(), b"first");
    assert_eq!(stored_states(&file), 2);
}

fn a_lost_or_altered_state_still_opens_and_can_be_loaded_again(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    session.load_state(device, b"first".to_vec()).unwrap();
    session.save().unwrap();
    drop(session);

    for damage in [
        "UPDATE plugin_states SET data = x'00'",
        "DELETE FROM plugin_states",
    ] {
        sql(&file, damage);
        let session = open(&file);
        assert!(matches!(
            session.device_state(device),
            Err(CoreError::StateNotFound(_))
        ));
    }

    let mut session = open(&file);
    session.load_state(device, b"first".to_vec()).unwrap();
    session.save().unwrap();
    drop(session);
    assert_eq!(open(&file).device_state(device).unwrap(), b"first");
}

fn a_damaged_row_is_repaired_by_the_next_save(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let device = insert_effect(plugins, &mut session);
    session.load_state(device, b"first".to_vec()).unwrap();
    session.save().unwrap();

    sql(&file, "UPDATE plugin_states SET data = x'00'");
    session.save().unwrap();
    drop(session);

    assert_eq!(open(&file).device_state(device).unwrap(), b"first");
}

fn an_export_leaves_plugins_out_and_says_so(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let track = add_track(&mut session, TrackKind::Audio);
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let clip = session
        .apply(EditCommand::ClipImport { path: tone })
        .unwrap()
        .created
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip: daw_model::ClipId::new(clip),
            track,
            start: daw_model::Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    session.save().unwrap();
    let render = |session: &Session, name: &str| {
        let out = dir.path().join(name);
        let report = render_mixdown(&file, session.state(), &out).unwrap();
        (std::fs::read(out).unwrap(), report.warnings)
    };
    let (dry, _) = render(&session, "dry.wav");

    insert_effect(plugins, &mut session);
    let (wet, warnings) = render(&session, "wet.wav");

    assert_eq!(wet, dry);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("Test Plugin"), "{}", warnings[0]);
}

fn a_plugin_generator_is_silent(plugins: &'static TestPlugins) {
    let dir = TempDir::new().unwrap();
    let (mut session, file) = new_session(&dir);
    let track = add_track(&mut session, TrackKind::Instrument);
    let length = daw_model::Tick(960);
    let clip = session
        .apply(EditCommand::MidiClipAdd { length })
        .unwrap()
        .created
        .map(daw_model::ClipId::new)
        .unwrap();
    session
        .apply(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: daw_model::Tick(0),
            length,
            pitch: 60,
            velocity: 100,
            channel: Default::default(),
        })
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: daw_model::Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    session.save().unwrap();
    let peak = |session: &Session, name: &str| {
        let out = dir.path().join(name);
        render_mixdown(&file, session.state(), &out).unwrap();
        hound::WavReader::open(out)
            .unwrap()
            .samples::<f32>()
            .fold(0.0_f32, |peak, sample| peak.max(sample.unwrap().abs()))
    };
    assert!(peak(&session, "synth.wav") > 0.0);

    let replace = EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(track),
        device: plugin(plugins, DeviceCategory::Generator),
    };
    session.apply(replace).unwrap();

    assert_eq!(peak(&session, "plugin.wav"), 0.0);
}

both_formats!(
    parameters_are_set_pinned_and_cleared_by_a_state_load,
    refused_plugin_commands_change_nothing,
    a_plugin_generator_follows_the_instrument_track_rules,
    a_state_survives_save_save_as_and_recovery,
    a_state_is_dropped_once_the_file_no_longer_names_it,
    a_lost_or_altered_state_still_opens_and_can_be_loaded_again,
    a_damaged_row_is_repaired_by_the_next_save,
    an_export_leaves_plugins_out_and_says_so,
    a_plugin_generator_is_silent,
    the_overlapping_notes_setting_survives_saving_and_is_undone,
);
