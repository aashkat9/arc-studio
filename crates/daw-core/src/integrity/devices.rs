//! The rules for mixer values, devices, chains and generators.

use super::broken;
use super::scope::Scope;
use crate::error::CoreError;
use daw_model::{
    ChainId, Clip, DRUM_MAX_LAYERS, DeviceCategory, DeviceId, DeviceKind, ExternalDevice,
    GAIN_DB_RANGE, MAX_CONTAINER_DEPTH, MAX_PINNED_PARAMS, PAN_RANGE, ProjectState, StockDevice,
    TrackKind, get_param, param_descriptors,
};
use std::collections::BTreeSet;

/// Edits clamp these values, but `project.json` can be edited by hand.
pub(super) fn check_mixer_values(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    scope.tracks.visit(&state.tracks, |id, track| {
        check_range(track.gain_db, GAIN_DB_RANGE, || {
            format!("track {id} gain_db")
        })?;
        check_range(track.pan, PAN_RANGE, || format!("track {id} pan"))
    })?;
    for (id, group) in &state.groups {
        check_range(group.gain_db, GAIN_DB_RANGE, || {
            format!("group {id} gain_db")
        })?;
        check_range(group.pan, PAN_RANGE, || format!("group {id} pan"))?;
    }
    for (id, row) in &state.sub_tracks {
        check_range(row.gain_db, GAIN_DB_RANGE, || {
            format!("sub-track {id} gain_db")
        })?;
    }
    check_range(state.master.gain_db, GAIN_DB_RANGE, || {
        "master gain_db".to_owned()
    })?;
    scope.clips.visit(&state.clips, |id, clip| {
        let Clip::Audio(clip) = clip else {
            return Ok(());
        };
        check_range(clip.gain_db, GAIN_DB_RANGE, || format!("clip {id} gain_db"))
    })?;
    if scope.routing {
        for send in &state.routing.sends {
            check_range(send.gain_db, GAIN_DB_RANGE, || {
                format!("send {} -> track {} gain_db", send.from, send.to_bus)
            })?;
        }
    }
    scope.chains.visit(&state.chains, |id, chain| {
        check_range(chain.gain_db, GAIN_DB_RANGE, || {
            format!("chain {id} gain_db")
        })?;
        check_range(chain.pan, PAN_RANGE, || format!("chain {id} pan"))
    })
}

/// The name is only built when the check fails, because this runs after every edit.
fn check_range(
    value: f32,
    (min, max): (f32, f32),
    name: impl FnOnce() -> String,
) -> Result<(), CoreError> {
    // `contains` is false for NaN, so non-finite values fail too.
    if (min..=max).contains(&value) {
        return Ok(());
    }
    Err(broken(format!(
        "{} is {value}, outside {min} to {max}",
        name()
    )))
}

pub(super) fn check_devices(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    if scope.device_chains {
        check_chains(state)?;
    }
    scope.devices.visit(&state.devices, |id, device| {
        if device.id != id {
            return Err(broken(format!("device {id} is stored under another id")));
        }
        match &device.kind {
            DeviceKind::Stock(stock) => check_stock_device(state, id, stock),
            DeviceKind::External(external) => check_external_device(id, external),
            // Its chains are walked from the tracks and the master.
            DeviceKind::Container(_) => Ok(()),
        }
    })
}

pub(super) fn check_stock_device(
    state: &ProjectState,
    id: DeviceId,
    stock: &StockDevice,
) -> Result<(), CoreError> {
    if let StockDevice::DrumKit(kit) = stock {
        for (note, pad) in &kit.pads {
            if *note > 127 {
                return Err(broken(format!("device {id} has a pad on note {note}")));
            }
            let starts_at_one = pad.layers.first().is_some_and(|layer| layer.from == 1);
            let ascending = pad.layers.windows(2).all(|two| two[0].from < two[1].from);
            let in_range = pad.layers.iter().all(|layer| layer.from <= 127);
            if pad.layers.len() > DRUM_MAX_LAYERS || !starts_at_one || !ascending || !in_range {
                return Err(broken(format!(
                    "device {id} has wrong velocity layers on note {note}"
                )));
            }
            for layer in &pad.layers {
                if !state.assets.contains_key(&layer.asset) {
                    return Err(broken(format!(
                        "device {id} uses missing asset {}",
                        layer.asset
                    )));
                }
            }
        }
    }
    for descriptor in param_descriptors(stock) {
        let value = get_param(stock, descriptor.id).unwrap_or(f64::NAN);
        let spec = descriptor.spec;
        if !(spec.min..=spec.max).contains(&value) {
            return Err(broken(format!(
                "device {id} parameter {} is {value}, outside {} to {}",
                descriptor.id, spec.min, spec.max
            )));
        }
    }
    Ok(())
}

pub(super) fn check_external_device(
    id: DeviceId,
    external: &ExternalDevice,
) -> Result<(), CoreError> {
    if external.plugin_id.is_empty() {
        return Err(broken(format!("device {id} names no plugin")));
    }
    if let Some(sha256) = &external.state.sha256 {
        let is_hash = sha256.len() == 64
            && sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !is_hash {
            return Err(broken(format!("device {id} has a state with a bad hash")));
        }
    }
    for (key, param) in &external.params {
        let info = &param.info;
        let range_is_sound = info.min.is_finite() && info.max.is_finite() && info.min <= info.max;
        let value_is_sound = param.value.is_none_or(f64::is_finite);
        let step_is_sound = info.step.is_none_or(|step| step.is_finite() && step > 0.0);
        if info.id != *key || !range_is_sound || !step_is_sound || !value_is_sound {
            return Err(broken(format!("device {id} parameter {key} is damaged")));
        }
    }
    let mut pinned = BTreeSet::new();
    for param in &external.pinned_params {
        if !external.params.contains_key(param) || !pinned.insert(*param) {
            return Err(broken(format!(
                "device {id} pins parameter {param}, which it does not hold exactly once"
            )));
        }
    }
    if pinned.len() > MAX_PINNED_PARAMS {
        return Err(broken(format!("device {id} pins too many parameters")));
    }
    Ok(())
}

fn check_chains(state: &ProjectState) -> Result<(), CoreError> {
    let mut walk = Walk {
        state,
        devices: BTreeSet::new(),
        chains: BTreeSet::new(),
    };
    for track in state.tracks.values() {
        let takes_instrument = track.kind == TrackKind::Instrument;
        walk.devices_of(&track.device_chain)?;
        check_generator(state, &track.device_chain, takes_instrument, track_reason)?;
        walk.containers_in(&track.device_chain, 1, takes_instrument)?;
    }
    for group in state.groups.values() {
        walk.devices_of(&group.device_chain)?;
        check_generator(state, &group.device_chain, false, group_reason)?;
        walk.containers_in(&group.device_chain, 1, false)?;
    }
    let master = &state.master.device_chain;
    walk.devices_of(master)?;
    check_generator(state, master, false, track_reason)?;
    walk.containers_in(master, 1, false)?;

    if walk.devices.len() != state.devices.len() {
        return Err(broken("a device is not in any device chain".to_owned()));
    }
    if walk.chains.len() != state.chains.len() {
        return Err(broken("a chain is not in any container".to_owned()));
    }
    Ok(())
}

/// What has been reached so far. An ID is recorded before going into it, so a container
/// inside itself is caught.
struct Walk<'a> {
    state: &'a ProjectState,
    devices: BTreeSet<DeviceId>,
    chains: BTreeSet<ChainId>,
}

impl Walk<'_> {
    /// Every device of one chain exists and is in no other place.
    fn devices_of(&mut self, chain: &[DeviceId]) -> Result<(), CoreError> {
        for device in chain {
            if !self.state.devices.contains_key(device) {
                return Err(broken(format!(
                    "a device chain lists missing device {device}"
                )));
            }
            if !self.devices.insert(*device) {
                return Err(broken(format!("device {device} is in more than one place")));
            }
        }
        Ok(())
    }

    /// Goes into the containers of a checked chain. `depth` is theirs, from 1, which also
    /// bounds the recursion on a damaged file. `on_instrument_track` says that they sit
    /// straight on an instrument track, where an instrument container gives its chains parts.
    fn containers_in(
        &mut self,
        devices: &[DeviceId],
        depth: usize,
        on_instrument_track: bool,
    ) -> Result<(), CoreError> {
        for id in devices {
            let DeviceKind::Container(container) = &self.state.devices[id].kind else {
                continue;
            };
            if depth > MAX_CONTAINER_DEPTH {
                return Err(CoreError::InvalidChain(
                    "containers can be nested 8 deep at most",
                ));
            }
            if container.chains.is_empty() {
                return Err(CoreError::InvalidChain(
                    "a container keeps at least one chain; remove the container instead",
                ));
            }
            let is_instrument = container.category == DeviceCategory::Generator;
            let has_parts = is_instrument && on_instrument_track;
            for chain_id in &container.chains {
                let Some(chain) = self.state.chains.get(chain_id) else {
                    return Err(broken(format!(
                        "device {id} lists missing chain {chain_id}"
                    )));
                };
                if !self.chains.insert(*chain_id) {
                    return Err(broken(format!(
                        "chain {chain_id} is in more than one place"
                    )));
                }
                if chain.part.is_some() != has_parts {
                    return Err(broken(format!(
                        "chain {chain_id} has a part it cannot have, or lacks one"
                    )));
                }
                self.devices_of(&chain.devices)?;
                check_generator(self.state, &chain.devices, is_instrument, chain_reason)?;
                self.containers_in(&chain.devices, depth + 1, false)?;
            }
        }
        Ok(())
    }
}

/// Why a chain has the wrong instruments, by whether it takes one and where they are.
type Reason = fn(bool, &[usize]) -> &'static str;

fn track_reason(takes_generator: bool, positions: &[usize]) -> &'static str {
    match (takes_generator, positions) {
        (false, _) => "a generator only goes on an instrument track",
        (true, []) => {
            "an instrument track always has a generator; change it instead of removing it"
        }
        (true, [_]) => "the generator always comes first",
        (true, _) => {
            "an instrument track has only one generator; change it instead of adding another"
        }
    }
}

fn group_reason(_: bool, _: &[usize]) -> &'static str {
    "a group has effects and no instruments"
}

fn chain_reason(takes_generator: bool, positions: &[usize]) -> &'static str {
    match (takes_generator, positions) {
        (false, _) => "an effect container holds only effects",
        (true, []) => "a chain of an instrument container starts with an instrument",
        (true, [_]) => "the instrument of a chain comes first",
        (true, _) => "a chain of an instrument container has only one instrument",
    }
}

/// A chain that takes a generator has exactly one, first. Other chains have none.
fn check_generator(
    state: &ProjectState,
    chain: &[DeviceId],
    takes_generator: bool,
    reason: Reason,
) -> Result<(), CoreError> {
    let positions: Vec<usize> = chain
        .iter()
        .enumerate()
        .filter(|(_, id)| state.devices[*id].category() == DeviceCategory::Generator)
        .map(|(position, _)| position)
        .collect();
    match (takes_generator, positions.as_slice()) {
        (false, []) | (true, [0]) => Ok(()),
        _ => Err(CoreError::InvalidChain(reason(takes_generator, &positions))),
    }
}
