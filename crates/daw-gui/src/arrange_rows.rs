//! The rows of the Arrange view, top to bottom, and where each lane's clips go in them. Plain
//! data built from the project, so it is tested without a window. A `y` here is measured from
//! the top of the first row, before scrolling; `screen_y` and `content_y` convert.

use std::collections::{HashMap, HashSet};

use daw_model::{Placement, ProjectState, SubTrackId, TrackId};

use crate::layout::{RULER_HEIGHT, SUB_TRACK_ROW_HEIGHT, TRACK_ROW_HEIGHT};
use crate::timeline_math::Viewport;

/// Where a folded track's strips are, inside its row, and the gap between them.
const STRIPS_TOP: f32 = 3.0;
const STRIPS_HEIGHT: f32 = 42.0;
const STRIP_GAP: f32 = 2.0;
const MIN_STRIP_HEIGHT: f32 = 1.5;

/// Where a clip can be: a track's main row, or one of its sub-tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Lane {
    pub track: TrackId,
    pub sub_track: Option<SubTrackId>,
}

impl Lane {
    #[must_use]
    pub fn main(track: TrackId) -> Self {
        Self {
            track,
            sub_track: None,
        }
    }

    #[must_use]
    pub fn of(placement: &Placement) -> Self {
        Self {
            track: placement.track,
            sub_track: placement.sub_track,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Track(TrackId),
    SubTrack(SubTrackId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    /// Where a clip dropped here goes. `None` for a row that holds no clips.
    pub lane: Option<Lane>,
    pub top: f32,
    pub height: f32,
}

impl Row {
    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Where a lane's clips are drawn and hit: a whole row, or a strip of a folded one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    /// The index of the row it is in.
    pub row: usize,
    pub top: f32,
    pub height: f32,
    pub strip: bool,
}

#[derive(Debug, Default)]
pub struct ArrangeRows {
    rows: Vec<Row>,
    slots: HashMap<Lane, Slot>,
}

impl ArrangeRows {
    #[must_use]
    pub fn new(state: &ProjectState, folded: &HashSet<TrackId>) -> Self {
        let mut list = Self::default();
        for &track in &state.track_order {
            let Some(found) = state.tracks.get(&track) else {
                continue;
            };
            let main = Lane::main(track);
            let subs = found.sub_tracks.iter().map(|&sub_track| Lane {
                track,
                sub_track: Some(sub_track),
            });
            if folded.contains(&track) && !found.sub_tracks.is_empty() {
                let lanes: Vec<Lane> = std::iter::once(main).chain(subs).collect();
                list.push_folded(track, &lanes);
                continue;
            }
            list.push(RowKind::Track(track), Some(main), TRACK_ROW_HEIGHT);
            for lane in subs {
                if let Some(sub_track) = lane.sub_track {
                    let kind = RowKind::SubTrack(sub_track);
                    list.push(kind, Some(lane), SUB_TRACK_ROW_HEIGHT);
                }
            }
        }
        list
    }

    fn push(&mut self, kind: RowKind, lane: Option<Lane>, height: f32) {
        let top = self.height();
        if let Some(lane) = lane {
            let slot = Slot {
                row: self.rows.len(),
                top,
                height,
                strip: false,
            };
            self.slots.insert(lane, slot);
        }
        self.rows.push(Row {
            kind,
            lane,
            top,
            height,
        });
    }

    /// One row of a track's height, its lanes sharing it as thin strips.
    fn push_folded(&mut self, track: TrackId, lanes: &[Lane]) {
        let top = self.height();
        let row = self.rows.len();
        let count = lanes.len() as f32;
        let height = ((STRIPS_HEIGHT - STRIP_GAP * (count - 1.0)) / count).max(MIN_STRIP_HEIGHT);
        // With very many strips the gaps shrink, and then the strips overlap.
        let step = (STRIPS_HEIGHT - height) / (count - 1.0).max(1.0);
        for (index, &lane) in lanes.iter().enumerate() {
            let slot = Slot {
                row,
                top: top + STRIPS_TOP + index as f32 * step,
                height,
                strip: true,
            };
            self.slots.insert(lane, slot);
        }
        self.rows.push(Row {
            kind: RowKind::Track(track),
            lane: Some(Lane::main(track)),
            top,
            height: TRACK_ROW_HEIGHT,
        });
    }

    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The height of all the rows.
    #[must_use]
    pub fn height(&self) -> f32 {
        self.rows.last().map_or(0.0, Row::bottom)
    }

    /// The row at `y`, or `None` above the first or below the last.
    #[must_use]
    pub fn row_at(&self, y: f32) -> Option<usize> {
        let index = self.nearest_row(y)?;
        let row = &self.rows[index];
        (row.top <= y && y < row.bottom()).then_some(index)
    }

    /// Like [`ArrangeRows::row_at`], but a `y` outside the rows gets the nearest end.
    #[must_use]
    pub fn nearest_row(&self, y: f32) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        let index = self.rows.partition_point(|row| row.bottom() <= y);
        Some(index.min(last))
    }

    #[must_use]
    pub fn slot(&self, lane: Lane) -> Option<Slot> {
        self.slots.get(&lane).copied()
    }

    /// The lane under `y`: the strip there on a folded row, otherwise the row's own.
    #[must_use]
    pub fn lane_at(&self, y: f32) -> Option<Lane> {
        let index = self.row_at(y)?;
        let strip = self.slots.iter().find(|(_, slot)| {
            slot.strip && slot.row == index && slot.top <= y && y < slot.top + slot.height
        });
        strip.map_or(self.rows[index].lane, |(lane, _)| Some(*lane))
    }

    /// Where a clip that was in `from` goes when dropped at `y`: back to `from` over the
    /// folded row that holds it, and otherwise the row's own lane.
    #[must_use]
    pub fn drop_lane(&self, y: f32, from: Option<Lane>) -> Option<Lane> {
        let index = self.nearest_row(y)?;
        from.filter(|lane| self.slot(*lane).is_some_and(|slot| slot.row == index))
            .or(self.rows[index].lane)
    }

    /// The top and bottom of a track's row and its sub-track rows.
    #[must_use]
    pub fn track_block(&self, track: TrackId) -> Option<(f32, f32)> {
        let first = self
            .rows
            .iter()
            .position(|row| row.kind == RowKind::Track(track))?;
        let bottom = self.rows[first..]
            .iter()
            .take_while(|row| row.lane.is_none_or(|lane| lane.track == track))
            .last()?
            .bottom();
        Some((self.rows[first].top, bottom))
    }

    /// Where a track dragged with the pointer at `y` goes in `order`. Each neighbour is passed
    /// by the smaller of its height and the dragged one, so that a still pointer never swaps
    /// two tracks back and forth.
    #[must_use]
    pub fn reorder_target(&self, order: &[TrackId], dragged: TrackId, y: f32) -> Option<usize> {
        let current = order.iter().position(|id| *id == dragged)?;
        let height = |(top, bottom): (f32, f32)| bottom - top;
        let held = height(self.track_block(dragged)?);
        let mut target = current;
        while let Some(&next) = order.get(target + 1) {
            let block = self.track_block(next)?;
            if y < block.1 - held.min(height(block)) {
                break;
            }
            target += 1;
        }
        if target != current {
            return Some(target);
        }
        while target > 0 {
            let block = self.track_block(order[target - 1])?;
            if y >= block.0 + held.min(height(block)) {
                break;
            }
            target -= 1;
        }
        Some(target)
    }

    /// Where `y` of this list is on the canvas, below the ruler and scrolled.
    #[must_use]
    pub fn screen_y(view: &Viewport, y: f32) -> f32 {
        RULER_HEIGHT + y - view.scroll_y_px
    }

    /// The opposite of [`ArrangeRows::screen_y`].
    #[must_use]
    pub fn content_y(view: &Viewport, y: f32) -> f32 {
        y - RULER_HEIGHT + view.scroll_y_px
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{OutputTarget, SubTrack, Track};

    use super::*;

    /// Three tracks; the middle one has two sub-tracks.
    fn project() -> (ProjectState, [TrackId; 3], [SubTrackId; 2]) {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let tracks = ["A", "B", "C"].map(|name| {
            let id = TrackId::new(state.allocate_id());
            let track = Track::new(name.to_owned(), OutputTarget::Master);
            state.tracks.insert(id, track);
            state.track_order.push(id);
            id
        });
        let subs = ["one", "two"].map(|name| {
            let id = SubTrackId::new(state.allocate_id());
            let sub = SubTrack {
                name: name.to_owned(),
                mute: false,
                solo: false,
            };
            state.sub_tracks.insert(id, sub);
            state
                .tracks
                .get_mut(&tracks[1])
                .unwrap()
                .sub_tracks
                .push(id);
            id
        });
        (state, tracks, subs)
    }

    fn tops(rows: &ArrangeRows) -> Vec<(f32, f32)> {
        rows.rows()
            .iter()
            .map(|row| (row.top, row.height))
            .collect()
    }

    fn lane(track: TrackId, sub_track: SubTrackId) -> Lane {
        Lane {
            track,
            sub_track: Some(sub_track),
        }
    }

    #[test]
    fn sub_tracks_get_rows_of_their_own_under_their_track() {
        let (state, [a, b, _], [one, _]) = project();
        let rows = ArrangeRows::new(&state, &HashSet::new());

        assert_eq!(
            tops(&rows),
            [
                (0.0, 52.0),
                (52.0, 52.0),
                (104.0, 28.0),
                (132.0, 28.0),
                (160.0, 52.0)
            ]
        );
        assert_eq!(rows.track_block(a), Some((0.0, 52.0)));
        assert_eq!(rows.track_block(b), Some((52.0, 160.0)));
        assert_eq!(rows.lane_at(103.9), Some(Lane::main(b)));
        assert_eq!(rows.lane_at(104.0), Some(lane(b, one)));
        assert_eq!(rows.row_at(-0.1), None);
        assert_eq!(rows.row_at(212.0), None);
        assert_eq!(rows.nearest_row(-10.0), Some(0));
        assert_eq!(rows.nearest_row(900.0), Some(4));
    }

    #[test]
    fn a_folded_track_shows_its_lanes_as_strips_in_order() {
        let (state, [_, b, _], [one, two]) = project();
        let rows = ArrangeRows::new(&state, &HashSet::from([b]));

        assert_eq!(tops(&rows), [(0.0, 52.0), (52.0, 52.0), (104.0, 52.0)]);
        let slots = [Lane::main(b), lane(b, one), lane(b, two)].map(|l| rows.slot(l).unwrap());
        let third = 38.0 / 3.0;
        for (index, slot) in slots.iter().enumerate() {
            assert!(slot.strip && slot.row == 1);
            assert!((slot.height - third).abs() < 1e-4);
            assert!((slot.top - (55.0 + index as f32 * (third + 2.0))).abs() < 1e-4);
        }
        assert!((slots[2].top + slots[2].height - 97.0).abs() < 1e-4);
        assert_eq!(rows.lane_at(slots[1].top + 1.0), Some(lane(b, one)));
        // Between the strips and above them, the row's own lane.
        assert_eq!(rows.lane_at(53.0), Some(Lane::main(b)));
        // A clip comes back to the strip it was in; one from elsewhere goes to the main row.
        assert_eq!(rows.drop_lane(60.0, Some(lane(b, two))), Some(lane(b, two)));
        assert_eq!(
            rows.drop_lane(10.0, Some(lane(b, two))),
            Some(Lane::main(state.track_order[0]))
        );
    }

    #[test]
    fn very_many_strips_are_still_drawn() {
        let (mut state, [_, b, _], _) = project();
        for _ in 0..30 {
            let id = SubTrackId::new(state.allocate_id());
            state.tracks.get_mut(&b).unwrap().sub_tracks.push(id);
        }
        let rows = ArrangeRows::new(&state, &HashSet::from([b]));
        let last = *state.tracks[&b].sub_tracks.last().unwrap();
        let slot = rows.slot(lane(b, last)).unwrap();

        assert_eq!(slot.height, 1.5);
        assert!((slot.top + slot.height - 97.0).abs() < 1e-3);
    }

    #[test]
    fn a_row_without_a_lane_takes_no_clip() {
        let (state, [a, ..], _) = project();
        let mut rows = ArrangeRows::new(&state, &HashSet::new());
        rows.push(RowKind::Track(a), None, 28.0);

        assert_eq!(rows.lane_at(220.0), None);
        assert_eq!(rows.drop_lane(220.0, None), None);
        assert_eq!(rows.row_at(220.0), Some(5));
    }

    #[test]
    fn a_dragged_track_passes_its_neighbours_without_swapping_back() {
        let (mut state, [a, b, c], _) = project();
        let folded = HashSet::new();
        // Every pointer position, dragging the short A down and the tall B up and down: after
        // one move, the same pointer must not move it again.
        for dragged in [a, b, c] {
            for y in 0..220 {
                let mut order = state.track_order.clone();
                let rows = ArrangeRows::new(&state, &folded);
                let target = rows.reorder_target(&order, dragged, y as f32).unwrap();
                let from = order.iter().position(|id| *id == dragged).unwrap();
                order.remove(from);
                order.insert(target, dragged);
                let before = std::mem::replace(&mut state.track_order, order.clone());
                let rows = ArrangeRows::new(&state, &folded);
                let again = rows.reorder_target(&order, dragged, y as f32);
                assert_eq!(again, Some(target), "{dragged:?} at {y}");
                state.track_order = before;
            }
        }
        let rows = ArrangeRows::new(&state, &folded);
        // A is 52 tall and B's block 108: A passes it once below 160 - 52.
        assert_eq!(rows.reorder_target(&state.track_order, a, 107.0), Some(0));
        assert_eq!(rows.reorder_target(&state.track_order, a, 108.0), Some(1));
    }
}
