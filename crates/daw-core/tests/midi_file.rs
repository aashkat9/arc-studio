//! Reading and writing Standard MIDI Files.

mod common;

use std::path::{Path, PathBuf};

use daw_core::{CoreError, ProcessKind, Session, export_midi};
use daw_model::{
    ChainId, ClipId, DeviceId, DeviceKind, EditCommand, MidiClip, MidiController, PartNumber, Tick,
    TrackId, TrackKind,
};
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
    let applied = session.apply(EditCommand::MidiImport {
        path,
        part: PartNumber::FIRST,
    })?;
    Ok(ClipId::new(applied.created.unwrap()))
}

fn midi(session: &Session, clip: ClipId) -> &MidiClip {
    session.state().clips[&clip].as_midi().unwrap()
}

fn notes(clip: &MidiClip) -> Vec<(u64, u64, u8, u8, u8)> {
    let mut notes: Vec<_> = clip
        .part(PartNumber::FIRST)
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
        midi(&session, clip).part(PartNumber::FIRST).controllers,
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
        part: PartNumber::FIRST,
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
            part: PartNumber::FIRST,
            clip,
            tick: Tick(240),
            channel: 9,
            controller: 7,
            value: 90,
        })
        .unwrap();
    let out = dir.path().join("out.mid");

    export_midi(session.state(), clip, None, &out).unwrap();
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
        midi(&session, copy).part(PartNumber::FIRST).controllers,
        midi(&session, clip).part(PartNumber::FIRST).controllers
    );
}

#[test]
fn only_a_midi_clip_can_be_exported() {
    let dir = TempDir::new().unwrap();
    let session = new_session(&dir);
    let out = dir.path().join("out.mid");

    let result = export_midi(session.state(), ClipId::new(99), None, &out);

    assert!(matches!(result, Err(CoreError::NotFound { .. })));
    assert!(!out.exists());
}

fn part(number: &str) -> PartNumber {
    number.parse().unwrap()
}

/// A clip with a note in each of `parts`, a pitch apart, and a controller point in each.
fn clip_with_parts(session: &mut Session, parts: &[&str]) -> ClipId {
    let command = EditCommand::MidiClipAdd {
        length: Tick(1_920),
    };
    let clip = ClipId::new(session.apply(command).unwrap().created.unwrap());
    for (pitch, number) in (60..).zip(parts) {
        session
            .apply(EditCommand::MidiNoteAdd {
                clip,
                part: part(number),
                start: Tick(0),
                length: Tick(480),
                pitch,
                velocity: 100,
                channel: 0,
            })
            .unwrap();
        session
            .apply(EditCommand::MidiControllerSet {
                clip,
                part: part(number),
                tick: Tick(240),
                channel: 0,
                controller: 7,
                value: pitch,
            })
            .unwrap();
    }
    clip
}

#[test]
fn every_part_is_exported_as_a_named_track() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = clip_with_parts(&mut session, &["1", "3"]);
    let out = dir.path().join("out.mid");

    export_midi(session.state(), clip, None, &out).unwrap();

    let bytes = std::fs::read(&out).unwrap();
    let file = Smf::parse(&bytes).unwrap();
    assert_eq!(file.header.format, Format::Parallel);
    assert_eq!(file.tracks.len(), 3);
    assert!(
        file.tracks[0].iter().all(|event| matches!(
            event.kind,
            TrackEventKind::Meta(
                MetaMessage::Tempo(_) | MetaMessage::TimeSignature(..) | MetaMessage::EndOfTrack
            )
        )),
        "{:?}",
        file.tracks[0]
    );
    for (track, name, pitch) in [(1, "Part 1", 60), (2, "Part 3", 61)] {
        let track = &file.tracks[track];
        assert_eq!(
            track[0].kind,
            TrackEventKind::Meta(MetaMessage::TrackName(name.as_bytes()))
        );
        let messages: Vec<_> = track
            .iter()
            .filter_map(|event| match event.kind {
                TrackEventKind::Midi { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(
            messages,
            [
                MidiMessage::NoteOn {
                    key: u7::new(pitch),
                    vel: u7::new(100)
                },
                MidiMessage::Controller {
                    controller: u7::new(7),
                    value: u7::new(pitch)
                },
                MidiMessage::NoteOff {
                    key: u7::new(pitch),
                    vel: u7::new(0)
                },
            ]
        );
        let length: u32 = track.iter().map(|event| event.delta.as_int()).sum();
        assert_eq!(length, 1_920);
    }

    let copy = import(&mut session, &out).unwrap();
    assert_eq!(midi(&session, copy).parts.len(), 1);
    assert_eq!(notes(midi(&session, copy)).len(), 2);
    assert_eq!(midi(&session, copy).length, Tick(1_920));
}

#[test]
fn a_clip_with_only_part_2_exports_like_the_same_notes_in_part_1() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let export = |session: &mut Session, number: &str| {
        let clip = clip_with_parts(session, &[number]);
        let out = dir.path().join(format!("{number}.mid"));
        export_midi(session.state(), clip, None, &out).unwrap();
        std::fs::read(out).unwrap()
    };

    assert_eq!(export(&mut session, "2"), export(&mut session, "1"));
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

fn instrument_track(session: &mut Session) -> TrackId {
    let command = EditCommand::TrackAdd {
        name: "Track".to_owned(),
        output: Default::default(),
        kind: TrackKind::Instrument,
    };
    TrackId::new(created(session, command))
}

/// Puts the instrument of `track` in a container, with a chain for each of `chains`: a name
/// and the part it plays.
fn give_chains(session: &mut Session, track: TrackId, chains: &[(&str, &str)]) {
    let devices = session.state().tracks[&track].device_chain.to_vec();
    let wrap = EditCommand::DeviceWrap {
        devices,
        name: None,
    };
    let container = DeviceId::new(created(session, wrap));
    let DeviceKind::Container(found) = &session.state().devices[&container].kind else {
        panic!("wrapping makes a container");
    };
    let first: ChainId = found.chains[0];
    for (name, number) in chains {
        let command = EditCommand::ChainAdd {
            container,
            name: Some((*name).to_owned()),
            part: Some(part(number)),
            device: None,
        };
        created(session, command);
    }
    session
        .apply(EditCommand::ChainRemove { chain: first })
        .unwrap();
}

fn place(session: &mut Session, clip: ClipId, track: TrackId) {
    let command = EditCommand::PlacementAdd {
        clip,
        track,
        start: Tick(0),
        end: None,
        sub_track: None,
    };
    created(session, command);
}

/// The names of the tracks after the tempo track.
fn track_names(path: &Path) -> Vec<String> {
    let bytes = std::fs::read(path).unwrap();
    let file = Smf::parse(&bytes).unwrap();
    let name = |track: &Vec<TrackEvent>| match track[0].kind {
        TrackEventKind::Meta(MetaMessage::TrackName(name)) => {
            String::from_utf8(name.to_vec()).unwrap()
        }
        other => panic!("{other:?}"),
    };
    file.tracks[1..].iter().map(name).collect()
}

#[test]
fn exported_tracks_are_named_after_the_instruments_of_a_track() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = clip_with_parts(&mut session, &["1", "2", "3"]);
    let first = instrument_track(&mut session);
    let second = instrument_track(&mut session);
    let without_clip = instrument_track(&mut session);
    let layered = [("Bass", "1"), ("Keys", "2"), ("Sub", "1")];
    give_chains(&mut session, first, &layered);
    // Placed on the second track first: the order of the tracks counts, not of the placements.
    place(&mut session, clip, second);
    place(&mut session, clip, first);
    let out = dir.path().join("out.mid");
    let names = |track| {
        export_midi(session.state(), clip, track, &out).unwrap();
        track_names(&out)
    };

    assert_eq!(names(None), ["Bass + Sub", "Keys", "Part 3"]);
    assert_eq!(names(Some(first)), names(None));
    // A plain instrument plays part 1 only.
    assert_eq!(names(Some(second)), ["Basic Synth", "Part 2", "Part 3"]);

    std::fs::remove_file(&out).unwrap();
    let elsewhere = export_midi(session.state(), clip, Some(without_clip), &out);
    assert!(matches!(elsewhere, Err(CoreError::ClipNotOnTrack { .. })));
    let missing = export_midi(session.state(), clip, Some(TrackId::new(999)), &out);
    assert!(matches!(missing, Err(CoreError::NotFound { .. })));
    assert!(!out.exists());
}

#[test]
fn a_track_changes_nothing_in_the_file_of_a_clip_with_one_part() {
    let dir = TempDir::new().unwrap();
    let mut session = new_session(&dir);
    let clip = clip_with_parts(&mut session, &["1"]);
    let out = dir.path().join("out.mid");
    export_midi(session.state(), clip, None, &out).unwrap();
    let alone = std::fs::read(&out).unwrap();

    let track = instrument_track(&mut session);
    place(&mut session, clip, track);
    export_midi(session.state(), clip, Some(track), &out).unwrap();

    assert_eq!(std::fs::read(&out).unwrap(), alone);
}
