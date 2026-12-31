//! Edits to devices, device chains and plugin parameters.

use super::Applied;
use super::container::{chain_entry, container_holding};
use super::track_mut;
use crate::error::{CoreError, EntityKind};
use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, ExternalDevice,
    ExternalParam, MAX_PINNED_PARAMS, ParamError, ParamId, PluginParamInfo, ProjectState, TrackId,
};

/// Adds a device to a chain, at the end unless `index` says where.
pub(super) fn insert_device(
    state: &mut ProjectState,
    target: DeviceTarget,
    index: Option<usize>,
    name: Option<String>,
    device: DeviceKind,
) -> Result<Applied, CoreError> {
    if matches!(device, DeviceKind::Container(_)) {
        // Its chains would not exist.
        return Err(CoreError::InvalidChain(
            "a container has its own command and cannot be inserted",
        ));
    }
    place_device(state, target, index, name, device)
}

/// [`insert_device`] for any kind, a container whose chains are already there included.
pub(super) fn place_device(
    state: &mut ProjectState,
    target: DeviceTarget,
    index: Option<usize>,
    name: Option<String>,
    device: DeviceKind,
) -> Result<Applied, CoreError> {
    let chain_len = chain_mut(state, target)?.len();
    let index = index.unwrap_or(chain_len);
    if index > chain_len {
        return Err(CoreError::IndexOutOfRange {
            index,
            len: chain_len,
        });
    }
    let id = DeviceId::new(state.allocate_id());
    let name = name.unwrap_or_else(|| device.default_name().to_owned());
    state.devices.insert(
        id,
        DeviceInstance {
            id,
            name,
            bypassed: false,
            kind: device,
        },
    );
    chain_mut(state, target)?.insert(index, id);
    Ok(Applied::created(id.get()))
}

pub(super) fn device_mut(
    state: &mut ProjectState,
    id: DeviceId,
) -> Result<&mut DeviceInstance, CoreError> {
    state
        .devices
        .get_mut(&id)
        .ok_or_else(|| CoreError::not_found(EntityKind::Device, id.get()))
}

pub(super) fn chain_mut(
    state: &mut ProjectState,
    target: DeviceTarget,
) -> Result<&mut Vec<DeviceId>, CoreError> {
    match target {
        DeviceTarget::Master => Ok(&mut state.master.device_chain),
        DeviceTarget::Track(id) => Ok(&mut track_mut(state, id)?.device_chain),
        DeviceTarget::Chain(id) => Ok(&mut chain_entry(state, id)?.devices),
    }
}

pub(super) fn chain_owner(
    state: &ProjectState,
    device: DeviceId,
) -> Result<DeviceTarget, CoreError> {
    if state.master.device_chain.contains(&device) {
        return Ok(DeviceTarget::Master);
    }
    let track = state
        .tracks
        .iter()
        .find(|(_, track)| track.device_chain.contains(&device))
        .map(|(id, _)| DeviceTarget::Track(*id));
    let chain = || {
        state
            .chains
            .iter()
            .find(|(_, chain)| chain.devices.contains(&device))
            .map(|(id, _)| DeviceTarget::Chain(*id))
    };
    track
        .or_else(chain)
        .ok_or_else(|| CoreError::not_found(EntityKind::Device, device.get()))
}

/// The track a device is on, however deep in containers. `None` on the master.
pub(crate) fn track_of(
    state: &ProjectState,
    mut device: DeviceId,
) -> Result<Option<TrackId>, CoreError> {
    loop {
        match chain_owner(state, device)? {
            DeviceTarget::Track(track) => return Ok(Some(track)),
            DeviceTarget::Master => return Ok(None),
            DeviceTarget::Chain(chain) => device = container_holding(state, chain)?,
        }
    }
}

pub(super) fn remove_device(state: &mut ProjectState, device: DeviceId) -> Result<(), CoreError> {
    let owner = chain_owner(state, device)?;
    let instance = &state.devices[&device];
    if matches!(owner, DeviceTarget::Track(_))
        && matches!(instance.kind, DeviceKind::Container(_))
        && instance.category() == DeviceCategory::Generator
    {
        return Err(CoreError::InvalidChain(
            "a track's instrument container can only be unwrapped",
        ));
    }
    chain_mut(state, owner)?.retain(|id| *id != device);
    forget_device(state, device);
    Ok(())
}

/// Drops a device that no chain lists any more, with the sidechains into it and, for a
/// container, everything inside.
pub(super) fn forget_device(state: &mut ProjectState, device: DeviceId) {
    if let Some(DeviceInstance {
        kind: DeviceKind::Container(container),
        ..
    }) = state.devices.remove(&device)
    {
        for chain in container.chains {
            forget_chain(state, chain);
        }
    }
    state
        .routing
        .sidechains
        .retain(|tap| tap.to_device != device);
}

/// Drops a chain that no container lists any more, with its devices.
pub(super) fn forget_chain(state: &mut ProjectState, chain: ChainId) {
    let Some(chain) = state.chains.remove(&chain) else {
        return;
    };
    for device in chain.devices {
        forget_device(state, device);
    }
}

pub(super) fn replace_generator(
    state: &mut ProjectState,
    target: DeviceTarget,
    device: DeviceKind,
) -> Result<Applied, CoreError> {
    if device.category() != DeviceCategory::Generator {
        return Err(CoreError::InvalidChain("that device is not a generator"));
    }
    let first = chain_mut(state, target)?.first().copied();
    let current = first
        .and_then(|id| state.devices.get(&id))
        .filter(|found| found.category() == DeviceCategory::Generator)
        .ok_or(CoreError::InvalidChain(
            "a generator only goes on an instrument track, or in an instrument container",
        ))?;
    // One command must not delete every chain.
    if matches!(current.kind, DeviceKind::Container(_)) {
        return Err(CoreError::InvalidChain(
            "this instrument is a container; name one of its chains instead",
        ));
    }
    let current = current.id;
    remove_device(state, current)?;
    insert_device(state, target, Some(0), None, device)
}

pub(super) fn external_mut(
    state: &mut ProjectState,
    device: DeviceId,
) -> Result<&mut ExternalDevice, CoreError> {
    match &mut device_mut(state, device)?.kind {
        DeviceKind::External(external) => Ok(external),
        DeviceKind::Stock(_) | DeviceKind::Container(_) => Err(CoreError::NotAPlugin(device.get())),
    }
}

/// Stores a parameter the device does not hold yet. Its value starts unset, so the plugin's
/// state still decides it.
pub(super) fn register_param(
    external: &mut ExternalDevice,
    id: u32,
    new_param: Option<PluginParamInfo>,
) -> Result<(), CoreError> {
    if external.params.contains_key(&id) {
        return Ok(());
    }
    let info = new_param
        .filter(|info| info.id == id)
        .ok_or(ParamError::Unknown(ParamId::Plugin(id)))?;
    external
        .params
        .insert(id, ExternalParam { info, value: None });
    Ok(())
}

pub(super) fn pin_param(
    external: &mut ExternalDevice,
    param: ParamId,
    new_param: Option<PluginParamInfo>,
) -> Result<(), CoreError> {
    let ParamId::Plugin(id) = param else {
        return Err(ParamError::WrongDevice(param).into());
    };
    register_param(external, id, new_param)?;
    if external.pinned_params.contains(&id) {
        return Ok(());
    }
    if external.pinned_params.len() >= MAX_PINNED_PARAMS {
        return Err(CoreError::TooManyPinned(MAX_PINNED_PARAMS));
    }
    external.pinned_params.push(id);
    Ok(())
}

pub(super) fn load_state(external: &mut ExternalDevice, sha256: String) {
    external.state.sha256 = Some(sha256);
    external.state.load = external.state.load.saturating_add(1);
    for id in external.params.keys().copied().collect::<Vec<_>>() {
        if let Some(param) = external.params.get_mut(&id) {
            param.value = None;
        }
    }
}

/// Moves a device within its chain, or into `target`. Sidechains name the device by ID, so they
/// follow it.
pub(super) fn move_device(
    state: &mut ProjectState,
    device: DeviceId,
    index: usize,
    target: Option<DeviceTarget>,
) -> Result<(), CoreError> {
    let owner = chain_owner(state, device)?;
    let target = target.unwrap_or(owner);
    let changes_chain = target != owner;
    if changes_chain {
        if state.devices[&device].category() == DeviceCategory::Generator {
            return Err(CoreError::InvalidChain(
                "an instrument stays in its place; replace it, or remove it with its chain",
            ));
        }
        if is_inside(state, target, device)? {
            return Err(CoreError::InvalidChain(
                "a container cannot go inside itself",
            ));
        }
    }
    let chain = chain_mut(state, target)?;
    let last_index = if changes_chain {
        chain.len()
    } else {
        chain.len() - 1
    };
    if index > last_index {
        return Err(CoreError::IndexOutOfRange {
            index,
            len: chain.len(),
        });
    }
    chain_mut(state, owner)?.retain(|id| *id != device);
    chain_mut(state, target)?.insert(index, device);
    Ok(())
}

/// Whether the chain of `target` is somewhere in `container`.
fn is_inside(
    state: &ProjectState,
    mut target: DeviceTarget,
    container: DeviceId,
) -> Result<bool, CoreError> {
    while let DeviceTarget::Chain(chain) = target {
        let holder = container_holding(state, chain)?;
        if holder == container {
            return Ok(true);
        }
        target = chain_owner(state, holder)?;
    }
    Ok(false)
}
