//! Which device sits in which pool slot: the processors to keep, build and retire.

use std::collections::{BTreeMap, BTreeSet};
use std::mem;

use daw_dsp::{DrumKitProcessor, PadAudio, ProcessConfig};
use daw_model::{
    DeviceId, DeviceKind, DrumKit, ParamId, ProjectState, StockDevice, TrackId, get_param,
    param_descriptors,
};

use super::ProcessorFactory;
use super::mirror::{Mirror, MirrorSlot, PluginValues, Plugins, PoolDevice, stored_values};
use crate::error::EngineError;
use crate::graph::{PoolSlot, Schedule, SwapPacket};
use crate::media::AssetCache;

/// A pool never has fewer slots than this once it has grown, so adding devices one by one does
/// not regrow it every time.
pub(super) const MIN_GROWN_POOL_SLOTS: usize = 16;

/// The devices that run on each track and then the master, and every device that needs a
/// processor.
pub(super) type DeviceChains = (Vec<Vec<DeviceId>>, Wanted);

pub(super) type Wanted = BTreeMap<DeviceId, PoolDevice>;

pub(super) fn device_chains(
    state: &ProjectState,
    track_ids: &[TrackId],
    plugins: &Plugins,
) -> Result<DeviceChains, EngineError> {
    let mut chains = Vec::with_capacity(track_ids.len() + 1);
    let mut wanted = BTreeMap::new();
    for chain in track_ids
        .iter()
        .map(|id| &state.tracks[id].device_chain)
        .chain([&state.master.device_chain])
    {
        let mut devices = Vec::new();
        for device_id in chain {
            let device = state.devices.get(device_id).ok_or_else(|| {
                EngineError::InvalidProject(format!("a chain uses missing device {device_id}"))
            })?;
            let pool_device = match &device.kind {
                DeviceKind::Stock(stock) => PoolDevice::Stock(stock.clone()),
                // Without a node it is left out of the chain, which stands in for it: an
                // effect passes audio through and a generator is silent.
                DeviceKind::External(_) => {
                    let Some(node) = plugins.get(device_id) else {
                        continue;
                    };
                    PoolDevice::Plugin(PluginValues {
                        generation: node.generation,
                        params: stored_values(state, *device_id).unwrap_or_default(),
                        note_support: node.note_support,
                    })
                }
            };
            // A bypassed device keeps its processor in the pool, so it comes back with its
            // filter memory and still takes parameter edits, but it is not in any chain.
            wanted.insert(*device_id, pool_device);
            if device.bypassed {
                continue;
            }
            devices.push(*device_id);
        }
        chains.push(devices);
    }
    Ok((chains, wanted))
}

/// The pool size that holds every used slot. A pool that has to grow at least doubles.
pub(super) fn grown_pool_size(used: &BTreeSet<usize>, current: usize) -> usize {
    let required = used.iter().next_back().map_or(0, |highest| highest + 1);
    if required <= current {
        return current;
    }
    required.max(current * 2).max(MIN_GROWN_POOL_SLOTS)
}

/// The packet that takes the audio thread from the running schedule to `schedule`.
pub(super) fn build_packet(
    schedule: Schedule,
    slots: SlotAssignment,
    grown_pool: Option<Vec<PoolSlot>>,
) -> SwapPacket {
    let mut packet = SwapPacket::new(Box::new(schedule));
    packet.grown_pool = grown_pool;
    // A removed device's slot is not listed when a new device takes it over: the install
    // already retires what was there.
    let removed_slots: Vec<usize> = slots
        .freed
        .iter()
        .filter(|slot| !slots.used.contains(slot))
        .copied()
        .collect();
    packet.retired_slots = Vec::with_capacity(slots.new_slots.len() + removed_slots.len());
    packet.new_slots = slots.new_slots;
    packet.removed_slots = removed_slots;
    packet.param_updates = slots.param_updates;
    packet
}

pub(super) struct SlotAssignment {
    pub(super) mirror_slots: BTreeMap<DeviceId, MirrorSlot>,
    pub(super) used: BTreeSet<usize>,
    pub(super) freed: Vec<usize>,
    pub(super) new_slots: Vec<(usize, PoolSlot)>,
    pub(super) param_updates: Vec<(usize, Vec<(ParamId, f64)>)>,
    pub(super) removed: Vec<DeviceId>,
}

/// Keeps the processor of every device that is still wanted with the same kind, builds the
/// others, and works out which slots are no longer needed.
pub(super) fn assign_slots(
    mirror: &Mirror,
    wanted: &Wanted,
    plugins: &Plugins,
    config: ProcessConfig,
    assets: &AssetCache,
    make_processor: &mut ProcessorFactory<'_>,
) -> Result<SlotAssignment, EngineError> {
    let mut assignment = SlotAssignment {
        mirror_slots: BTreeMap::new(),
        used: BTreeSet::new(),
        freed: Vec::new(),
        new_slots: Vec::new(),
        param_updates: Vec::new(),
        removed: Vec::new(),
    };

    for (device_id, device) in wanted {
        let Some(old) = mirror.slots.get(device_id) else {
            continue;
        };
        let changed = match (&old.device, device) {
            (PoolDevice::Stock(old), PoolDevice::Stock(new))
                if mem::discriminant(old) == mem::discriminant(new) && same_sounds(old, new) =>
            {
                changed_params(old, new)
            }
            (PoolDevice::Plugin(old), PoolDevice::Plugin(new))
                if old.generation == new.generation =>
            {
                changed_values(&old.params, &new.params)
            }
            _ => continue,
        };
        assignment.used.insert(old.slot);
        if !changed.is_empty() {
            assignment.param_updates.push((old.slot, changed));
        }
        assignment.mirror_slots.insert(
            *device_id,
            MirrorSlot {
                slot: old.slot,
                device: device.clone(),
                latency: old.latency,
            },
        );
    }

    for (device_id, old) in &mirror.slots {
        if assignment.mirror_slots.contains_key(device_id) {
            continue;
        }
        assignment.freed.push(old.slot);
        assignment.removed.push(*device_id);
    }

    for (device_id, device) in wanted {
        if assignment.mirror_slots.contains_key(device_id) {
            continue;
        }
        let slot = (0..)
            .find(|candidate| !assignment.used.contains(candidate))
            .expect("there is always a free slot index");
        assignment.used.insert(slot);

        // A Drum Kit is built here, where the audio of its pads is.
        let mut processor = match device.stock() {
            Some(StockDevice::DrumKit(kit)) => {
                Box::new(DrumKitProcessor::new(kit, &pad_audio(kit, assets)?))
            }
            stock => make_processor(*device_id, stock),
        };
        // A plugin's node was activated with the values of that time, which may be old.
        if let (PoolDevice::Plugin(new), Some(node)) = (device, plugins.get(device_id)) {
            let changed = changed_values(&node.params, &new.params);
            if !changed.is_empty() {
                assignment.param_updates.push((slot, changed));
            }
        }
        processor.prepare(config);
        let latency = processor.latency_samples();
        assignment.new_slots.push((slot, PoolSlot::new(processor)));
        assignment.mirror_slots.insert(
            *device_id,
            MirrorSlot {
                slot,
                device: device.clone(),
                latency,
            },
        );
    }
    Ok(assignment)
}

/// Whether the processor of `old` can go on playing `new`. A Drum Kit's processor holds the
/// sounds of its pads, so it is kept only while they stay the same.
///
/// shortcut: a new sound on one pad rebuilds the processor, which cuts what is ringing. Swap
/// the buffer inside the running processor if the cut is heard.
pub(super) fn same_sounds(old: &StockDevice, new: &StockDevice) -> bool {
    let (StockDevice::DrumKit(old), StockDevice::DrumKit(new)) = (old, new) else {
        return true;
    };
    let sounds = |kit: &DrumKit| {
        kit.pads
            .iter()
            .map(|(note, pad)| (*note, pad.layers.clone()))
            .collect::<Vec<_>>()
    };
    sounds(old) == sounds(new)
}

pub(super) fn pad_audio(kit: &DrumKit, assets: &AssetCache) -> Result<PadAudio, EngineError> {
    kit.pads
        .iter()
        .map(|(note, pad)| {
            let layers = pad.layers.iter().map(|layer| {
                assets
                    .pad(layer.asset)
                    .ok_or(EngineError::MissingAsset(layer.asset))
            });
            Ok((*note, layers.collect::<Result<Vec<_>, EngineError>>()?))
        })
        .collect()
}

/// The plugin values of `new` that differ from `old`.
pub(super) fn changed_values(
    old: &BTreeMap<u32, f64>,
    new: &BTreeMap<u32, f64>,
) -> Vec<(ParamId, f64)> {
    new.iter()
        .filter(|(id, value)| old.get(*id) != Some(*value))
        .map(|(id, value)| (ParamId::Plugin(*id), *value))
        .collect()
}

/// The parameters of `new` that differ from `old`, with their values.
pub(super) fn changed_params(old: &StockDevice, new: &StockDevice) -> Vec<(ParamId, f64)> {
    param_descriptors(new)
        .into_iter()
        .filter_map(|descriptor| {
            let value = get_param(new, descriptor.id)?;
            if get_param(old, descriptor.id) == Some(value) {
                return None;
            }
            Some((descriptor.id, value))
        })
        .collect()
}
