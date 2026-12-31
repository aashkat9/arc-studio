//! Edits to tracks, their mixer and their sends.

use super::clamp;
use super::device::forget_device;
use super::track_mut;
use crate::error::{CoreError, EntityKind};
use daw_model::{
    GAIN_DB_RANGE, OutputTarget, PAN_RANGE, PlacementId, ProjectState, SendEdge, Track, TrackId,
};

/// Changes the values that are given and leaves the rest.
pub(super) fn set_track_mixer(
    track: &mut Track,
    gain_db: Option<f32>,
    pan: Option<f32>,
    mute: Option<bool>,
    solo: Option<bool>,
) -> Result<(), CoreError> {
    if let Some(value) = gain_db {
        track.gain_db = clamp("gain_db", value, GAIN_DB_RANGE)?;
    }
    if let Some(value) = pan {
        track.pan = clamp("pan", value, PAN_RANGE)?;
    }
    if let Some(value) = mute {
        track.mute = value;
    }
    if let Some(value) = solo {
        track.solo = value;
    }
    Ok(())
}

pub(super) fn remove_send(
    state: &mut ProjectState,
    from: TrackId,
    to: TrackId,
) -> Result<(), CoreError> {
    let before = state.routing.sends.len();
    state
        .routing
        .sends
        .retain(|send| !(send.from_track == from && send.to_bus == to));
    if state.routing.sends.len() == before {
        return Err(CoreError::SendNotFound {
            from: from.get(),
            to: to.get(),
        });
    }
    Ok(())
}

pub(super) fn remove_track(state: &mut ProjectState, id: TrackId) -> Result<(), CoreError> {
    if !state.tracks.contains_key(&id) {
        return Err(CoreError::not_found(EntityKind::Track, id.get()));
    }
    // Tracks that output to the bus fall back to Master, so deleting it never fails.
    for (_, track) in state.tracks.iter_mut() {
        if track.output == OutputTarget::Bus(id) {
            track.output = OutputTarget::Master;
        }
    }

    let removed = state.tracks.remove(&id).expect("checked above");
    state.track_order.retain(|track| *track != id);
    let orphaned: Vec<PlacementId> = state
        .placements
        .iter()
        .filter(|(_, placement)| placement.track == id)
        .map(|(placement_id, _)| *placement_id)
        .collect();
    for placement_id in orphaned {
        state.placements.remove(&placement_id);
    }
    for sub_track in &removed.sub_tracks {
        state.sub_tracks.remove(sub_track);
    }
    state
        .routing
        .sends
        .retain(|send| send.from_track != id && send.to_bus != id);
    state.routing.sidechains.retain(|tap| tap.from_track != id);
    for device in removed.device_chain {
        forget_device(state, device);
    }
    Ok(())
}

pub(super) fn move_track(
    state: &mut ProjectState,
    id: TrackId,
    index: usize,
) -> Result<(), CoreError> {
    let len = state.track_order.len();
    if index >= len {
        return Err(CoreError::IndexOutOfRange { index, len });
    }
    let position = state
        .track_order
        .iter()
        .position(|track| *track == id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Track, id.get()))?;
    state.track_order.remove(position);
    state.track_order.insert(index, id);
    Ok(())
}

pub(super) fn add_send(
    state: &mut ProjectState,
    from_track: TrackId,
    to_bus: TrackId,
    gain_db: f32,
    pre_fader: bool,
) -> Result<(), CoreError> {
    track_mut(state, from_track)?;
    track_mut(state, to_bus)?;
    let exists = state
        .routing
        .sends
        .iter()
        .any(|send| send.from_track == from_track && send.to_bus == to_bus);
    if exists {
        return Err(CoreError::DuplicateSend {
            from: from_track.get(),
            to: to_bus.get(),
        });
    }
    state.routing.sends.push(SendEdge {
        from_track,
        to_bus,
        gain_db: clamp("gain_db", gain_db, GAIN_DB_RANGE)?,
        pre_fader,
    });
    Ok(())
}

/// Validates before it writes, so a live drag that fails leaves the send as it was.
pub(super) fn set_send(
    state: &mut ProjectState,
    from_track: TrackId,
    to_bus: TrackId,
    gain_db: Option<f32>,
    pre_fader: Option<bool>,
) -> Result<(), CoreError> {
    let gain_db = gain_db
        .map(|value| clamp("gain_db", value, GAIN_DB_RANGE))
        .transpose()?;
    let send = state
        .routing
        .sends
        .iter_mut()
        .find(|send| send.from_track == from_track && send.to_bus == to_bus)
        .ok_or(CoreError::SendNotFound {
            from: from_track.get(),
            to: to_bus.get(),
        })?;
    if let Some(value) = gain_db {
        send.gain_db = value;
    }
    if let Some(value) = pre_fader {
        send.pre_fader = value;
    }
    Ok(())
}
