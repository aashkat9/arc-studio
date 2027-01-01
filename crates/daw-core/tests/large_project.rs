//! Measures what one edit costs on a large project. `Session::apply` shares the state with
//! its undo snapshot and checks only what the edit changed. `Session::apply_live`, which a
//! drag uses, skips even that until the drag ends. These are the numbers that decide whether
//! a 60 Hz knob drag stays smooth. Run it in release:
//!
//! `cargo test -p daw-core --release -- --ignored --nocapture`

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use daw_core::{ProcessKind, Session};
use daw_model::{
    ClipId, DeviceId, DeviceKind, DeviceTarget, EditCommand, EqParam, MixerChannel, OutputTarget,
    ParamId, ParametricEqParams, PlacementId, StockDevice, Tick, TrackId,
};
use tempfile::TempDir;

const TRACKS: usize = 256;
const PLACEMENTS_PER_TRACK: usize = 16;
const DEVICES_PER_TRACK: usize = 2;
const SENDS: usize = 64;
const PARAM_EDITS: usize = 1_000;
const TRACK_ADDS: usize = 100;
const LIVE_EDITS: usize = 1_000;

/// A 60 Hz drag has 16.7 ms per frame; the edit should take a small slice of that.
const MAX_AVERAGE_PARAM_EDIT: Duration = Duration::from_millis(2);

/// A live step does no clone, check or comparison. Measured at tens of nanoseconds; this
/// bound is far above that and far below the cost of an accidental whole-state clone.
const MAX_AVERAGE_LIVE_EDIT: Duration = Duration::from_micros(50);

fn created(session: &mut Session, command: EditCommand) -> u64 {
    session.apply(command).unwrap().created.unwrap()
}

/// 256 tracks, 4 096 placements, 512 EQs and 64 sends.
fn build_large_project(session: &mut Session) -> DeviceId {
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let clip = ClipId::new(created(session, EditCommand::ClipImport { path: tone }));

    let mut tracks = Vec::with_capacity(TRACKS);
    let mut last_device = None;
    for index in 0..TRACKS {
        let track = TrackId::new(created(
            session,
            EditCommand::TrackAdd {
                name: format!("Track {index}"),
                output: OutputTarget::Parent,
                kind: Default::default(),
            },
        ));
        tracks.push(track);
        for slot in 0..PLACEMENTS_PER_TRACK {
            let start = Tick(slot as u64 * 4 * 960);
            created(
                session,
                EditCommand::PlacementAdd {
                    clip,
                    track,
                    start,
                    end: None,
                    sub_track: None,
                },
            );
        }
        for _ in 0..DEVICES_PER_TRACK {
            let device = created(
                session,
                EditCommand::DeviceInsert {
                    target: DeviceTarget::Track(track),
                    index: None,
                    name: None,
                    device: DeviceKind::Stock(StockDevice::ParametricEq(
                        ParametricEqParams::default(),
                    )),
                },
            );
            last_device = Some(DeviceId::new(device));
        }
    }

    // Sends from the first tracks into the last ones, which never feed back.
    for index in 0..SENDS {
        session
            .apply(EditCommand::RoutingAddSend {
                from: MixerChannel::Track(tracks[index]),
                to_bus: tracks[TRACKS - 1 - index],
                gain_db: -12.0,
                pre_fader: false,
            })
            .unwrap();
    }
    last_device.unwrap()
}

#[test]
#[ignore = "timing test, run in release with --ignored"]
fn one_edit_on_a_large_project_fits_inside_a_60_hz_frame() {
    let dir = TempDir::new().unwrap();
    let file = common::project_path(&dir, "large.arc");
    let mut session = Session::create_default(&file, ProcessKind::Cli).unwrap();

    let build_started = Instant::now();
    let eq = build_large_project(&mut session);
    let build_time = build_started.elapsed();
    session.save().unwrap();
    drop(session);

    let open_started = Instant::now();
    let (mut session, _) = Session::open(&file, ProcessKind::Cli).unwrap();
    let open_time = open_started.elapsed();
    assert_eq!(
        session.state().placements.len(),
        TRACKS * PLACEMENTS_PER_TRACK
    );

    session.begin_transaction("drag").unwrap();
    let drag_started = Instant::now();
    for step in 0..PARAM_EDITS {
        session
            .apply(EditCommand::SetDeviceParam {
                device: eq,
                param: ParamId::Eq {
                    band: 0,
                    param: EqParam::FreqHz,
                },
                value: 100.0 + step as f64,
            })
            .unwrap();
    }
    let param_edit = drag_started.elapsed() / PARAM_EDITS as u32;
    session.commit_transaction().unwrap();

    let (live_param_edit, live_param_commit) = live_param_drag(&mut session, eq);
    let (live_move_edit, live_move_commit) = live_placement_drag(&mut session);

    let adds_started = Instant::now();
    for index in 0..TRACK_ADDS {
        created(
            &mut session,
            EditCommand::TrackAdd {
                name: format!("Extra {index}"),
                output: OutputTarget::Parent,
                kind: Default::default(),
            },
        );
    }
    let track_add = adds_started.elapsed() / TRACK_ADDS as u32;

    println!("build (≈5 000 edits): {build_time:?}");
    println!("open + check:         {open_time:?}");
    println!("SetDeviceParam avg:   {param_edit:?}");
    println!("TrackAdd avg:         {track_add:?}");
    println!("live param avg:       {live_param_edit:?} (commit {live_param_commit:?})");
    println!("live move avg:        {live_move_edit:?} (commit {live_move_commit:?})");
    assert!(
        param_edit < MAX_AVERAGE_PARAM_EDIT,
        "one parameter edit took {param_edit:?} on average"
    );
    for (name, live_edit) in [
        ("parameter", live_param_edit),
        ("clip move", live_move_edit),
    ] {
        assert!(
            live_edit < MAX_AVERAGE_LIVE_EDIT,
            "one live {name} step took {live_edit:?} on average"
        );
    }
}

/// Average time of one live parameter step, and of the commit that checks the project once.
fn live_param_drag(session: &mut Session, eq: DeviceId) -> (Duration, Duration) {
    session.begin_transaction("live param drag").unwrap();
    let started = Instant::now();
    for step in 0..LIVE_EDITS {
        session
            .apply_live(EditCommand::SetDeviceParam {
                device: eq,
                param: ParamId::Eq {
                    band: 0,
                    param: EqParam::FreqHz,
                },
                value: 100.0 + step as f64,
            })
            .unwrap();
    }
    let per_step = started.elapsed() / LIVE_EDITS as u32;
    let commit_started = Instant::now();
    session.commit_transaction().unwrap();
    (per_step, commit_started.elapsed())
}

/// Average time of one live clip-move step, and of the commit.
fn live_placement_drag(session: &mut Session) -> (Duration, Duration) {
    let placement: PlacementId = *session.state().placements.keys().next().unwrap();
    session.begin_transaction("live move drag").unwrap();
    let started = Instant::now();
    for step in 0..LIVE_EDITS {
        session
            .apply_live(EditCommand::PlacementMove {
                placement,
                start: Tick(step as u64 * 10),
                track: None,
                sub_track: None,
            })
            .unwrap();
    }
    let per_step = started.elapsed() / LIVE_EDITS as u32;
    let commit_started = Instant::now();
    session.commit_transaction().unwrap();
    (per_step, commit_started.elapsed())
}
