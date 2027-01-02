//! The rows of the Arrange view, top to bottom, and where each lane's clips go in them. Plain
//! data built from the project, so it is tested without a window. A `y` here is measured from
//! the top of the first row, before scrolling; `screen_y` and `content_y` convert.

use std::collections::{HashMap, HashSet};

use daw_model::{GroupId, LayoutItem, Placement, ProjectState, SubTrackId, TrackId};

use crate::layout::{GROUP_ROW_HEIGHT, RULER_HEIGHT, SUB_TRACK_ROW_HEIGHT, TRACK_ROW_HEIGHT};
use crate::timeline_math::Viewport;

/// Where a folded track's strips are, inside its row, and the gap between them.
const STRIPS_TOP: f32 = 3.0;
const STRIPS_HEIGHT: f32 = 42.0;
/// The same in a folded group's lower row.
const GROUP_STRIPS_HEIGHT: f32 = 30.0;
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
    /// A group's header, and when it is folded the clips of all its tracks.
    Group(GroupId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    /// Where a clip dropped here goes. `None` for a row that holds no clips.
    pub lane: Option<Lane>,
    /// The group a track or sub-track row is in.
    pub group: Option<GroupId>,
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
    pub fn new(
        state: &ProjectState,
        folded_tracks: &HashSet<TrackId>,
        folded_groups: &HashSet<GroupId>,
    ) -> Self {
        Self::grown(state, folded_tracks, folded_groups, &HashMap::new())
    }

    /// [`ArrangeRows::new`] with sub-track rows grown towards a track's height: by how much of
    /// the way, from 0 to 1, for each in `grown`.
    #[must_use]
    pub fn grown(
        state: &ProjectState,
        folded_tracks: &HashSet<TrackId>,
        folded_groups: &HashSet<GroupId>,
        grown: &HashMap<SubTrackId, f32>,
    ) -> Self {
        let mut list = Self::default();
        for item in &state.layout {
            match *item {
                LayoutItem::Track(track) => {
                    list.push_track(state, folded_tracks, grown, track, None);
                }
                LayoutItem::Group(id) => {
                    let Some(group) = state.groups.get(&id) else {
                        continue;
                    };
                    let kind = RowKind::Group(id);
                    if folded_groups.contains(&id) {
                        let lanes: Vec<Lane> = group
                            .tracks
                            .iter()
                            .flat_map(|&track| lanes_of(state, track))
                            .collect();
                        let row = (kind, None, GROUP_ROW_HEIGHT);
                        list.push_folded(row, None, GROUP_STRIPS_HEIGHT, &lanes);
                        continue;
                    }
                    list.push(kind, None, None, GROUP_ROW_HEIGHT);
                    for &track in &group.tracks {
                        list.push_track(state, folded_tracks, grown, track, Some(id));
                    }
                }
            }
        }
        list
    }

    /// A track's row and those of its sub-tracks, or one row with strips when it is folded.
    fn push_track(
        &mut self,
        state: &ProjectState,
        folded: &HashSet<TrackId>,
        grown: &HashMap<SubTrackId, f32>,
        track: TrackId,
        group: Option<GroupId>,
    ) {
        let lanes: Vec<Lane> = lanes_of(state, track).collect();
        if folded.contains(&track) && lanes.len() > 1 {
            let row = (
                RowKind::Track(track),
                lanes.first().copied(),
                TRACK_ROW_HEIGHT,
            );
            self.push_folded(row, group, STRIPS_HEIGHT, &lanes);
            return;
        }
        for lane in lanes {
            match lane.sub_track {
                None => self.push(RowKind::Track(track), Some(lane), group, TRACK_ROW_HEIGHT),
                Some(sub_track) => {
                    let kind = RowKind::SubTrack(sub_track);
                    let open = grown.get(&sub_track).copied().unwrap_or(0.0);
                    let height =
                        SUB_TRACK_ROW_HEIGHT + (TRACK_ROW_HEIGHT - SUB_TRACK_ROW_HEIGHT) * open;
                    self.push(kind, Some(lane), group, height);
                }
            }
        }
    }

    fn push(&mut self, kind: RowKind, lane: Option<Lane>, group: Option<GroupId>, height: f32) {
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
            group,
            top,
            height,
        });
    }

    /// One row whose `lanes` share `strips_height` of it as thin strips.
    fn push_folded(
        &mut self,
        (kind, lane, row_height): (RowKind, Option<Lane>, f32),
        group: Option<GroupId>,
        strips_height: f32,
        lanes: &[Lane],
    ) {
        let top = self.height();
        let row = self.rows.len();
        let count = lanes.len().max(1) as f32;
        let height = ((strips_height - STRIP_GAP * (count - 1.0)) / count).max(MIN_STRIP_HEIGHT);
        // With very many strips the gaps shrink, and then the strips overlap.
        let step = (strips_height - height) / (count - 1.0).max(1.0);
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
            kind,
            lane,
            group,
            top,
            height: row_height,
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
            .take_while(|row| row.lane.is_some_and(|lane| lane.track == track))
            .last()?
            .bottom();
        Some((self.rows[first].top, bottom))
    }

    /// The top and bottom of a group's header and of the rows of its tracks.
    #[must_use]
    pub fn group_block(&self, group: GroupId) -> Option<(f32, f32)> {
        let first = self
            .rows
            .iter()
            .position(|row| row.kind == RowKind::Group(group))?;
        let inside = self.rows[first + 1..]
            .iter()
            .take_while(|row| row.group == Some(group));
        let bottom = inside.last().unwrap_or(&self.rows[first]).bottom();
        Some((self.rows[first].top, bottom))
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

/// A track's main row and then each of its sub-tracks.
fn lanes_of(state: &ProjectState, track: TrackId) -> impl Iterator<Item = Lane> + '_ {
    state.tracks.get(&track).into_iter().flat_map(move |found| {
        let subs = found.sub_tracks.iter().map(move |&sub_track| Lane {
            track,
            sub_track: Some(sub_track),
        });
        std::iter::once(Lane::main(track)).chain(subs)
    })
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
            let track = Track::new(name.to_owned(), OutputTarget::Parent);
            state.tracks.insert(id, track);
            state.layout.push(daw_model::LayoutItem::Track(id));
            id
        });
        let subs = ["one", "two"].map(|name| {
            let id = SubTrackId::new(state.allocate_id());
            let sub = SubTrack {
                name: name.to_owned(),
                mute: false,
                solo: false,
                gain_db: 0.0,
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
        let rows = ArrangeRows::new(&state, &HashSet::new(), &HashSet::new());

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
    fn a_grown_sub_track_pushes_the_rows_under_it_down() {
        let (state, [_, b, _], [one, two]) = project();
        let grown = HashMap::from([(one, 1.0), (two, 0.5)]);
        let rows = ArrangeRows::grown(&state, &HashSet::new(), &HashSet::new(), &grown);

        assert_eq!(
            tops(&rows),
            [
                (0.0, 52.0),
                (52.0, 52.0),
                (104.0, 52.0),
                (156.0, 40.0),
                (196.0, 52.0)
            ]
        );
        assert_eq!(rows.lane_at(150.0), Some(lane(b, one)));
    }

    #[test]
    fn a_folded_track_shows_its_lanes_as_strips_in_order() {
        let (state, [_, b, _], [one, two]) = project();
        let rows = ArrangeRows::new(&state, &HashSet::from([b]), &HashSet::new());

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
            Some(Lane::main(state.tracks_in_order()[0]))
        );
    }

    #[test]
    fn very_many_strips_are_still_drawn() {
        let (mut state, [_, b, _], _) = project();
        for _ in 0..30 {
            let id = SubTrackId::new(state.allocate_id());
            state.tracks.get_mut(&b).unwrap().sub_tracks.push(id);
        }
        let rows = ArrangeRows::new(&state, &HashSet::from([b]), &HashSet::new());
        let last = *state.tracks[&b].sub_tracks.last().unwrap();
        let slot = rows.slot(lane(b, last)).unwrap();

        assert_eq!(slot.height, 1.5);
        assert!((slot.top + slot.height - 97.0).abs() < 1e-3);
    }

    #[test]
    fn a_row_without_a_lane_takes_no_clip() {
        let (state, [a, ..], _) = project();
        let mut rows = ArrangeRows::new(&state, &HashSet::new(), &HashSet::new());
        rows.push(RowKind::Track(a), None, None, 28.0);

        assert_eq!(rows.lane_at(220.0), None);
        assert_eq!(rows.drop_lane(220.0, None), None);
        assert_eq!(rows.row_at(220.0), Some(5));
    }

    /// A, then a group of B (with its sub-tracks) and C.
    fn grouped() -> (ProjectState, [TrackId; 3], GroupId) {
        let (mut state, tracks, _) = project();
        let group = GroupId::new(state.allocate_id());
        let mut found = daw_model::Group::new("Kit".to_owned());
        found.tracks = vec![tracks[1], tracks[2]];
        state.groups.insert(group, found);
        state.layout = [LayoutItem::Track(tracks[0]), LayoutItem::Group(group)]
            .into_iter()
            .collect();
        (state, tracks, group)
    }

    #[test]
    fn a_group_has_a_header_row_above_its_tracks() {
        let (state, [a, b, c], group) = grouped();
        let rows = ArrangeRows::new(&state, &HashSet::new(), &HashSet::new());

        assert_eq!(
            tops(&rows),
            [
                (0.0, 52.0),
                (52.0, 40.0),
                (92.0, 52.0),
                (144.0, 28.0),
                (172.0, 28.0),
                (200.0, 52.0)
            ]
        );
        // A following group header is not part of the track above it.
        assert_eq!(rows.track_block(a), Some((0.0, 52.0)));
        assert_eq!(rows.track_block(b), Some((92.0, 200.0)));
        assert_eq!(rows.group_block(group), Some((52.0, 252.0)));
        assert_eq!(rows.lane_at(60.0), None);
        let inside = |row: &Row| row.group == Some(group);
        assert!(rows.rows()[2..].iter().all(inside));
        assert_eq!(rows.slot(Lane::main(c)).map(|slot| slot.strip), Some(false));
    }

    #[test]
    fn a_folded_group_is_one_row_with_a_strip_for_every_lane() {
        let (state, [_, b, c], group) = grouped();
        let folded = HashSet::from([group]);
        let rows = ArrangeRows::new(&state, &HashSet::new(), &folded);

        assert_eq!(tops(&rows), [(0.0, 52.0), (52.0, 40.0)]);
        // Three strips for B and its sub-tracks and one for C, in 30 px.
        let first = rows.slot(Lane::main(b)).unwrap();
        let last = rows.slot(Lane::main(c)).unwrap();
        assert_eq!((first.row, first.top, first.height), (1, 55.0, 6.0));
        assert_eq!((last.top, last.height), (79.0, 6.0));
        assert_eq!(rows.lane_at(56.0), Some(Lane::main(b)));
        assert_eq!(
            rows.drop_lane(56.0, Some(Lane::main(c))),
            Some(Lane::main(c))
        );
        assert_eq!(
            rows.drop_lane(56.0, Some(Lane::main(state.tracks_in_order()[0]))),
            None
        );
    }

    #[test]
    fn an_empty_group_is_its_header_alone() {
        let (mut state, _, group) = grouped();
        state.groups.get_mut(&group).unwrap().tracks.clear();
        let rows = ArrangeRows::new(&state, &HashSet::new(), &HashSet::from([group]));

        assert_eq!(tops(&rows), [(0.0, 52.0), (52.0, 40.0)]);
        assert_eq!(rows.group_block(group), Some((52.0, 92.0)));
    }
}
