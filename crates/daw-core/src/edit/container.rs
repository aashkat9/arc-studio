//! Edits to containers and their chains. The rules they have to keep, such as the one
//! instrument per chain and the depth limit, are left to the project check.

use std::collections::BTreeSet;

use super::Applied;
use super::clamp;
use super::device::{
    chain_mut, chain_owner, device_mut, forget_chain, forget_device, insert_device, place_device,
};
use super::non_empty;
use crate::error::{CoreError, EntityKind};
use daw_model::{
    Chain, ChainId, Clip, ClipId, Container, DeviceCategory, DeviceId, DeviceKind, DeviceTarget,
    GAIN_DB_RANGE, PAN_RANGE, PartNumber, ProjectState, StockDevice, TrackId,
};

pub(super) fn add_container(
    state: &mut ProjectState,
    target: DeviceTarget,
    index: Option<usize>,
    name: Option<String>,
) -> Result<Applied, CoreError> {
    let name = name.map(non_empty).transpose()?;
    let chain = ChainId::new(state.allocate_id());
    state.chains.insert(chain, Chain::new("Chain 1".to_owned()));
    let kind = DeviceKind::Container(Container {
        category: DeviceCategory::Effect,
        chains: vec![chain],
    });
    place_device(state, target, index, name, kind)
}

pub(super) fn wrap_devices(
    state: &mut ProjectState,
    devices: &[DeviceId],
    name: Option<String>,
) -> Result<Applied, CoreError> {
    let Some(&first) = devices.first() else {
        return Err(CoreError::InvalidChain(
            "there are no devices to put in a container",
        ));
    };
    let name = name.map(non_empty).transpose()?;
    let wanted: BTreeSet<DeviceId> = devices.iter().copied().collect();
    if wanted.len() != devices.len() {
        return Err(CoreError::InvalidChain("a device is listed twice"));
    }
    let owner = chain_owner(state, first)?;
    for &device in devices {
        if chain_owner(state, device)? != owner {
            return Err(CoreError::InvalidChain(
                "only devices next to each other in one chain go in a container",
            ));
        }
    }

    let chain = chain_mut(state, owner)?.clone();
    let positions: Vec<usize> = (0..chain.len())
        .filter(|&position| wanted.contains(&chain[position]))
        .collect();
    let start = positions[0];
    if positions[positions.len() - 1] - start + 1 != positions.len() {
        return Err(CoreError::InvalidChain(
            "only devices next to each other in one chain go in a container",
        ));
    }
    let wrapped = chain[start..start + positions.len()].to_vec();

    let mut category = DeviceCategory::Effect;
    for device in &wrapped {
        let instance = &state.devices[device];
        if instance.category() != DeviceCategory::Generator {
            continue;
        }
        if matches!(instance.kind, DeviceKind::Container(_))
            && matches!(owner, DeviceTarget::Track(_))
        {
            return Err(CoreError::InvalidChain(
                "a track's instrument container cannot go in another container",
            ));
        }
        category = DeviceCategory::Generator;
    }

    let mut inner = Chain::new(state.devices[&wrapped[0]].name.clone());
    // The wrapped instrument was already playing part 1.
    if category == DeviceCategory::Generator && matches!(owner, DeviceTarget::Track(_)) {
        inner.part = Some(PartNumber::FIRST);
    }
    inner.devices = wrapped;
    chain_mut(state, owner)?.retain(|device| !wanted.contains(device));
    let chain_id = ChainId::new(state.allocate_id());
    state.chains.insert(chain_id, inner);
    let kind = DeviceKind::Container(Container {
        category,
        chains: vec![chain_id],
    });
    place_device(state, owner, Some(start), name, kind)
}

/// Puts the devices of a container's only chain where the container was.
pub(super) fn unwrap_container(
    state: &mut ProjectState,
    container: DeviceId,
) -> Result<(), CoreError> {
    let &[chain_id] = container_of_device(state, container)?.chains.as_slice() else {
        return Err(CoreError::InvalidChain(
            "only a container with one chain left can be unwrapped",
        ));
    };
    let track = own_track(state, container)?;
    let owner = chain_owner(state, container)?;
    let bypassed = state.devices[&container].bypassed;
    let chain = std::mem::take(&mut chain_entry(state, chain_id)?.devices);
    let part = state.chains[&chain_id].part;

    // Unwrapping must not switch on what the container kept off.
    if bypassed {
        for &device in &chain {
            device_mut(state, device)?.bypassed = true;
        }
    }
    // A container inside this one becomes the track's own, whose chains have parts. They all
    // played this chain's part, which is part 1 from here on.
    if track.is_some()
        && let Some(&instrument) = chain.first()
        && let Ok(inner) = container_of_device(state, instrument)
    {
        for layer in inner.chains.clone() {
            chain_entry(state, layer)?.part = Some(PartNumber::FIRST);
        }
    }
    let siblings = chain_mut(state, owner)?;
    if let Some(position) = siblings.iter().position(|id| *id == container) {
        siblings.splice(position..=position, chain);
    }
    // The chain is empty now, so only the container and the chain go.
    forget_device(state, container);

    match (track, part) {
        (Some(track), Some(part)) if part != PartNumber::FIRST => {
            swap_with_first_part(state, track, part);
        }
        _ => {}
    }
    Ok(())
}

/// Swaps `part` with part 1 in the MIDI clips on `track`, so that a plain instrument goes on
/// playing what its chain played. A clip that is also on another track is copied for this one.
fn swap_with_first_part(state: &mut ProjectState, track: TrackId, part: PartNumber) {
    let on_track: BTreeSet<ClipId> = state
        .placements
        .values()
        .filter(|placement| placement.track == track)
        .map(|placement| placement.clip)
        .collect();
    for clip_id in on_track {
        let Some(Clip::Midi(midi)) = state.clips.get(&clip_id) else {
            continue;
        };
        let mut midi = midi.clone();
        let first = midi.parts.remove(&PartNumber::FIRST);
        let other = midi.parts.remove(&part);
        if first.is_none() && other.is_none() {
            continue;
        }
        if let Some(other) = other {
            midi.parts.insert(PartNumber::FIRST, other);
        }
        if let Some(first) = first {
            midi.parts.insert(part, first);
        }

        let is_shared = state
            .placements
            .values()
            .any(|placement| placement.clip == clip_id && placement.track != track);
        if !is_shared {
            state.clips.insert(clip_id, Clip::Midi(midi));
            continue;
        }
        let copy = ClipId::new(state.allocate_id());
        state.clips.insert(copy, Clip::Midi(midi));
        for (_, placement) in state.placements.iter_mut() {
            if placement.clip == clip_id && placement.track == track {
                placement.clip = copy;
            }
        }
    }
}

pub(super) fn add_chain(
    state: &mut ProjectState,
    container: DeviceId,
    name: Option<String>,
    part: Option<PartNumber>,
    device: Option<DeviceKind>,
) -> Result<Applied, CoreError> {
    let name = name.map(non_empty).transpose()?;
    let found = container_of_device(state, container)?;
    let is_instrument = found.category == DeviceCategory::Generator;
    let chain_count = found.chains.len();
    let part = match own_track(state, container)? {
        Some(_) if part.is_some() => part,
        Some(track) => Some(free_part(state, container, track)?),
        None if part.is_some() => {
            return Err(CoreError::InvalidChain(
                "only the chains of a track's instrument container have parts",
            ));
        }
        None => None,
    };
    let device = device.or_else(|| {
        is_instrument.then(|| DeviceKind::Stock(StockDevice::generators().swap_remove(0)))
    });
    let name = name.unwrap_or_else(|| match &device {
        Some(device) => device.default_name().to_owned(),
        None => format!("Chain {}", chain_count + 1),
    });

    let id = ChainId::new(state.allocate_id());
    let mut chain = Chain::new(name);
    chain.part = part;
    state.chains.insert(id, chain);
    container_mut(state, container)?.chains.push(id);
    if let Some(device) = device {
        insert_device(state, DeviceTarget::Chain(id), None, None, device)?;
    }
    Ok(Applied::created(id.get()))
}

pub(super) fn remove_chain(state: &mut ProjectState, chain: ChainId) -> Result<(), CoreError> {
    let container = container_holding(state, chain)?;
    container_mut(state, container)?
        .chains
        .retain(|id| *id != chain);
    forget_chain(state, chain);
    Ok(())
}

pub(super) fn move_chain(
    state: &mut ProjectState,
    chain: ChainId,
    index: usize,
) -> Result<(), CoreError> {
    let container = container_holding(state, chain)?;
    let chains = &mut container_mut(state, container)?.chains;
    if index >= chains.len() {
        return Err(CoreError::IndexOutOfRange {
            index,
            len: chains.len(),
        });
    }
    chains.retain(|id| *id != chain);
    chains.insert(index, chain);
    Ok(())
}

/// Validates before it writes, so a live drag that fails leaves the chain as it was.
pub(super) fn set_chain_mixer(
    state: &mut ProjectState,
    chain: ChainId,
    gain_db: Option<f32>,
    pan: Option<f32>,
    mute: Option<bool>,
    solo: Option<bool>,
) -> Result<(), CoreError> {
    let gain_db = gain_db
        .map(|value| clamp("gain_db", value, GAIN_DB_RANGE))
        .transpose()?;
    let pan = pan
        .map(|value| clamp("pan", value, PAN_RANGE))
        .transpose()?;
    let chain = chain_entry(state, chain)?;
    chain.gain_db = gain_db.unwrap_or(chain.gain_db);
    chain.pan = pan.unwrap_or(chain.pan);
    chain.mute = mute.unwrap_or(chain.mute);
    chain.solo = solo.unwrap_or(chain.solo);
    Ok(())
}

pub(super) fn set_chain_part(
    state: &mut ProjectState,
    chain: ChainId,
    part: Option<PartNumber>,
) -> Result<(), CoreError> {
    let container = container_holding(state, chain)?;
    let Some(track) = own_track(state, container)? else {
        return Err(CoreError::InvalidChain(
            "only the chains of a track's instrument container have parts",
        ));
    };
    let part = match part {
        Some(part) => part,
        None => free_part(state, container, track)?,
    };
    chain_entry(state, chain)?.part = Some(part);
    Ok(())
}

pub(super) fn chain_entry(state: &mut ProjectState, id: ChainId) -> Result<&mut Chain, CoreError> {
    state
        .chains
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Chain, id.get()))
}

fn container_of_device(state: &ProjectState, id: DeviceId) -> Result<&Container, CoreError> {
    let device = state
        .devices
        .get(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Device, id.get()))?;
    let DeviceKind::Container(container) = &device.kind else {
        return Err(CoreError::InvalidChain("that device is not a container"));
    };
    Ok(container)
}

fn container_mut(state: &mut ProjectState, id: DeviceId) -> Result<&mut Container, CoreError> {
    match state.devices.get_mut(&id).map(|device| &mut device.kind) {
        Some(DeviceKind::Container(container)) => Ok(container),
        Some(_) => Err(CoreError::InvalidChain("that device is not a container")),
        None => Err(CoreError::not_found(EntityKind::Device, id.get())),
    }
}

/// The container that lists `chain`.
pub(super) fn container_holding(
    state: &ProjectState,
    chain: ChainId,
) -> Result<DeviceId, CoreError> {
    state
        .devices
        .iter()
        .find(|(_, device)| {
            matches!(&device.kind, DeviceKind::Container(container) if container.chains.contains(&chain))
        })
        .map(|(id, _)| *id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Chain, chain.get()))
}

/// For a track's own instrument container, the track: its chains have parts. `None` for every
/// other container.
fn own_track(state: &ProjectState, container: DeviceId) -> Result<Option<TrackId>, CoreError> {
    if container_of_device(state, container)?.category != DeviceCategory::Generator {
        return Ok(None);
    }
    match chain_owner(state, container)? {
        DeviceTarget::Track(track) => Ok(Some(track)),
        DeviceTarget::Master | DeviceTarget::Chain(_) => Ok(None),
    }
}

/// One more than the highest part a chain of `container` or a clip on its track uses, so a new
/// instrument never picks up old notes.
fn free_part(
    state: &ProjectState,
    container: DeviceId,
    track: TrackId,
) -> Result<PartNumber, CoreError> {
    let chain_parts = container_of_device(state, container)?
        .chains
        .iter()
        .filter_map(|id| state.chains.get(id)?.part);
    let clip_parts = state
        .placements
        .values()
        .filter(|placement| placement.track == track)
        .filter_map(|placement| state.clips.get(&placement.clip)?.as_midi())
        .filter_map(|midi| midi.parts.get_max().map(|(part, _)| *part));
    match chain_parts.chain(clip_parts).max() {
        None => Ok(PartNumber::FIRST),
        Some(highest) => highest
            .next()
            .ok_or(CoreError::InvalidChain("there is no part number left")),
    }
}
