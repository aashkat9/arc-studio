//! What the pointer is on and where a drag puts things, on the arrangement canvas. Plain
//! functions of the project and the viewport, so they are tested without a window.

use std::collections::BTreeSet;

use daw_model::{PlacementId, ProjectState, Tick, TickRange, TimeSignatureMap, TrackId, TrackKind};
use iced::Point;

use crate::layout::{LOOP_STRIP_HEIGHT, RULER_HEIGHT, TRACK_ROW_HEIGHT};
use crate::timeline_math::{Snap, Viewport, snap_tick};

/// How close to a placement's left or right side a press grabs that edge.
pub(crate) const EDGE_GRAB_PX: f32 = 8.0;
/// How far outside a placement's side a press still grabs that edge.
const EDGE_HALO_PX: f32 = 5.0;
pub const PLAYHEAD_HANDLE: f32 = 11.0;
/// Extra reach around the playhead's handle in which a press still grabs it.
const HANDLE_GRAB_SLACK_PX: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// A placement under the pointer, and which of its edges the pointer is on, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub id: PlacementId,
    pub start: Tick,
    pub edge: Option<Edge>,
}

/// The track whose row is under `y`, or `None` below the last track.
#[must_use]
pub fn track_under(state: &ProjectState, view: &Viewport, y: f32) -> Option<TrackId> {
    let row = view.row_at(y - RULER_HEIGHT, TRACK_ROW_HEIGHT)?;
    state.track_order.get(row).copied()
}

/// The row under `y`, kept inside the existing rows.
#[must_use]
pub fn row_for_y(state: &ProjectState, view: &Viewport, y: f32) -> Option<usize> {
    let last = state.track_order.len().checked_sub(1)?;
    let row = view.row_at(y - RULER_HEIGHT, TRACK_ROW_HEIGHT).unwrap_or(0);
    Some(row.min(last))
}

/// Like [`track_under`], but a pointer outside the rows gets the nearest end.
#[must_use]
pub fn track_at_row(state: &ProjectState, view: &Viewport, y: f32) -> Option<TrackId> {
    let row = row_for_y(state, view, y)?;
    state.track_order.get(row).copied()
}

/// Why audio is refused on an instrument track.
pub const AUDIO_ON_INSTRUMENT: &str = "Audio clips can't go on an instrument track";

/// Why `placement` cannot be dragged onto `track`, or `None` when it can.
#[must_use]
pub fn drop_refusal(
    state: &ProjectState,
    placement: PlacementId,
    track: TrackId,
) -> Option<&'static str> {
    let clip = state.clips.get(&state.placements.get(&placement)?.clip)?;
    let kind = state.tracks.get(&track)?.kind;
    if kind.accepts(clip) {
        return None;
    }
    match kind {
        TrackKind::Audio => Some("MIDI clips can't go on an audio track"),
        TrackKind::Instrument => Some(AUDIO_ON_INSTRUMENT),
    }
}

/// The placement under `position`. Of two that overlap, the one drawn last.
#[must_use]
pub fn placement_hit(state: &ProjectState, view: &Viewport, position: Point) -> Option<Hit> {
    let track = track_under(state, view, position.y)?;
    let tick = view.x_to_tick(position.x);
    let (id, placement) = state.placements.iter().rfind(|(_, placement)| {
        placement.track == track && placement.range.start <= tick && tick < placement.range.end
    })?;
    let left = view.tick_to_x(placement.range.start);
    let right = view.tick_to_x(placement.range.end);
    // A narrow placement keeps a middle to grab it by.
    let reach = EDGE_GRAB_PX.min((right - left) / 3.0);
    let edge = if position.x - left <= reach {
        Some(Edge::Start)
    } else if right - position.x <= reach {
        Some(Edge::End)
    } else {
        None
    };
    Some(Hit {
        id: *id,
        start: placement.range.start,
        edge,
    })
}

/// Like [`placement_hit`], but a pointer just outside a placement's side is on that edge. A
/// placement under the pointer wins over a neighbour's halo.
#[must_use]
pub fn edge_or_placement_hit(
    state: &ProjectState,
    view: &Viewport,
    position: Point,
) -> Option<Hit> {
    placement_hit(state, view, position).or_else(|| {
        let probes = [(EDGE_HALO_PX, Edge::Start), (-EDGE_HALO_PX, Edge::End)];
        probes.into_iter().find_map(|(dx, edge)| {
            let probe = Point::new(position.x + dx, position.y);
            placement_hit(state, view, probe).filter(|hit| hit.edge == Some(edge))
        })
    })
}

/// The placements a selection box with corners `a` and `b` touches, on any track.
#[must_use]
pub fn placements_in_box(
    state: &ProjectState,
    view: &Viewport,
    a: Point,
    b: Point,
) -> BTreeSet<PlacementId> {
    let (top, bottom) = (a.y.min(b.y), a.y.max(b.y));
    let (from, to) = (view.x_to_tick(a.x.min(b.x)), view.x_to_tick(a.x.max(b.x)));
    let in_rows = |track: TrackId| {
        let row = state.track_order.iter().position(|id| *id == track);
        row.is_some_and(|row| {
            let row_top = RULER_HEIGHT + row as f32 * TRACK_ROW_HEIGHT - view.scroll_y_px;
            row_top < bottom && top < row_top + TRACK_ROW_HEIGHT
        })
    };
    state
        .placements
        .iter()
        .filter(|(_, placement)| {
            placement.range.start <= to && from < placement.range.end && in_rows(placement.track)
        })
        .map(|(id, _)| *id)
        .collect()
}

/// Where each of `selected` goes when `anchor`, one of them, is dragged to `start` in `row`.
/// They keep their places relative to each other. They stay on their tracks when any of them
/// could not go on the track it would reach.
#[must_use]
pub fn group_moves(
    state: &ProjectState,
    selected: &BTreeSet<PlacementId>,
    anchor: PlacementId,
    start: Tick,
    row: usize,
) -> Vec<(PlacementId, Tick, TrackId)> {
    let row_of = |track: TrackId| state.track_order.iter().position(|id| *id == track);
    let members: Vec<_> = selected
        .iter()
        .filter_map(|id| {
            let placement = state.placements.get(id)?;
            Some((*id, placement, row_of(placement.track)?.cast_signed()))
        })
        .collect();
    let Some((_, held, held_row)) = members.iter().find(|(id, ..)| *id == anchor) else {
        return Vec::new();
    };
    let earliest = members.iter().map(|(_, p, _)| p.range.start.0).min();
    let ticks = (start.0.cast_signed() - held.range.start.0.cast_signed())
        .max(-earliest.unwrap_or(0).cast_signed());
    let highest = members.iter().map(|(.., row)| *row).min().unwrap_or(0);
    let lowest = members.iter().map(|(.., row)| *row).max().unwrap_or(0);
    let last_row = state.track_order.len().cast_signed() - 1;
    let mut rows = (row.cast_signed() - held_row).clamp(-highest, last_row - lowest);
    let track_at = |row: isize| state.track_order[row.cast_unsigned()];
    if members
        .iter()
        .any(|(id, _, row)| drop_refusal(state, *id, track_at(row + rows)).is_some())
    {
        rows = 0;
    }
    members
        .iter()
        .map(|(id, placement, row)| {
            let start = placement.range.start.0.cast_signed() + ticks;
            (*id, Tick(start.cast_unsigned()), track_at(row + rows))
        })
        .collect()
}

/// The placements a cut at `tick` from `y_a` to `y_b` goes through.
#[must_use]
pub fn placements_crossed_by_cut(
    state: &ProjectState,
    view: &Viewport,
    tick: Tick,
    y_a: f32,
    y_b: f32,
) -> Vec<PlacementId> {
    let (Some(first), Some(last)) = (
        row_for_y(state, view, y_a.min(y_b)),
        row_for_y(state, view, y_a.max(y_b)),
    ) else {
        return Vec::new();
    };
    let tracks = &state.track_order[first..=last];
    state
        .placements
        .iter()
        .filter(|(_, placement)| {
            tracks.contains(&placement.track)
                && placement.range.start < tick
                && tick < placement.range.end
        })
        .map(|(id, _)| *id)
        .collect()
}

#[must_use]
pub fn on_playhead_handle(view: &Viewport, playhead: Tick, position: Point) -> bool {
    let x = view.tick_to_x(playhead);
    let reach = PLAYHEAD_HANDLE / 2.0 + HANDLE_GRAB_SLACK_PX;
    (position.x - x).abs() <= reach
        && position.y >= LOOP_STRIP_HEIGHT - HANDLE_GRAB_SLACK_PX
        && position.y <= LOOP_STRIP_HEIGHT + PLAYHEAD_HANDLE + HANDLE_GRAB_SLACK_PX
}

/// How many ticks the pointer at `x` is after `start`, to keep while dragging.
#[must_use]
pub fn grab_offset(view: &Viewport, x: f32, start: Tick) -> i64 {
    view.x_to_tick(x).0.cast_signed() - start.0.cast_signed()
}

/// Where the thing being dragged goes when the pointer is at `x`: the offset it was grabbed
/// at is kept, then it is snapped. Never before tick 0.
#[must_use]
pub fn dragged_tick(
    signatures: &TimeSignatureMap,
    view: &Viewport,
    x: f32,
    grab_offset: i64,
    snap: Snap,
) -> Tick {
    let pointer = view.x_to_tick(x).0.cast_signed();
    let tick = Tick(u64::try_from(pointer - grab_offset).unwrap_or(0));
    snap_tick(signatures, tick, snap)
}

/// `range` with one edge moved to `tick`. An edge stops one tick short of the other, so the
/// placement never empties.
#[must_use]
pub fn resized_range(range: TickRange, edge: Edge, tick: Tick) -> TickRange {
    match edge {
        Edge::Start => TickRange {
            start: tick.min(Tick(range.end.0.saturating_sub(1))),
            end: range.end,
        },
        Edge::End => TickRange {
            start: range.start,
            end: tick.max(Tick(range.start.0 + 1)),
        },
    }
}

/// The loop between two ticks in either order, or `None` when they are the same.
#[must_use]
pub fn loop_range(a: Tick, b: Tick) -> Option<TickRange> {
    (a != b).then(|| TickRange {
        start: a.min(b),
        end: a.max(b),
    })
}

#[cfg(test)]
mod tests {
    use daw_model::{ClipId, OutputTarget, Placement, Track};

    use super::*;

    /// Two tracks, each with one placement from tick 960 to 1920, at 0.1 pixels per tick.
    fn project() -> (ProjectState, Viewport, [PlacementId; 2]) {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let ids = ["A", "B"].map(|name| {
            let track = TrackId::new(state.allocate_id());
            state
                .tracks
                .insert(track, Track::new(name.to_owned(), OutputTarget::Master));
            state.track_order.push(track);
            let id = PlacementId::new(state.allocate_id());
            state.placements.insert(
                id,
                Placement {
                    clip: ClipId::new(1),
                    source_offset_samples: 0,
                    source_offset_ticks: 0,
                    track,
                    range: TickRange {
                        start: Tick(960),
                        end: Tick(1920),
                    },
                },
            );
            id
        });
        let view = Viewport {
            px_per_tick: 0.1,
            ..Viewport::default()
        };
        (state, view, ids)
    }

    fn row(index: usize) -> f32 {
        RULER_HEIGHT + (index as f32 + 0.5) * TRACK_ROW_HEIGHT
    }

    #[test]
    fn a_press_finds_the_body_or_an_edge() {
        let (state, view, [first, _]) = project();
        let edge_at =
            |x| placement_hit(&state, &view, Point::new(x, row(0))).map(|hit| (hit.id, hit.edge));

        assert_eq!(edge_at(144.0), Some((first, None)));
        assert_eq!(edge_at(98.0), Some((first, Some(Edge::Start))));
        assert_eq!(edge_at(190.0), Some((first, Some(Edge::End))));
        assert_eq!(edge_at(50.0), None);
    }

    #[test]
    fn an_edge_is_grabbed_from_just_outside_its_placement() {
        let (state, view, [first, _]) = project();
        let edge_at = |x| {
            edge_or_placement_hit(&state, &view, Point::new(x, row(0)))
                .map(|hit| (hit.id, hit.edge))
        };

        assert_eq!(edge_at(92.0), Some((first, Some(Edge::Start))));
        assert_eq!(edge_at(195.0), Some((first, Some(Edge::End))));
        assert_eq!(edge_at(144.0), Some((first, None)));
        assert_eq!(edge_at(80.0), None);
    }

    #[test]
    fn a_narrow_placement_still_has_a_middle_to_grab() {
        let (state, mut view, _) = project();
        // 9 pixels wide: each edge reaches 3, not 8.
        view.px_per_tick = 0.009_375;
        let middle = view.tick_to_x(Tick(1440));

        let hit = placement_hit(&state, &view, Point::new(middle, row(0))).unwrap();

        assert_eq!(hit.edge, None);
    }

    #[test]
    fn below_the_last_track_nothing_is_under_but_the_last_row_is_nearest() {
        let (state, view, _) = project();

        assert_eq!(track_under(&state, &view, row(5)), None);
        assert_eq!(
            track_at_row(&state, &view, row(5)),
            state.track_order.last().copied()
        );
    }

    #[test]
    fn a_box_takes_what_it_touches_across_tracks_and_moves_it_together() {
        let (state, view, [first, second]) = project();
        let boxed = |a, b| placements_in_box(&state, &view, a, b);

        let both = boxed(Point::new(50.0, row(0)), Point::new(150.0, row(1)));
        assert_eq!(both, BTreeSet::from([first, second]));
        let below = boxed(Point::new(50.0, row(4)), Point::new(500.0, row(5)));
        assert!(below.is_empty());

        // Dragged left past the start, the group stops with its earliest at zero.
        let moves = group_moves(&state, &both, first, Tick(0), 0);
        let starts: Vec<u64> = moves.iter().map(|(_, start, _)| start.0).collect();
        assert_eq!(starts, [0, 0]);
    }

    #[test]
    fn a_cut_splits_only_what_it_crosses() {
        let (state, view, [first, second]) = project();
        let cut = |tick, a, b| placements_crossed_by_cut(&state, &view, Tick(tick), a, b);

        assert_eq!(cut(1_000, row(0), row(0)), [first]);
        assert_eq!(cut(1_000, row(1), row(0)), [first, second]);
        // On an edge there is nothing to split.
        assert!(cut(960, row(0), row(1)).is_empty());
        assert!(cut(1_920, row(0), row(1)).is_empty());
    }

    #[test]
    fn a_resize_never_empties_the_placement() {
        let range = TickRange {
            start: Tick(960),
            end: Tick(1920),
        };

        assert_eq!(
            resized_range(range, Edge::Start, Tick(5_000)).start,
            Tick(1919)
        );
        assert_eq!(resized_range(range, Edge::End, Tick(0)).end, Tick(961));
    }

    #[test]
    fn a_drag_keeps_its_grab_offset_and_stops_at_zero() {
        let (state, view, _) = project();
        let signatures = &state.time_signatures;
        let offset = grab_offset(&view, 144.0, Tick(960));

        assert_eq!(offset, 480);
        assert_eq!(
            dragged_tick(signatures, &view, 240.0, offset, Snap::Off),
            Tick(1920)
        );
        assert_eq!(
            dragged_tick(signatures, &view, 10.0, offset, Snap::Off),
            Tick(0)
        );
    }

    #[test]
    fn the_playhead_handle_reaches_a_little_past_itself() {
        let (_, view, _) = project();
        let at = |x, y| on_playhead_handle(&view, Tick(1_000), Point::new(x, y));

        assert!(at(100.0, LOOP_STRIP_HEIGHT));
        assert!(at(108.0, LOOP_STRIP_HEIGHT));
        assert!(!at(120.0, LOOP_STRIP_HEIGHT));
    }

    #[test]
    fn a_loop_is_ordered_and_never_empty() {
        assert_eq!(loop_range(Tick(5), Tick(5)), None);
        assert_eq!(
            loop_range(Tick(9), Tick(2)),
            Some(TickRange {
                start: Tick(2),
                end: Tick(9)
            })
        );
    }
}
