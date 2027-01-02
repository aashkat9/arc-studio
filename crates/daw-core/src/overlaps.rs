//! Spreading a track's overlapping clips over its sub-tracks: working out the plan, and
//! sending it as edit commands.

use daw_model::{
    EditCommand, Placement, PlacementId, ProjectState, SubTrackId, TickRange, TrackId,
};

use crate::error::{CoreError, EntityKind};
use crate::session::Session;

/// The row a clip moves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpreadRow {
    /// A sub-track the track already has.
    Existing(SubTrackId),
    /// The `n`th of [`OverlapSpread::new_rows`].
    New(usize),
}

/// What [`spread_overlaps`] would do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverlapSpread {
    /// The mute, solo and volume in dB of each row to add.
    pub new_rows: Vec<(bool, bool, f32)>,
    /// Each clip that moves, and where to.
    pub moves: Vec<(PlacementId, SpreadRow)>,
}

/// A sub-track as the spread fills it.
struct Target {
    row: SpreadRow,
    plays: bool,
    taken: Vec<TickRange>,
}

impl Target {
    fn has_room(&self, range: TickRange) -> bool {
        self.taken
            .iter()
            .all(|taken| range.end <= taken.start || taken.end <= range.start)
    }
}

/// How to move the clips of `track` so that no two on one row overlap, the fewest rows added.
/// A clip only goes to a row that plays if its own row plays, and is silent if its own is
/// silent, so the track sounds the same afterwards.
#[must_use]
pub fn spread_overlaps(state: &ProjectState, track: TrackId) -> OverlapSpread {
    let mut spread = OverlapSpread::default();
    let Some(found) = state.tracks.get(&track) else {
        return spread;
    };
    let playing = state.rows_playing(track);
    let by_start = |placements: &mut Vec<(PlacementId, &Placement)>| {
        placements.sort_by_key(|(id, placement)| (placement.range.start, *id));
    };
    let mut targets = Vec::new();
    let mut to_move = Vec::new();
    let rows = std::iter::once(None).chain(found.sub_tracks.iter().copied().map(Some));
    for row in rows {
        let mut placements: Vec<_> = state
            .placements
            .iter()
            .filter(|(_, p)| p.track == track && p.sub_track == row)
            .map(|(id, p)| (*id, p))
            .collect();
        by_start(&mut placements);
        let mut kept: Vec<TickRange> = Vec::new();
        for (id, placement) in placements {
            let overlaps = kept
                .last()
                .is_some_and(|last| placement.range.start < last.end);
            if overlaps {
                to_move.push((id, placement));
            } else {
                kept.push(placement.range);
            }
        }
        if let Some(sub_track) = row {
            targets.push(Target {
                row: SpreadRow::Existing(sub_track),
                plays: playing.contains(&row),
                taken: kept,
            });
        }
    }
    by_start(&mut to_move);
    for (id, placement) in to_move {
        let plays = playing.contains(&placement.sub_track);
        let free = targets
            .iter()
            .position(|target| target.plays == plays && target.has_room(placement.range));
        let index = free.unwrap_or_else(|| {
            let origin = placement.sub_track.and_then(|id| state.sub_tracks.get(&id));
            let mixer = origin.map_or((false, false, 0.0), |sub| (sub.mute, sub.solo, sub.gain_db));
            targets.push(Target {
                row: SpreadRow::New(spread.new_rows.len()),
                plays,
                taken: Vec::new(),
            });
            spread.new_rows.push(mixer);
            targets.len() - 1
        });
        targets[index].taken.push(placement.range);
        spread.moves.push((id, targets[index].row));
    }
    spread
}

/// Sends `spread` as edit commands inside the caller's open transaction. Returns the new rows.
///
/// # Errors
///
/// When a command is refused, or a clip of `spread` is gone. The caller's transaction then
/// holds the commands sent so far.
pub fn apply_overlap_spread(
    session: &mut Session,
    track: TrackId,
    spread: &OverlapSpread,
) -> Result<Vec<SubTrackId>, CoreError> {
    let mut added = Vec::new();
    for &(mute, solo, gain_db) in &spread.new_rows {
        let applied = session.apply(EditCommand::SubTrackAdd { track, name: None })?;
        // `SubTrackAdd` always says what it made.
        let sub_track = SubTrackId::new(applied.created.expect("the new sub-track's ID"));
        added.push(sub_track);
        // An instrument track's rows are always at unity, and take no volume edit.
        let gain_db = (gain_db != 0.0).then_some(gain_db);
        if mute || solo || gain_db.is_some() {
            session.apply(EditCommand::SubTrackSetMixer {
                sub_track,
                gain_db,
                mute: Some(mute),
                solo: Some(solo),
            })?;
        }
    }
    for &(placement, row) in &spread.moves {
        let found = session.state().placements.get(&placement);
        let start = found
            .ok_or_else(|| CoreError::not_found(EntityKind::Placement, placement.get()))?
            .range
            .start;
        let sub_track = match row {
            SpreadRow::Existing(sub_track) => sub_track,
            SpreadRow::New(index) => added[index],
        };
        // Checked and sent to the engine once, when the transaction commits.
        session.apply_live(EditCommand::PlacementMove {
            placement,
            start,
            track: Some(track),
            sub_track: Some(sub_track),
        })?;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use daw_model::{ClipId, OutputTarget, SubTrack, Tick, Track};

    use super::*;

    struct Project {
        state: ProjectState,
        track: TrackId,
    }

    impl Project {
        fn new() -> Self {
            let mut state = ProjectState::new(48_000, 120.0).unwrap();
            let track = TrackId::new(state.allocate_id());
            let found = Track::new("A".to_owned(), OutputTarget::Parent);
            state.tracks.insert(track, found);
            state.layout.push(daw_model::LayoutItem::Track(track));
            Self { state, track }
        }

        fn sub(&mut self, mute: bool, solo: bool) -> SubTrackId {
            let id = SubTrackId::new(self.state.allocate_id());
            let sub = SubTrack {
                name: "row".to_owned(),
                mute,
                solo,
                gain_db: 0.0,
            };
            self.state.sub_tracks.insert(id, sub);
            let track = self.state.tracks.get_mut(&self.track).unwrap();
            track.sub_tracks.push(id);
            id
        }

        fn clip(&mut self, row: Option<SubTrackId>, start: u64, end: u64) -> PlacementId {
            let id = PlacementId::new(self.state.allocate_id());
            let placement = Placement {
                clip: ClipId::new(1),
                source_offset_samples: 0,
                source_offset_ticks: 0,
                track: self.track,
                range: TickRange {
                    start: Tick(start),
                    end: Tick(end),
                },
                sub_track: row,
            };
            self.state.placements.insert(id, placement);
            id
        }

        /// Does what the plan says to the state, as the GUI does with commands.
        fn apply(&mut self) -> OverlapSpread {
            let spread = spread_overlaps(&self.state, self.track);
            let added: Vec<_> = spread
                .new_rows
                .iter()
                .map(|&(mute, solo, _)| self.sub(mute, solo))
                .collect();
            for &(id, row) in &spread.moves {
                let row = match row {
                    SpreadRow::Existing(sub_track) => sub_track,
                    SpreadRow::New(index) => added[index],
                };
                let mut placement = self.state.placements[&id].clone();
                placement.sub_track = Some(row);
                self.state.placements.insert(id, placement);
            }
            spread
        }
    }

    #[test]
    fn clips_that_only_touch_stay() {
        let mut project = Project::new();
        project.clip(None, 0, 100);
        project.clip(None, 100, 200);

        assert_eq!(project.apply(), OverlapSpread::default());
    }

    #[test]
    fn three_deep_takes_two_rows_and_a_second_run_changes_nothing() {
        let mut project = Project::new();
        project.clip(None, 0, 300);
        let second = project.clip(None, 100, 300);
        let third = project.clip(None, 200, 300);

        let spread = project.apply();

        assert_eq!(spread.new_rows, [(false, false, 0.0); 2]);
        assert_eq!(
            spread.moves,
            [(second, SpreadRow::New(0)), (third, SpreadRow::New(1))]
        );
        assert_eq!(project.apply(), OverlapSpread::default());
    }

    #[test]
    fn a_gap_on_a_sub_track_is_filled_before_a_row_is_added() {
        let mut project = Project::new();
        let row = project.sub(false, false);
        project.clip(Some(row), 500, 600);
        project.clip(None, 0, 300);
        let moved = project.clip(None, 100, 400);
        // An overlap inside the sub-track is spread too.
        let inside = project.clip(Some(row), 550, 650);

        let spread = project.apply();

        assert_eq!(spread.new_rows, [(false, false, 0.0)]);
        assert_eq!(
            spread.moves,
            [
                (moved, SpreadRow::Existing(row)),
                (inside, SpreadRow::New(0))
            ]
        );
    }

    #[test]
    fn a_clip_stays_as_loud_as_it_was() {
        let mut project = Project::new();
        let muted = project.sub(true, false);
        let soloed = project.sub(false, true);
        // The solo silences the main row, so its mover must not land on the soloed row.
        project.clip(None, 0, 300);
        let quiet = project.clip(None, 100, 400);
        project.clip(Some(soloed), 0, 100);
        project.clip(Some(soloed), 1000, 1100);
        let loud = project.clip(Some(soloed), 1050, 1200);

        let spread = project.apply();

        assert_eq!(spread.moves[0], (quiet, SpreadRow::Existing(muted)));
        assert_eq!(spread.moves[1], (loud, SpreadRow::New(0)));
        assert_eq!(spread.new_rows, [(false, true, 0.0)]);
    }

    #[test]
    fn any_mix_ends_with_no_overlap_and_every_clip_as_audible_as_before() {
        let mut seed = 7_u64;
        let mut next = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        for round in 0..200 {
            let mut project = Project::new();
            let mut rows = vec![None];
            for _ in 0..next(4) {
                rows.push(Some(project.sub(next(3) == 0, next(4) == 0)));
            }
            for _ in 0..next(12) {
                let row = rows[next(rows.len() as u64) as usize];
                let start = next(1000);
                project.clip(row, start, start + 1 + next(400));
            }
            let audible = |project: &Project| {
                let playing = project.state.rows_playing(project.track);
                project
                    .state
                    .placements
                    .iter()
                    .map(|(id, p)| (*id, playing.contains(&p.sub_track)))
                    .collect::<Vec<_>>()
            };
            let before = audible(&project);

            project.apply();

            assert_eq!(audible(&project), before, "round {round}");
            let placements: Vec<_> = project.state.placements.values().collect();
            for (index, a) in placements.iter().enumerate() {
                for b in &placements[index + 1..] {
                    let apart = a.range.end <= b.range.start || b.range.end <= a.range.start;
                    assert!(a.sub_track != b.sub_track || apart, "round {round}");
                }
            }
        }
    }
}
