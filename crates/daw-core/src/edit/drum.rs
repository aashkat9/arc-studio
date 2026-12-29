//! Edits to the pads and layers of a Drum Kit.

use super::MAX_NOTE;
use super::clip::register_asset;
use super::device::device_mut;
use super::non_empty;
use crate::error::CoreError;
use crate::media::import::ImportedAsset;
use daw_model::{
    AssetId, DRUM_MAX_LAYERS, DeviceId, DeviceKind, DrumKit, ModelError, Pad, PadLayer, ParamError,
    ProjectState, StockDevice,
};
use std::path::Path;

/// The asset and file name of a sound imported for a pad.
fn pad_sound(
    state: &mut ProjectState,
    path: &Path,
    imported: Option<ImportedAsset>,
) -> (AssetId, String) {
    let asset = match imported {
        Some(ImportedAsset::New { asset, .. }) => register_asset(state, asset),
        Some(ImportedAsset::Existing(id)) => id,
        None => unreachable!("the session imports the file before it gets to a pad"),
    };
    let file = path.file_name().unwrap_or_default();
    (asset, file.to_string_lossy().into_owned())
}

/// Puts the imported sound on a pad as its only layer. A filled pad keeps its settings.
pub(super) fn set_pad(
    state: &mut ProjectState,
    device: DeviceId,
    note: u8,
    path: &Path,
    name: Option<String>,
    imported: Option<ImportedAsset>,
) -> Result<(), CoreError> {
    let (asset, file) = pad_sound(state, path, imported);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = non_empty(name.unwrap_or_else(|| stem.into_owned()))?;
    let layers = vec![PadLayer {
        asset,
        file,
        from: 1,
    }];
    let pads = &mut drum_kit_mut(state, device)?.pads;
    let pad = match pads.get(&note) {
        Some(old) => Pad {
            name,
            layers,
            ..old.clone()
        },
        None => Pad {
            name,
            layers,
            gain_db: 0.0,
            pan: 0.0,
            tune_semitones: 0.0,
            choke: 0,
            start: 0.0,
            length: 1.0,
            decay_s: 0.0,
            gate: false,
        },
    };
    pads.insert(note, pad);
    Ok(())
}

pub(super) fn swap_pads(
    state: &mut ProjectState,
    device: DeviceId,
    from: u8,
    to: u8,
) -> Result<(), CoreError> {
    if to > MAX_NOTE {
        return Err(ModelError::MidiValueOutOfRange {
            field: "note",
            value: to,
            min: 0,
            max: MAX_NOTE,
        }
        .into());
    }
    let pads = &mut drum_kit_mut(state, device)?.pads;
    let moved = pads.remove(&from).ok_or(ParamError::EmptyPad(from))?;
    if let Some(other) = pads.insert(to, moved) {
        pads.insert(from, other);
    }
    Ok(())
}

/// The softest velocity a new hardest layer of `pad` can start at, `wanted` when given.
pub(crate) fn new_layer_start(pad: &Pad, note: u8, wanted: Option<u8>) -> Result<u8, CoreError> {
    let top = pad.layers.last().map_or(0, |layer| layer.from);
    // The upper half of the hardest layer's range.
    let half = top + (128_u8.saturating_sub(top) / 2);
    let from = wanted.unwrap_or(half);
    if pad.layers.len() >= DRUM_MAX_LAYERS || from <= top || from > 127 {
        return Err(CoreError::NoRoomForLayer(note));
    }
    Ok(from)
}

pub(super) fn add_layer(
    state: &mut ProjectState,
    device: DeviceId,
    note: u8,
    path: &Path,
    from: Option<u8>,
    imported: Option<ImportedAsset>,
) -> Result<(), CoreError> {
    let (asset, file) = pad_sound(state, path, imported);
    let pad = drum_kit_mut(state, device)?
        .pads
        .get_mut(&note)
        .ok_or(ParamError::EmptyPad(note))?;
    let from = new_layer_start(pad, note, from)?;
    pad.layers.push(PadLayer { asset, file, from });
    Ok(())
}

/// The filled pad on `note`, which has a layer at `layer`.
pub(super) fn layered_pad(
    state: &mut ProjectState,
    device: DeviceId,
    note: u8,
    layer: usize,
) -> Result<&mut Pad, CoreError> {
    let pad = drum_kit_mut(state, device)?
        .pads
        .get_mut(&note)
        .ok_or(ParamError::EmptyPad(note))?;
    if layer >= pad.layers.len() {
        return Err(CoreError::NoSuchLayer { note, layer });
    }
    Ok(pad)
}

/// Moves where a layer starts, between its neighbours. The softest one stays at 1.
pub(super) fn split_layers(pad: &mut Pad, layer: usize, from: u8) {
    if layer == 0 {
        return;
    }
    let lowest = pad.layers[layer - 1].from.saturating_add(1);
    let highest = pad.layer_top(layer);
    pad.layers[layer].from = from.clamp(lowest, highest.max(lowest));
}

/// The settings of a Drum Kit device.
pub(crate) fn drum_kit_mut(
    state: &mut ProjectState,
    device: DeviceId,
) -> Result<&mut DrumKit, CoreError> {
    match &mut device_mut(state, device)?.kind {
        DeviceKind::Stock(StockDevice::DrumKit(kit)) => Ok(kit),
        _ => Err(CoreError::NotADrumKit(device.get())),
    }
}
