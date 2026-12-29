//! Edits to devices, device chains and plugin parameters.

use super::Applied;
use super::track_mut;
use crate::error::{CoreError, EntityKind};
use daw_model::{
    DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, ExternalDevice,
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

fn chain_mut(
    state: &mut ProjectState,
    target: DeviceTarget,
) -> Result<&mut Vec<DeviceId>, CoreError> {
    match target {
        DeviceTarget::Master => Ok(&mut state.master.device_chain),
        DeviceTarget::Track(id) => Ok(&mut track_mut(state, id)?.device_chain),
    }
}

pub(crate) fn chain_owner(
    state: &ProjectState,
    device: DeviceId,
) -> Result<DeviceTarget, CoreError> {
    if state.master.device_chain.contains(&device) {
        return Ok(DeviceTarget::Master);
    }
    state
        .tracks
        .iter()
        .find(|(_, track)| track.device_chain.contains(&device))
        .map(|(id, _)| DeviceTarget::Track(*id))
        .ok_or_else(|| CoreError::not_found(EntityKind::Device, device.get()))
}

pub(super) fn remove_device(state: &mut ProjectState, device: DeviceId) -> Result<(), CoreError> {
    let owner = chain_owner(state, device)?;
    chain_mut(state, owner)?.retain(|id| *id != device);
    forget_device(state, device);
    Ok(())
}

/// Drops a device that no chain lists any more, with the sidechains into it.
pub(super) fn forget_device(state: &mut ProjectState, device: DeviceId) {
    state.devices.remove(&device);
    state
        .routing
        .sidechains
        .retain(|tap| tap.to_device != device);
}

pub(super) fn replace_generator(
    state: &mut ProjectState,
    track: TrackId,
    device: DeviceKind,
) -> Result<Applied, CoreError> {
    if device.category() != DeviceCategory::Generator {
        return Err(CoreError::InvalidChain("that device is not a generator"));
    }
    let current = track_mut(state, track)?
        .device_chain
        .first()
        .copied()
        .filter(|id| {
            state
                .devices
                .get(id)
                .is_some_and(|found| found.category() == DeviceCategory::Generator)
        })
        .ok_or(CoreError::InvalidChain(
            "a generator only goes on an instrument track",
        ))?;
    remove_device(state, current)?;
    insert_device(state, DeviceTarget::Track(track), Some(0), None, device)
}

pub(super) fn external_mut(
    state: &mut ProjectState,
    device: DeviceId,
) -> Result<&mut ExternalDevice, CoreError> {
    match &mut device_mut(state, device)?.kind {
        DeviceKind::External(external) => Ok(external),
        DeviceKind::Stock(_) => Err(CoreError::NotAPlugin(device.get())),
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

pub(super) fn move_device(
    state: &mut ProjectState,
    device: DeviceId,
    index: usize,
) -> Result<(), CoreError> {
    let owner = chain_owner(state, device)?;
    let chain = chain_mut(state, owner)?;
    if index >= chain.len() {
        return Err(CoreError::IndexOutOfRange {
            index,
            len: chain.len(),
        });
    }
    chain.retain(|id| *id != device);
    chain.insert(index, device);
    Ok(())
}
