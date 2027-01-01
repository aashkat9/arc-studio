use std::collections::BTreeSet;

use daw_dsp::{Event, EventBuffer};
use daw_model::{MidiClip, Placement, ProjectState, Tick, TrackId};

use super::schedule::{ControllerPoint, MidiSchedule, NoteEdge, NoteRef};
use super::*;
use daw_model::{
    Clip, ClipId, MidiController, MidiNote, MidiPart, NoteId, NoteMode, OutputTarget, PartNumber,
    PlacementId, TickRange, Track,
};

/// At 120 BPM and 48 kHz one tick is 25 frames.
const TICK: u64 = 25;

fn project() -> (ProjectState, TrackId) {
    let mut state = ProjectState::new(48_000, 120.0).unwrap();
    let track = TrackId::new(state.allocate_id());
    state
        .tracks
        .insert(track, Track::new("track".to_owned(), OutputTarget::Parent));
    (state, track)
}

fn parts(numbers: &[u16]) -> BTreeSet<PartNumber> {
    let numbers = numbers.iter().map(|number| number.to_string());
    numbers.map(|number| number.parse().unwrap()).collect()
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
            parts: std::iter::once((
                PartNumber::FIRST,
                MidiPart {
                    notes,
                    controllers: controllers.to_vec(),
                },
            ))
            .collect(),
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
            sub_track: None,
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

    let (schedule, end) = MidiSchedule::build(&state, track, &parts(&[1]));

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

    let (schedule, end) = MidiSchedule::build(&state, track, &parts(&[1]));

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

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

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

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

    // Ticks last twice as long from tick 100 on.
    let times: Vec<u64> = schedule.notes.iter().map(|edge| edge.at).collect();
    assert_eq!(times, [50 * TICK, 100 * TICK + 50 * 2 * TICK]);
}

#[test]
fn notes_on_one_key_keep_their_own_ends() {
    let (mut state, track) = project();
    let notes = [
        note(0, 100, 60, 1),
        note(40, 20, 60, 2),
        // Two that start together: the louder one first.
        note(0, 10, 61, 3),
        note(0, 30, 61, 4),
    ];
    place(&mut state, track, &notes, &[], 0..1_000, 0);

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

    assert_eq!(
        edges(&schedule),
        [
            (0, 60, 1),
            (0, 61, 4),
            (0, 61, 3),
            (10, 61, 0),
            (30, 61, 0),
            (40, 60, 2),
            (60, 60, 0),
            (100, 60, 0),
        ]
    );
}

#[test]
fn controller_points_before_the_window_leave_their_last_value_at_its_start() {
    let (mut state, track) = project();
    let points = [cc(0, 7, 10), cc(20, 7, 20), cc(60, 7, 30), cc(150, 7, 40)];
    place(&mut state, track, &[], &points, 0..100, 50);

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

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

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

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

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1]));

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
                    note: NoteRef {
                        placement: PlacementId::new(0),
                        pass: 0,
                        note: NoteId::new(u64::from(channel) * 128 + u64::from(key)),
                    },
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
        parts: parts(&[1]),
    };

    for frames in [5, 512] {
        let mut player = MidiPlayer::default();
        let mut events = EventBuffer::new(100);
        let span = BlockSpan {
            position: 0,
            frames,
            delay: 0,
        };
        player.play(&schedule, span, false, &mut events);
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

/// Puts notes and controllers in part 2 of the only clip.
fn fill_part_two(state: &mut ProjectState, notes: &[MidiNote], controllers: &[MidiController]) {
    let notes: Vec<_> = notes
        .iter()
        .map(|note| (NoteId::new(state.allocate_id()), *note))
        .collect();
    let clip = *state.clips.keys().next().unwrap();
    let Some(Clip::Midi(midi)) = state.clips.get_mut(&clip) else {
        panic!("not a MIDI clip");
    };
    midi.edit_part("2".parse().unwrap(), |part| {
        part.notes.extend(notes);
        part.controllers.extend_from_slice(controllers);
    });
}

#[test]
fn only_the_parts_asked_for_play() {
    let (mut state, track) = project();
    place(&mut state, track, &[note(0, 100, 60, 9)], &[], 0..1_000, 0);
    fill_part_two(&mut state, &[note(0, 100, 72, 9)], &[cc(0, 7, 100)]);
    let play = |numbers: &[u16]| {
        let (schedule, end) = MidiSchedule::build(&state, track, &parts(numbers));
        assert_eq!(end, 1_000 * TICK, "the clip is as long either way");
        (edges(&schedule), schedule.controllers.len())
    };

    assert_eq!(play(&[]), (vec![], 0));
    assert_eq!(play(&[1]), (vec![(0, 60, 9), (100, 60, 0)], 0));
    assert_eq!(play(&[2]), (vec![(0, 72, 9), (100, 72, 0)], 1));
    let both = vec![(0, 60, 9), (0, 72, 9), (100, 60, 0), (100, 72, 0)];
    assert_eq!(play(&[1, 2]), (both, 1));
}

#[test]
fn a_pedal_lifted_in_one_part_does_not_hide_one_left_down_in_another() {
    let (mut state, track) = project();
    place(&mut state, track, &[], &[cc(500, 64, 127)], 0..1_000, 0);
    fill_part_two(&mut state, &[], &[cc(100, 64, 0)]);

    let (schedule, _) = MidiSchedule::build(&state, track, &parts(&[1, 2]));

    let points: Vec<_> = schedule
        .controllers
        .iter()
        .map(|point| (point.at / TICK, point.value))
        .collect();
    assert_eq!(points, [(100, 0), (500, 127), (1_000, 0)]);
}

/// The voices a plugin that matches notes by ID would still be sounding.
#[derive(Default)]
struct Voices(BTreeSet<(u8, u8, i32)>);

impl Voices {
    fn hear(&mut self, events: &EventBuffer) {
        for event in events.as_slice() {
            match *event {
                Event::NoteOn {
                    channel, key, id, ..
                } => assert!(self.0.insert((channel, key, id.get())), "an ID came back"),
                Event::NoteOff {
                    channel, key, id, ..
                } => assert!(
                    self.0.remove(&(channel, key, id.get())),
                    "no note-on has this ID"
                ),
                _ => {}
            }
        }
    }
}

fn play_block(
    player: &mut MidiPlayer,
    schedule: &MidiSchedule,
    position: u64,
    voices: &mut Voices,
) {
    let mut events = EventBuffer::new(64);
    let span = BlockSpan {
        position,
        frames: (10 * TICK) as usize,
        delay: 0,
    };
    player.play(schedule, span, false, &mut events);
    voices.hear(&events);
}

/// A schedule holding key 60 from tick 0 to `end`.
fn held_60(end: u64) -> MidiSchedule {
    let (mut state, track) = project();
    place(&mut state, track, &[note(0, end, 60, 9)], &[], 0..1_000, 0);
    MidiSchedule::build(&state, track, &parts(&[1])).0
}

#[test]
fn every_note_off_has_its_note_ons_id_across_loops_jumps_and_edits() {
    let (mut state, track) = project();
    let notes = [note(0, 600, 60, 9), note(500, 500, 62, 9)];
    place(&mut state, track, &notes, &[], 0..3_000, 0);
    let looped = MidiSchedule::build(&state, track, &parts(&[1])).0;
    let edited = held_60(20);
    let mut player = MidiPlayer::default();
    let mut voices = Voices::default();

    for block in 0..150 {
        play_block(&mut player, &looped, block * 10 * TICK, &mut voices);
    }
    // A jump back into a note, then a new schedule without it.
    play_block(&mut player, &looped, 100 * TICK, &mut voices);
    player.mark_schedule_changed();
    play_block(&mut player, &edited, 110 * TICK, &mut voices);
    let mut events = EventBuffer::new(64);
    player.silence(&mut events);
    voices.hear(&events);

    assert_eq!(voices.0, BTreeSet::new());
    assert_eq!(player.held, 0);
}

#[test]
fn a_key_shared_by_preview_and_clip_ends_whichever_lets_go_first() {
    let schedule = held_60(20);
    let preview = Some((1u128 << 60, 100));

    // Preview first, then the clip; and the clip first, then the preview.
    for preview_released_at in [10 * TICK, 30 * TICK] {
        let mut player = MidiPlayer::default();
        let mut voices = Voices::default();
        for block in 0..5 {
            let position = block * 10 * TICK;
            let held = position < preview_released_at;
            player.set_audition(preview.filter(|_| held));
            play_block(&mut player, &schedule, position, &mut voices);
        }

        assert_eq!(voices.0, BTreeSet::new(), "{preview_released_at}");
        assert_eq!(player.held, 0);
    }
}

#[test]
fn previewing_a_waiting_key_again_ends_the_old_voice_first() {
    let schedule = held_60(40);
    let preview = Some((1u128 << 60, 100));
    let mut player = MidiPlayer::default();
    let mut voices = Voices::default();

    for (block, wanted) in [preview, None, preview, None].into_iter().enumerate() {
        player.set_audition(wanted);
        play_block(
            &mut player,
            &schedule,
            block as u64 * 10 * TICK,
            &mut voices,
        );
        // The clip's voice, and the one preview voice there may be.
        assert!(voices.0.len() <= 2, "{:?}", voices.0);
    }
    play_block(&mut player, &schedule, 40 * TICK, &mut voices);

    assert_eq!(voices.0, BTreeSet::new());
    assert_eq!(player.held, 0);
}

/// What one block sent about notes: `(tick, ID, velocity)`, with velocity 0 for an end.
fn block(player: &mut MidiPlayer, schedule: &MidiSchedule, tick: u64) -> Vec<(u64, i32, u8)> {
    let mut events = EventBuffer::new(64);
    let span = BlockSpan {
        position: tick * TICK,
        frames: (10 * TICK) as usize,
        delay: 0,
    };
    player.play(schedule, span, false, &mut events);
    note_events(&events, tick)
}

fn note_events(events: &EventBuffer, tick: u64) -> Vec<(u64, i32, u8)> {
    events
        .as_slice()
        .iter()
        .filter_map(|event| {
            let (offset, id, velocity) = match *event {
                Event::NoteOn {
                    offset,
                    id,
                    velocity,
                    ..
                } => (offset, id, velocity),
                Event::NoteOff { offset, id, .. } => (offset, id, 0),
                _ => return None,
            };
            Some((tick + u64::from(offset) / TICK, id.get(), velocity))
        })
        .collect()
}

/// Every block of 10 ticks from 0 to `end`.
fn run(player: &mut MidiPlayer, schedule: &MidiSchedule, end: u64) -> Vec<(u64, i32, u8)> {
    (0..end)
        .step_by(10)
        .flat_map(|tick| block(player, schedule, tick))
        .collect()
}

fn schedule_of(notes: &[MidiNote]) -> MidiSchedule {
    let (mut state, track) = project();
    place(&mut state, track, notes, &[], 0..1_000, 0);
    MidiSchedule::build(&state, track, &parts(&[1])).0
}

fn player(mode: NoteMode) -> MidiPlayer {
    let mut player = MidiPlayer::default();
    player.set_mode(mode);
    player
}

#[test]
fn a_held_key_is_struck_again_and_released_by_its_last_holder() {
    // The second starts later, and ends first.
    let schedule = schedule_of(&[note(0, 100, 60, 1), note(20, 20, 60, 2)]);

    let sent = run(&mut player(NoteMode::Held), &schedule, 120);

    assert_eq!(sent, [(0, 1, 1), (20, 1, 0), (20, 2, 2), (100, 2, 0)]);
}

#[test]
fn notes_that_start_together_strike_a_held_key_once_at_the_loudest() {
    let schedule = schedule_of(&[note(0, 20, 60, 3), note(0, 40, 60, 9)]);

    let sent = run(&mut player(NoteMode::Held), &schedule, 60);

    assert_eq!(sent, [(0, 1, 9), (40, 1, 0)]);
}

#[test]
fn a_note_that_ends_where_another_starts_is_released_first() {
    let schedule = schedule_of(&[note(0, 20, 60, 1), note(20, 20, 60, 2)]);

    for mode in [NoteMode::Held, NoteMode::Layered] {
        let sent = run(&mut player(mode), &schedule, 60);

        assert_eq!(sent, [(0, 1, 1), (20, 1, 0), (20, 2, 2), (40, 2, 0)]);
    }
}

#[test]
fn layered_notes_on_one_key_both_ring() {
    let schedule = schedule_of(&[note(0, 100, 60, 1), note(20, 20, 60, 2)]);

    let sent = run(&mut player(NoteMode::Layered), &schedule, 120);

    assert_eq!(sent, [(0, 1, 1), (20, 2, 2), (40, 2, 0), (100, 1, 0)]);
}

#[test]
fn deleting_either_of_two_notes_on_a_held_key_keeps_it_down() {
    let both = [note(0, 100, 60, 1), note(20, 100, 60, 2)];
    for kept in both {
        let mut player = player(NoteMode::Held);
        run(&mut player, &schedule_of(&both), 40);
        let edited = schedule_of(&[kept]);

        player.mark_schedule_changed();
        let sent = block(&mut player, &edited, 40);

        assert_eq!(sent, [], "{kept:?}");
        assert_eq!(player.held, 1);
    }
}

#[test]
fn splitting_a_clip_restarts_nothing() {
    let (mut state, track) = project();
    place(&mut state, track, &[note(0, 100, 60, 9)], &[], 0..1_000, 0);
    let whole = MidiSchedule::build(&state, track, &parts(&[1])).0;
    // The note now comes from another placement.
    let (mut moved, track) = project();
    moved.allocate_id();
    place(&mut moved, track, &[note(0, 100, 60, 9)], &[], 0..1_000, 0);
    let renamed = MidiSchedule::build(&moved, track, &parts(&[1])).0;
    assert_ne!(renamed.notes, whole.notes);

    for mode in [NoteMode::Held, NoteMode::Layered] {
        let mut player = player(mode);
        run(&mut player, &whole, 20);

        player.mark_schedule_changed();
        let mut sent = block(&mut player, &renamed, 20);
        assert_eq!(sent, [], "{mode:?}");

        for tick in (30..120).step_by(10) {
            sent.extend(block(&mut player, &renamed, tick));
        }
        assert_eq!(sent, [(100, 1, 0)], "{mode:?}");
    }
}

#[test]
fn a_previewed_key_the_clip_holds_is_struck_again_or_layered() {
    let schedule = schedule_of(&[note(10, 40, 60, 9)]);
    let preview = Some((1u128 << 60, 100));
    let play = |mode, pressed: u64, released: u64| {
        let mut player = player(mode);
        let mut sent = Vec::new();
        for tick in (0..80).step_by(10) {
            player.set_audition(preview.filter(|_| (pressed..released).contains(&tick)));
            sent.extend(block(&mut player, &schedule, tick));
        }
        assert_eq!(player.held, 0);
        sent
    };

    // The preview first, let go while the clip's note sounds.
    assert_eq!(
        play(NoteMode::Held, 0, 30),
        [(0, 1, 100), (10, 1, 0), (10, 2, 9), (50, 2, 0)]
    );
    assert_eq!(
        play(NoteMode::Layered, 0, 30),
        [(0, 1, 100), (10, 2, 9), (30, 1, 0), (50, 2, 0)]
    );
    // The clip first, let go while the preview sounds.
    assert_eq!(
        play(NoteMode::Held, 20, 70),
        [(10, 1, 9), (20, 1, 0), (20, 2, 100), (70, 2, 0)]
    );
    assert_eq!(
        play(NoteMode::Layered, 20, 70),
        [(10, 1, 9), (20, 2, 100), (50, 1, 0), (70, 2, 0)]
    );
}

#[test]
fn a_mode_change_releases_everything_and_starts_it_again() {
    let schedule = schedule_of(&[note(0, 100, 60, 1), note(20, 100, 60, 2)]);
    let mut player = player(NoteMode::Layered);
    player.set_audition(Some((1u128 << 72, 100)));
    run(&mut player, &schedule, 30);

    player.set_mode(NoteMode::Held);
    let sent = block(&mut player, &schedule, 30);

    let ended: Vec<i32> = sent.iter().filter(|e| e.2 == 0).map(|e| e.1).collect();
    let started: Vec<u8> = sent.iter().filter(|e| e.2 > 0).map(|e| e.2).collect();
    assert_eq!(ended.len(), 3, "{sent:?}");
    // The preview, and one note for the key, at the loudest.
    assert_eq!(started, [100, 2], "{sent:?}");
    let mut events = EventBuffer::new(64);
    player.set_audition(None);
    player.silence(&mut events);
    assert_eq!(note_events(&events, 40).len(), 2);
    assert_eq!(player.held, 0);
}
