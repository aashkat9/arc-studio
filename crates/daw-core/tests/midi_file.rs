//! Reading and writing Standard MIDI Files.

mod common;

use std::path::{Path, PathBuf};

use daw_core::{CoreError, ProcessKind, Session, export_midi};
use daw_model::{ClipId, EditCommand, MidiClip, MidiController, Tick};
use midly::num::{u4, u7, u15, u28};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};
use tempfile::TempDir;

use common::project_path;

fn new_session(dir: &TempDir) -> Session {
    let path = project_path(dir, "demo.arc");
    Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap()
}

fn event(delta: u32, message: MidiMessage) -> TrackEvent<'static> {
    let channel = u4::new(2);
    TrackEvent {
        delta: u28::new(delta),
        kind: TrackEventKind::Midi { channel, message },
    }
}

fn on(delta: u32, key: u8, vel: u8) -> TrackEvent<'static> {
    let (key, vel) = (u7::new(key), u7::new(vel));
    event(delta, MidiMessage::NoteOn { key, vel })
}

fn end(delta: u32) -> TrackEvent<'static> {
    TrackEvent {
        delta: u28::new(delta),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    }
}

fn write_file(dir: &TempDir, timing: Timing, tracks: Vec<Vec<TrackEvent<'static>>>) -> PathBuf {
    let path = dir.path().join("in.mid");
    let mut file = Smf::new(Header::new(Format::Parallel, timing));
    file.tracks = tracks;
    file.save(&path).unwrap();
    path
}

fn import(session: &mut Session, path: &Path) -> Result<ClipId, CoreError> {
    let path = path.to_path_buf();
    let applied = session.apply(EditCommand::MidiImport { path })?;
    Ok(ClipId::new(applied.created.unwrap()))
}

fn midi(session: &Session, clip: ClipId) -> &MidiClip {
    session.state().clips[&clip].as_midi().unwrap()
}

fn notes(clip: &MidiClip) -> Vec<(u64, u64, u8, u8, u8)> {
    let mut notes: Vec<_> = clip
        .notes
        .values()
        .map(|n| (n.start.0, n.length.0, n.pitch, n.velocity, n.channel))
        .collect();
    notes.sort_unstable();
    notes
}

#[test]
fn importing_merges_the_tracks_and_rescales_to_project_ticks() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let controller = MidiMessage::Controller {
        controller: u7::new(1),
        value: u7::new(64),
    };
    // 480 ticks per quarter, so every position doubles. A note-on at velocity 0 ends a note,
    // and the last note is never ended, so it stops with its track.
    let path = write_file(
        &dir,
        Timing::Metrical(u15::new(480)),
        vec![
            vec![
                on(0, 60, 100),
                event(0, controller),
                on(480, 60, 0),
                end(480),
            ],
            vec![on(240, 64, 90), end(1_680)],
        ],
    );

    let clip = import(&mut session, &path).unwrap();

    assert_eq!(midi(&session, clip).length, Tick(3_840));
    assert_eq!(
        notes(midi(&session, clip)),
        [(0, 960, 60, 100, 2), (480, 3_360, 64, 90, 2)]
    );
    assert_eq!(
        midi(&session, clip).controllers,
        [MidiController {
            tick: Tick(0),
            channel: 2,
            controller: 1,
            value: 64,
        }]
    );
    session.undo().unwrap();
    assert!(session.state().clips.is_empty());
}

#[test]
fn a_file_that_cannot_be_imported_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let not_midi = dir.path().join("notes.mid");
    std::fs::write(&not_midi, "not a midi file").unwrap();
    let empty = write_file(&dir, Timing::Metrical(u15::new(960)), vec![vec![end(0)]]);
    let missing = dir.path().join("missing.mid");

    for path in [&not_midi, &empty, &missing] {
        assert!(import(&mut session, path).is_err(), "{}", path.display());
    }

    assert!(session.state().clips.is_empty());
    assert!(!session.can_undo());
}

#[test]
fn an_exported_clip_imports_back_with_what_it_plays() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let command = EditCommand::MidiClipAdd {
        length: Tick(1_920),
    };
    let clip = ClipId::new(session.apply(command).unwrap().created.unwrap());
    let note = |start, length, pitch| EditCommand::MidiNoteAdd {
        clip,
        start: Tick(start),
        length: Tick(length),
        pitch,
        velocity: 100,
        channel: 9,
    };
    // Back to back on one key, one that runs past the end, and one that starts past it.
    for command in [
        note(0, 480, 36),
        note(480, 480, 36),
        note(1_440, 960, 38),
        note(1_920, 10, 40),
    ] {
        session.apply(command).unwrap();
    }
    session
        .apply(EditCommand::MidiControllerSet {
            clip,
            tick: Tick(240),
            channel: 9,
            controller: 7,
            value: 90,
        })
        .unwrap();
    let out = dir.path().join("out.mid");

    export_midi(session.state(), clip, &out).unwrap();
    let copy = import(&mut session, &out).unwrap();

    assert_eq!(midi(&session, copy).length, Tick(1_920));
    assert_eq!(
        notes(midi(&session, copy)),
        [
            (0, 480, 36, 100, 9),
            (480, 480, 36, 100, 9),
            (1_440, 480, 38, 100, 9)
        ]
    );
    assert_eq!(
        midi(&session, copy).controllers,
        midi(&session, clip).controllers
    );
}

#[test]
fn only_a_midi_clip_can_be_exported() {
    let dir = TempDir::new().unwrap();
    let session = new_session(&dir);
    let out = dir.path().join("out.mid");

    let result = export_midi(session.state(), ClipId::new(99), &out);

    assert!(matches!(result, Err(CoreError::NotFound { .. })));
    assert!(!out.exists());
}
