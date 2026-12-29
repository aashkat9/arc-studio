//! The rules for mixer values, devices, chains and generators.

use super::broken;
use super::scope::Scope;
use crate::error::CoreError;
use daw_model::{
    Clip, DRUM_MAX_LAYERS, DeviceCategory, DeviceId, DeviceKind, ExternalDevice, GAIN_DB_RANGE,
    MAX_PINNED_PARAMS, PAN_RANGE, ProjectState, StockDevice, TrackKind, get_param,
    param_descriptors,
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
                format!("send {} -> {} gain_db", send.from_track, send.to_bus)
            })?;
        }
    }
    Ok(())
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
    if scope.chains {
        check_chains(state)?;
    }
    scope.devices.visit(&state.devices, |id, device| {
        if device.id != id {
            return Err(broken(format!("device {id} is stored under another id")));
        }
        match &device.kind {
            DeviceKind::Stock(stock) => check_stock_device(state, id, stock),
            DeviceKind::External(external) => check_external_device(id, external),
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
    let chains = state
        .tracks
        .values()
        .map(|track| &track.device_chain)
        .chain(std::iter::once(&state.master.device_chain));

    let mut seen = BTreeSet::new();
    for device in chains.flatten() {
        if !state.devices.contains_key(device) {
            return Err(broken(format!(
                "a device chain lists missing device {device}"
            )));
        }
        if !seen.insert(*device) {
            return Err(broken(format!("device {device} is in more than one place")));
        }
    }
    if seen.len() != state.devices.len() {
        return Err(broken("a device is not in any device chain".to_owned()));
    }
    for track in state.tracks.values() {
        check_generator(
            state,
            &track.device_chain,
            track.kind == TrackKind::Instrument,
        )?;
    }
    check_generator(state, &state.master.device_chain, false)
}

/// An instrument track has exactly one generator, first in its chain. Other chains have none.
fn check_generator(
    state: &ProjectState,
    chain: &[DeviceId],
    takes_generator: bool,
) -> Result<(), CoreError> {
    let positions: Vec<usize> = chain
        .iter()
        .enumerate()
        .filter(|(_, id)| state.devices[*id].category() == DeviceCategory::Generator)
        .map(|(position, _)| position)
        .collect();
    let reason = match (takes_generator, positions.as_slice()) {
        (false, []) | (true, [0]) => return Ok(()),
        (false, _) => "a generator only goes on an instrument track",
        (true, []) => {
            "an instrument track always has a generator; change it instead of removing it"
        }
        (true, [_]) => "the generator always comes first",
        (true, _) => {
            "an instrument track has only one generator; change it instead of adding another"
        }
    };
    Err(CoreError::InvalidChain(reason))
}
