//! Projects from released versions of the app. `format_12.arc` was written by `arc` 0.1.0:
//! an audio clip, a MIDI clip with notes and controllers, an empty MIDI clip, ten saves in
//! the history and one autosave with a third note.
//!
//! `format_13.arc` was written before containers: an instrument track with notes in parts 1
//! and 2, an effect, a plugin with `overlapping_notes` set, and a master effect.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{edit_project_json, init_state_dir, project_json};
use daw_core::{CoreError, ProcessKind, Session, read_project, render_mixdown};
use daw_model::{
    Clip, ClipId, DeviceId, DeviceKind, EditCommand, MixerChannel, OutputTarget, PartNumber,
    SCHEMA_VERSION, SidechainEdge, SidechainSource, TrackId,
};
use tempfile::TempDir;

const MIDI: ClipId = ClipId::new(7);
const EMPTY_MIDI: ClipId = ClipId::new(11);

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// A copy of the sample, so no test writes to the checked-in file.
fn old_project(dir: &TempDir) -> PathBuf {
    init_state_dir();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_12.arc"), &path).unwrap();
    path
}

fn open(path: &Path) -> Session {
    Session::open(path, ProcessKind::Cli).unwrap().0
}

fn edit(session: &mut Session) {
    session
        .apply(EditCommand::TrackAdd {
            name: "New".to_owned(),
            output: OutputTarget::Parent,
            kind: Default::default(),
        })
        .unwrap();
}

fn notes(session: &Session, clip: ClipId) -> usize {
    let Clip::Midi(midi) = &session.state().clips[&clip] else {
        panic!("clip {clip} is not MIDI");
    };
    midi.part(PartNumber::FIRST).notes.len()
}

/// The files in `dir`, sorted by name.
fn names(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".arc") && !name.ends_with(".lock"))
        .collect();
    names.sort();
    names
}

#[test]
fn an_older_project_opens_recovers_and_renders() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);

    let (mut session, report) = Session::open(&path, ProcessKind::Cli).unwrap();

    assert_eq!(session.state().schema_version, SCHEMA_VERSION);
    assert_eq!(notes(&session, MIDI), 2);
    let Clip::Midi(empty) = &session.state().clips[&EMPTY_MIDI] else {
        panic!("not MIDI");
    };
    assert!(empty.parts.is_empty());
    session.recover(report.recovery.unwrap()).unwrap();
    assert_eq!(notes(&session, MIDI), 3);

    let out = dir.path().join("out.wav");
    render_mixdown(&path, &read_project(&path).unwrap(), &out).unwrap();
    assert!(fs::metadata(out).unwrap().len() > 1_000_000);
}

#[test]
fn reading_an_older_project_leaves_the_file_alone() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);
    let before = fs::read(&path).unwrap();

    let reader = Session::open_read_only(&path).unwrap();
    render_mixdown(&path, reader.state(), &dir.path().join("out.wav")).unwrap();
    drop(reader);
    let session = open(&path);
    session.discard_unsaved_imports().unwrap();

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&dir), ["Song.arc"]);
}

#[test]
fn the_first_save_keeps_the_original_and_reports_it_once() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);
    let before = project_json(&path);
    let mut session = open(&path);
    assert_eq!(session.take_kept_original(), None);

    edit(&mut session);
    session.save().unwrap();

    let copy = dir.path().join("Song (format 12).arc");
    assert_eq!(session.take_kept_original(), Some(copy.clone()));
    assert_eq!(project_json(&copy), before);
    assert_eq!(project_json(&path)["schema_version"], SCHEMA_VERSION);
    session.save().unwrap();
    assert_eq!(session.take_kept_original(), None);
    assert_eq!(names(&dir), ["Song (format 12).arc", "Song.arc"]);
}

#[test]
fn a_taken_name_gets_a_number() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);
    fs::write(dir.path().join("Song (format 12).arc"), "mine").unwrap();
    let mut session = open(&path);

    session.save().unwrap();

    let copy = dir.path().join("Song (format 12) 2.arc");
    assert_eq!(session.take_kept_original(), Some(copy.clone()));
    assert_eq!(project_json(&copy)["schema_version"], 12);
    assert_eq!(
        fs::read_to_string(dir.path().join("Song (format 12).arc")).unwrap(),
        "mine"
    );
}

#[test]
fn discarding_recovery_when_there_is_none_makes_no_copy() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM history WHERE kind = 'autosave'", [])
        .unwrap();
    let before = fs::read(&path).unwrap();

    open(&path).discard_recovery().unwrap();

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&dir), ["Song.arc"]);
}

#[test]
fn save_as_leaves_an_older_file_as_it_was() {
    let dir = TempDir::new().unwrap();
    let path = old_project(&dir);
    let before = fs::read(&path).unwrap();
    let mut session = open(&path);
    edit(&mut session);

    let new = dir.path().join("New.arc");
    session.save_as(&new).unwrap();
    edit(&mut session);
    session.save().unwrap();

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(session.take_kept_original(), None);
    assert_eq!(names(&dir), ["New.arc", "Song.arc"]);
    assert_eq!(project_json(&new)["schema_version"], SCHEMA_VERSION);
}

#[cfg(unix)]
#[test]
fn nothing_is_written_when_the_original_cannot_be_kept() {
    use std::os::unix::fs::PermissionsExt;

    let locked = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let path = old_project(&locked);
    let before = fs::read(&path).unwrap();
    let mut session = open(&path);
    edit(&mut session);
    let set_mode = |mode| fs::set_permissions(locked.path(), fs::Permissions::from_mode(mode));
    set_mode(0o555).unwrap();

    let saved = session.save();
    let autosaved = session.autosave();
    let saved_as = session.save_as(&elsewhere.path().join("Song.arc"));
    set_mode(0o755).unwrap();

    assert!(
        matches!(saved, Err(CoreError::KeepOriginal(_))),
        "{saved:?}"
    );
    assert!(
        matches!(autosaved, Err(CoreError::KeepOriginal(_))),
        "{autosaved:?}"
    );
    saved_as.unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(names(&locked), ["Song.arc"]);
}

#[test]
fn a_damaged_older_project_is_refused() {
    let damage: [fn(&mut serde_json::Value); 5] = [
        |project| project["clips"] = serde_json::json!("not a map"),
        |project| project["clips"]["7"] = serde_json::json!(3),
        |project| project["clips"]["7"]["midi"] = serde_json::json!([]),
        |project| project["clips"]["7"]["midi"]["notes"] = serde_json::json!(5),
        |project| project["clips"]["7"]["midi"]["controllers"] = serde_json::json!({}),
    ];
    for edit in damage {
        let dir = TempDir::new().unwrap();
        let path = old_project(&dir);
        edit_project_json(&path, edit);

        let opened = Session::open(&path, ProcessKind::Cli);

        assert!(
            matches!(opened, Err(CoreError::ProjectFile { .. })),
            "{opened:?}"
        );
    }
}

#[test]
fn a_project_from_before_containers_keeps_its_parts_and_overlap_setting() {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_13.arc"), &path).unwrap();
    let before = project_json(&path);

    let mut session = open(&path);

    assert!(session.state().chains.is_empty());
    let midi = session
        .state()
        .clips
        .values()
        .find_map(Clip::as_midi)
        .unwrap();
    assert_eq!(midi.parts.len(), 2);
    let allowed = session
        .state()
        .devices
        .values()
        .find_map(|device| match &device.kind {
            DeviceKind::External(external) => external.overlapping_notes,
            DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
        });
    assert_eq!(allowed, Some(true));
    edit(&mut session);
    session.save().unwrap();
    assert_eq!(
        project_json(&dir.path().join("Song (format 13).arc")),
        before
    );

    let out = dir.path().join("out.wav");
    render_mixdown(&path, &read_project(&path).unwrap(), &out).unwrap();
    assert!(fs::metadata(out).unwrap().len() > 10_000);
}

/// `format_14.arc` was written before sub-tracks: an instrument track with a two-chain
/// container and a MIDI clip, and an audio track with two overlapping placements.
#[test]
fn a_project_from_before_sub_tracks_keeps_its_clips() {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_14.arc"), &path).unwrap();
    let before = project_json(&path);

    let mut session = open(&path);

    let state = session.state();
    assert!(state.sub_tracks.is_empty());
    assert_eq!(state.chains.len(), 2);
    assert_eq!(state.placements.len(), 3);
    assert!(state.placements.values().all(|p| p.sub_track.is_none()));
    edit(&mut session);
    session.save().unwrap();
    assert_eq!(
        project_json(&dir.path().join("Song (format 14).arc")),
        before
    );

    let out = dir.path().join("out.wav");
    render_mixdown(&path, &read_project(&path).unwrap(), &out).unwrap();
    assert!(fs::metadata(out).unwrap().len() > 10_000);
}

/// `format_15.arc` was written before groups: three audio tracks in an order that differs from
/// their IDs, one outputting to a bus, a send, and a sub-track with a clip.
#[test]
fn a_project_from_before_groups_keeps_its_order_and_routing() {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_15.arc"), &path).unwrap();
    let before = project_json(&path);

    let mut session = open(&path);

    let state = session.state();
    let [drums, bus, vocals] = [1, 2, 3].map(TrackId::new);
    assert_eq!(state.tracks_in_order(), [vocals, drums, bus]);
    assert!(state.groups.is_empty());
    assert!(state.sub_tracks.values().all(|row| row.gain_db == 0.0));
    assert!(!state.sub_tracks.is_empty());
    assert_eq!(state.tracks[&drums].output, OutputTarget::Bus(bus));
    assert_eq!(state.tracks[&vocals].output, OutputTarget::Parent);
    assert_eq!(state.routing.sends[0].from, MixerChannel::Track(vocals));
    edit(&mut session);
    session.save().unwrap();
    assert_eq!(
        project_json(&dir.path().join("Song (format 15).arc")),
        before
    );

    let out = dir.path().join("out.wav");
    render_mixdown(&path, &read_project(&path).unwrap(), &out).unwrap();
    assert!(fs::metadata(out).unwrap().len() > 10_000);
}

#[test]
fn a_damaged_track_order_or_send_is_refused() {
    let damage: [fn(&mut serde_json::Value); 4] = [
        |project| project["track_order"] = serde_json::json!("not a list"),
        |project| project["track_order"] = serde_json::json!([[]]),
        |project| project["routing"]["sends"] = serde_json::json!(3),
        |project| project["routing"]["sends"][0] = serde_json::json!("not a send"),
    ];
    for edit in damage {
        init_state_dir();
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("Song.arc");
        fs::copy(fixtures().join("format_15.arc"), &path).unwrap();
        edit_project_json(&path, edit);

        let opened = Session::open(&path, ProcessKind::Cli);

        assert!(
            matches!(opened, Err(CoreError::ProjectFile { .. })),
            "{opened:?}"
        );
    }
}

/// `format_16.arc` was written before sub-tracks had a volume: an audio track with a soloed
/// sub-track that holds a clip.
#[test]
fn a_project_from_before_row_volumes_opens_with_them_at_unity() {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_16.arc"), &path).unwrap();
    let before = project_json(&path);

    let mut session = open(&path);

    let state = session.state();
    assert_eq!(state.schema_version, SCHEMA_VERSION);
    let row = state.sub_tracks.values().next().expect("the sub-track");
    assert_eq!((row.gain_db, row.solo), (0.0, true));
    edit(&mut session);
    session.save().unwrap();
    assert_eq!(
        project_json(&dir.path().join("Song (format 16).arc")),
        before
    );
}

/// `format_17.arc` was written before a sidechain said where it is tapped: an audio track
/// "Kick" with one hand-written sidechain into a plugin on "Bass".
#[test]
fn a_format_17_sidechain_becomes_a_pre_fader_one() {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Song.arc");
    fs::copy(fixtures().join("format_17.arc"), &path).unwrap();

    let session = open(&path);

    assert_eq!(
        session.state().routing.sidechains,
        [SidechainEdge {
            from: SidechainSource::Track(TrackId::new(1)),
            pre_fader: true,
            to_device: DeviceId::new(7),
            port: 1,
        }]
    );
    let out = dir.path().join("out.wav");
    render_mixdown(&path, &read_project(&path).unwrap(), &out).unwrap();
    assert!(fs::metadata(out).unwrap().len() > 10_000);
}
