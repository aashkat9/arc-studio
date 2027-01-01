//! Bringing the engine in line with the project, by swap or by single change.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use daw_dsp::{AudioProcessor, create_processor};
use daw_model::{
    ChainId, DeviceId, GroupId, NoteSupport, ParamId, ProjectState, StockDevice, TempoMap, TrackId,
    set_param,
};
use rtrb::{Consumer, RingBuffer};

use super::{EngineController, PluginNode};
use crate::compile::{Mirror, Planned, PluginValues, Plugins, PoolDevice, plan_swap};
use crate::engine::TAP_RING_SAMPLES;
use crate::engine::command::EngineCommand;
use crate::error::EngineError;
use crate::media::AssetCache;
use crate::meter::{MeterBank, MeterLayout};

type BoxedFactory = Box<dyn FnMut(&StockDevice) -> Box<dyn AudioProcessor> + Send>;

/// The third-party nodes and test processors the next sync uses.
#[derive(Default)]
pub(super) struct PluginNodes {
    /// Plugin nodes for the next sync.
    offered: BTreeMap<DeviceId, PluginNode>,
    /// Plugins whose node the next sync takes out.
    withdrawn: BTreeSet<DeviceId>,
    pub(super) custom_factory: Option<BoxedFactory>,
    /// What plugins said about notes after their node was made.
    note_support: BTreeMap<DeviceId, NoteSupport>,
}

/// What the last sync that was queued produced: the control side's picture of the engine.
pub(super) struct Committed {
    pub(super) mirror: Mirror,
    pub(super) layout: MeterLayout,
    pub(super) meters: Arc<MeterBank>,
    pub(super) tempo_map: TempoMap,
    pub(super) length_samples: u64,
    pub(super) latency_samples: u64,
}

impl Committed {
    /// A silent engine, before the first sync.
    ///
    /// # Panics
    ///
    /// Never in practice: the built in default tempo is valid.
    pub(super) fn silent() -> Self {
        Self {
            mirror: Mirror::default(),
            layout: MeterLayout::default(),
            meters: Arc::new(MeterBank::new(1)),
            tempo_map: TempoMap::constant(daw_model::DEFAULT_BPM)
                .expect("the default tempo is valid"),
            length_samples: 0,
            latency_samples: 0,
        }
    }
}

impl EngineController {
    /// Puts a third-party device's node in the engine with the next
    /// [`EngineController::sync`].
    pub fn offer_plugin_node(&mut self, device: DeviceId, node: PluginNode) {
        self.nodes.withdrawn.remove(&device);
        // The new node is asked again.
        self.nodes.note_support.remove(&device);
        self.nodes.offered.insert(device, node);
    }

    /// A plugin changed what it says it can do with notes. The next
    /// [`EngineController::maintain`] makes the engine follow.
    pub fn note_plugin_support(&mut self, device: DeviceId, support: NoteSupport) {
        self.nodes.note_support.insert(device, support);
        self.needs_resync = true;
    }

    /// Takes a third-party device's node out with the next [`EngineController::sync`]. It is
    /// dropped once the audio thread has let go of it.
    pub fn withdraw_plugin_node(&mut self, device: DeviceId) {
        self.nodes.offered.remove(&device);
        self.nodes.withdrawn.insert(device);
    }

    /// The plugins that have a node, in the pool or waiting for it.
    fn plugins(&self) -> Plugins {
        let mut plugins: Plugins = self
            .committed
            .mirror
            .slots
            .iter()
            .filter(|(device, _)| !self.nodes.withdrawn.contains(device))
            .filter_map(|(device, slot)| match &slot.device {
                PoolDevice::Plugin(values) => Some((*device, values.clone())),
                PoolDevice::Stock(_) => None,
            })
            .collect();
        for (device, node) in &self.nodes.offered {
            let values = PluginValues {
                generation: node.generation,
                params: node.params.clone(),
                note_support: node.processor.note_support(),
            };
            plugins.insert(*device, values);
        }
        for (device, support) in &self.nodes.note_support {
            if let Some(values) = plugins.get_mut(device) {
                values.note_support = *support;
            }
        }
        plugins
    }

    /// Compiles the project against what the engine is running and queues the swap. Devices
    /// that stay keep their processors, and their changed parameters are sent as events. When
    /// the command queue is full, nothing changes and the next [`EngineController::maintain`]
    /// tries again.
    ///
    /// # Errors
    ///
    /// Returns an [`EngineError`] when the project cannot be compiled.
    pub fn sync(&mut self, state: &ProjectState, assets: &AssetCache) -> Result<(), EngineError> {
        // Checked before any offered node is taken: a packet that cannot be queued would drop it.
        if self.commands.slots() == 0 {
            self.needs_resync = true;
            return Ok(());
        }
        let plugins = self.plugins();
        let mut taps: Vec<(DeviceId, Consumer<f32>)> = Vec::new();
        let planned = {
            let offered = &mut self.nodes.offered;
            let custom = &mut self.nodes.custom_factory;
            let mut make = |device_id: DeviceId, device: Option<&StockDevice>| {
                let Some(device) = device else {
                    return offered
                        .remove(&device_id)
                        .expect("a plugin without a node in the pool has one offered")
                        .processor;
                };
                if let Some(factory) = custom.as_mut() {
                    return factory(device);
                }
                if !matches!(device, StockDevice::ParametricEq(_)) {
                    return create_processor(device, None);
                }
                let (producer, consumer) = RingBuffer::new(TAP_RING_SAMPLES);
                taps.push((device_id, consumer));
                create_processor(device, Some(producer))
            };
            plan_swap(
                &self.committed.mirror,
                state,
                assets,
                &self.armed,
                &plugins,
                self.config,
                &mut make,
            )?
        };

        let Planned {
            packet,
            mirror,
            layout,
            meters,
            length_samples,
            latency_samples,
            removed,
            stream_regions,
        } = planned;
        // The plan goes first, so the chunks the new schedule needs are loading by the time the
        // audio thread starts using it.
        self.disk.send_plan(
            &stream_regions,
            self.config.sample_rate as u32,
            self.queue.loop_range,
        );
        if self.commands.push(EngineCommand::Swap(packet)).is_err() {
            self.needs_resync = true;
            return Ok(());
        }

        self.disk.set_regions(stream_regions);
        self.committed = Committed {
            mirror,
            layout,
            meters,
            tempo_map: state.tempo_map.clone(),
            length_samples,
            latency_samples,
        };
        self.needs_resync = false;
        // What is left was offered for a device the project no longer has.
        self.nodes.offered.clear();
        self.nodes.withdrawn.clear();
        // The mirror holds them now.
        self.nodes.note_support.clear();

        for device in removed {
            self.spectra.remove(device);
        }
        for (device, samples) in taps {
            self.spectra
                .add(device, samples, self.config.sample_rate as f32);
        }
        Ok(())
    }

    /// Sets the tracks armed for recording. They take effect with the next
    /// [`EngineController::sync`].
    pub fn set_armed(&mut self, armed: BTreeSet<TrackId>) {
        self.armed = armed;
    }

    /// Sets one device parameter now. When the queue is full the change is not lost: it is in
    /// the project state, and the next [`EngineController::maintain`] sends it with a swap.
    pub fn set_param(&mut self, device: DeviceId, param: ParamId, value: f64) {
        // A device the engine does not have (not synced yet) needs nothing now:
        // the next compile builds it from the project state.
        let Some(slot) = self.committed.mirror.slots.get_mut(&device) else {
            return;
        };
        let mut updated = slot.device.clone();
        match (&mut updated, param) {
            // Checked first, so a value the model rejects never reaches the audio thread.
            (PoolDevice::Stock(stock), _) => {
                if let Err(error) = set_param(stock, param, value) {
                    tracing::warn!(?device, ?param, value, %error, "rejected a parameter change");
                    return;
                }
            }
            // The model checked it against the plugin's range.
            (PoolDevice::Plugin(values), ParamId::Plugin(id)) => {
                values.params.insert(id, value);
            }
            (PoolDevice::Plugin(_), _) => return,
        }
        let command = EngineCommand::SetParam {
            device,
            param,
            value,
        };
        if self.commands.push(command).is_err() {
            self.needs_resync = true;
            return;
        }
        slot.device = updated;
    }

    /// A plugin changed one of its own parameters, so it is not told.
    pub fn note_plugin_param(&mut self, device: DeviceId, param: u32, value: f64) {
        if let Some(slot) = self.committed.mirror.slots.get_mut(&device)
            && let PoolDevice::Plugin(values) = &mut slot.device
        {
            values.params.insert(param, value);
        }
    }

    /// Moves a track's fader and pan now. A full queue is made up for by the next maintenance.
    pub fn set_track_mixer(&mut self, track: TrackId, gain_db: f32, pan: f32) {
        if !self.committed.layout.tracks.contains_key(&track) {
            self.needs_resync = true;
            return;
        }
        let command = EngineCommand::SetTrackMixer {
            track,
            gain_db,
            pan,
        };
        if self.commands.push(command).is_err() {
            self.needs_resync = true;
        }
    }

    /// Moves a group's fader and pan now, like [`EngineController::set_track_mixer`].
    pub fn set_group_mixer(&mut self, group: GroupId, gain_db: f32, pan: f32) {
        if !self.committed.layout.groups.contains_key(&group) {
            self.needs_resync = true;
            return;
        }
        let command = EngineCommand::SetGroupMixer {
            group,
            gain_db,
            pan,
        };
        if self.commands.push(command).is_err() {
            self.needs_resync = true;
        }
    }

    /// Moves a chain's fader and pan now. A full queue is made up for by the next maintenance.
    pub fn set_chain_mixer(&mut self, chain: ChainId, gain_db: f32, pan: f32) {
        // Its container may be bypassed. The next compile that has the chain reads the values
        // from the project state.
        if !self.committed.layout.chains.contains_key(&chain) {
            return;
        }
        let command = EngineCommand::SetChainMixer {
            chain,
            gain_db,
            pan,
        };
        if self.commands.push(command).is_err() {
            self.needs_resync = true;
        }
    }

    /// Moves the master fader now.
    pub fn set_master_gain(&mut self, gain_db: f32) {
        if self
            .commands
            .push(EngineCommand::SetMasterGain { gain_db })
            .is_err()
        {
            self.needs_resync = true;
        }
    }

    /// Clears every processor's history and the delay lines, without moving the transport.
    pub fn reset(&mut self) {
        if self.commands.push(EngineCommand::Reset).is_err() {
            self.needs_resync = true;
        }
    }
}
