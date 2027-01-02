//! Edits to tracks, their mixer and their sends.

use super::clamp;
use super::container::chain_entry;
use super::device::{device_mut, forget_device};
use super::group::group_mut;
use super::track_mut;
use crate::error::{CoreError, EntityKind};
use crate::integrity::routing::can_join_group;
use crate::integrity::sidechain::{device_place_name, sidechain_source_name, sidechain_sources};
use daw_model::{
    DeviceId, DeviceKind, GAIN_DB_RANGE, GroupId, LayoutItem, MixerChannel, OutputTarget,
    PAN_RANGE, PlacementId, ProjectState, SendEdge, SidechainEdge, SidechainSource, Track, TrackId,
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
    from: MixerChannel,
    to: TrackId,
) -> Result<(), CoreError> {
    let before = state.routing.sends.len();
    state
        .routing
        .sends
        .retain(|send| !(send.from == from && send.to_bus == to));
    if state.routing.sends.len() == before {
        return Err(CoreError::SendNotFound { from, to: to.get() });
    }
    Ok(())
}

pub(super) fn remove_track(state: &mut ProjectState, id: TrackId) -> Result<(), CoreError> {
    if !state.tracks.contains_key(&id) {
        return Err(CoreError::not_found(EntityKind::Track, id.get()));
    }
    // Whatever outputs to the bus falls back to its parent, so deleting it never fails.
    for (_, track) in state.tracks.iter_mut() {
        if track.output == OutputTarget::Bus(id) {
            track.output = OutputTarget::Parent;
        }
    }

    for (_, group) in state.groups.iter_mut() {
        if group.output == OutputTarget::Bus(id) {
            group.output = OutputTarget::Parent;
        }
        group.tracks.retain(|track| *track != id);
    }

    let removed = state.tracks.remove(&id).expect("checked above");
    state.layout.retain(|item| *item != LayoutItem::Track(id));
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
        .retain(|send| send.from != MixerChannel::Track(id) && send.to_bus != id);
    state
        .routing
        .sidechains
        .retain(|tap| tap.from != SidechainSource::Track(id));
    for device in removed.device_chain {
        forget_device(state, device);
    }
    Ok(())
}

/// `index` counts the top-level items without `group`, else that group's tracks. Everything
/// is checked before anything changes.
pub(super) fn move_track(
    state: &mut ProjectState,
    id: TrackId,
    index: usize,
    group: Option<GroupId>,
) -> Result<(), CoreError> {
    track_mut(state, id)?;
    let current = state.group_of(id);
    let len = match group {
        Some(group) => group_mut(state, group)?.tracks.len(),
        None => state.layout.len(),
    };
    let max = if group == current {
        len.saturating_sub(1)
    } else {
        len
    };
    if index > max {
        return Err(CoreError::IndexOutOfRange {
            index,
            len: max + 1,
        });
    }
    if let Some(group) = group
        && current != Some(group)
    {
        can_join_group(state, id, group)?;
    }

    match current {
        Some(current) => group_mut(state, current)?
            .tracks
            .retain(|track| *track != id),
        None => state.layout.retain(|item| *item != LayoutItem::Track(id)),
    }
    match group {
        Some(group) => group_mut(state, group)?.tracks.insert(index, id),
        None => state.layout.insert(index, LayoutItem::Track(id)),
    }
    Ok(())
}

pub(super) fn add_send(
    state: &mut ProjectState,
    from: MixerChannel,
    to_bus: TrackId,
    gain_db: f32,
    pre_fader: bool,
) -> Result<(), CoreError> {
    match from {
        MixerChannel::Track(track) => {
            track_mut(state, track)?;
        }
        MixerChannel::Group(group) => {
            group_mut(state, group)?;
        }
    }
    track_mut(state, to_bus)?;
    let exists = state
        .routing
        .sends
        .iter()
        .any(|send| send.from == from && send.to_bus == to_bus);
    if exists {
        return Err(CoreError::DuplicateSend {
            from,
            to: to_bus.get(),
        });
    }
    state.routing.sends.push(SendEdge {
        from,
        to_bus,
        gain_db: clamp("gain_db", gain_db, GAIN_DB_RANGE)?,
        pre_fader,
    });
    Ok(())
}

/// Validates before it writes, so a live drag that fails leaves the send as it was.
pub(super) fn set_send(
    state: &mut ProjectState,
    from: MixerChannel,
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
        .find(|send| send.from == from && send.to_bus == to_bus)
        .ok_or(CoreError::SendNotFound {
            from,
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

/// Connects a side input, in the place of what it had, so that the list keeps its order.
pub(super) fn set_sidechain(
    state: &mut ProjectState,
    to_device: DeviceId,
    port: u32,
    from: SidechainSource,
    pre_fader: bool,
) -> Result<(), CoreError> {
    match from {
        SidechainSource::Track(track) => {
            track_mut(state, track)?;
        }
        SidechainSource::Group(group) => {
            group_mut(state, group)?;
        }
        SidechainSource::Chain(chain) => {
            chain_entry(state, chain)?;
        }
    }
    if !matches!(device_mut(state, to_device)?.kind, DeviceKind::External(_)) {
        return Err(CoreError::NotAPlugin(to_device.get()));
    }
    if !sidechain_sources(state, to_device).contains(&from) {
        return Err(CoreError::SidechainSourceLoop {
            source_name: sidechain_source_name(state, from),
            device: state.devices[&to_device].name.clone(),
            place: device_place_name(state, to_device),
        });
    }
    let edge = SidechainEdge {
        from,
        pre_fader,
        to_device,
        port,
    };
    let sidechains = &mut state.routing.sidechains;
    match sidechains
        .iter_mut()
        .find(|tap| tap.to_device == to_device && tap.port == port)
    {
        Some(existing) => *existing = edge,
        None => sidechains.push(edge),
    }
    Ok(())
}

pub(super) fn remove_sidechain(
    state: &mut ProjectState,
    to_device: DeviceId,
    port: u32,
) -> Result<(), CoreError> {
    let before = state.routing.sidechains.len();
    state
        .routing
        .sidechains
        .retain(|tap| !(tap.to_device == to_device && tap.port == port));
    if state.routing.sidechains.len() == before {
        return Err(CoreError::not_found(EntityKind::Sidechain, port.into()));
    }
    Ok(())
}
