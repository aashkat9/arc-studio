use daw_dsp::{Event, EventBuffer};
use daw_model::{MidiClip, Placement, ProjectState, Tick, TrackId};

use super::schedule::{ControllerPoint, MidiSchedule, NoteEdge};
use super::*;
use daw_model::{
    Clip, ClipId, MidiController, MidiNote, NoteId, OutputTarget, PlacementId, TickRange, Track,
};

/// At 120 BPM and 48 kHz one tick is 25 frames.
const TICK: u64 = 25;

fn project() -> (ProjectState, TrackId) {
    let mut state = ProjectState::new(48_000, 120.0).unwrap();
    let track = TrackId::new(state.allocate_id());
    state
        .tracks
        .insert(track, Track::new("track".to_owned(), OutputTarget::Master));
    (state, track)
}

fn note(start: u64, length: u64, pitch: u8, velocity: u8) -> MidiNote {
    MidiNote {
        start: Tick(start),
        length: Tick(length),
        pitch,
        velocity,
        channel: 0,
    }
}

fn cc(tick: u64, controller: u8, value: u8) -> MidiController {
    MidiController {
        tick: Tick(tick),
        channel: 0,
        controller,
        value,
    }
}

/// Places a clip of 1,000 ticks over `range`, starting `offset` ticks into it.
fn place(
    state: &mut ProjectState,
    track: TrackId,
    notes: &[MidiNote],
    controllers: &[MidiController],
    range: std::ops::Range<u64>,
    offset: u64,
) {
    let notes = notes
        .iter()
        .map(|note| (NoteId::new(state.allocate_id()), *note))
        .collect();
    let clip = ClipId::new(state.allocate_id());
    state.clips.insert(
        clip,
        Clip::Midi(MidiClip {
            grown_from: None,
            length: Tick(1_000),
            notes,
            controllers: controllers.to_vec(),
        }),
    );
    let placement = PlacementId::new(state.allocate_id());
    state.placements.insert(
        placement,
        Placement {
            clip,
            track,
            range: TickRange {
                start: Tick(range.start),
                end: Tick(range.end),
            },
            source_offset_samples: 0,
            source_offset_ticks: offset,
        },
    );
}

/// Every edge as (tick, key, velocity), with velocity 0 for an end.
fn edges(schedule: &MidiSchedule) -> Vec<(u64, u8, u8)> {
    schedule
        .notes
        .iter()
        .map(|edge| (edge.at / TICK, edge.key, edge.starts.unwrap_or(0)))
        .collect()
}

#[test]
fn notes_are_cut_to_the_part_of_the_clip_that_plays() {
    let (mut state, track) = project();
    let notes = [
        note(0, 100, 60, 1),   // ends before the window
        note(50, 100, 61, 2),  // starts before it
        note(200, 50, 62, 3),  // inside
        note(280, 100, 63, 4), // ends after it
        note(300, 100, 64, 5), // starts where it ends
    ];
    place(&mut state, track, &notes, &[], 1_000..1_200, 100);

    let (schedule, end) = MidiSchedule::build(&state, track);

    assert_eq!(end, 1_200 * TICK);
    assert_eq!(
        edges(&schedule),
        [
            (1_000, 61, 2),
            (1_050, 61, 0),
            (1_100, 62, 3),
            (1_150, 62, 0),
            (1_180, 63, 4),
            (1_200, 63, 0),
        ]
    );
}

#[test]
fn a_clip_shorter_than_its_placement_loops() {
    let (mut state, track) = project();
    let notes = [note(0, 100, 60, 1), note(900, 500, 61, 2)];
    place(&mut state, track, &notes, &[], 0..2_500, 0);

    let (schedule, end) = MidiSchedule::build(&state, track);

    assert_eq!(end, 2_500 * TICK);
    // A note is cut where the clip starts again.
    assert_eq!(
        edges(&schedule),
        [
            (0, 60, 1),
            (100, 60, 0),
            (900, 61, 2),
            (1_000, 61, 0),
            (1_000, 60, 1),
            (1_100, 60, 0),
            (1_900, 61, 2),
            (2_000, 61, 0),
            (2_000, 60, 1),
            (2_100, 60, 0),
        ]
    );
}

#[test]
fn a_hold_pedal_is_lifted_only_where_a_looped_placement_ends() {
    let (mut state, track) = project();
    place(&mut state, track, &[], &[cc(500, 64, 127)], 0..2_000, 0);

    let (schedule, _) = MidiSchedule::build(&state, track);

    let points: Vec<(u64, u8)> = schedule
        .controllers
        .iter()
        .map(|point| (point.at / TICK, point.value))
        .collect();
    assert_eq!(points, [(500, 127), (1_500, 127), (2_000, 0)]);
}

#[test]
fn a_tempo_change_inside_a_clip_moves_the_notes_after_it() {
    let (mut state, track) = project();
    state.tempo_map.set(Tick(100), 60.0).unwrap();
    place(&mut state, track, &[note(50, 100, 60, 9)], &[], 0..1_000, 0);

    let (schedule, _) = MidiSchedule::build(&state, track);

    // Ticks last twice as long from tick 100 on.
    let times: Vec<u64> = schedule.notes.iter().map(|edge| edge.at).collect();
    assert_eq!(times, [50 * TICK, 100 * TICK + 50 * 2 * TICK]);
}

#[test]
fn a_later_note_cuts_an_earlier_one_on_the_same_key() {
    let (mut state, track) = project();
    let notes = [
        note(0, 100, 60, 1),
        note(40, 20, 60, 2),
        // Two that start together, on another key.
        note(0, 10, 61, 3),
        note(0, 30, 61, 4),
    ];
    place(&mut state, track, &notes, &[], 0..1_000, 0);

    let (schedule, _) = MidiSchedule::build(&state, track);

    assert_eq!(
        edges(&schedule),
        [
            (0, 60, 1),
            (0, 61, 4),
            (30, 61, 0),
            (40, 60, 0),
            (40, 60, 2),
            (60, 60, 0),
        ]
    );
}

#[test]
fn controller_points_before_the_window_leave_their_last_value_at_its_start() {
    let (mut state, track) = project();
    let points = [cc(0, 7, 10), cc(20, 7, 20), cc(60, 7, 30), cc(150, 7, 40)];
    place(&mut state, track, &[], &points, 0..100, 50);

    let (schedule, _) = MidiSchedule::build(&state, track);

    let values: Vec<(u64, u8)> = schedule
        .controllers
        .iter()
        .map(|point| (point.at / TICK, point.value))
        .collect();
    assert_eq!(values, [(0, 20), (10, 30)]);
}

#[test]
fn a_pedal_left_down_is_lifted_at_the_placement_end() {
    let (mut state, track) = project();
    // Sustain is left down, sostenuto is lifted by the clip itself, volume is no pedal.
    let points = [cc(0, 64, 127), cc(0, 66, 127), cc(10, 66, 0), cc(0, 7, 100)];
    place(&mut state, track, &[], &points, 0..100, 0);

    let (schedule, _) = MidiSchedule::build(&state, track);

    let added: Vec<(u64, u8, u8)> = schedule
        .controllers
        .iter()
        .filter(|point| point.at == 100 * TICK)
        .map(|point| (point.at / TICK, point.controller, point.value))
        .collect();
    assert_eq!(added, [(100, 64, 0)]);
}

#[test]
fn a_placement_that_follows_keeps_its_own_pedal_value() {
    let (mut state, track) = project();
    place(&mut state, track, &[], &[cc(0, 64, 127)], 0..100, 0);
    place(&mut state, track, &[], &[cc(0, 64, 127)], 100..200, 0);

    let (schedule, _) = MidiSchedule::build(&state, track);

    let values: Vec<(u64, u8)> = schedule
        .controllers
        .iter()
        .map(|point| (point.at / TICK, point.value))
        .collect();
    assert_eq!(values, [(0, 127), (100, 127), (200, 0)]);
}

/// More notes and pedals than a block has places for: what is accepted is always released.
#[test]
fn a_full_buffer_never_loses_a_release() {
    let mut notes = Vec::new();
    for channel in 0..16 {
        for key in 0..128 {
            for (at, starts) in [(0, Some(100)), (10, None)] {
                notes.push(NoteEdge {
                    at,
                    channel,
                    key,
                    starts,
                });
            }
        }
    }
    notes.sort_by_key(|edge| (edge.at, edge.starts.is_some()));
    let controllers = (0..16)
        .map(|channel| ControllerPoint {
            at: 0,
            channel,
            controller: HOLD_PEDALS[0],
            value: 127,
        })
        .collect();
    let schedule = MidiSchedule {
        notes,
        controllers,
        one_shot: false,
    };

    for frames in [5, 512] {
        let mut player = MidiPlayer::default();
        let mut events = EventBuffer::new(100);
        let span = BlockSpan {
            position: 0,
            frames,
            delay: 0,
        };
        player.play(&schedule, span, &mut events);
        let mut starts = 0;
        let mut ends = 0;
        let mut count = |events: &EventBuffer| {
            for event in events.as_slice() {
                match event {
                    Event::NoteOn { .. } => starts += 1,
                    Event::NoteOff { .. } => ends += 1,
                    _ => {}
                }
            }
        };
        count(&events);
        events.clear();
        player.silence(&mut events);
        count(&events);

        assert!(starts > 0);
        assert_eq!(starts, ends);
        assert_eq!(player.held, 0);
        assert_eq!(player.pedals_down.iter().count(), 0);
        assert!(player.take_dropped() > 0);
    }
}
