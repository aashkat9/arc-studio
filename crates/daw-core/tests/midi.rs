//! MIDI clips and the commands that edit them.

mod common;

use daw_core::{CoreError, EntityKind, ProcessKind, Session};
use daw_model::{
    ClipId, EditCommand, MidiClip, MidiController, MidiNote, NoteId, OutputTarget, PartNumber,
    PlacementId, Tick, TrackId, TrackKind,
};
use tempfile::TempDir;

use common::project_path;

fn new_session(dir: &TempDir) -> Session {
    Session::create(
        &project_path(dir, "demo.arc"),
        48_000,
        120.0,
        ProcessKind::Cli,
    )
    .unwrap()
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

fn add_track(session: &mut Session) -> TrackId {
    TrackId::new(created(
        session,
        EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Master,
            kind: TrackKind::Instrument,
        },
    ))
}

fn add_clip(session: &mut Session, length: u64) -> ClipId {
    ClipId::new(created(
        session,
        EditCommand::MidiClipAdd {
            length: Tick(length),
        },
    ))
}

fn note_add(clip: ClipId, start: u64, length: u64, pitch: u8, velocity: u8) -> EditCommand {
    EditCommand::MidiNoteAdd {
        part: PartNumber::FIRST,
        clip,
        start: Tick(start),
        length: Tick(length),
        pitch,
        velocity,
        channel: 0,
    }
}

fn add_note(session: &mut Session, clip: ClipId) -> NoteId {
    NoteId::new(created(session, note_add(clip, 0, 480, 60, 100)))
}

fn note_set(clip: ClipId, note: NoteId, pitch: Option<u8>, start: Option<u64>) -> EditCommand {
    EditCommand::MidiNoteSet {
        part: None,
        clip,
        note,
        start: start.map(Tick),
        length: None,
        pitch,
        velocity: None,
        channel: None,
    }
}

fn controller_set(clip: ClipId, tick: u64, value: u8) -> EditCommand {
    EditCommand::MidiControllerSet {
        part: PartNumber::FIRST,
        clip,
        tick: Tick(tick),
        channel: 0,
        controller: 64,
        value,
    }
}

fn midi(session: &Session, clip: ClipId) -> &MidiClip {
    session.state().clips[&clip].as_midi().unwrap()
}

fn place(session: &mut Session, clip: ClipId, track: TrackId, start: u64) -> PlacementId {
    PlacementId::new(created(
        session,
        EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(start),
            end: None,
            sub_track: None,
        },
    ))
}

/// The start, end and tick offset of a placement.
fn span(session: &Session, placement: PlacementId) -> (u64, u64, u64) {
    let placement = &session.state().placements[&placement];
    (
        placement.range.start.0,
        placement.range.end.0,
        placement.source_offset_ticks,
    )
}

#[test]
fn notes_are_added_changed_removed_and_undone() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let note = add_note(&mut session, clip);

    session
        .apply(note_set(clip, note, Some(72), Some(960)))
        .unwrap();

    assert_eq!(
        midi(&session, clip).part(PartNumber::FIRST).notes[&note],
        MidiNote {
            start: Tick(960),
            length: Tick(480),
            pitch: 72,
            velocity: 100,
            channel: 0,
        }
    );
    session
        .apply(EditCommand::MidiNoteRemove { clip, note })
        .unwrap();
    assert!(
        midi(&session, clip)
            .part(PartNumber::FIRST)
            .notes
            .is_empty()
    );
    assert!(session.undo().unwrap());
    assert_eq!(
        midi(&session, clip).part(PartNumber::FIRST).notes[&note].pitch,
        72
    );
}

#[test]
fn a_midi_clip_survives_save_and_reopen() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 3_840);
    add_note(&mut session, clip);
    session.apply(controller_set(clip, 0, 127)).unwrap();
    place(&mut session, clip, track, 0);
    session.save().unwrap();
    let saved = session.state().clone();
    drop(session);

    let (session, _) = Session::open(&project_path(&dir, "demo.arc"), ProcessKind::Cli).unwrap();

    assert_eq!(session.state(), &saved);
}

#[test]
fn a_bad_value_is_refused_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let note = add_note(&mut session, clip);
    let before = session.state().clone();

    let bad = [
        note_add(clip, 0, 480, 128, 100),
        note_add(clip, 0, 480, 60, 0),
        note_add(clip, 0, 480, 60, 128),
        note_add(clip, 0, 0, 60, 100),
        note_add(clip, u64::MAX, 2, 60, 100),
        note_set(clip, note, Some(200), None),
        EditCommand::MidiNoteSet {
            part: None,
            clip,
            note,
            start: None,
            length: None,
            pitch: None,
            velocity: None,
            channel: Some(16),
        },
        controller_set(clip, 0, 128),
        EditCommand::MidiClipSetLength {
            clip,
            length: Tick(0),
        },
        EditCommand::MidiClipAdd {
            length: Tick(u64::MAX),
        },
    ];

    for command in bad {
        let result = session.apply(command.clone());
        assert!(result.is_err(), "{command:?} was accepted");
        assert_eq!(session.state(), &before, "{command:?} changed the state");
    }
}

#[test]
fn a_failed_live_edit_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let note = add_note(&mut session, clip);
    let before = session.state().clone();

    session.begin_transaction("Move note").unwrap();
    assert!(
        session
            .apply_live(note_set(clip, note, Some(200), Some(10)))
            .is_err()
    );
    assert!(session.apply_live(controller_set(clip, 0, 200)).is_err());
    assert_eq!(session.state(), &before);
    session
        .apply_live(note_set(clip, note, Some(61), None))
        .unwrap();
    session.commit_transaction().unwrap();

    assert_eq!(
        midi(&session, clip).part(PartNumber::FIRST).notes[&note].pitch,
        61
    );
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn missing_things_and_wrong_clip_kinds_are_reported() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 3_840);
    let empty = PlacementId::new(created(
        &mut session,
        EditCommand::PlacementAddEmpty {
            track,
            start: Tick(0),
            end: Tick(960),
            sub_track: None,
        },
    ));
    let empty_clip = session.state().placements[&empty].clip;

    let missing = session.apply(EditCommand::MidiNoteRemove {
        clip,
        note: NoteId::new(999),
    });
    assert!(matches!(
        missing,
        Err(CoreError::NotFound {
            kind: EntityKind::Note,
            id: 999
        })
    ));
    let controller = session.apply(EditCommand::MidiControllerRemove {
        part: PartNumber::FIRST,
        clip,
        tick: Tick(0),
        channel: 0,
        controller: 64,
    });
    assert!(matches!(
        controller,
        Err(CoreError::ControllerNotFound { .. })
    ));
    let gain = session.apply(EditCommand::ClipSetGain { clip, gain_db: 1.0 });
    assert!(matches!(gain, Err(CoreError::WrongClipKind { .. })));
    let notes = session.apply(note_add(empty_clip, 0, 10, 60, 100));
    assert!(matches!(notes, Err(CoreError::WrongClipKind { .. })));
}

#[test]
fn a_controller_point_replaces_its_key_and_stays_sorted() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);

    for (tick, value) in [(960, 1), (0, 2), (960, 3)] {
        session.apply(controller_set(clip, tick, value)).unwrap();
    }

    let points: Vec<(u64, u8)> = midi(&session, clip)
        .part(PartNumber::FIRST)
        .controllers
        .iter()
        .map(|point: &MidiController| (point.tick.0, point.value))
        .collect();
    assert_eq!(points, [(0, 2), (960, 3)]);
    session
        .apply(EditCommand::MidiControllerRemove {
            part: PartNumber::FIRST,
            clip,
            tick: Tick(0),
            channel: 0,
            controller: 64,
        })
        .unwrap();
    assert_eq!(
        midi(&session, clip)
            .part(PartNumber::FIRST)
            .controllers
            .len(),
        1
    );
}

#[test]
fn a_placed_midi_clip_cannot_be_removed() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 3_840);
    place(&mut session, clip, track, 0);

    let result = session.apply(EditCommand::ClipRemove { clip });

    assert!(matches!(result, Err(CoreError::ClipInUse { .. })));
}

#[test]
fn a_midi_placement_is_cut_and_resized_in_ticks() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 3_840);
    let first = place(&mut session, clip, track, 960);
    assert_eq!(span(&session, first), (960, 4_800, 0));

    let second = PlacementId::new(created(
        &mut session,
        EditCommand::PlacementSplit {
            placements: vec![first],
            at: Tick(1_920),
        },
    ));
    assert_eq!(span(&session, first), (960, 1_920, 0));
    assert_eq!(span(&session, second), (1_920, 4_800, 960));

    // The offset is in ticks, so a tempo change does not move it.
    session
        .apply(EditCommand::SetTempo {
            tick: Tick(0),
            bpm: 60.0,
        })
        .unwrap();
    let resize = |start, end| EditCommand::PlacementResize {
        placement: second,
        start: Tick(start),
        end: Tick(end),
    };
    // The clip is 3,840 ticks: past either end it starts again.
    session.apply(resize(0, 9_600)).unwrap();
    assert_eq!(span(&session, second), (0, 9_600, 2_880));
    session.apply(resize(1_440, 3_000)).unwrap();
    assert_eq!(span(&session, second), (1_440, 3_000, 480));
    session.apply(resize(480, 3_000)).unwrap();
    assert_eq!(span(&session, second), (480, 3_000, 3_360));
    assert!(session.apply(resize(3_000, 3_000)).is_err());
}

#[test]
fn cutting_a_looped_placement_keeps_the_offset_inside_the_clip() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 960);
    let first = place(&mut session, clip, track, 0);
    session
        .apply(EditCommand::PlacementResize {
            placement: first,
            start: Tick(0),
            end: Tick(3_840),
        })
        .unwrap();

    let second = PlacementId::new(created(
        &mut session,
        EditCommand::PlacementSplit {
            placements: vec![first],
            at: Tick(2_160),
        },
    ));

    assert_eq!(span(&session, second), (2_160, 3_840, 240));
}

#[test]
fn a_placement_repeats_its_clip_at_most_so_many_times() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let track = add_track(&mut session);
    let clip = add_clip(&mut session, 1);
    let placement = place(&mut session, clip, track, 0);

    session
        .apply(EditCommand::PlacementResize {
            placement,
            start: Tick(0),
            end: Tick(1_000_000),
        })
        .unwrap();

    assert_eq!(span(&session, placement), (0, 4_096, 0));
}

#[test]
fn shortening_a_clip_keeps_the_notes_past_its_end() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    created(&mut session, note_add(clip, 2_000, 480, 60, 100));

    session
        .apply(EditCommand::MidiClipSetLength {
            clip,
            length: Tick(960),
        })
        .unwrap();

    assert_eq!(midi(&session, clip).part(PartNumber::FIRST).notes.len(), 1);
}

#[test]
fn a_hand_edited_note_is_refused_on_open() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let note = add_note(&mut session, clip);
    session.save().unwrap();
    drop(session);
    common::edit_project_json(&project_path(&dir, "demo.arc"), |project| {
        project["clips"][clip.to_string()]["midi"]["parts"]["1"]["notes"][note.to_string()]["pitch"] =
            serde_json::json!(200);
    });

    let result = Session::open(&project_path(&dir, "demo.arc"), ProcessKind::Cli);

    assert!(
        matches!(result, Err(CoreError::Inconsistent(_))),
        "{result:?}"
    );
}

#[test]
fn a_live_note_add_returns_its_id_and_live_edits_are_one_undo_step() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let kept = add_note(&mut session, clip);
    let before = session.state().clone();

    session.begin_transaction("Draw").unwrap();
    let added = session
        .apply_live(note_add(clip, 960, 480, 64, 90))
        .unwrap();
    let note = NoteId::new(added.created.unwrap());
    assert_eq!(
        midi(&session, clip).part(PartNumber::FIRST).notes[&note].pitch,
        64
    );
    session
        .apply_live(EditCommand::MidiNoteRemove { clip, note: kept })
        .unwrap();
    session.commit_transaction().unwrap();

    assert_eq!(midi(&session, clip).part(PartNumber::FIRST).notes.len(), 1);
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn a_live_note_add_to_a_wrong_clip_changes_nothing_not_even_the_id_counter() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let track = add_track(&mut session);
    let placeholder = created(
        &mut session,
        EditCommand::PlacementAddEmpty {
            track,
            start: Tick(0),
            end: Tick(960),
            sub_track: None,
        },
    );
    let placeholder = session.state().placements[&PlacementId::new(placeholder)].clip;
    let before = session.state().clone();

    session.begin_transaction("Draw").unwrap();
    let missing = session.apply_live(note_add(ClipId::new(9_999), 0, 480, 60, 100));
    let not_midi = session.apply_live(note_add(placeholder, 0, 480, 60, 100));
    assert!(not_midi.is_err());
    let not_a_note = session.apply_live(EditCommand::MidiNoteRemove {
        clip,
        note: NoteId::new(9_999),
    });
    assert!(missing.is_err());
    assert!(not_a_note.is_err());
    assert_eq!(session.state(), &before);
    session.commit_transaction().unwrap();
}

#[test]
fn two_parts_hold_the_same_controller_point_and_moving_a_note_keeps_its_id() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let second: PartNumber = "2".parse().unwrap();
    let note = add_note(&mut session, clip);
    session.apply(controller_set(clip, 0, 127)).unwrap();
    session
        .apply(EditCommand::MidiControllerSet {
            part: second,
            clip,
            tick: Tick(0),
            channel: 0,
            controller: 64,
            value: 10,
        })
        .unwrap();
    let before = session.state().clone();
    assert_eq!(
        midi(&session, clip).part(PartNumber::FIRST).controllers[0].value,
        127
    );
    assert_eq!(midi(&session, clip).part(second).controllers[0].value, 10);

    let move_to = |part| EditCommand::MidiNoteSet {
        part: Some(part),
        clip,
        note,
        start: None,
        length: None,
        pitch: None,
        velocity: None,
        channel: None,
    };
    session.apply(move_to(second)).unwrap();

    assert_eq!(midi(&session, clip).find_note(note).unwrap().0, second);
    assert!(
        midi(&session, clip)
            .part(PartNumber::FIRST)
            .notes
            .is_empty()
    );
    assert!(session.undo().unwrap());
    assert_eq!(session.state(), &before);
}

#[test]
fn a_part_goes_with_its_last_content_and_a_failed_edit_leaves_none() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = add_clip(&mut session, 3_840);
    let second: PartNumber = "2".parse().unwrap();
    let note_in_second = |pitch| EditCommand::MidiNoteAdd {
        part: second,
        clip,
        start: Tick(0),
        length: Tick(480),
        pitch,
        velocity: 100,
        channel: 0,
    };

    session.begin_transaction("Draw").unwrap();
    assert!(session.apply_live(note_in_second(200)).is_err());
    assert!(midi(&session, clip).parts.is_empty());
    let note = NoteId::new(
        session
            .apply_live(note_in_second(60))
            .unwrap()
            .created
            .unwrap(),
    );
    session.commit_transaction().unwrap();
    session
        .apply(EditCommand::MidiNoteRemove { clip, note })
        .unwrap();

    assert!(midi(&session, clip).parts.is_empty());
    assert!(session.undo().unwrap());
    assert_eq!(midi(&session, clip).part(second).notes.len(), 1);
}
