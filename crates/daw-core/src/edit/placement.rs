//! Edits to where clips sit on the timeline.

use super::Applied;
use super::clip::clip_ref;
use super::clip::clip_samples;
use super::clip::not_an_audio_clip;
use super::sub_track::check_row;
use crate::error::{CoreError, EntityKind};
use daw_model::{
    Clip, ClipId, EmptyClip, MAX_LOOP_PASSES, Placement, PlacementId, ProjectState, SubTrackId,
    TempoMap, Tick, TickRange, TrackId, frames_to_project_samples, sample_to_tick, tick_to_sample,
};

/// A row of a track: the sub-track, or `None` for the main row.
type Row = (TrackId, Option<SubTrackId>);

/// A trim moves where the clip's audio starts, but a placement's offset counts from that
/// start. This finds, for every placement of the clip, the range and offset that keep it
/// playing the same audio at the same time under the new trim. A placement whose audio now
/// starts later loses its head, and one whose audio now ends sooner loses its tail. It
/// computes everything before anything is written, because a trim drag is a live edit.
pub(super) fn reconcile_placements(
    state: &ProjectState,
    id: ClipId,
    new_start: u64,
    new_length: u64,
) -> Result<Vec<(PlacementId, TickRange, u64)>, CoreError> {
    let clip = clip_ref(state, id)?
        .as_audio()
        .ok_or_else(|| not_an_audio_clip(id))?;
    let project_rate = state.project_sample_rate;
    let clip_rate = state.assets[&clip.asset].sample_rate;
    let to_samples = |frames| frames_to_project_samples(frames, clip_rate, project_rate);
    let new_length_samples = to_samples(new_length);
    let start_shift =
        to_samples(clip.source_start).cast_signed() - to_samples(new_start).cast_signed();

    let mut reconciled = Vec::new();
    for (placement_id, placement) in &state.placements {
        if placement.clip != id {
            continue;
        }
        let current_start = tick_to_sample(placement.range.start, &state.tempo_map, project_rate);
        let shifted_offset = placement.source_offset_samples.cast_signed() + start_shift;
        // A negative offset means the placement began before the clip's new first sample, so
        // it starts later instead.
        let (anchor_start, offset) = if shifted_offset < 0 {
            (current_start + shifted_offset.unsigned_abs(), 0)
        } else {
            (current_start, shifted_offset as u64)
        };
        let fitted = fit_placement(
            &state.tempo_map,
            project_rate,
            FitAnchor {
                start_sample: anchor_start,
                offset_samples: offset,
                clip_samples: new_length_samples,
            },
            placement.range,
        )
        .map_err(|_| CoreError::TrimEmptiesPlacement {
            placement: placement_id.get(),
        })?;
        reconciled.push((*placement_id, fitted.0, fitted.1));
    }
    Ok(reconciled)
}

pub(super) fn add_placement(
    state: &mut ProjectState,
    clip: ClipId,
    (track, sub_track): Row,
    start: Tick,
    end: Option<Tick>,
) -> Result<Applied, CoreError> {
    check_row(state, track, sub_track)?;
    let end = match end {
        Some(end) => end,
        None => whole_clip_end(state, clip, start)?,
    };
    if end <= start {
        return Err(CoreError::EmptyRange);
    }
    let id = PlacementId::new(state.allocate_id());
    state.placements.insert(
        id,
        Placement {
            clip,
            track,
            sub_track,
            range: TickRange { start, end },
            source_offset_samples: 0,
            source_offset_ticks: 0,
        },
    );
    Ok(Applied::created(id.get()))
}

/// Where a clip placed at `start` ends. A MIDI clip is already measured in ticks. The others
/// are converted from their length in project samples through the tempo map.
pub(super) fn whole_clip_end(
    state: &ProjectState,
    id: ClipId,
    start: Tick,
) -> Result<Tick, CoreError> {
    if let Clip::Midi(midi) = clip_ref(state, id)? {
        let end = start.0.checked_add(midi.length.0);
        return end.map(Tick).ok_or(CoreError::TickOverflow);
    }
    let length_in_project_samples = clip_samples(state, id)?;
    let project_rate = state.project_sample_rate;
    let start_sample = tick_to_sample(start, &state.tempo_map, project_rate);
    let end_sample = start_sample.saturating_add(length_in_project_samples);
    let end = sample_to_tick(end_sample, &state.tempo_map, project_rate);

    let one_tick_later = Tick(start.0.saturating_add(1));
    Ok(end.max(one_tick_later))
}

pub(super) fn move_placement(
    state: &mut ProjectState,
    id: PlacementId,
    start: Tick,
    track: Option<TrackId>,
    sub_track: Option<SubTrackId>,
) -> Result<(), CoreError> {
    let current = placement_ref(state, id)?;
    // Naming neither keeps the row. Checked before anything is written: a drag is a live edit.
    let row = if track.is_none() && sub_track.is_none() {
        (current.track, current.sub_track)
    } else {
        let row = (track.unwrap_or(current.track), sub_track);
        check_row(state, row.0, row.1)?;
        row
    };
    let placement = state
        .placements
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Placement, id.get()))?;
    let end = start
        .0
        .checked_add(placement.range.length())
        .ok_or(CoreError::TickOverflow)?;
    placement.range = TickRange {
        start,
        end: Tick(end),
    };
    (placement.track, placement.sub_track) = row;
    Ok(())
}

fn placement_ref(state: &ProjectState, id: PlacementId) -> Result<&Placement, CoreError> {
    state
        .placements
        .get(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Placement, id.get()))
}

/// Where a placement's audio sits: the sample its first audible frame plays at, how far into
/// the clip that frame is, and how many samples the clip holds. All in project-rate samples.
#[derive(Clone, Copy)]
struct FitAnchor {
    start_sample: u64,
    offset_samples: u64,
    clip_samples: u64,
}

/// Fits the requested edges inside the audio the clip holds: the start cannot go before the
/// clip's first sample and the end cannot go past its last. Returns the new range and the
/// offset that goes with its start. Pure, so a caller can check every placement before it
/// writes one.
fn fit_placement(
    tempo: &TempoMap,
    project_rate: u32,
    anchor: FitAnchor,
    requested: TickRange,
) -> Result<(TickRange, u64), CoreError> {
    let requested_start = tick_to_sample(requested.start, tempo, project_rate);
    let requested_end = tick_to_sample(requested.end, tempo, project_rate);

    let earliest_start = anchor.start_sample.saturating_sub(anchor.offset_samples);
    let new_start = requested_start.max(earliest_start);
    let new_offset = (anchor.offset_samples + new_start).saturating_sub(anchor.start_sample);
    if new_offset >= anchor.clip_samples {
        return Err(CoreError::EmptyRange);
    }
    let latest_end = new_start + (anchor.clip_samples - new_offset);
    let new_end = requested_end.min(latest_end);
    if new_end <= new_start {
        return Err(CoreError::EmptyRange);
    }

    // An edge that was not clamped keeps its tick, so a round trip through samples cannot
    // nudge it.
    let start = if new_start == requested_start {
        requested.start
    } else {
        sample_to_tick(new_start, tempo, project_rate)
    };
    let end = if new_end == requested_end {
        requested.end
    } else {
        sample_to_tick(new_end, tempo, project_rate)
    };
    if end <= start {
        return Err(CoreError::EmptyRange);
    }
    Ok((TickRange { start, end }, new_offset))
}

/// [`fit_placement`] for a MIDI clip, where everything is in ticks: `current` is where the
/// placement is now, `offset` how far into the clip its start is, and `length` the clip's.
///
/// A MIDI clip loops in a placement longer than it, so neither edge stops at the clip's ends.
fn fit_midi_placement(
    current: TickRange,
    offset: u64,
    length: Tick,
    requested: TickRange,
) -> Result<(TickRange, u64), CoreError> {
    let TickRange { start, end } = requested;
    if end <= start {
        return Err(CoreError::EmptyRange);
    }
    let length = length.0.max(1);
    // Moving the left edge moves the phase with it, so the notes stay where they are.
    let moved = i128::from(start.0) - i128::from(current.start.0);
    let new_offset = (i128::from(offset) + moved).rem_euclid(i128::from(length)) as u64;
    let longest = length.saturating_mul(MAX_LOOP_PASSES as u64);
    let end = Tick(end.0.min(start.0.saturating_add(longest - new_offset)));
    Ok((TickRange { start, end }, new_offset))
}

/// Moves a placement's edges, keeping it inside what its clip holds. An edge dragged past
/// that stops there, so callers can send the pointer position as it is.
pub(super) fn resize_placement(
    state: &mut ProjectState,
    id: PlacementId,
    start: Tick,
    end: Tick,
) -> Result<(), CoreError> {
    let placement = placement_ref(state, id)?;
    let requested = TickRange { start, end };
    if let Clip::Midi(midi) = clip_ref(state, placement.clip)? {
        let (range, offset) = fit_midi_placement(
            placement.range,
            placement.source_offset_ticks,
            midi.length,
            requested,
        )?;
        let placement = placement_mut(state, id);
        placement.range = range;
        placement.source_offset_ticks = offset;
        return Ok(());
    }

    let project_rate = state.project_sample_rate;
    let anchor = FitAnchor {
        start_sample: tick_to_sample(placement.range.start, &state.tempo_map, project_rate),
        offset_samples: placement.source_offset_samples,
        clip_samples: clip_samples(state, placement.clip)?,
    };
    let (range, offset) = fit_placement(&state.tempo_map, project_rate, anchor, requested)?;

    let placement = placement_mut(state, id);
    placement.range = range;
    placement.source_offset_samples = offset;
    Ok(())
}

/// A placement the caller has already read.
fn placement_mut(state: &mut ProjectState, id: PlacementId) -> &mut Placement {
    state
        .placements
        .get_mut(&id)
        .expect("the placement was read above")
}

/// Cuts each listed placement that spans `at` into two. The second half is a new placement
/// that continues the audio exactly where the first half stops.
pub(super) fn split_placements(
    state: &mut ProjectState,
    ids: &[PlacementId],
    at: Tick,
) -> Result<Applied, CoreError> {
    let mut halves = Vec::new();
    for id in ids {
        let placement = placement_ref(state, *id)?;
        if placement.range.start >= at || at >= placement.range.end {
            continue;
        }
        // A MIDI clip keeps its offset in ticks, every other clip in samples.
        let mut sample_offset = placement.source_offset_samples;
        let mut tick_offset = placement.source_offset_ticks;
        if let Clip::Midi(midi) = clip_ref(state, placement.clip)? {
            tick_offset = (tick_offset + (at.0 - placement.range.start.0)) % midi.length.0.max(1);
        } else {
            let project_rate = state.project_sample_rate;
            sample_offset += tick_to_sample(at, &state.tempo_map, project_rate)
                - tick_to_sample(placement.range.start, &state.tempo_map, project_rate);
        }
        halves.push((*id, sample_offset, tick_offset));
    }
    if halves.is_empty() {
        return Err(CoreError::NothingToSplit);
    }

    let mut last_created = None;
    for (id, sample_offset, tick_offset) in halves {
        let first = placement_mut(state, id);
        let second = Placement {
            clip: first.clip,
            track: first.track,
            sub_track: first.sub_track,
            range: TickRange {
                start: at,
                end: first.range.end,
            },
            source_offset_samples: sample_offset,
            source_offset_ticks: tick_offset,
        };
        first.range.end = at;
        let second_id = PlacementId::new(state.allocate_id());
        state.placements.insert(second_id, second);
        last_created = Some(second_id.get());
    }
    Ok(Applied {
        created: last_created,
    })
}

pub(super) fn duplicate_placement(
    state: &mut ProjectState,
    id: PlacementId,
    (track, sub_track): Row,
    start: Tick,
) -> Result<Applied, CoreError> {
    check_row(state, track, sub_track)?;
    let original = placement_ref(state, id)?.clone();
    let end = start
        .0
        .checked_add(original.range.length())
        .ok_or(CoreError::TickOverflow)?;
    let copy_id = PlacementId::new(state.allocate_id());
    state.placements.insert(
        copy_id,
        Placement {
            track,
            sub_track,
            range: TickRange {
                start,
                end: Tick(end),
            },
            ..original
        },
    );
    Ok(Applied::created(copy_id.get()))
}

pub(super) fn add_empty_placement(
    state: &mut ProjectState,
    (track, sub_track): Row,
    start: Tick,
    end: Tick,
) -> Result<Applied, CoreError> {
    check_row(state, track, sub_track)?;
    if end <= start {
        return Err(CoreError::EmptyRange);
    }
    let project_rate = state.project_sample_rate;
    let length_in_samples = tick_to_sample(end, &state.tempo_map, project_rate)
        - tick_to_sample(start, &state.tempo_map, project_rate);
    let clip_id = ClipId::new(state.allocate_id());
    state.clips.insert(
        clip_id,
        Clip::Empty(EmptyClip {
            length_samples: length_in_samples.max(1),
        }),
    );
    let placement_id = PlacementId::new(state.allocate_id());
    state.placements.insert(
        placement_id,
        Placement {
            clip: clip_id,
            track,
            sub_track,
            range: TickRange { start, end },
            source_offset_samples: 0,
            source_offset_ticks: 0,
        },
    );
    Ok(Applied::created(placement_id.get()))
}
