//! Edits to sub-tracks, the extra rows of clips under a track.

use super::{Applied, clamp, non_empty, track_mut};
use crate::error::{CoreError, EntityKind};
use daw_model::{GAIN_DB_RANGE, ProjectState, SubTrack, SubTrackId, TrackId, TrackKind};
use std::collections::HashSet;

pub(super) fn add_sub_track(
    state: &mut ProjectState,
    track: TrackId,
    name: Option<String>,
) -> Result<Applied, CoreError> {
    track_mut(state, track)?;
    let name = non_empty(name.unwrap_or_else(|| free_name(state, track)))?;
    let id = SubTrackId::new(state.allocate_id());
    let row = SubTrack {
        name,
        mute: false,
        solo: false,
        gain_db: 0.0,
    };
    state.sub_tracks.insert(id, row);
    track_mut(state, track)?.sub_tracks.push(id);
    Ok(Applied::created(id.get()))
}

/// "Sub-track N" with the lowest N that no row of `track` has.
fn free_name(state: &ProjectState, track: TrackId) -> String {
    let rows = &state.tracks[&track].sub_tracks;
    let taken: HashSet<&str> = rows
        .iter()
        .filter_map(|id| state.sub_tracks.get(id))
        .map(|row| row.name.as_str())
        .collect();
    let mut number = 1;
    loop {
        let name = format!("Sub-track {number}");
        if !taken.contains(name.as_str()) {
            return name;
        }
        number += 1;
    }
}

pub(super) fn remove_sub_track(state: &mut ProjectState, id: SubTrackId) -> Result<(), CoreError> {
    let track = track_of(state, id)?;
    track_mut(state, track)?.sub_tracks.retain(|row| *row != id);
    state.sub_tracks.remove(&id);
    let orphaned: Vec<_> = state
        .placements
        .iter()
        .filter(|(_, placement)| placement.sub_track == Some(id))
        .map(|(placement, _)| *placement)
        .collect();
    for placement in orphaned {
        state.placements.remove(&placement);
    }
    Ok(())
}

pub(super) fn move_sub_track(
    state: &mut ProjectState,
    id: SubTrackId,
    index: usize,
) -> Result<(), CoreError> {
    let track = track_of(state, id)?;
    let rows = &mut track_mut(state, track)?.sub_tracks;
    let len = rows.len();
    if index >= len {
        return Err(CoreError::IndexOutOfRange { index, len });
    }
    rows.retain(|row| *row != id);
    rows.insert(index, id);
    Ok(())
}

pub(super) fn set_sub_track_mixer(
    state: &mut ProjectState,
    id: SubTrackId,
    gain_db: Option<f32>,
    mute: Option<bool>,
    solo: Option<bool>,
) -> Result<(), CoreError> {
    let gain_db = gain_db
        .map(|value| clamp("gain_db", value, GAIN_DB_RANGE))
        .transpose()?;
    if gain_db.is_some() {
        let track = track_of(state, id)?;
        if track_mut(state, track)?.kind != TrackKind::Audio {
            return Err(CoreError::WrongTrackKind {
                track: track.get(),
                reason: "an instrument track's sub-tracks have no volume of their own",
            });
        }
    }
    let row = sub_track_mut(state, id)?;
    row.gain_db = gain_db.unwrap_or(row.gain_db);
    row.mute = mute.unwrap_or(row.mute);
    row.solo = solo.unwrap_or(row.solo);
    Ok(())
}

pub(super) fn sub_track_mut(
    state: &mut ProjectState,
    id: SubTrackId,
) -> Result<&mut SubTrack, CoreError> {
    state
        .sub_tracks
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::SubTrack, id.get()))
}

/// Checks that `track` exists and that `sub_track`, when one is named, is a row of it.
pub(super) fn check_row(
    state: &ProjectState,
    track: TrackId,
    sub_track: Option<SubTrackId>,
) -> Result<(), CoreError> {
    let found = state
        .tracks
        .get(&track)
        .ok_or_else(|| CoreError::not_found(EntityKind::Track, track.get()))?;
    let Some(sub_track) = sub_track else {
        return Ok(());
    };
    if found.sub_tracks.contains(&sub_track) {
        return Ok(());
    }
    if !state.sub_tracks.contains_key(&sub_track) {
        return Err(CoreError::not_found(EntityKind::SubTrack, sub_track.get()));
    }
    Err(CoreError::SubTrackNotOnTrack {
        sub_track: sub_track.get(),
        track: track.get(),
    })
}

fn track_of(state: &ProjectState, id: SubTrackId) -> Result<TrackId, CoreError> {
    state
        .track_of_sub_track(id)
        .ok_or_else(|| CoreError::not_found(EntityKind::SubTrack, id.get()))
}
