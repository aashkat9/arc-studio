mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{edit_project_json, history_rows, init_state_dir};
use daw_core::{
    CoreError, EntityKind, ProcessKind, Session, drum_kit_commands, read_project,
    stored_asset_paths, validate_asset_path,
};
use daw_model::{
    Clip, ClipId, DeviceId, DeviceKind, DeviceTarget, EditCommand, EmptyClip, GainParams,
    MixerChannel, OutputTarget, Pad, ParamId, PartNumber, PlacementId, SCHEMA_VERSION,
    SidechainSource, StockDevice, SynthParams, Tick, TrackId, TrackInput, TrackKind,
};
use tempfile::TempDir;

fn tone() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav")
}

fn new_session(dir: &TempDir) -> Session {
    Session::create(&project_path(dir), 48_000, 120.0, ProcessKind::Cli).unwrap()
}

fn project_path(dir: &TempDir) -> PathBuf {
    init_state_dir();
    dir.path().join("demo.arc")
}

fn add_track(session: &mut Session, name: &str) -> TrackId {
    let applied = session
        .apply(EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap();
    TrackId::new(applied.created.unwrap())
}

fn add_gain(session: &mut Session, track: TrackId) -> DeviceId {
    let applied = session
        .apply(EditCommand::DeviceInsert {
            target: DeviceTarget::Track(track),
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
        })
        .unwrap();
    DeviceId::new(applied.created.unwrap())
}

fn import_tone(session: &mut Session) -> ClipId {
    let applied = session
        .apply(EditCommand::ClipImport { path: tone() })
        .unwrap();
    ClipId::new(applied.created.unwrap())
}

#[test]
fn unknown_ids_are_reported_and_leave_the_project_unchanged() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let before = session.state().clone();

    let error = session
        .apply(EditCommand::TrackRemove {
            track: TrackId::new(99),
        })
        .unwrap_err();

    assert!(matches!(
        error,
        CoreError::NotFound {
            kind: EntityKind::Track,
            id: 99
        }
    ));
    assert_eq!(session.state(), &before);
    assert!(!session.can_undo());
}

#[test]
fn a_routing_cycle_is_refused_and_rolled_back() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let a = add_track(&mut session, "A");
    let b = add_track(&mut session, "B");
    session
        .apply(EditCommand::TrackSetOutput {
            track: a,
            output: OutputTarget::Bus(b),
        })
        .unwrap();
    let before = session.state().clone();

    let by_output = session.apply(EditCommand::TrackSetOutput {
        track: b,
        output: OutputTarget::Bus(a),
    });
    let by_send = session.apply(EditCommand::RoutingAddSend {
        from: MixerChannel::Track(b),
        to_bus: a,
        gain_db: 0.0,
        pre_fader: false,
    });

    assert!(matches!(by_output, Err(CoreError::RoutingCycle)));
    assert!(matches!(by_send, Err(CoreError::RoutingCycle)));
    assert_eq!(session.state(), &before);
}

#[test]
fn removing_a_clip_that_is_placed_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "Drums");
    let clip = import_tone(&mut session);
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();

    let error = session.apply(EditCommand::ClipRemove { clip }).unwrap_err();

    assert!(matches!(error, CoreError::ClipInUse { .. }));
}

#[test]
fn removing_a_track_that_uses_a_bus_cascades_to_its_placements_and_devices() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let bus = add_track(&mut session, "Bus");
    let drums = add_track(&mut session, "Drums");
    let clip = import_tone(&mut session);
    session
        .apply(EditCommand::TrackSetOutput {
            track: drums,
            output: OutputTarget::Bus(bus),
        })
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track: drums,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    add_gain(&mut session, drums);

    session
        .apply(EditCommand::TrackRemove { track: drums })
        .unwrap();

    let state = session.state();
    assert!(state.placements.is_empty());
    assert!(state.devices.is_empty());
    assert_eq!(state.tracks_in_order(), vec![bus]);
}

#[test]
fn removing_a_bus_sends_the_tracks_that_output_to_it_to_master_and_one_undo_restores_it() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let bus = add_track(&mut session, "Bus");
    let drums = add_track(&mut session, "Drums");
    let bass = add_track(&mut session, "Bass");
    for track in [drums, bass] {
        session
            .apply(EditCommand::TrackSetOutput {
                track,
                output: OutputTarget::Bus(bus),
            })
            .unwrap();
    }
    add_send(&mut session, drums, bus);
    let before = session.state().clone();

    session
        .apply(EditCommand::TrackRemove { track: bus })
        .unwrap();

    let state = session.state();
    assert_eq!(state.tracks_in_order(), vec![drums, bass]);
    assert_eq!(state.tracks[&drums].output, OutputTarget::Parent);
    assert_eq!(state.tracks[&bass].output, OutputTarget::Parent);
    assert!(state.routing.sends.is_empty());

    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn a_second_send_between_the_same_tracks_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let a = add_track(&mut session, "A");
    let bus = add_track(&mut session, "Bus");
    let send = EditCommand::RoutingAddSend {
        from: MixerChannel::Track(a),
        to_bus: bus,
        gain_db: -3.0,
        pre_fader: true,
    };
    session.apply(send.clone()).unwrap();

    let error = session.apply(send).unwrap_err();

    assert!(matches!(error, CoreError::DuplicateSend { .. }));
}

#[test]
fn mixer_values_are_clamped_and_non_finite_values_are_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");

    session
        .apply(EditCommand::TrackSetMixer {
            track,
            gain_db: Some(500.0),
            pan: Some(-4.0),
            mute: None,
            solo: None,
        })
        .unwrap();
    let refused = session.apply(EditCommand::TrackSetMixer {
        track,
        gain_db: Some(f32::NAN),
        pan: None,
        mute: None,
        solo: None,
    });

    let stored = &session.state().tracks[&track];
    assert_eq!((stored.gain_db, stored.pan), (24.0, -1.0));
    assert!(matches!(refused, Err(CoreError::NotFinite { .. })));
}

#[test]
fn a_new_device_with_out_of_range_parameters_is_refused() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let before = session.state().clone();

    let error = session
        .apply(EditCommand::DeviceInsert {
            target: DeviceTarget::Track(track),
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams {
                gain_db: 1.0e6,
                ..GainParams::default()
            })),
        })
        .unwrap_err();

    assert!(matches!(error, CoreError::Inconsistent(_)));
    assert_eq!(session.state(), &before);
}

#[test]
fn device_commands_keep_chain_order_and_clear_the_registry() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let first = add_gain(&mut session, track);
    let second = add_gain(&mut session, track);

    session
        .apply(EditCommand::DeviceMove {
            device: second,
            index: 0,
            target: None,
        })
        .unwrap();
    assert_eq!(
        session.state().tracks[&track].device_chain,
        vec![second, first]
    );

    session
        .apply(EditCommand::DeviceRemove { device: second })
        .unwrap();
    assert_eq!(session.state().tracks[&track].device_chain, vec![first]);
    assert!(!session.state().devices.contains_key(&second));
}

#[test]
fn a_command_that_changes_nothing_adds_no_undo_step_and_does_not_dirty() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    session.save().unwrap();

    session
        .apply(EditCommand::TrackSetMixer {
            track,
            gain_db: None,
            pan: None,
            mute: None,
            solo: None,
        })
        .unwrap();

    assert!(!session.is_dirty());
    session.undo().unwrap();
    assert!(
        session.state().tracks.is_empty(),
        "one undo must revert the track add"
    );
}

#[test]
fn undo_and_redo_walk_the_history() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let empty = session.state().clone();
    add_track(&mut session, "A");
    let one_track = session.state().clone();
    add_track(&mut session, "B");

    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &one_track);
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &empty);
    assert!(!session.undo().unwrap());
    assert!(session.redo().unwrap());
    assert_eq!(session.state(), &one_track);

    add_track(&mut session, "C");
    assert!(!session.can_redo(), "a new edit clears redo");
}

#[test]
fn a_transaction_collapses_a_drag_into_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    let before_drag = session.state().clone();
    let param: ParamId = "gain.gain_db".parse().unwrap();

    session.begin_transaction("Gain").unwrap();
    for step in 1..=20 {
        session
            .apply(EditCommand::SetDeviceParam {
                device,
                param,
                value: -f64::from(step),
            })
            .unwrap();
    }
    session.commit_transaction().unwrap();

    assert_eq!(session.undo_label(), Some("Gain"));
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before_drag);
}

fn add_send(session: &mut Session, from_track: TrackId, to_bus: TrackId) {
    session
        .apply(EditCommand::RoutingAddSend {
            from: MixerChannel::Track(from_track),
            to_bus,
            gain_db: 0.0,
            pre_fader: false,
        })
        .unwrap();
}

#[test]
fn a_send_changes_in_place_and_a_missing_field_keeps_its_value() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (a, b, c) = (
        add_track(&mut session, "A"),
        add_track(&mut session, "B"),
        add_track(&mut session, "C"),
    );
    add_send(&mut session, a, b);
    add_send(&mut session, a, c);

    session
        .apply(EditCommand::RoutingSetSend {
            from: MixerChannel::Track(a),
            to_bus: b,
            gain_db: Some(-6.0),
            pre_fader: None,
        })
        .unwrap();
    session
        .apply(EditCommand::RoutingSetSend {
            from: MixerChannel::Track(a),
            to_bus: b,
            gain_db: None,
            pre_fader: Some(true),
        })
        .unwrap();

    let sends = &session.state().routing.sends;
    assert_eq!(sends.len(), 2);
    assert_eq!(
        (sends[0].to_bus, sends[0].gain_db, sends[0].pre_fader),
        (b, -6.0, true),
        "the send keeps its place in the list"
    );
    assert_eq!(sends[1].to_bus, c);
}

#[test]
fn changing_a_send_that_does_not_exist_or_is_not_finite_leaves_the_state_alone() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (a, b, c) = (
        add_track(&mut session, "A"),
        add_track(&mut session, "B"),
        add_track(&mut session, "C"),
    );
    add_send(&mut session, a, b);
    let before = session.state().clone();

    let missing = session.apply(EditCommand::RoutingSetSend {
        from: MixerChannel::Track(a),
        to_bus: c,
        gain_db: Some(-3.0),
        pre_fader: None,
    });
    let not_finite = session.apply(EditCommand::RoutingSetSend {
        from: MixerChannel::Track(a),
        to_bus: b,
        gain_db: Some(f32::NAN),
        pre_fader: Some(true),
    });

    assert!(matches!(missing, Err(CoreError::SendNotFound { .. })));
    assert!(matches!(not_finite, Err(CoreError::NotFinite { .. })));
    assert_eq!(session.state(), &before);
}

#[test]
fn a_send_gain_drag_is_live_and_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let (a, b) = (add_track(&mut session, "A"), add_track(&mut session, "B"));
    add_send(&mut session, a, b);
    let before_drag = session.state().clone();

    session.begin_transaction("Change send").unwrap();
    for gain_db in [-3.0, -6.0, -9.0] {
        session
            .apply_live(EditCommand::RoutingSetSend {
                from: MixerChannel::Track(a),
                to_bus: b,
                gain_db: Some(gain_db),
                pre_fader: None,
            })
            .unwrap();
    }
    session.commit_transaction().unwrap();

    assert_eq!(session.state().routing.sends[0].gain_db, -9.0);
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before_drag);
}

#[test]
fn a_device_can_be_renamed_but_not_to_nothing_and_the_rename_undoes() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    let before = session.state().clone();

    session
        .apply(EditCommand::DeviceRename {
            device,
            name: "Vocal trim".to_owned(),
        })
        .unwrap();
    assert_eq!(session.state().devices[&device].name, "Vocal trim");

    let empty = session.apply(EditCommand::DeviceRename {
        device,
        name: "  ".to_owned(),
    });
    assert!(matches!(empty, Err(CoreError::EmptyName)));
    assert_eq!(session.state().devices[&device].name, "Vocal trim");

    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn transactions_cannot_nest_and_block_undo_and_save() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);

    assert!(matches!(
        session.commit_transaction(),
        Err(CoreError::NoTransaction)
    ));
    session.begin_transaction("drag").unwrap();

    assert!(matches!(
        session.begin_transaction("again"),
        Err(CoreError::TransactionActive)
    ));
    assert!(matches!(session.undo(), Err(CoreError::TransactionActive)));
    assert!(matches!(session.save(), Err(CoreError::TransactionActive)));
}

#[test]
fn saving_and_reopening_gives_the_same_project() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "Drums");
    add_gain(&mut session, track);
    import_tone(&mut session);
    session.save().unwrap();
    let saved = session.state().clone();
    drop(session);

    let (reopened, report) = Session::open(&project_path(&dir), ProcessKind::Cli).unwrap();

    assert_eq!(reopened.state(), &saved);
    assert!(!report.previous_session_crashed);
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        1,
        "the project is one file, with no journal left beside it"
    );
}

#[test]
fn saving_keeps_the_replaced_project_in_the_history() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "A");

    session.save().unwrap();

    assert_eq!(history_rows(&project_path(&dir), "save"), 1);
}

#[test]
fn only_the_last_ten_saves_are_kept() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    for round in 0..12 {
        add_track(&mut session, &format!("Track {round}"));
        session.save().unwrap();
    }

    assert_eq!(history_rows(&project_path(&dir), "save"), 10);
}

#[test]
fn a_project_open_for_editing_refuses_a_second_editor_but_allows_reading() {
    let dir = TempDir::new().unwrap();
    let session = new_session(&dir);

    let second = Session::open(&project_path(&dir), ProcessKind::Gui);
    let read_only = read_project(&project_path(&dir));

    let Err(CoreError::Locked(Some(holder))) = second else {
        panic!("expected a lock error naming the holder");
    };
    assert_eq!(holder.pid, std::process::id());
    assert_eq!(holder.kind, ProcessKind::Cli);
    assert!(read_only.is_ok());
    drop(session);
    assert!(Session::open(&project_path(&dir), ProcessKind::Gui).is_ok());
}

#[test]
fn a_clean_close_empties_the_owner_file_and_frees_the_project() {
    let dir = TempDir::new().unwrap();
    let session = new_session(&dir);
    let owner = daw_core::owner_file_for(&project_path(&dir));

    assert!(daw_core::project_in_use(&project_path(&dir)));
    assert!(!fs::read_to_string(&owner).unwrap().trim().is_empty());
    drop(session);

    assert!(!daw_core::project_in_use(&project_path(&dir)));
    assert!(fs::read_to_string(&owner).unwrap().trim().is_empty());
}

#[test]
fn an_owner_file_left_with_content_is_reported_as_a_crash() {
    let dir = TempDir::new().unwrap();
    drop(new_session(&dir));
    let owner = daw_core::owner_file_for(&project_path(&dir));
    fs::write(owner, r#"{"pid":1}"#).unwrap();

    let (session, report) = Session::open(&project_path(&dir), ProcessKind::Cli).unwrap();
    drop(session);
    let (_, second_report) = Session::open(&project_path(&dir), ProcessKind::Cli).unwrap();

    assert!(report.previous_session_crashed);
    assert!(!second_report.previous_session_crashed);
}

#[test]
fn an_autosave_newer_than_the_last_save_is_offered_and_can_be_recovered() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    assert_eq!(session.autosave().unwrap(), None, "nothing to autosave yet");
    add_track(&mut session, "Unsaved");
    let unsaved = session.state().clone();
    session.autosave().unwrap().unwrap();
    drop(session);

    let (mut reopened, report) = Session::open(&project_path(&dir), ProcessKind::Gui).unwrap();
    let autosave = report
        .recovery
        .expect("the autosave is newer than the last save");
    assert!(reopened.state().tracks.is_empty());
    reopened.recover(autosave).unwrap();

    assert_eq!(reopened.state(), &unsaved);
    assert!(reopened.is_dirty());
}

#[test]
fn a_save_makes_an_earlier_autosave_stale() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "A");
    session.autosave().unwrap().unwrap();
    assert!(session.pending_recovery().unwrap().is_some());

    session.save().unwrap();

    assert_eq!(session.pending_recovery().unwrap(), None);
}

#[test]
fn asset_paths_that_are_not_plain_relative_names_are_rejected() {
    for bad in [
        "../secret.wav",
        "audio/../../secret.wav",
        "..\\secret.wav",
        "/etc/passwd",
        "C:/x.wav",
        "audio/nul.wav",
        "audio/COM1",
        "audio/a:b.wav",
        "audio/ends_with_dot.",
        "",
    ] {
        assert!(
            matches!(
                validate_asset_path(bad),
                Err(CoreError::InvalidAssetPath { .. })
            ),
            "{bad:?}"
        );
    }
    assert!(validate_asset_path("audio/abc123_tone.wav").is_ok());
}

#[test]
fn a_project_file_with_a_traversal_asset_path_does_not_open() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    import_tone(&mut session);
    session.save().unwrap();
    drop(session);
    edit_project_json(&project_path(&dir), |project| {
        let assets = project["assets"].as_object_mut().unwrap();
        let asset = assets.values_mut().next().unwrap();
        asset["path"] = serde_json::json!("../secret.wav");
    });

    let result = Session::open(&project_path(&dir), ProcessKind::Cli);

    assert!(matches!(result, Err(CoreError::InvalidAssetPath { .. })));
}

#[test]
fn a_project_file_with_an_out_of_range_send_gain_does_not_open() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let drums = add_track(&mut session, "Drums");
    let reverb = add_track(&mut session, "Reverb");
    session
        .apply(EditCommand::RoutingAddSend {
            from: MixerChannel::Track(drums),
            to_bus: reverb,
            gain_db: -6.0,
            pre_fader: false,
        })
        .unwrap();
    session.save().unwrap();
    drop(session);
    edit_project_json(&project_path(&dir), |project| {
        project["routing"]["sends"][0]["gain_db"] = serde_json::json!(1000.0);
    });

    let result = Session::open(&project_path(&dir), ProcessKind::Cli);

    let Err(CoreError::Inconsistent(message)) = result else {
        panic!("expected an inconsistency error, got {result:?}");
    };
    assert!(message.contains("gain_db is 1000"), "{message}");
}

#[test]
fn only_the_current_schema_opens() {
    // 12 is the oldest released format, which still opens (`older_projects.rs`).
    for found in [11, u64::from(SCHEMA_VERSION) + 1] {
        let dir = TempDir::new().unwrap();
        let mut session = new_session(&dir);
        add_track(&mut session, "Unsaved");
        session.autosave().unwrap().unwrap();
        drop(session);
        let edit = |project: &mut serde_json::Value| {
            project["schema_version"] = serde_json::json!(found);
            // An old file may have a shape this build cannot parse at all.
            project["tracks"] = serde_json::json!("not a track map");
        };
        let conn = rusqlite::Connection::open(project_path(&dir)).unwrap();
        let json: String = conn
            .query_row(
                "SELECT json FROM history WHERE kind = 'autosave'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let mut value = serde_json::from_str(&json).unwrap();
        edit(&mut value);
        conn.execute(
            "UPDATE history SET json = ?1 WHERE kind = 'autosave'",
            [value.to_string()],
        )
        .unwrap();
        drop(conn);

        let (mut reopened, report) = Session::open(&project_path(&dir), ProcessKind::Gui).unwrap();
        let recovered = reopened.recover(report.recovery.unwrap());
        assert!(
            matches!(recovered, Err(CoreError::UnsupportedSchema { found: v, .. }) if v == found),
            "{recovered:?}"
        );
        drop(reopened);

        edit_project_json(&project_path(&dir), edit);
        let opened = Session::open(&project_path(&dir), ProcessKind::Cli);
        assert!(
            matches!(opened, Err(CoreError::UnsupportedSchema { found: v, .. }) if v == found),
            "{opened:?}"
        );
    }
}

fn synth() -> StockDevice {
    StockDevice::Synth(SynthParams::default())
}

fn add_keys(session: &mut Session) -> TrackId {
    let applied = session
        .apply(EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        })
        .unwrap();
    TrackId::new(applied.created.unwrap())
}

fn chain(session: &Session, track: TrackId) -> Vec<DeviceId> {
    session.state().tracks[&track].device_chain.clone()
}

fn assert_invalid_chain(session: &mut Session, command: EditCommand, reason: &str) {
    let before = session.state().clone();
    let result = session.apply(command);
    let Err(CoreError::InvalidChain(found)) = &result else {
        panic!("expected an invalid chain, got {result:?}");
    };
    assert_eq!(*found, reason);
    assert_eq!(session.state(), &before);
}

fn insert(track: TrackId, index: Option<usize>, device: StockDevice) -> EditCommand {
    EditCommand::DeviceInsert {
        target: DeviceTarget::Track(track),
        index,
        name: None,
        device: DeviceKind::Stock(device),
    }
}

#[test]
fn an_instrument_track_arrives_with_a_generator() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let keys = add_keys(&mut session);

    let devices = chain(&session, keys);
    assert_eq!(devices.len(), 1);
    assert_eq!(session.state().devices[&devices[0]].name, "Basic Synth");

    assert!(session.undo().unwrap());
    assert!(session.state().tracks.is_empty());
    assert!(session.state().devices.is_empty());
}

#[test]
fn the_generator_cannot_be_removed_moved_or_doubled() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let keys = add_keys(&mut session);
    let generator = chain(&session, keys)[0];
    let gain = add_gain(&mut session, keys);

    let missing = "an instrument track always has a generator; change it instead of removing it";
    let first = "the generator always comes first";
    let two = "an instrument track has only one generator; change it instead of adding another";
    assert_invalid_chain(
        &mut session,
        EditCommand::DeviceRemove { device: generator },
        missing,
    );
    assert_invalid_chain(
        &mut session,
        EditCommand::DeviceMove {
            device: generator,
            index: 1,
            target: None,
        },
        first,
    );
    assert_invalid_chain(
        &mut session,
        EditCommand::DeviceMove {
            device: gain,
            index: 0,
            target: None,
        },
        first,
    );
    assert_invalid_chain(
        &mut session,
        insert(keys, Some(0), StockDevice::Gain(GainParams::default())),
        first,
    );
    assert_invalid_chain(&mut session, insert(keys, None, synth()), two);
}

#[test]
fn a_generator_is_refused_on_audio_tracks_and_master() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let audio = add_track(&mut session, "Audio");
    let reason = "a generator only goes on an instrument track";

    assert_invalid_chain(&mut session, insert(audio, None, synth()), reason);
    assert_invalid_chain(
        &mut session,
        EditCommand::DeviceInsert {
            target: DeviceTarget::Master,
            index: None,
            name: None,
            device: DeviceKind::Stock(synth()),
        },
        reason,
    );
}

#[test]
fn replacing_the_generator_keeps_everything_else() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let keys = add_keys(&mut session);
    let audio = add_track(&mut session, "Audio");
    let bus = add_track(&mut session, "Bus");
    add_send(&mut session, keys, bus);
    // Only a plugin has a side input.
    session
        .apply(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(keys),
            device: common::absent_plugin(daw_model::DeviceCategory::Generator),
        })
        .unwrap();
    let generator = chain(&session, keys)[0];
    let gain = add_gain(&mut session, keys);
    let clip = ClipId::new(
        session
            .apply(EditCommand::MidiClipAdd { length: Tick(960) })
            .unwrap()
            .created
            .unwrap(),
    );
    session
        .apply(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: Tick(0),
            length: Tick(240),
            pitch: 60,
            velocity: 100,
            channel: 0,
        })
        .unwrap();
    session
        .apply(EditCommand::RoutingSetSidechain {
            to_device: generator,
            port: 1,
            from: SidechainSource::Track(audio),
            pre_fader: true,
        })
        .unwrap();
    let before = session.state().clone();
    assert_eq!(before.routing.sidechains.len(), 1);

    let applied = session
        .apply(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(keys),
            device: DeviceKind::Stock(synth()),
        })
        .unwrap();

    let new = DeviceId::new(applied.created.unwrap());
    assert_ne!(new, generator);
    assert_eq!(chain(&session, keys), vec![new, gain]);
    let state = session.state();
    assert!(!state.devices.contains_key(&generator));
    assert!(state.routing.sidechains.is_empty());
    assert_eq!(state.routing.sends, before.routing.sends);
    assert_eq!(state.clips, before.clips);
    assert_eq!(state.tracks[&keys].gain_db, before.tracks[&keys].gain_db);
    assert!(session.undo().unwrap());
    assert_eq!(session.state().devices, before.devices);
    assert_eq!(session.state().routing, before.routing);

    let effect = session.apply(EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(keys),
        device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
    });
    assert!(
        matches!(effect, Err(CoreError::InvalidChain(_))),
        "{effect:?}"
    );
    let on_audio = session.apply(EditCommand::GeneratorReplace {
        target: DeviceTarget::Track(audio),
        device: DeviceKind::Stock(synth()),
    });
    assert!(
        matches!(on_audio, Err(CoreError::InvalidChain(_))),
        "{on_audio:?}"
    );
    assert_eq!(session.state().devices, before.devices);
}

#[test]
fn importing_the_same_file_twice_reuses_the_asset() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);

    let first = import_tone(&mut session);
    let second = import_tone(&mut session);

    let state = session.state();
    assert_ne!(first, second);
    assert_eq!(state.assets.len(), 1);
    assert_eq!(state.clips.len(), 2);
    let asset = state.assets.values().next().unwrap();
    assert_eq!(
        (asset.sample_rate, asset.channels, asset.frames),
        (44_100, 2, 11_025)
    );
    assert!(
        stored_asset_paths(&project_path(&dir))
            .unwrap()
            .contains(&asset.path)
    );
    assert_eq!(asset.sha256.len(), 64);
}

#[test]
fn importing_a_file_that_is_not_audio_is_refused_and_stores_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let not_audio = dir.path().join("notes.wav");
    fs::write(&not_audio, b"this is not audio").unwrap();

    let result = session.apply(EditCommand::ClipImport { path: not_audio });

    assert!(matches!(result, Err(CoreError::Decode(_))));
    assert!(stored_asset_paths(&project_path(&dir)).unwrap().is_empty());
}

#[test]
fn an_import_can_be_undone_and_redone() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    import_tone(&mut session);
    let imported = session.state().clone();

    session.undo().unwrap();
    assert!(session.state().clips.is_empty());
    session.redo().unwrap();

    assert_eq!(session.state(), &imported);
}

#[test]
fn a_placement_without_an_end_covers_the_whole_clip() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let clip = import_tone(&mut session);

    let applied = session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(960),
            end: None,
            sub_track: None,
        })
        .unwrap();

    // 0.25 s at 120 bpm is half a beat: 480 ticks.
    let placement = &session.state().placements[&PlacementId::new(applied.created.unwrap())];
    assert_eq!(placement.range.start, Tick(960));
    assert_eq!(placement.range.end, Tick(1_440));
}

#[test]
fn moving_a_placement_keeps_its_length_and_can_change_track() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let a = add_track(&mut session, "A");
    let b = add_track(&mut session, "B");
    let clip = import_tone(&mut session);
    let placement = PlacementId::new(
        session
            .apply(EditCommand::PlacementAdd {
                clip,
                track: a,
                start: Tick(0),
                end: Some(Tick(100)),
                sub_track: None,
            })
            .unwrap()
            .created
            .unwrap(),
    );

    session
        .apply(EditCommand::PlacementMove {
            placement,
            start: Tick(5_000),
            track: Some(b),
            sub_track: None,
        })
        .unwrap();

    let moved = &session.state().placements[&placement];
    assert_eq!(
        (moved.range.start, moved.range.end, moved.track),
        (Tick(5_000), Tick(5_100), b)
    );
}

#[test]
fn runtime_actions_other_than_inspect_need_the_engine() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);

    assert!(session.run(&daw_model::RuntimeAction::InspectState).is_ok());
    assert!(matches!(
        session.run(&daw_model::RuntimeAction::TransportPlay),
        Err(CoreError::EngineUnavailable("transport_play"))
    ));
}

#[test]
fn creating_over_an_existing_project_is_refused() {
    let dir = TempDir::new().unwrap();
    drop(new_session(&dir));

    let result = Session::create_default(&project_path(&dir), ProcessKind::Cli);

    assert!(matches!(result, Err(CoreError::ProjectExists(_))));
}

#[test]
fn opening_a_file_that_is_not_a_project_is_refused_without_creating_a_lock() {
    let dir = TempDir::new().unwrap();
    init_state_dir();
    let missing = dir.path().join("missing.arc");
    let text = dir.path().join("notes.arc");
    fs::write(&text, "this is not a database").unwrap();
    let other_database = dir.path().join("other.arc");
    rusqlite::Connection::open(&other_database)
        .unwrap()
        .execute_batch("CREATE TABLE t (x)")
        .unwrap();

    for path in [&missing, &text, &other_database, &dir.path().to_path_buf()] {
        let result = Session::open(path, ProcessKind::Cli);

        assert!(matches!(result, Err(CoreError::NotAProject(_))), "{path:?}");
        assert!(!daw_core::owner_file_for(path).exists(), "{path:?}");
    }
}

#[test]
fn a_read_only_session_opens_beside_a_locked_one_and_refuses_every_change() {
    let dir = TempDir::new().unwrap();
    let mut editing = new_session(&dir);
    add_track(&mut editing, "Drums");
    editing.save().unwrap();
    add_track(&mut editing, "Bass");
    let autosave = editing.autosave().unwrap().unwrap();
    let before = fs::read(project_path(&dir)).unwrap();
    let files_before = fs::read_dir(dir.path()).unwrap().count();

    let mut viewing = Session::open_read_only(&project_path(&dir)).unwrap();

    assert!(viewing.is_read_only());
    assert!(!editing.is_read_only());
    assert_eq!(viewing.state().tracks.len(), 1);
    let refused = [
        viewing
            .apply(EditCommand::ClipImport { path: tone() })
            .map(drop),
        viewing.begin_transaction("drag"),
        viewing.undo().map(drop),
        viewing.redo().map(drop),
        viewing.recover(autosave),
        viewing.save(),
        viewing.autosave().map(drop),
        viewing.discard_recovery(),
    ];
    for result in refused {
        assert!(matches!(result, Err(CoreError::ReadOnly)), "{result:?}");
    }
    assert_eq!(fs::read(project_path(&dir)).unwrap(), before);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), files_before);
    assert!(
        stored_asset_paths(&project_path(&dir)).unwrap().is_empty(),
        "the refused import must not store the file"
    );
}

#[test]
fn a_read_only_session_needs_a_project_and_creates_nothing() {
    let dir = TempDir::new().unwrap();
    init_state_dir();
    let missing = dir.path().join("missing.arc");

    let result = Session::open_read_only(&missing);

    assert!(matches!(result, Err(CoreError::NotAProject(_))));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_pending_recovery_is_reported_until_it_is_set_aside() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    assert_eq!(session.pending_recovery().unwrap(), None);
    add_track(&mut session, "Unsaved");
    let autosave = session.autosave().unwrap().unwrap();

    assert_eq!(session.pending_recovery().unwrap(), Some(autosave));

    session.discard_recovery().unwrap();
    assert_eq!(session.pending_recovery().unwrap(), None);
}

#[test]
fn starting_audio_on_a_host_that_does_not_exist_leaves_no_engine() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let settings = daw_model::AudioOutputSettings {
        host: Some("no-such-host".to_owned()),
        ..Default::default()
    };

    let result = session.run(&daw_model::RuntimeAction::StartAudio(settings));

    assert!(matches!(result, Err(CoreError::Engine(_))));
    assert_eq!(session.audio_settings(), None);
    assert!(session.telemetry().is_none());
    assert!(
        session
            .run(&daw_model::RuntimeAction::StopAudio)
            .is_ok_and(|result| matches!(result, daw_core::ActionResult::Done))
    );
}

#[test]
fn save_as_copies_the_project_file_and_carries_on_editing_the_copy() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    import_tone(&mut session);
    add_track(&mut session, "Drums");
    let copy = dir.path().join("copy.arc");

    session.save_as(&copy).unwrap();

    assert_eq!(session.file(), copy);
    assert!(!session.is_dirty());
    assert_eq!(read_project(&copy).unwrap(), *session.state());
    assert_eq!(stored_asset_paths(&copy).unwrap().len(), 1);
    assert!(
        !dir.path().join("copy.arc.tmp").exists(),
        "the temporary copy is gone"
    );
    // The original still has the project as last saved: no tracks.
    assert!(read_project(&project_path(&dir)).unwrap().tracks.is_empty());
    // The original is free for another editor, and the copy is now the locked one.
    assert!(Session::open(&project_path(&dir), ProcessKind::Gui).is_ok());
    assert!(matches!(
        Session::open(&copy, ProcessKind::Gui),
        Err(CoreError::Locked(_))
    ));
    // Later saves go to the copy.
    add_track(&mut session, "Bass");
    session.save().unwrap();
    assert_eq!(read_project(&copy).unwrap().tracks.len(), 2);
}

#[test]
fn the_copy_made_by_save_as_starts_with_an_empty_history() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "A");
    session.save().unwrap();
    add_track(&mut session, "B");
    session.autosave().unwrap().unwrap();
    let copy = dir.path().join("copy.arc");

    session.save_as(&copy).unwrap();

    for kind in ["save", "autosave", "discarded_autosave"] {
        assert_eq!(history_rows(&copy, kind), 0, "{kind}");
    }
    assert_eq!(session.pending_recovery().unwrap(), None);
}

#[test]
fn save_as_over_an_existing_file_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "Drums");
    let taken = dir.path().join("taken.arc");
    fs::write(&taken, "keep me").unwrap();

    let result = session.save_as(&taken);

    assert!(matches!(result, Err(CoreError::ProjectExists(_))));
    assert_eq!(session.file(), project_path(&dir));
    assert!(session.is_dirty());
    assert_eq!(fs::read_to_string(&taken).unwrap(), "keep me");
}

#[test]
fn save_as_is_refused_during_a_transaction_and_for_a_read_only_session() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    session.begin_transaction("drag").unwrap();
    let copy = dir.path().join("copy.arc");

    assert!(matches!(
        session.save_as(&copy),
        Err(CoreError::TransactionActive)
    ));
    assert!(!copy.exists());

    session.commit_transaction().unwrap();
    let mut read_only = Session::open_read_only(&project_path(&dir)).unwrap();
    assert!(matches!(read_only.save_as(&copy), Err(CoreError::ReadOnly)));
}

#[test]
fn save_as_sets_the_old_autosaves_aside() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "Drums");
    session.autosave().unwrap().unwrap();
    assert!(session.pending_recovery().unwrap().is_some());
    let copy = dir.path().join("copy.arc");

    session.save_as(&copy).unwrap();

    assert_eq!(read_project(&copy).unwrap().tracks.len(), 1);
    let old = Session::open(&project_path(&dir), ProcessKind::Gui).unwrap();
    assert!(
        old.1.recovery.is_none(),
        "the work moved, so the old file offers no recovery"
    );
    assert_eq!(history_rows(&project_path(&dir), "discarded_autosave"), 1);
}

fn gain_param() -> ParamId {
    "gain.gain_db".parse().unwrap()
}

fn set_gain(device: DeviceId, value: f64) -> EditCommand {
    EditCommand::SetDeviceParam {
        device,
        param: gain_param(),
        value,
    }
}

#[test]
fn a_live_step_needs_an_open_transaction() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    let before = session.state().clone();

    let result = session.apply_live(set_gain(device, -6.0));

    assert!(matches!(result, Err(CoreError::NoTransaction)));
    assert_eq!(session.state(), &before);
}

/// Two tracks, a clip, a placement and a Gain device. Ids are handed out in order, so two
/// sessions built by this function hold identical projects.
struct LiveProject {
    a: TrackId,
    b: TrackId,
    clip: ClipId,
    placement: PlacementId,
    device: DeviceId,
}

fn build_live_project(session: &mut Session) -> LiveProject {
    let a = add_track(session, "A");
    let b = add_track(session, "B");
    let clip = import_tone(session);
    let placement = PlacementId::new(
        session
            .apply(EditCommand::PlacementAdd {
                clip,
                track: a,
                start: Tick(0),
                end: Some(Tick(100)),
                sub_track: None,
            })
            .unwrap()
            .created
            .unwrap(),
    );
    let device = add_gain(session, a);
    LiveProject {
        a,
        b,
        clip,
        placement,
        device,
    }
}

#[test]
fn a_live_drag_is_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    let before_drag = session.state().clone();

    session.begin_transaction("Gain").unwrap();
    for step in 1..=20 {
        session
            .apply_live(set_gain(device, -f64::from(step)))
            .unwrap();
    }
    session.commit_transaction().unwrap();

    assert_eq!(session.undo_label(), Some("Gain"));
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before_drag);
}

#[test]
fn every_live_command_changes_the_project_like_apply_does() {
    let live_dir = TempDir::new().unwrap();
    let mut live = new_session(&live_dir);
    let ids = build_live_project(&mut live);
    let applied_dir = TempDir::new().unwrap();
    let mut applied = new_session(&applied_dir);
    build_live_project(&mut applied);
    let commands = [
        set_gain(ids.device, -9.0),
        EditCommand::ClipSetGain {
            clip: ids.clip,
            gain_db: 4.5,
        },
        EditCommand::PlacementMove {
            placement: ids.placement,
            start: Tick(960),
            track: Some(ids.b),
            sub_track: None,
        },
        EditCommand::TrackSetMixer {
            track: ids.a,
            gain_db: Some(-3.0),
            pan: None,
            mute: None,
            solo: None,
        },
        EditCommand::TrackSetMixer {
            track: ids.a,
            gain_db: None,
            pan: Some(0.5),
            mute: None,
            solo: None,
        },
        EditCommand::MasterSetMixer {
            gain_db: Some(-2.0),
            mute: None,
        },
    ];

    live.begin_transaction("All").unwrap();
    for command in commands.clone() {
        live.apply_live(command).unwrap();
    }
    live.commit_transaction().unwrap();
    for command in commands {
        applied.apply(command).unwrap();
    }

    assert_eq!(live.state(), applied.state());
}

#[test]
fn a_live_trim_is_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = import_tone(&mut session);
    let whole = session.state().clips[&clip].as_audio().unwrap().clone();
    let before_drag = session.state().clone();

    session.begin_transaction("Trim clip").unwrap();
    for step in 1..=5u64 {
        session
            .apply_live(EditCommand::ClipSetTrim {
                clip,
                source_start: step * 100,
                source_length: whole.source_length - 2 * step * 100,
            })
            .unwrap();
    }
    session.commit_transaction().unwrap();

    assert_eq!(
        session.state().clips[&clip]
            .as_audio()
            .unwrap()
            .source_start,
        500
    );
    assert_eq!(session.undo_label(), Some("Trim clip"));
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before_drag);
}

#[test]
fn a_live_trim_past_the_end_of_the_file_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = import_tone(&mut session);
    let whole = session.state().clips[&clip].as_audio().unwrap().clone();
    let label_before = session.undo_label().map(str::to_owned);

    session.begin_transaction("Trim clip").unwrap();
    let result = session.apply_live(EditCommand::ClipSetTrim {
        clip,
        source_start: 1,
        source_length: whole.source_length,
    });
    assert!(result.is_err());
    assert_eq!(session.state().clips[&clip].as_audio(), Some(&whole));
    session.commit_transaction().unwrap();
    assert_eq!(session.undo_label().map(str::to_owned), label_before);
}

#[test]
fn a_mixer_command_that_sets_two_fields_is_not_run_in_place() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    session.begin_transaction("Mixer").unwrap();

    let result = session.apply_live(EditCommand::TrackSetMixer {
        track,
        gain_db: Some(-3.0),
        pan: Some(f32::NAN),
        mute: None,
        solo: None,
    });

    assert!(result.is_err());
    assert_eq!(session.state().tracks[&track].gain_db, 0.0);
}

#[test]
fn a_command_that_cannot_run_in_place_goes_through_apply() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);

    session
        .apply_live(EditCommand::TrackAdd {
            name: "A".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap();

    assert_eq!(session.state().tracks.len(), 1);
    assert!(session.can_undo());
}

#[test]
fn a_failed_live_step_changes_nothing_and_the_drag_goes_on() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    session.begin_transaction("Gain").unwrap();
    session.apply_live(set_gain(device, -6.0)).unwrap();
    let mid_drag = session.state().clone();

    assert!(session.apply_live(set_gain(device, f64::NAN)).is_err());
    assert!(
        session
            .apply_live(set_gain(DeviceId::new(9_999), -1.0))
            .is_err()
    );
    assert_eq!(session.state(), &mid_drag);

    session.apply_live(set_gain(device, -12.0)).unwrap();
    session.commit_transaction().unwrap();
    assert!(session.undo().unwrap());
}

#[test]
fn a_transaction_whose_edits_cancel_out_leaves_no_undo_step_and_no_unsaved_changes() {
    // Both ways of editing inside a transaction.
    for live in [false, true] {
        let dir = TempDir::new().unwrap();
        let mut session = new_session(&dir);
        let track = add_track(&mut session, "A");
        let device = add_gain(&mut session, track);
        session.save().unwrap();
        let edit = |session: &mut Session, gain_db| {
            let command = set_gain(device, gain_db);
            if live {
                session.apply_live(command).map(drop).unwrap();
            } else {
                session.apply(command).map(drop).unwrap();
            }
        };

        session.begin_transaction("Gain").unwrap();
        edit(&mut session, -6.0);
        assert!(session.is_dirty(), "dirty while the edit is in");
        edit(&mut session, 0.0);
        session.commit_transaction().unwrap();

        assert!(!session.is_dirty(), "live: {live}");
        assert_ne!(session.undo_label(), Some("Gain"), "live: {live}");
    }
}

#[test]
fn a_transaction_leaves_the_project_as_saved_or_unsaved_as_its_result() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);

    // Changing nothing does not make an unsaved project saved.
    session.begin_transaction("Gain").unwrap();
    session.apply_live(set_gain(device, -6.0)).unwrap();
    session.apply_live(set_gain(device, 0.0)).unwrap();
    session.commit_transaction().unwrap();
    assert!(session.is_dirty());

    // Changing something makes a saved project unsaved.
    session.save().unwrap();
    assert!(!session.is_dirty());
    session.begin_transaction("Gain").unwrap();
    session.apply_live(set_gain(device, -6.0)).unwrap();
    session.commit_transaction().unwrap();
    assert!(session.is_dirty());
    assert_eq!(session.undo_label(), Some("Gain"));
}

#[test]
fn undo_back_to_the_saved_project_leaves_it_saved() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    session.save().unwrap();

    session.apply(set_gain(device, -6.0)).unwrap();
    assert!(session.is_dirty());
    session.undo().unwrap();
    assert!(!session.is_dirty(), "undo returned to the saved state");
    session.redo().unwrap();
    assert!(session.is_dirty());
}

#[test]
fn undoing_past_the_saved_project_dirties_it_and_redo_returns_to_it() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    session.apply(set_gain(device, -6.0)).unwrap();
    session.save().unwrap();

    session.undo().unwrap();
    assert!(session.is_dirty(), "the saved edit was undone");
    session.redo().unwrap();
    assert!(!session.is_dirty(), "redo returned to the saved state");
}

#[test]
fn undo_after_a_save_as_compares_with_the_copy() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let device = add_gain(&mut session, track);
    session.apply(set_gain(device, -6.0)).unwrap();
    let copy = dir.path().join("copy");
    session.save_as(&copy).unwrap();

    session.undo().unwrap();
    assert!(session.is_dirty());
    session.redo().unwrap();
    assert!(!session.is_dirty());
}

/// The fixture tone is 0.25 s, which is 480 ticks at 120 bpm.
fn place_tone(session: &mut Session, track: TrackId, start: u64) -> PlacementId {
    let clip = import_tone(session);
    let applied = session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(start),
            end: None,
            sub_track: None,
        })
        .unwrap();
    PlacementId::new(applied.created.unwrap())
}

fn resize(session: &mut Session, placement: PlacementId, start: u64, end: u64) {
    session
        .apply(EditCommand::PlacementResize {
            placement,
            start: Tick(start),
            end: Tick(end),
        })
        .unwrap();
}

#[test]
fn resizing_the_right_edge_shortens_and_grows_back_but_stops_at_the_audio() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let placement = place_tone(&mut session, track, 960);

    resize(&mut session, placement, 960, 1_200);
    assert_eq!(
        session.state().placements[&placement].range.end,
        Tick(1_200)
    );

    resize(&mut session, placement, 960, 9_999);
    let restored = &session.state().placements[&placement];
    assert_eq!(
        (restored.range.start, restored.range.end),
        (Tick(960), Tick(1_440))
    );
    assert_eq!(restored.source_offset_samples, 0);
}

#[test]
fn resizing_the_left_edge_moves_the_source_offset_and_stops_at_the_first_frame() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let placement = place_tone(&mut session, track, 960);

    // 240 of the 480 ticks cut from the front: 6,000 of the 12,000 project samples.
    resize(&mut session, placement, 1_200, 1_440);
    let trimmed = &session.state().placements[&placement];
    assert_eq!(
        (trimmed.range.start, trimmed.range.end),
        (Tick(1_200), Tick(1_440))
    );
    assert_eq!(trimmed.source_offset_samples, 6_000);

    resize(&mut session, placement, 0, 1_440);
    let restored = &session.state().placements[&placement];
    assert_eq!(
        (restored.range.start, restored.range.end),
        (Tick(960), Tick(1_440))
    );
    assert_eq!(restored.source_offset_samples, 0);
}

#[test]
fn a_resize_to_nothing_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let placement = place_tone(&mut session, track, 960);
    let before = session.state().clone();

    let result = session.apply(EditCommand::PlacementResize {
        placement,
        start: Tick(1_000),
        end: Tick(1_000),
    });

    assert!(matches!(result, Err(CoreError::EmptyRange)));
    assert_eq!(session.state(), &before);
}

#[test]
fn a_live_resize_drag_is_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let placement = place_tone(&mut session, track, 960);
    let before_drag = session.state().clone();

    session.begin_transaction("Trim placement").unwrap();
    for end in [1_400, 1_300, 1_200] {
        session
            .apply_live(EditCommand::PlacementResize {
                placement,
                start: Tick(960),
                end: Tick(end),
            })
            .unwrap();
    }
    session.commit_transaction().unwrap();

    assert_eq!(
        session.state().placements[&placement].range.end,
        Tick(1_200)
    );
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before_drag);
}

#[test]
fn splitting_makes_two_placements_that_continue_the_same_audio() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let placement = place_tone(&mut session, track, 960);
    let before = session.state().clone();

    let applied = session
        .apply(EditCommand::PlacementSplit {
            placements: vec![placement],
            at: Tick(1_200),
        })
        .unwrap();

    let first = &session.state().placements[&placement];
    let second = &session.state().placements[&PlacementId::new(applied.created.unwrap())];
    assert_eq!(
        (first.range.start, first.range.end),
        (Tick(960), Tick(1_200))
    );
    assert_eq!(
        (second.range.start, second.range.end),
        (Tick(1_200), Tick(1_440))
    );
    assert_eq!(first.clip, second.clip);
    assert_eq!(second.source_offset_samples, 6_000);

    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn splitting_only_cuts_placements_the_position_falls_inside() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let a = add_track(&mut session, "A");
    let b = add_track(&mut session, "B");
    let crossed = place_tone(&mut session, a, 0);
    let later = place_tone(&mut session, b, 2_000);

    session
        .apply(EditCommand::PlacementSplit {
            placements: vec![crossed, later],
            at: Tick(240),
        })
        .unwrap();

    assert_eq!(session.state().placements.len(), 3);
    assert_eq!(session.state().placements[&later].range.start, Tick(2_000));

    let nothing = session.apply(EditCommand::PlacementSplit {
        placements: vec![later],
        at: Tick(240),
    });
    assert!(matches!(nothing, Err(CoreError::NothingToSplit)));
}

#[test]
fn a_duplicate_shows_the_same_part_of_the_clip_at_the_new_position() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let a = add_track(&mut session, "A");
    let b = add_track(&mut session, "B");
    let placement = place_tone(&mut session, a, 0);
    resize(&mut session, placement, 120, 360);

    let applied = session
        .apply(EditCommand::PlacementDuplicate {
            placement,
            track: b,
            start: Tick(2_000),
            sub_track: None,
        })
        .unwrap();

    let original = session.state().placements[&placement].clone();
    let copy = &session.state().placements[&PlacementId::new(applied.created.unwrap())];
    assert_eq!(copy.clip, original.clip);
    assert_eq!(copy.track, b);
    assert_eq!(copy.source_offset_samples, original.source_offset_samples);
    assert_eq!(
        (copy.range.start, copy.range.end),
        (Tick(2_000), Tick(2_240))
    );
}

#[test]
fn an_empty_placement_has_a_clip_without_audio_and_cannot_grow_past_its_length() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");

    let applied = session
        .apply(EditCommand::PlacementAddEmpty {
            track,
            start: Tick(3_840),
            end: Tick(7_680),
            sub_track: None,
        })
        .unwrap();
    let placement = PlacementId::new(applied.created.unwrap());

    let clip = &session.state().clips[&session.state().placements[&placement].clip];
    // 4 beats at 120 bpm is 2 seconds, which is 96,000 samples at 48 kHz.
    assert_eq!(
        clip,
        &Clip::Empty(EmptyClip {
            length_samples: 96_000
        })
    );

    resize(&mut session, placement, 3_840, 99_999);
    assert_eq!(
        session.state().placements[&placement].range.end,
        Tick(7_680)
    );
    resize(&mut session, placement, 3_840, 5_000);
    assert_eq!(
        session.state().placements[&placement].range.end,
        Tick(5_000)
    );
}

#[test]
fn a_track_cannot_be_added_or_renamed_with_a_blank_name() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "A");
    let before = session.state().clone();

    let added = session.apply(EditCommand::TrackAdd {
        name: "  ".to_owned(),
        output: OutputTarget::Parent,
        kind: Default::default(),
    });
    let renamed = session.apply(EditCommand::TrackRename {
        track,
        name: "  ".to_owned(),
    });

    assert!(matches!(added, Err(CoreError::EmptyName)));
    assert!(matches!(renamed, Err(CoreError::EmptyName)));
    assert_eq!(session.state(), &before);
}

/// Copies `source` together with a genuine hot rollback journal to `dest` by starting a write
/// transaction with a tiny page cache so SQLite spills dirty pages to disk before committing.
fn snapshot_with_hot_journal(source: &Path, dest: &Path, table_sql: &str) {
    let conn = rusqlite::Connection::open(source).unwrap();
    conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    conn.pragma_update(None, "cache_size", 1).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    for i in 0..40 {
        conn.execute(table_sql, [format!("row-{i}-{}", "x".repeat(512))])
            .unwrap();
    }

    let source_journal = PathBuf::from(format!("{}-journal", source.display()));
    let dest_journal = PathBuf::from(format!("{}-journal", dest.display()));
    assert!(
        source_journal.exists(),
        "expected SQLite to spill a journal"
    );
    fs::copy(source, dest).unwrap();
    fs::copy(&source_journal, &dest_journal).unwrap();
    conn.execute_batch("ROLLBACK").unwrap();

    // Confirm a plain read-only open really fails on the snapshot's hot journal.
    let probe = rusqlite::Connection::open_with_flags(
        dest,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let err = probe
        .pragma_query_value(None, "application_id", |row| row.get::<_, i32>(0))
        .unwrap_err();
    assert!(
        matches!(
            err,
            rusqlite::Error::SqliteFailure(failure, _)
                if failure.extended_code.get() == rusqlite::ffi::SQLITE_READONLY_ROLLBACK
        ),
        "expected SQLITE_READONLY_ROLLBACK, got {err:?}"
    );
}

#[test]
fn read_only_opens_recover_a_hot_journal_and_preserve_crash_state() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    add_track(&mut session, "Saved");
    session.save().unwrap();
    add_track(&mut session, "Unsaved");
    let autosave = session.autosave().unwrap().unwrap();
    drop(session);

    let source = project_path(&dir);
    let insert_history =
        "INSERT INTO history (kind, written_at_ms, json) VALUES ('autosave', 0, ?1)";

    let for_read = dir.path().join("crashed_read.arc");
    snapshot_with_hot_journal(&source, &for_read, insert_history);
    let owner = daw_core::owner_file_for(&for_read);
    fs::create_dir_all(owner.parent().unwrap()).unwrap();
    fs::write(&owner, r#"{"pid":1}"#).unwrap();

    let state = read_project(&for_read).unwrap();
    assert_eq!(state.tracks.len(), 1);
    assert!(!PathBuf::from(format!("{}-journal", for_read.display())).exists());

    // The read-only recovery must not disturb the lock owner or autosave history.
    let (reopened, report) = Session::open(&for_read, ProcessKind::Gui).unwrap();
    assert!(report.previous_session_crashed);
    assert_eq!(report.recovery, Some(autosave));
    drop(reopened);

    let for_assets = dir.path().join("crashed_assets.arc");
    snapshot_with_hot_journal(&source, &for_assets, insert_history);
    assert!(stored_asset_paths(&for_assets).unwrap().is_empty());

    let for_session = dir.path().join("crashed_session.arc");
    snapshot_with_hot_journal(&source, &for_session, insert_history);
    let viewing = Session::open_read_only(&for_session).unwrap();
    assert!(viewing.is_read_only());
    assert_eq!(viewing.state().tracks.len(), 1);
}

#[test]
fn a_non_project_database_with_a_hot_journal_is_reported_as_not_a_project() {
    let dir = TempDir::new().unwrap();
    init_state_dir();
    let source = dir.path().join("other.arc");
    rusqlite::Connection::open(&source)
        .unwrap()
        .execute_batch("CREATE TABLE t (x TEXT)")
        .unwrap();

    let crashed = dir.path().join("other_crashed.arc");
    snapshot_with_hot_journal(&source, &crashed, "INSERT INTO t (x) VALUES (?1)");

    assert!(matches!(
        read_project(&crashed),
        Err(CoreError::NotAProject(_))
    ));
}

#[test]
fn edits_that_point_outside_the_project_are_refused_and_change_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = Session::create(
        &common::project_path(&dir, "bounds.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap();
    let mut add = |name: &str| {
        let id = session
            .apply(EditCommand::TrackAdd {
                name: name.to_owned(),
                output: OutputTarget::Parent,
                kind: Default::default(),
            })
            .unwrap()
            .created
            .unwrap();
        TrackId::new(id)
    };
    let (track, bus) = (add("A"), add("B"));
    session
        .apply(EditCommand::TrackSetMonitor {
            track,
            mode: daw_model::MonitorMode::On,
        })
        .unwrap();
    let before = session.state().clone();

    let past_the_end = session.apply(EditCommand::DeviceInsert {
        target: DeviceTarget::Track(track),
        index: Some(3),
        name: None,
        device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
    });
    assert!(matches!(
        past_the_end,
        Err(CoreError::IndexOutOfRange { index: 3, len: 0 })
    ));
    let no_send = session.apply(EditCommand::RoutingRemoveSend {
        from: MixerChannel::Track(track),
        to_bus: bus,
    });
    assert!(matches!(no_send, Err(CoreError::SendNotFound { .. })));
    let empty = session.apply(EditCommand::PlacementAddEmpty {
        track,
        start: Tick(10),
        end: Tick(10),
        sub_track: None,
    });
    assert!(matches!(empty, Err(CoreError::EmptyRange)));
    let moved = session.apply(EditCommand::TrackMove {
        track,
        index: 9,
        group: None,
    });
    assert!(matches!(moved, Err(CoreError::IndexOutOfRange { .. })));
    let no_clip = session.apply(EditCommand::ClipSetGain {
        clip: ClipId::new(404),
        gain_db: 0.0,
    });
    assert!(matches!(no_clip, Err(CoreError::NotFound { .. })));
    assert_eq!(session.state(), &before);
}

#[test]
fn a_project_from_a_newer_container_version_is_not_opened() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "newer.arc");
    drop(Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap());
    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();

    assert!(matches!(
        daw_core::read_project(&path),
        Err(CoreError::UnsupportedContainer { found: 99, .. })
    ));
}

/// A project file made by someone else can hold any text where the audio's hash belongs, and
/// that text names cache files.
#[test]
fn a_project_whose_audio_hash_is_not_a_hash_is_not_opened() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "evil.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    session
        .apply(EditCommand::ClipImport {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav"),
        })
        .unwrap();
    session.save().unwrap();
    drop(session);

    for hash in ["../../../escaped", "/tmp/anywhere", "ABC", ""] {
        common::edit_project_json(&path, |project| {
            for asset in project["assets"].as_object_mut().unwrap().values_mut() {
                asset["sha256"] = serde_json::Value::String(hash.to_owned());
            }
        });

        assert!(daw_core::read_project(&path).is_err(), "{hash:?}");
    }
}

/// Extreme values used to be accepted, then vanished from renders or aborted them.
#[test]
fn tempos_and_positions_far_outside_music_are_refused() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "extreme.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    let track = session
        .apply(EditCommand::TrackAdd {
            name: "A".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap()
        .created
        .unwrap();
    let track = TrackId::new(track);
    let before = session.state().clone();
    let far = Tick(daw_model::MAX_TICK + 1);

    let tempo = |tick, bpm| EditCommand::SetTempo { tick, bpm };
    for command in [
        tempo(Tick(0), 1e-30),
        tempo(Tick(0), 1e30),
        tempo(far, 120.0),
        EditCommand::PlacementAddEmpty {
            track,
            start: far,
            end: Tick(far.0 + 960),
            sub_track: None,
        },
    ] {
        assert!(session.apply(command.clone()).is_err(), "{command:?}");
    }
    assert_eq!(session.state(), &before);
}

/// The longest render is what one WAV file can hold.
#[test]
fn a_project_too_long_for_one_wav_file_is_not_rendered() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "long.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    session
        .apply(EditCommand::ClipImport {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav"),
        })
        .unwrap();
    let clip = *session.state().clips.keys().next().unwrap();
    let track = session
        .apply(EditCommand::TrackAdd {
            name: "A".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap()
        .created
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track: TrackId::new(track),
            start: Tick(100_000_000),
            end: None,
            sub_track: None,
        })
        .unwrap();
    session.save().unwrap();
    let out = dir.path().join("long.wav");

    let result = daw_core::render_mixdown(&path, session.state(), &out);

    assert!(
        matches!(result, Err(CoreError::RenderTooLong { .. })),
        "{result:?}"
    );
    assert!(!out.exists());
}

/// The decoded and peaks caches are shared between projects and named by the hash, so audio
/// that is not what its hash says must never reach them.
#[test]
fn stored_audio_that_does_not_match_its_hash_is_not_loaded() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "swapped.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    session
        .apply(EditCommand::ClipImport {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav"),
        })
        .unwrap();
    let clip = *session.state().clips.keys().next().unwrap();
    let track = session
        .apply(EditCommand::TrackAdd {
            name: "A".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap()
        .created
        .unwrap();
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track: TrackId::new(track),
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    session.save().unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE assets SET data = zeroblob(length(data))", [])
        .unwrap();

    let result = daw_core::render_mixdown(&path, session.state(), &dir.path().join("out.wav"));

    let message = result.unwrap_err().to_string();
    assert!(message.contains("tone.wav"), "{message}");
}

/// Sample counts come from the file and get added together, so absurd ones must not get in.
#[test]
fn a_project_with_an_absurd_sample_count_is_not_opened() {
    let dir = TempDir::new().unwrap();
    let path = common::project_path(&dir, "huge.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    session
        .apply(EditCommand::ClipImport {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav"),
        })
        .unwrap();
    session.save().unwrap();
    drop(session);

    common::edit_project_json(&path, |project| {
        for asset in project["assets"].as_object_mut().unwrap().values_mut() {
            asset["frames"] = serde_json::Value::from(u64::MAX);
        }
    });

    assert!(daw_core::read_project(&path).is_err());
}

fn add_instrument(session: &mut Session, name: &str) -> TrackId {
    let applied = session
        .apply(EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        })
        .unwrap();
    TrackId::new(applied.created.unwrap())
}

fn place(session: &mut Session, clip: ClipId, track: TrackId) -> PlacementId {
    let applied = session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    PlacementId::new(applied.created.unwrap())
}

#[track_caller]
fn assert_wrong_kind(session: &mut Session, command: EditCommand) {
    let before = session.state().clone();

    let result = session.apply(command);

    assert!(
        matches!(result, Err(CoreError::WrongTrackKind { .. })),
        "{result:?}"
    );
    assert_eq!(*session.state(), before);
}

#[test]
fn a_clip_only_goes_on_a_track_of_its_kind() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let audio = add_track(&mut session, "Audio");
    let keys = add_instrument(&mut session, "Keys");
    let tone = import_tone(&mut session);
    let midi = session
        .apply(EditCommand::MidiClipAdd { length: Tick(960) })
        .unwrap();
    let midi = ClipId::new(midi.created.unwrap());
    let on_audio = place(&mut session, tone, audio);
    let on_keys = place(&mut session, midi, keys);

    for (clip, track) in [(tone, keys), (midi, audio)] {
        assert_wrong_kind(
            &mut session,
            EditCommand::PlacementAdd {
                clip,
                track,
                start: Tick(0),
                end: None,
                sub_track: None,
            },
        );
    }
    for (placement, track) in [(on_audio, keys), (on_keys, audio)] {
        assert_wrong_kind(
            &mut session,
            EditCommand::PlacementMove {
                placement,
                start: Tick(0),
                track: Some(track),
                sub_track: None,
            },
        );
        assert_wrong_kind(
            &mut session,
            EditCommand::PlacementDuplicate {
                placement,
                start: Tick(0),
                track,
                sub_track: None,
            },
        );
    }
}

#[test]
fn an_instrument_track_has_no_input() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let keys = add_instrument(&mut session, "Keys");

    assert_wrong_kind(
        &mut session,
        EditCommand::TrackSetInput {
            track: keys,
            input: Some(TrackInput {
                first_channel: 0,
                stereo: false,
            }),
        },
    );
}

#[test]
fn nothing_outputs_or_sends_to_an_instrument_track() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let audio = add_track(&mut session, "Audio");
    let keys = add_instrument(&mut session, "Keys");

    assert_wrong_kind(
        &mut session,
        EditCommand::TrackSetOutput {
            track: audio,
            output: OutputTarget::Bus(keys),
        },
    );
    assert_wrong_kind(
        &mut session,
        EditCommand::RoutingAddSend {
            from: MixerChannel::Track(audio),
            to_bus: keys,
            gain_db: 0.0,
            pre_fader: false,
        },
    );
    assert!(daw_core::routing_targets(session.state(), MixerChannel::Track(audio)).is_empty());
}

fn add_drum_kit(session: &mut Session) -> DeviceId {
    let track = session
        .apply(EditCommand::TrackAdd {
            name: "Drums".to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        })
        .unwrap();
    let applied = session
        .apply(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(TrackId::new(track.created.unwrap())),
            device: DeviceKind::Stock(StockDevice::DrumKit(Default::default())),
        })
        .unwrap();
    DeviceId::new(applied.created.unwrap())
}

fn pad(session: &Session, device: DeviceId, note: u8) -> Option<Pad> {
    match &session.state().devices[&device].kind {
        DeviceKind::Stock(StockDevice::DrumKit(kit)) => kit.pads.get(&note).cloned(),
        other => panic!("not a Drum Kit: {other:?}"),
    }
}

#[test]
fn a_new_sound_keeps_the_pads_settings_and_the_project_reopens() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let device = add_drum_kit(&mut session);
    let set = |name: Option<&str>| EditCommand::DrumPadSet {
        device,
        note: 36,
        path: tone(),
        name: name.map(str::to_owned),
    };
    session.apply(set(Some("Kick"))).unwrap();
    session
        .apply(EditCommand::SetDeviceParam {
            device,
            param: "drum.36.pan".parse().unwrap(),
            value: 0.5,
        })
        .unwrap();

    session.apply(set(None)).unwrap();
    session.save().unwrap();

    let kept = pad(&session, device, 36).unwrap();
    assert_eq!(
        (kept.name.as_str(), kept.layers[0].file.as_str()),
        ("tone", "tone.wav")
    );
    assert!((kept.pan - 0.5).abs() < f32::EPSILON);
    let reopened = read_project(&project_path(&dir)).unwrap();
    assert_eq!(&reopened, session.state());
}

#[test]
fn a_refused_pad_stores_no_audio() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session, "Keys");
    let gain = add_gain(&mut session, track);
    let kit = add_drum_kit(&mut session);
    let set = |device, note| EditCommand::DrumPadSet {
        device,
        note,
        path: tone(),
        name: None,
    };

    assert!(matches!(
        session.apply(set(gain, 36)),
        Err(CoreError::NotADrumKit(_))
    ));
    assert!(session.apply(set(kit, 128)).is_err());

    assert!(session.state().assets.is_empty());
    assert!(stored_asset_paths(&project_path(&dir)).unwrap().is_empty());
}

#[test]
fn a_kit_with_a_missing_sound_is_refused_before_anything_changes() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let device = add_drum_kit(&mut session);
    let folder = dir.path().join("kit");
    fs::create_dir_all(folder.join("Kicks")).unwrap();
    fs::write(
        folder.join("kit.json"),
        r#"{"pads":[{"note":36,"file":"Kicks/Gone.wav","name":"Gone"}]}"#,
    )
    .unwrap();

    assert!(drum_kit_commands(session.state(), device, &folder).is_err());

    fs::copy(tone(), folder.join("Kicks/Gone.wav")).unwrap();
    for command in drum_kit_commands(session.state(), device, &folder).unwrap() {
        session.apply(command).unwrap();
    }
    assert_eq!(session.state().devices[&device].name, "Drum Kit · kit");
    assert!(pad(&session, device, 36).is_some());
}

#[test]
fn layers_split_the_velocities_and_each_edit_undoes() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let device = add_drum_kit(&mut session);
    let note = 36;
    session
        .apply(EditCommand::DrumPadSet {
            device,
            note,
            path: tone(),
            name: None,
        })
        .unwrap();
    let add = |from| EditCommand::DrumLayerAdd {
        device,
        note,
        path: tone(),
        from,
    };
    session.apply(add(None)).unwrap();
    session.apply(add(None)).unwrap();
    let starts = |session: &Session| -> Vec<u8> {
        let pad = pad(session, device, note).unwrap();
        pad.layers.iter().map(|layer| layer.from).collect()
    };
    assert_eq!(starts(&session), [1, 64, 96]);
    assert!(matches!(
        session.apply(add(Some(96))),
        Err(CoreError::NoRoomForLayer(36))
    ));

    let split = |layer, from| EditCommand::DrumLayerSplit {
        device,
        note,
        layer,
        from,
    };
    session.apply(split(1, 120)).unwrap();
    assert_eq!(starts(&session), [1, 95, 96]);
    session.undo().unwrap();

    let remove = |layer| EditCommand::DrumLayerRemove {
        device,
        note,
        layer,
    };
    session.apply(remove(0)).unwrap();
    assert_eq!(starts(&session), [1, 96]);
    session.apply(remove(1)).unwrap();
    assert!(matches!(
        session.apply(remove(0)),
        Err(CoreError::LastLayer(36))
    ));
    session.undo().unwrap();
    session.undo().unwrap();
    assert_eq!(starts(&session), [1, 64, 96]);
}

#[test]
fn pads_swap_with_their_settings_and_move_onto_an_empty_one() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let device = add_drum_kit(&mut session);
    for (note, name) in [(36, "A"), (37, "B")] {
        session
            .apply(EditCommand::DrumPadSet {
                device,
                note,
                path: tone(),
                name: Some(name.to_owned()),
            })
            .unwrap();
    }
    let swap = |from, to| EditCommand::DrumPadSwap { device, from, to };
    let names =
        |session: &Session| [36, 37, 38].map(|note| pad(session, device, note).map(|pad| pad.name));
    let some = |name: &str| Some(name.to_owned());

    session.apply(swap(36, 37)).unwrap();
    assert_eq!(names(&session), [some("B"), some("A"), None]);
    session.apply(swap(37, 38)).unwrap();
    assert_eq!(names(&session), [some("B"), None, some("A")]);
    assert!(session.apply(swap(37, 36)).is_err());
    session.undo().unwrap();
    assert_eq!(names(&session), [some("B"), some("A"), None]);
}

/// Goes through `Session::apply`, so it also covers what an edit has to check again.
#[test]
fn a_device_cannot_move_to_the_track_that_triggers_it() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let kick = add_track(&mut session, "Kick");
    let bass = add_track(&mut session, "Bass");
    let receiver = add_absent_plugin(&mut session, bass);
    session
        .apply(EditCommand::RoutingSetSidechain {
            to_device: receiver,
            port: 1,
            from: SidechainSource::Track(kick),
            pre_fader: true,
        })
        .unwrap();
    let before = session.state().clone();

    let refused = session.apply(EditCommand::DeviceMove {
        device: receiver,
        index: 0,
        target: Some(DeviceTarget::Track(kick)),
    });

    assert!(
        matches!(refused, Err(CoreError::SidechainLoop { .. })),
        "{refused:?}"
    );
    assert_eq!(session.state(), &before);
}

#[test]
fn asking_what_a_removal_loses_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let kick = add_track(&mut session, "Kick");
    let bass = add_track(&mut session, "Bass");
    let receiver = add_absent_plugin(&mut session, bass);
    session
        .apply(EditCommand::RoutingSetSidechain {
            to_device: receiver,
            port: 1,
            from: SidechainSource::Track(kick),
            pre_fader: true,
        })
        .unwrap();
    session.save().unwrap();
    let before = session.state().clone();
    let (can_undo, dirty) = (session.can_undo(), session.is_dirty());

    let lost = session
        .lost_connections(&[EditCommand::TrackRemove { track: kick }])
        .unwrap();

    assert_eq!(lost.len(), 1);
    assert_eq!(session.state(), &before);
    assert_eq!((session.can_undo(), session.is_dirty()), (can_undo, dirty));
}

fn add_absent_plugin(session: &mut Session, track: TrackId) -> DeviceId {
    let applied = session
        .apply(EditCommand::DeviceInsert {
            target: DeviceTarget::Track(track),
            index: None,
            name: None,
            device: common::absent_plugin(daw_model::DeviceCategory::Effect),
        })
        .unwrap();
    DeviceId::new(applied.created.unwrap())
}
