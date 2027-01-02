//! Edits to track groups.

use super::device::forget_device;
use super::{Applied, clamp, non_empty, track_mut};
use crate::error::{CoreError, EntityKind};
use daw_model::{
    GAIN_DB_RANGE, Group, GroupId, LayoutItem, MixerChannel, OutputTarget, PAN_RANGE, ProjectState,
    SidechainSource, TrackId,
};
use std::collections::HashSet;

pub(super) fn group_mut(state: &mut ProjectState, id: GroupId) -> Result<&mut Group, CoreError> {
    state
        .groups
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Group, id.get()))
}

/// The new group goes straight above its first track, below that track's old group if it had
/// one, and at the bottom with no tracks.
pub(super) fn add_group(
    state: &mut ProjectState,
    name: Option<String>,
    tracks: &[TrackId],
) -> Result<Applied, CoreError> {
    for &track in tracks {
        track_mut(state, track)?;
    }
    let name = non_empty(name.unwrap_or_else(|| free_name(state)))?;
    let wanted: HashSet<TrackId> = tracks.iter().copied().collect();
    let mut members = state.tracks_in_order();
    members.retain(|track| wanted.contains(track));

    let above = members.first().map(|&first| match state.group_of(first) {
        Some(group) => position_of(state, LayoutItem::Group(group)).map(|at| at + 1),
        None => position_of(state, LayoutItem::Track(first)),
    });
    let at = above.flatten().unwrap_or(state.layout.len());

    let id = GroupId::new(state.allocate_id());
    state.layout.insert(at, LayoutItem::Group(id));
    state
        .layout
        .retain(|item| !matches!(item, LayoutItem::Track(track) if wanted.contains(track)));
    for (_, group) in state.groups.iter_mut() {
        group.tracks.retain(|track| !wanted.contains(track));
    }
    let mut group = Group::new(name);
    group.tracks = members;
    state.groups.insert(id, group);
    Ok(Applied::created(id.get()))
}

fn position_of(state: &ProjectState, wanted: LayoutItem) -> Option<usize> {
    state.layout.iter().position(|item| *item == wanted)
}

/// "Group N" with the lowest N that no group has.
fn free_name(state: &ProjectState) -> String {
    let taken: HashSet<&str> = state
        .groups
        .values()
        .map(|group| group.name.as_str())
        .collect();
    let mut number = 1;
    loop {
        let name = format!("Group {number}");
        if !taken.contains(name.as_str()) {
            return name;
        }
        number += 1;
    }
}

/// The group's tracks take its place; its devices and sends go.
pub(super) fn remove_group(state: &mut ProjectState, id: GroupId) -> Result<(), CoreError> {
    group_mut(state, id)?;
    let removed = state.groups.remove(&id).expect("checked above");
    if let Some(at) = position_of(state, LayoutItem::Group(id)) {
        let tracks = removed.tracks.into_iter().map(LayoutItem::Track);
        state.layout.splice(at..=at, tracks);
    }
    state
        .routing
        .sends
        .retain(|send| send.from != MixerChannel::Group(id));
    state
        .routing
        .sidechains
        .retain(|tap| tap.from != SidechainSource::Group(id));
    for device in removed.device_chain {
        forget_device(state, device);
    }
    Ok(())
}

pub(super) fn move_group(
    state: &mut ProjectState,
    id: GroupId,
    index: usize,
) -> Result<(), CoreError> {
    group_mut(state, id)?;
    let len = state.layout.len();
    if index >= len {
        return Err(CoreError::IndexOutOfRange { index, len });
    }
    let item = LayoutItem::Group(id);
    state.layout.retain(|found| *found != item);
    state.layout.insert(index, item);
    Ok(())
}

/// Changes the values that are given and leaves the rest.
pub(super) fn set_group_mixer(
    group: &mut Group,
    gain_db: Option<f32>,
    pan: Option<f32>,
    mute: Option<bool>,
    solo: Option<bool>,
) -> Result<(), CoreError> {
    if let Some(value) = gain_db {
        group.gain_db = clamp("gain_db", value, GAIN_DB_RANGE)?;
    }
    if let Some(value) = pan {
        group.pan = clamp("pan", value, PAN_RANGE)?;
    }
    if let Some(value) = mute {
        group.mute = value;
    }
    if let Some(value) = solo {
        group.solo = value;
    }
    Ok(())
}

pub(super) fn set_group_output(
    state: &mut ProjectState,
    id: GroupId,
    output: OutputTarget,
) -> Result<(), CoreError> {
    if let OutputTarget::Bus(bus) = output {
        track_mut(state, bus)?;
    }
    group_mut(state, id)?.output = output;
    Ok(())
}
