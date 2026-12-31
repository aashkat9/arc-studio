//! Pure maths for the piano roll: where ticks, pitches and velocities are on screen, what a
//! press hits, and what a drag does to notes. Nothing here touches the session.

use std::collections::BTreeSet;

use daw_model::{
    MAX_TICK, MidiClip, MidiNote, NoteId, PartNumber, Tick, TimeSignatureMap, bar_beat_sixteenth,
    bar_start,
};
use iced::{Point, Size};

use crate::timeline_hit::{EDGE_GRAB_PX, Edge};
use crate::timeline_math::{Snap, Viewport, snap_tick, snap_tick_down};

/// The keyboard down the left side.
pub const KEYS_WIDTH: f32 = 80.0;
/// The bar numbers along the top.
pub const RULER_HEIGHT: f32 = 20.0;
/// One key's row, before any vertical zoom.
pub const ROW_HEIGHT: f32 = 15.0;
/// The velocity lane along the bottom.
pub const LANE_HEIGHT: f32 = 52.0;
/// The space above the tallest velocity stem.
const LANE_PADDING: f32 = 8.0;
/// A velocity sweep this close to a note's stem sets it.
const STEM_REACH_PX: f32 = 3.0;
const TOP_PITCH: u8 = 127;

/// Which part of the canvas a point is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Ruler,
    Keys,
    Grid,
    Velocity,
}

/// Where things are on the piano roll. Positions along time are ticks from the clip's start;
/// the view itself scrolls in project time, so `origin` is the project tick of the clip's
/// start. It is negative when the placement starts further into the clip than into the
/// project.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RollAxes {
    /// `scroll_x_ticks` is in project time and `scroll_y_px` counts down from the top key.
    pub viewport: Viewport,
    pub size: Size,
    pub origin: i64,
    /// The height of one key's row.
    pub row_height: f32,
}

impl RollAxes {
    #[must_use]
    pub fn zone_at(&self, point: Point) -> Zone {
        if point.y < RULER_HEIGHT {
            Zone::Ruler
        } else if point.y >= self.size.height - LANE_HEIGHT {
            Zone::Velocity
        } else if point.x < KEYS_WIDTH {
            Zone::Keys
        } else {
            Zone::Grid
        }
    }

    /// `point` moved to the nearest place in the rows on screen, so that a drag which leaves
    /// them cannot reach the notes scrolled out of sight.
    #[must_use]
    pub fn clamp_to_grid(&self, point: Point) -> Point {
        Point::new(
            point.x.clamp(KEYS_WIDTH, self.size.width.max(KEYS_WIDTH)),
            point
                .y
                .clamp(RULER_HEIGHT, self.size.height - LANE_HEIGHT - 1.0),
        )
    }

    #[must_use]
    pub fn project_tick_to_x(&self, tick: i64) -> f32 {
        let ticks_in = tick as f64 - self.viewport.scroll_x_ticks;
        KEYS_WIDTH + (ticks_in * self.viewport.px_per_tick) as f32
    }

    #[must_use]
    pub fn tick_to_x(&self, tick: u64) -> f32 {
        self.project_tick_to_x(self.origin + tick.cast_signed())
    }

    /// The clip tick under column `x`, never before the start of the clip or of the project.
    #[must_use]
    pub fn x_to_tick(&self, x: f32) -> u64 {
        let project = self.viewport.x_to_tick(x - KEYS_WIDTH).0.cast_signed();
        clip_tick(self.origin, project)
    }

    /// The top of a key's row.
    #[must_use]
    pub fn pitch_to_y(&self, pitch: u8) -> f32 {
        let row = f32::from(TOP_PITCH - pitch.min(TOP_PITCH));
        RULER_HEIGHT + row * self.row_height - self.viewport.scroll_y_px
    }

    #[must_use]
    pub fn y_to_pitch(&self, y: f32) -> u8 {
        let row = ((y - RULER_HEIGHT + self.viewport.scroll_y_px) / self.row_height).floor();
        TOP_PITCH - row.clamp(0.0, f32::from(TOP_PITCH)) as u8
    }

    /// The top of a velocity stem.
    #[must_use]
    pub fn velocity_to_y(&self, velocity: u8) -> f32 {
        let travel = LANE_HEIGHT - LANE_PADDING;
        self.size.height - f32::from(velocity) / f32::from(TOP_PITCH) * travel
    }

    #[must_use]
    pub fn y_to_velocity(&self, y: f32) -> u8 {
        let travel = LANE_HEIGHT - LANE_PADDING;
        let fraction = (self.size.height - y) / travel;
        (fraction * f32::from(TOP_PITCH)).round().clamp(1.0, 127.0) as u8
    }

    /// The left, right, top and bottom of a note's block.
    #[must_use]
    pub fn note_bounds(&self, note: &MidiNote) -> (f32, f32, f32, f32) {
        let left = self.tick_to_x(note.start.0);
        let right = self.tick_to_x(note.start.0 + note.length.0);
        let top = self.pitch_to_y(note.pitch);
        (left, right, top, top + self.row_height)
    }
}

/// The clip tick at project tick `tick`, kept inside the clip's time.
fn clip_tick(origin: i64, tick: i64) -> u64 {
    u64::try_from(tick - origin).unwrap_or(0).min(MAX_TICK)
}

/// The project tick at clip tick `tick`, never before the project starts.
fn project_tick(origin: i64, tick: i64) -> Tick {
    Tick(u64::try_from(origin + tick).unwrap_or(0))
}

/// The grid line nearest to clip tick `tick`, in clip ticks. The grid is the project's.
#[must_use]
pub fn snap_clip_tick(signatures: &TimeSignatureMap, origin: i64, tick: i64, snap: Snap) -> u64 {
    let snapped = snap_tick(signatures, project_tick(origin, tick), snap);
    clip_tick(origin, snapped.0.cast_signed())
}

/// The start of the grid cell that holds clip tick `tick`.
#[must_use]
pub fn cell_start(signatures: &TimeSignatureMap, origin: i64, tick: u64, snap: Snap) -> u64 {
    let cell = snap_tick_down(signatures, project_tick(origin, tick.cast_signed()), snap);
    clip_tick(origin, cell.0.cast_signed())
}

/// What a press at a point grabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteHit {
    pub note: NoteId,
    /// The side that was grabbed, or `None` for the middle.
    pub edge: Option<Edge>,
}

/// The note under `point`. Of two that overlap, the one drawn last.
#[must_use]
pub fn note_hit(clip: &MidiClip, axes: &RollAxes, point: Point) -> Option<NoteHit> {
    clip.part(PartNumber::FIRST)
        .notes
        .iter()
        .rev()
        .find_map(|(id, note)| {
            let (left, right, top, bottom) = axes.note_bounds(note);
            let inside = point.x >= left && point.x < right && point.y >= top && point.y < bottom;
            if !inside {
                return None;
            }
            // A narrow note keeps a middle to grab it by.
            let reach = EDGE_GRAB_PX.min((right - left) / 3.0);
            let edge = if point.x - left <= reach {
                Some(Edge::Start)
            } else if right - point.x <= reach {
                Some(Edge::End)
            } else {
                None
            };
            Some(NoteHit { note: *id, edge })
        })
}

/// Whether the line from `from` to `to` goes through the rectangle.
fn segment_crosses(
    from: Point,
    to: Point,
    (left, right, top, bottom): (f32, f32, f32, f32),
) -> bool {
    let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
    let axes = [
        (from.x, to.x - from.x, left, right),
        (from.y, to.y - from.y, top, bottom),
    ];
    for (start, delta, low, high) in axes {
        if delta == 0.0 {
            if start < low || start >= high {
                return false;
            }
            continue;
        }
        let (a, b) = ((low - start) / delta, (high - start) / delta);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    enter <= leave
}

/// The notes a pointer moving from `from` to `to` crosses, so that a fast stroke skips none.
#[must_use]
pub fn notes_on_path(clip: &MidiClip, axes: &RollAxes, from: Point, to: Point) -> Vec<NoteId> {
    clip.part(PartNumber::FIRST)
        .notes
        .iter()
        .filter(|(_, note)| segment_crosses(from, to, axes.note_bounds(note)))
        .map(|(id, _)| *id)
        .collect()
}

/// The notes that overlap the box between corners `a` and `b`.
#[must_use]
pub fn notes_in_box(clip: &MidiClip, axes: &RollAxes, a: Point, b: Point) -> BTreeSet<NoteId> {
    clip.part(PartNumber::FIRST)
        .notes
        .iter()
        .filter(|(_, note)| {
            let (left, right, top, bottom) = axes.note_bounds(note);
            left <= a.x.max(b.x)
                && right >= a.x.min(b.x)
                && top <= a.y.max(b.y)
                && bottom >= a.y.min(b.y)
        })
        .map(|(id, _)| *id)
        .collect()
}

/// The notes whose velocity stem a sweep from column `from_x` to `to_x` passes. With several
/// notes selected, only those. One selected note, which every draw and click leaves behind,
/// only claims the stems stacked on its own.
#[must_use]
pub fn velocity_targets(
    clip: &MidiClip,
    axes: &RollAxes,
    from_x: f32,
    to_x: f32,
    selection: &BTreeSet<NoteId>,
) -> Vec<NoteId> {
    let low = from_x.min(to_x) - STEM_REACH_PX;
    let high = from_x.max(to_x) + STEM_REACH_PX;
    let only_selected = selection.len() > 1;
    let lone = selection
        .first()
        .filter(|_| !only_selected)
        .and_then(|id| Some((*id, clip.part(PartNumber::FIRST).notes.get(id)?.start)));
    clip.part(PartNumber::FIRST)
        .notes
        .iter()
        .filter(|(id, _)| !only_selected || selection.contains(id))
        .filter(|(id, note)| lone.is_none_or(|(one, start)| **id == one || note.start != start))
        .filter(|(_, note)| (low..=high).contains(&axes.tick_to_x(note.start.0)))
        .map(|(id, _)| *id)
        .collect()
}

/// The notes as a drag leaves them: the grabbed one starts at `tick` on `pitch`, and the
/// others move by the same amount. The amount is limited once for them all, so a chord keeps
/// its shape at the ends.
#[must_use]
pub fn moved_notes(
    originals: &[(NoteId, MidiNote)],
    grabbed: NoteId,
    tick: u64,
    pitch: u8,
) -> Vec<(NoteId, MidiNote)> {
    let Some((_, held)) = originals.iter().find(|(id, _)| *id == grabbed) else {
        return originals.to_vec();
    };
    let notes = || originals.iter().map(|(_, note)| note);
    let earliest = notes().map(|note| note.start.0).min().unwrap_or(0);
    let latest = notes()
        .map(|note| note.start.0 + note.length.0)
        .max()
        .unwrap_or(0);
    let lowest = notes().map(|note| note.pitch).min().unwrap_or(0);
    let highest = notes().map(|note| note.pitch).max().unwrap_or(0);

    let time = (tick.cast_signed() - held.start.0.cast_signed()).clamp(
        -earliest.cast_signed(),
        MAX_TICK.saturating_sub(latest).cast_signed(),
    );
    let keys = (i16::from(pitch) - i16::from(held.pitch)).clamp(
        -i16::from(lowest),
        i16::from(TOP_PITCH) - i16::from(highest),
    );

    originals
        .iter()
        .map(|(id, note)| {
            let moved = MidiNote {
                start: Tick(note.start.0.saturating_add_signed(time)),
                pitch: (i16::from(note.pitch) + keys) as u8,
                ..*note
            };
            (*id, moved)
        })
        .collect()
}

/// The notes as a drag of `edge` of the grabbed note to `tick` leaves them: the same edge of
/// each moves by the same amount. No note gets shorter than `min_length`, or than it was if
/// it was already shorter.
#[must_use]
pub fn resized_notes(
    originals: &[(NoteId, MidiNote)],
    grabbed: NoteId,
    edge: Edge,
    tick: u64,
    min_length: u64,
) -> Vec<(NoteId, MidiNote)> {
    let Some((_, held)) = originals.iter().find(|(id, _)| *id == grabbed) else {
        return originals.to_vec();
    };
    let held_edge = match edge {
        Edge::Start => held.start.0,
        Edge::End => held.start.0 + held.length.0,
    };
    let wanted = tick.cast_signed() - held_edge.cast_signed();
    let notes = || originals.iter().map(|(_, note)| note);
    // How far the shortest note may give way.
    let slack = notes()
        .map(|note| note.length.0 - min_length.min(note.length.0))
        .min()
        .unwrap_or(0)
        .cast_signed();
    let delta = match edge {
        Edge::Start => {
            let earliest = notes().map(|note| note.start.0).min().unwrap_or(0);
            wanted.clamp(-earliest.cast_signed(), slack)
        }
        Edge::End => {
            let latest = notes()
                .map(|note| note.start.0 + note.length.0)
                .max()
                .unwrap_or(0);
            wanted.clamp(-slack, MAX_TICK.saturating_sub(latest).cast_signed())
        }
    };

    originals
        .iter()
        .map(|(id, note)| {
            let resized = match edge {
                Edge::Start => MidiNote {
                    start: Tick(note.start.0.saturating_add_signed(delta)),
                    length: Tick(note.length.0.saturating_add_signed(-delta)),
                    ..*note
                },
                Edge::End => MidiNote {
                    length: Tick(note.length.0.saturating_add_signed(delta)),
                    ..*note
                },
            };
            (*id, resized)
        })
        .collect()
}

/// Where the clip and its placement should end after a gesture: the bar line at or after the
/// furthest note it touched, when that note now reaches further than before and past the
/// `visible_end`. All in clip ticks.
#[must_use]
pub fn grown_end(
    signatures: &TimeSignatureMap,
    origin: i64,
    reach_before: u64,
    reach_now: u64,
    visible_end: u64,
) -> Option<u64> {
    if reach_now <= reach_before || reach_now <= visible_end {
        return None;
    }
    let end = project_tick(origin, reach_now.cast_signed());
    // A note that ends on a bar line stays in the bar before it.
    let bar = bar_beat_sixteenth(signatures, Tick(end.0.saturating_sub(1))).bar;
    let bar_end = bar_start(signatures, bar + 1);
    Some(clip_tick(origin, bar_end.0.cast_signed()))
}

#[must_use]
pub fn is_black_key(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

/// The key's name, with middle C (60) as C4.
#[must_use]
pub fn key_name(pitch: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = i16::from(pitch / 12) - 1;
    format!("{}{octave}", NAMES[usize::from(pitch % 12)])
}

#[cfg(test)]
mod tests {
    use daw_model::{PPQN, TimeSignature};

    use super::*;
    use daw_model::MidiPart;

    fn axes(origin: i64) -> RollAxes {
        RollAxes {
            viewport: Viewport {
                scroll_x_ticks: 0.0,
                px_per_tick: 0.1,
                scroll_y_px: 600.0,
            },
            size: Size::new(1_000.0, 300.0),
            origin,
            row_height: ROW_HEIGHT,
        }
    }

    fn note(start: u64, length: u64, pitch: u8) -> MidiNote {
        MidiNote {
            start: Tick(start),
            length: Tick(length),
            pitch,
            velocity: 100,
            channel: 0,
        }
    }

    fn clip(notes: &[MidiNote]) -> MidiClip {
        MidiClip {
            grown_from: None,
            length: Tick(3_840),
            parts: std::iter::once((
                PartNumber::FIRST,
                MidiPart {
                    notes: notes
                        .iter()
                        .enumerate()
                        .map(|(i, note)| (NoteId::new(i as u64 + 1), *note))
                        .collect(),
                    controllers: Vec::new(),
                },
            ))
            .collect(),
        }
    }

    fn id(n: u64) -> NoteId {
        NoteId::new(n)
    }

    /// The middle of a note's block.
    fn center(axes: &RollAxes, note: &MidiNote) -> Point {
        Point::new(
            axes.tick_to_x(note.start.0 + note.length.0 / 2),
            axes.pitch_to_y(note.pitch) + ROW_HEIGHT / 2.0,
        )
    }

    #[test]
    fn one_selected_note_takes_only_its_own_column_of_the_velocity_lane() {
        let mut clip = MidiClip {
            grown_from: None,
            length: Tick(4 * PPQN),
            parts: Default::default(),
        };
        // Two notes stacked at the start, one a beat later.
        for (id, start, pitch) in [(1, 0, 60), (2, 0, 64), (3, PPQN, 67)] {
            let note = MidiNote {
                start: Tick(start),
                length: Tick(PPQN),
                pitch,
                velocity: 100,
                channel: 0,
            };
            clip.edit_part(PartNumber::FIRST, |part| {
                part.notes.insert(NoteId::new(id), note);
            });
        }
        let axes = RollAxes {
            viewport: Viewport {
                scroll_x_ticks: 0.0,
                px_per_tick: 0.1,
                scroll_y_px: 0.0,
            },
            size: Size::new(800.0, 360.0),
            origin: 0,
            row_height: ROW_HEIGHT,
        };
        let selection = BTreeSet::from([NoteId::new(2)]);

        let swept = velocity_targets(&clip, &axes, KEYS_WIDTH, KEYS_WIDTH + 100.0, &selection);

        assert_eq!(swept, [NoteId::new(2), NoteId::new(3)]);
    }

    #[test]
    fn each_axis_round_trips_even_with_a_negative_origin() {
        for origin in [0, 960, -480] {
            let axes = axes(origin);
            for tick in [480, 1_200, 9_600] {
                assert_eq!(axes.x_to_tick(axes.tick_to_x(tick)), tick, "{origin}");
            }
            for pitch in [0, 60, 127] {
                assert_eq!(axes.y_to_pitch(axes.pitch_to_y(pitch) + 1.0), pitch);
            }
            for velocity in [1, 64, 127] {
                assert_eq!(axes.y_to_velocity(axes.velocity_to_y(velocity)), velocity);
            }
        }
    }

    #[test]
    fn positions_off_the_ends_are_clamped() {
        let axes = axes(-1_000);
        assert_eq!(axes.x_to_tick(-500.0), 1_000, "project tick 0");
        assert_eq!(axes.y_to_pitch(-10_000.0), 127);
        assert_eq!(axes.y_to_pitch(100_000.0), 0);
        assert_eq!(axes.y_to_velocity(0.0), 127);
        assert_eq!(axes.y_to_velocity(10_000.0), 1);
        let far = RollAxes {
            viewport: Viewport {
                scroll_x_ticks: MAX_TICK as f64 * 2.0,
                ..axes.viewport
            },
            ..axes
        };
        assert_eq!(far.x_to_tick(500.0), MAX_TICK);
    }

    #[test]
    fn zones_split_the_canvas() {
        let axes = axes(0);
        assert_eq!(axes.zone_at(Point::new(200.0, 10.0)), Zone::Ruler);
        assert_eq!(axes.zone_at(Point::new(40.0, 100.0)), Zone::Keys);
        assert_eq!(axes.zone_at(Point::new(200.0, 100.0)), Zone::Grid);
        assert_eq!(axes.zone_at(Point::new(200.0, 290.0)), Zone::Velocity);
    }

    #[test]
    fn a_hit_finds_the_last_drawn_note_and_its_edges() {
        let axes = axes(0);
        let clip = clip(&[note(0, 960, 60), note(480, 960, 60)]);
        let y = axes.pitch_to_y(60) + 2.0;
        let hit = |x| note_hit(&clip, &axes, Point::new(x, y));
        assert_eq!(hit(axes.tick_to_x(600)).unwrap().note, id(2));
        assert_eq!(hit(axes.tick_to_x(600)).unwrap().edge, None);
        assert_eq!(hit(axes.tick_to_x(1)).unwrap().edge, Some(Edge::Start));
        assert_eq!(hit(axes.tick_to_x(1_430)).unwrap().edge, Some(Edge::End));
        assert_eq!(hit(axes.tick_to_x(2_000)), None);
        assert_eq!(note_hit(&clip, &axes, Point::new(100.0, y - 20.0)), None);
    }

    #[test]
    fn a_narrow_note_keeps_a_middle_to_grab() {
        let axes = axes(0);
        // 6 px wide, so each edge takes 2 px.
        let clip = clip(&[note(0, 60, 60)]);
        let y = axes.pitch_to_y(60) + 2.0;
        let x = axes.tick_to_x(30);
        assert_eq!(note_hit(&clip, &axes, Point::new(x, y)).unwrap().edge, None);
    }

    #[test]
    fn a_fast_erase_stroke_crosses_every_note_in_its_way() {
        let axes = axes(0);
        let notes = [note(0, 240, 64), note(960, 240, 62), note(1_920, 240, 60)];
        let clip = clip(&notes);
        let from = center(&axes, &notes[0]);
        let to = center(&axes, &notes[2]);
        assert_eq!(notes_on_path(&clip, &axes, from, to), [id(1), id(2), id(3)]);
        assert_eq!(notes_on_path(&clip, &axes, from, from), [id(1)]);
    }

    #[test]
    fn a_box_selects_what_it_overlaps_from_any_corner() {
        let axes = axes(0);
        let notes = [note(0, 240, 64), note(960, 240, 62), note(1_920, 240, 60)];
        let clip = clip(&notes);
        let a = center(&axes, &notes[0]);
        let b = center(&axes, &notes[1]);
        let both = [id(1), id(2)].into_iter().collect();
        assert_eq!(notes_in_box(&clip, &axes, a, b), both);
        assert_eq!(notes_in_box(&clip, &axes, b, a), both);
    }

    #[test]
    fn a_velocity_sweep_changes_the_notes_it_passes_or_only_the_selected_ones() {
        let axes = axes(0);
        let clip = clip(&[note(0, 240, 60), note(960, 240, 62), note(1_920, 240, 64)]);
        let (from, to) = (axes.tick_to_x(960), axes.tick_to_x(0));
        let none = BTreeSet::new();
        assert_eq!(
            velocity_targets(&clip, &axes, from, to, &none),
            [id(1), id(2)]
        );
        let only = [id(2), id(3)].into_iter().collect();
        assert_eq!(velocity_targets(&clip, &axes, from, to, &only), [id(2)]);
    }

    #[test]
    fn a_moved_chord_keeps_its_shape_against_the_edges() {
        let originals = [(id(1), note(480, 480, 1)), (id(2), note(960, 480, 126))];
        let moved = moved_notes(&originals, id(2), 0, 0);
        assert_eq!(moved[0].1, note(0, 480, 0));
        assert_eq!(moved[1].1, note(480, 480, 125));
        let up = moved_notes(&originals, id(1), MAX_TICK, 127);
        assert_eq!(up[1].1.pitch, 127);
        assert_eq!(up[1].1.start.0 + up[1].1.length.0, MAX_TICK);
        assert_eq!(up[1].1.start.0 - up[0].1.start.0, 480);
    }

    #[test]
    fn resizing_moves_one_edge_of_every_note_and_never_below_the_step() {
        let originals = [(id(1), note(480, 480, 60)), (id(2), note(480, 120, 64))];
        let longer = resized_notes(&originals, id(1), Edge::End, 1_440, 240);
        assert_eq!(longer[0].1, note(480, 960, 60));
        assert_eq!(longer[1].1, note(480, 600, 64));
        // The short note is already under the step, so the group may not shrink it.
        let shorter = resized_notes(&originals, id(1), Edge::End, 0, 240);
        assert_eq!(shorter[0].1, note(480, 480, 60));
        assert_eq!(shorter[1].1, note(480, 120, 64));
        let lone = [originals[0]];
        let trimmed = resized_notes(&lone, id(1), Edge::Start, 10_000, 240);
        assert_eq!(trimmed[0].1, note(720, 240, 60));
        let grown = resized_notes(&originals, id(1), Edge::Start, 0, 240);
        assert_eq!(grown[0].1, note(0, 960, 60));
        assert_eq!(grown[1].1, note(0, 600, 64));
    }

    #[test]
    fn a_note_past_the_end_grows_to_its_bar_line() {
        let map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        let bar = 4 * PPQN;
        assert_eq!(grown_end(&map, 0, bar, bar + 1, bar), Some(2 * bar));
        assert_eq!(grown_end(&map, 0, bar, 2 * bar, bar), Some(2 * bar));
        assert_eq!(grown_end(&map, 0, bar, bar, bar), None);
        // A note that was already past the end does not grow it unless it reaches further.
        assert_eq!(grown_end(&map, 0, 2 * bar, 2 * bar, bar), None);
        // The bar line is in project time.
        assert_eq!(grown_end(&map, 960, 0, bar, bar - 960), Some(2 * bar - 960));
    }

    #[test]
    fn a_drag_snaps_in_project_time_across_signature_changes() {
        let mut map = TimeSignatureMap::constant(TimeSignature::new(7, 8).unwrap());
        // A 7/8 bar is 3360 ticks; 4/4 starts at the second bar.
        map.set(Tick(3_360), TimeSignature::new(4, 4).unwrap());
        assert_eq!(snap_clip_tick(&map, 0, 3_300, Snap::Sixteenth), 3_360);
        assert_eq!(snap_clip_tick(&map, 0, 500, Snap::Eighth), 480);
        assert_eq!(snap_clip_tick(&map, 100, 850, Snap::Beat), 860);
        assert_eq!(snap_clip_tick(&map, -100, 0, Snap::Sixteenth), 100);
        assert_eq!(cell_start(&map, 0, 700, Snap::Eighth), 480);
        assert_eq!(cell_start(&map, 100, 300, Snap::Sixteenth), 140);
        assert_eq!(snap_clip_tick(&map, 0, -500, Snap::Off), 0);
    }

    #[test]
    fn keys_are_named_with_middle_c_as_c4() {
        assert_eq!(key_name(60), "C4");
        assert_eq!(key_name(69), "A4");
        assert_eq!(key_name(0), "C-1");
        assert!(is_black_key(61));
        assert!(!is_black_key(64));
    }
}
