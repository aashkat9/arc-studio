//! The control thread's picture of what the pool holds.

use std::collections::BTreeMap;

use daw_model::{DeviceId, DeviceKind, NoteMode, NoteSupport, ProjectState, StockDevice};

#[derive(Debug, Clone)]
pub(crate) struct MirrorSlot {
    pub(crate) slot: usize,
    /// What the processor in the slot has been given so far.
    pub(crate) device: PoolDevice,
    pub(crate) latency: u32,
}

/// A third-party plugin's node, as the control thread knows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginValues {
    /// Tells one node of a device from the next.
    pub(crate) generation: u64,
    /// Parameter values the node has, by parameter ID.
    pub(crate) params: BTreeMap<u32, f64>,
    /// What the plugin says it can do with notes.
    pub(crate) note_support: NoteSupport,
}

/// The third-party devices that have a node, in the pool or ready for it.
pub(crate) type Plugins = BTreeMap<DeviceId, PluginValues>;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PoolDevice {
    Stock(StockDevice),
    Plugin(PluginValues),
}

impl PoolDevice {
    pub(super) fn stock(&self) -> Option<&StockDevice> {
        match self {
            PoolDevice::Stock(stock) => Some(stock),
            PoolDevice::Plugin(_) => None,
        }
    }
}

/// The parameter values the project sets on a third-party device. `None` for other devices.
pub(super) fn stored_values(state: &ProjectState, device: DeviceId) -> Option<BTreeMap<u32, f64>> {
    let DeviceKind::External(external) = &state.devices.get(&device)?.kind else {
        return None;
    };
    Some(
        external
            .params
            .iter()
            .filter_map(|(id, param)| Some((*id, param.value?)))
            .collect(),
    )
}

/// The control thread's picture of the pool.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mirror {
    pub(crate) slots: BTreeMap<DeviceId, MirrorSlot>,
    pub(crate) pool_size: usize,
}

/// How overlapping notes reach the processor of `device`.
pub(super) fn note_mode(state: &ProjectState, id: DeviceId, device: &PoolDevice) -> NoteMode {
    let PoolDevice::Plugin(values) = device else {
        return NoteSupport::Overlapping.mode(None);
    };
    let setting = match state.devices.get(&id).map(|device| &device.kind) {
        Some(DeviceKind::External(external)) => external.overlapping_notes,
        _ => None,
    };
    values.note_support.mode(setting)
}
