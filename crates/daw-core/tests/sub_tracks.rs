//! Sub-tracks: the commands, the placements on their rows, and what is saved.

mod common;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use common::init_state_dir;
use daw_core::{
    CoreError, EntityKind, ProcessKind, Session, apply_overlap_spread, spread_overlaps,
};
use daw_model::{
    ClipId, EditCommand, OutputTarget, Placement, PlacementId, SubTrackId, Tick, TrackId, TrackKind,
};
use tempfile::TempDir;

struct Rig {
    session: Session,
    track: TrackId,
    other: TrackId,
    rows: [SubTrackId; 2],
    clip: ClipId,
    path: PathBuf,
    _dir: TempDir,
}

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

/// Two audio tracks, the first with two sub-tracks, and a tone to place.
fn rig() -> Rig {
    init_state_dir();
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("rows.arc");
    let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
    let [track, other] = ["One", "Two"].map(|name| {
        TrackId::new(created(
            &mut session,
            EditCommand::TrackAdd {
                name: name.to_owned(),
                output: OutputTarget::Parent,
                kind: TrackKind::Audio,
            },
        ))
    });
    let rows = [(); 2].map(|()| {
        SubTrackId::new(created(
            &mut session,
            EditCommand::SubTrackAdd { track, name: None },
        ))
    });
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let clip = ClipId::new(created(
        &mut session,
        EditCommand::ClipImport { path: tone },
    ));
    Rig {
        session,
        track,
        other,
        rows,
        clip,
        path,
        _dir: dir,
    }
}

impl Rig {
    fn place(&mut self, sub_track: Option<SubTrackId>) -> PlacementId {
        let command = EditCommand::PlacementAdd {
            clip: self.clip,
            track: self.track,
            start: Tick(0),
            end: None,
            sub_track,
        };
        PlacementId::new(created(&mut self.session, command))
    }

    fn placement(&self, id: PlacementId) -> &Placement {
        &self.session.state().placements[&id]
    }

    /// Applies `command`, then checks that one undo restores the exact state.
    fn apply_and_undo(&mut self, command: EditCommand) {
        let before = self.session.state().clone();
        self.session.apply(command).unwrap();
        let after = self.session.state().clone();
        assert_ne!(before, after);
        self.session.undo().unwrap();
        assert_eq!(*self.session.state(), before);
        self.session.redo().unwrap();
        assert_eq!(*self.session.state(), after);
    }
}

#[test]
fn every_command_undoes_and_the_rows_are_saved() {
    let mut rig = rig();
    let [first, second] = rig.rows;
    let track = rig.track;
    rig.place(Some(first));
    assert_eq!(rig.session.state().sub_tracks[&second].name, "Sub-track 2");

    rig.apply_and_undo(EditCommand::SubTrackAdd {
        track,
        name: Some("Take".to_owned()),
    });
    rig.apply_and_undo(EditCommand::SubTrackMove {
        sub_track: first,
        index: 1,
    });
    assert_eq!(rig.session.state().tracks[&track].sub_tracks[1], first);
    rig.apply_and_undo(EditCommand::SubTrackRename {
        sub_track: first,
        name: "Doubles".to_owned(),
    });
    rig.apply_and_undo(EditCommand::SubTrackSetMixer {
        gain_db: None,
        sub_track: first,
        mute: Some(true),
        solo: None,
    });
    let row = &rig.session.state().sub_tracks[&first];
    assert!(row.mute && !row.solo);

    rig.session.save().unwrap();
    let saved = rig.session.state().clone();
    drop(rig.session);
    let reopened = Session::open(&rig.path, ProcessKind::Cli).unwrap().0;
    assert_eq!(*reopened.state(), saved);
}

#[test]
fn bad_names_and_positions_are_refused() {
    let mut rig = rig();
    let sub_track = rig.rows[0];

    let blank = EditCommand::SubTrackRename {
        sub_track,
        name: "  ".to_owned(),
    };
    assert!(matches!(
        rig.session.apply(blank),
        Err(CoreError::EmptyName)
    ));
    let past = EditCommand::SubTrackMove {
        sub_track,
        index: 2,
    };
    assert!(matches!(
        rig.session.apply(past),
        Err(CoreError::IndexOutOfRange { index: 2, len: 2 })
    ));
    let unknown = EditCommand::SubTrackRemove {
        sub_track: SubTrackId::new(999),
    };
    assert!(matches!(
        rig.session.apply(unknown),
        Err(CoreError::NotFound {
            kind: EntityKind::SubTrack,
            id: 999
        })
    ));
}

#[test]
fn a_move_keeps_or_changes_the_row_by_what_it_names() {
    let mut rig = rig();
    let [first, second] = rig.rows;
    let (track, other) = (rig.track, rig.other);
    let placement = rig.place(Some(first));
    let move_to = |track, sub_track| EditCommand::PlacementMove {
        placement,
        start: Tick(960),
        track,
        sub_track,
    };

    for (command, expected) in [
        (move_to(None, None), (track, Some(first))),
        (move_to(None, Some(second)), (track, Some(second))),
        (move_to(Some(track), None), (track, None)),
        (move_to(Some(track), Some(first)), (track, Some(first))),
        (move_to(Some(other), None), (other, None)),
    ] {
        rig.session.apply(command).unwrap();
        let found = rig.placement(placement);
        assert_eq!((found.track, found.sub_track), expected);
    }
}

#[test]
fn splitting_keeps_the_row_and_duplicating_to_another_track_leaves_it() {
    let mut rig = rig();
    let first = rig.rows[0];
    let placement = rig.place(Some(first));

    let second_half = PlacementId::new(created(
        &mut rig.session,
        EditCommand::PlacementSplit {
            placements: vec![placement],
            at: Tick(120),
        },
    ));
    assert_eq!(rig.placement(second_half).sub_track, Some(first));

    let copy = EditCommand::PlacementDuplicate {
        placement,
        track: rig.other,
        start: Tick(0),
        sub_track: None,
    };
    let copy = PlacementId::new(created(&mut rig.session, copy));
    assert_eq!(rig.placement(copy).sub_track, None);
}

#[test]
fn removing_a_row_or_its_track_takes_its_placements_and_keeps_the_clips() {
    let mut rig = rig();
    let [first, _] = rig.rows;
    let on_main = rig.place(None);
    rig.place(Some(first));

    rig.session
        .apply(EditCommand::SubTrackRemove { sub_track: first })
        .unwrap();
    let state = rig.session.state();
    assert_eq!(
        state.placements.keys().copied().collect::<Vec<_>>(),
        [on_main]
    );
    assert!(state.clips.contains_key(&rig.clip));
    assert!(!state.sub_tracks.contains_key(&first));

    rig.session
        .apply(EditCommand::TrackRemove { track: rig.track })
        .unwrap();
    let state = rig.session.state();
    assert!(state.sub_tracks.is_empty() && state.placements.is_empty());
}

#[test]
fn a_row_of_another_track_is_refused_and_nothing_changes() {
    let mut rig = rig();
    let [first, _] = rig.rows;
    let other = rig.other;
    let placement = rig.place(None);
    let before = rig.session.state().clone();
    let sub_track = Some(first);
    let refused = [
        EditCommand::PlacementAdd {
            clip: rig.clip,
            track: other,
            start: Tick(0),
            end: None,
            sub_track,
        },
        EditCommand::PlacementMove {
            placement,
            start: Tick(960),
            track: Some(other),
            sub_track,
        },
        EditCommand::PlacementDuplicate {
            placement,
            track: other,
            start: Tick(0),
            sub_track,
        },
        EditCommand::PlacementAddEmpty {
            track: other,
            start: Tick(0),
            end: Tick(960),
            sub_track,
        },
    ];

    for command in refused {
        let error = rig.session.apply(command).unwrap_err();
        assert!(
            matches!(error, CoreError::SubTrackNotOnTrack { .. }),
            "{error}"
        );
        assert_eq!(*rig.session.state(), before);
    }

    rig.session.begin_transaction("drag").unwrap();
    let live = EditCommand::PlacementMove {
        placement,
        start: Tick(960),
        track: Some(other),
        sub_track,
    };
    assert!(rig.session.apply_live(live).is_err());
    assert_eq!(*rig.session.state(), before);
}

#[test]
fn placement_commands_written_before_sub_tracks_still_parse() {
    for json in [
        r#"{"cmd":"placement_add","clip":1,"track":2,"start":0}"#,
        r#"{"cmd":"placement_move","placement":1,"start":0}"#,
        r#"{"cmd":"placement_duplicate","placement":1,"track":2,"start":0}"#,
        r#"{"cmd":"placement_add_empty","track":2,"start":0,"end":960}"#,
    ] {
        serde_json::from_str::<EditCommand>(json).unwrap();
    }
}

#[test]
fn a_default_name_is_the_lowest_one_free_on_the_track() {
    let mut rig = rig();
    let add = |rig: &mut Rig, track| {
        let id = created(
            &mut rig.session,
            EditCommand::SubTrackAdd { track, name: None },
        );
        let rows = &rig.session.state().sub_tracks;
        rows[&SubTrackId::new(id)].name.clone()
    };
    let [first, _] = rig.rows;
    let (track, other) = (rig.track, rig.other);
    rig.session
        .apply(EditCommand::SubTrackRemove { sub_track: first })
        .unwrap();

    assert_eq!(add(&mut rig, track), "Sub-track 1");
    assert_eq!(add(&mut rig, track), "Sub-track 3");
    assert_eq!(add(&mut rig, other), "Sub-track 1");
}

#[test]
fn a_spread_gives_overlapping_clips_their_own_rows_in_one_undo_step() {
    let mut rig = rig();
    let [row, _] = rig.rows;
    rig.session
        .apply(EditCommand::SubTrackSetMixer {
            gain_db: None,
            sub_track: row,
            mute: None,
            solo: Some(true),
        })
        .unwrap();
    for _ in 0..3 {
        rig.place(Some(row));
    }
    let before = rig.session.state().clone();
    let spread = spread_overlaps(&before, rig.track);

    rig.session.begin_transaction("Spread").unwrap();
    let added = apply_overlap_spread(&mut rig.session, rig.track, &spread).unwrap();
    rig.session.commit_transaction().unwrap();

    let state = rig.session.state();
    assert_eq!(added.len(), 2);
    assert!(added.iter().all(|row| state.sub_tracks[row].solo));
    let rows: HashSet<_> = state.placements.values().map(|p| p.sub_track).collect();
    assert_eq!(rows.len(), 3);
    rig.session.undo().unwrap();
    assert_eq!(*rig.session.state(), before);
}

#[test]
fn a_rows_volume_undoes_and_only_an_audio_track_has_one() {
    let mut rig = rig();
    let [first, _] = rig.rows;
    let volume = |sub_track, gain_db| EditCommand::SubTrackSetMixer {
        sub_track,
        gain_db: Some(gain_db),
        mute: None,
        solo: None,
    };
    rig.apply_and_undo(volume(first, -6.0));
    assert_eq!(rig.session.state().sub_tracks[&first].gain_db, -6.0);

    let keys = TrackId::new(created(
        &mut rig.session,
        EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        },
    ));
    let row = SubTrackId::new(created(
        &mut rig.session,
        EditCommand::SubTrackAdd {
            track: keys,
            name: None,
        },
    ));
    let before = rig.session.state().clone();
    let refused = rig.session.apply(volume(row, -6.0));
    assert!(
        matches!(refused, Err(CoreError::WrongTrackKind { .. })),
        "{refused:?}"
    );
    assert_eq!(*rig.session.state(), before);
}
