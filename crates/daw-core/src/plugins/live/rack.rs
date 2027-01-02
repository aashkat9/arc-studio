//! Telling the rack which plugins the project wants, and hearing what it did with them.

use super::LivePlugins;
use super::blame::disabled_file;
use super::captures::Reading;
use crate::engine::EngineHandle;
use crate::plugins::states::{MAX_STATE_BYTES, PluginStateStore, check_size};
use crate::{CoreError, plugin_catalog};
use daw_audio::{NodeRequest, PluginNode, PluginRack, RackChange, RackState, offline_config};
use daw_model::{
    AudioEvent, DeviceId, DeviceInstance, DeviceKind, ExternalDevice, ExternalDeviceStatus,
    PluginInfo, ProjectState,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What it takes to create the plugin of a third-party device.
pub(crate) fn node_request(
    device: &DeviceInstance,
    external: &ExternalDevice,
    info: &PluginInfo,
    state: Option<Arc<[u8]>>,
    side_inputs: Vec<u32>,
) -> NodeRequest {
    NodeRequest {
        device: device.id,
        name: external.plugin_name.clone(),
        bundle: info.bundle_path.clone(),
        plugin_id: external.plugin_id.clone(),
        category: external.category,
        state,
        origin: external.state.clone(),
        params: external
            .params
            .iter()
            .filter_map(|(id, param)| Some((*id, param.value?)))
            .collect(),
        side_inputs,
        has_editor: info.has_gui,
    }
}

/// The side inputs of a device that have a source, in order. A bypassed device keeps them.
pub(crate) fn connected_inputs(state: &ProjectState, device: DeviceId) -> Vec<u32> {
    let mut ports: Vec<u32> = state
        .routing
        .sidechains
        .iter()
        .filter(|edge| edge.to_device == device)
        .map(|edge| edge.port)
        .collect();
    ports.sort_unstable();
    ports
}

impl LivePlugins {
    pub(crate) fn play(&self) -> bool {
        self.play
    }

    pub(crate) fn set_play(&mut self, play: bool) {
        self.play = play;
        self.stale = true;
    }

    pub(crate) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// The session has a new engine, which has no plugin nodes yet.
    pub(crate) fn engine_replaced(&mut self) {
        if let Some(rack) = self.rack.as_mut() {
            rack.engine_replaced();
        }
    }

    /// Picks up a scan made since the catalog was last read.
    pub(crate) fn reread_catalog(&mut self) {
        self.catalog = None;
        self.stale = true;
    }

    /// Tells the rack what the project wants and passes on to the engine what the rack has
    /// for it.
    pub(crate) fn update(
        &mut self,
        engine: &mut EngineHandle,
        state: &ProjectState,
        states: &PluginStateStore,
    ) -> Result<(), CoreError> {
        if self.stale {
            self.stale = false;
            self.tell_rack(state, states);
        }
        self.show_texts(state);
        if self.apply_changes(Some(&mut *engine)) {
            engine.sync(state)?;
        }
        Ok(())
    }

    /// Takes what the rack has to say. Returns whether the engine has to be synced. Without
    /// an engine a ready node is dropped, and the rack makes another later.
    pub(super) fn apply_changes(&mut self, mut engine: Option<&mut EngineHandle>) -> bool {
        let Some(rack) = self.rack.as_mut() else {
            return false;
        };
        let mut sync = false;
        for change in rack.poll() {
            match change {
                RackChange::Ready {
                    device,
                    node,
                    generation,
                    params,
                } => {
                    if let Some(engine) = engine.as_deref_mut() {
                        engine.controller().offer_plugin_node(
                            device,
                            PluginNode {
                                processor: node,
                                generation,
                                params,
                            },
                        );
                        sync = true;
                    }
                }
                RackChange::Withdraw { device } => {
                    if let Some(engine) = engine.as_deref_mut() {
                        engine.controller().withdraw_plugin_node(device);
                        sync = true;
                    }
                }
                RackChange::NoteSupport { device, support } => {
                    if let Some(engine) = engine.as_deref_mut() {
                        engine.controller().note_plugin_support(device, support);
                        sync = true;
                    }
                }
                RackChange::Captured {
                    device,
                    name,
                    origin,
                    state,
                } => match check_size(state.len() as u64, MAX_STATE_BYTES) {
                    Ok(()) => {
                        let reading = self
                            .readings
                            .iter_mut()
                            .find(|reading| reading.device == device && reading.origin == origin);
                        // It may hold a preset, which must not replace the state before it.
                        if let Some(reading) = reading {
                            reading.state = Some(state);
                            reading.captured = true;
                        } else {
                            self.captures.insert((device, origin), state);
                        }
                    }
                    Err(error) => self.events.push(AudioEvent::PluginStateNotSaved {
                        name,
                        reason: error.to_string(),
                    }),
                },
                RackChange::CaptureFailed { name, reason, .. } => {
                    self.events
                        .push(AudioEvent::PluginStateNotSaved { name, reason });
                }
                RackChange::Lost => self.stale = true,
                RackChange::Dirty => self.dirty = true,
                RackChange::EditorClosed { device } => self.closed_editors.push(device),
                RackChange::Rescanned {
                    device,
                    origin,
                    read_at,
                    values,
                    state,
                } => {
                    let earlier = self
                        .readings
                        .iter()
                        .position(|reading| reading.device == device)
                        .map(|index| self.readings.swap_remove(index));
                    let state = state
                        .filter(|state| check_size(state.len() as u64, MAX_STATE_BYTES).is_ok());
                    self.readings.push(Reading {
                        device,
                        captured: earlier
                            .is_some_and(|reading| reading.captured && reading.origin == origin),
                        origin,
                        read_at,
                        values,
                        state,
                    });
                }
                RackChange::Key {
                    device,
                    key,
                    pressed,
                } => self.events.push(AudioEvent::PluginKey {
                    device,
                    key,
                    pressed,
                }),
                RackChange::EditorFailed { name, reason } => {
                    self.events
                        .push(AudioEvent::PluginEditorFailed { name, reason });
                }
                RackChange::Failed { name, reason, .. } => {
                    self.events.push(AudioEvent::PluginFailed { name, reason });
                }
            }
        }
        sync
    }

    fn tell_rack(&mut self, state: &ProjectState, states: &PluginStateStore) {
        let devices: Vec<(&DeviceInstance, &ExternalDevice)> = state
            .devices
            .values()
            .filter_map(|device| match &device.kind {
                DeviceKind::External(external) => Some((device, external)),
                DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
            })
            .collect();
        let before = std::mem::take(&mut self.left_out);
        if devices.is_empty() && self.rack.is_none() {
            return;
        }
        let mut wanted = Vec::new();
        for (device, external) in devices {
            let status = match self.request_for(state, device, external, states) {
                Ok(request) => {
                    wanted.push(request);
                    continue;
                }
                Err(status) => status,
            };
            let reason = match &status {
                // Turned off by the user, so nothing to tell.
                ExternalDeviceStatus::Disabled { .. } if !self.play => None,
                ExternalDeviceStatus::Disabled { reason, .. }
                | ExternalDeviceStatus::Failed { reason } => Some(reason.clone()),
                ExternalDeviceStatus::Missing => {
                    Some("it is not installed or not scanned".to_owned())
                }
                ExternalDeviceStatus::Loading | ExternalDeviceStatus::Loaded { .. } => None,
            };
            if let Some(reason) = reason
                && before.get(&device.id) != Some(&status)
            {
                self.events.push(AudioEvent::PluginFailed {
                    name: external.plugin_name.clone(),
                    reason,
                });
            }
            self.left_out.insert(device.id, status);
        }
        let rate = state.project_sample_rate;
        self.rack
            .get_or_insert_with(|| {
                let marker = self.writes_marker.then(|| self.marker.clone());
                PluginRack::new(offline_config(rate), marker)
            })
            .set_wanted(wanted);
    }

    /// The request for a device's plugin, or why it gets none.
    fn request_for(
        &mut self,
        state: &ProjectState,
        device: &DeviceInstance,
        external: &ExternalDevice,
        states: &PluginStateStore,
    ) -> Result<NodeRequest, ExternalDeviceStatus> {
        if !self.play {
            return Err(ExternalDeviceStatus::Disabled {
                reason: "plugins are off".to_owned(),
                crashed: false,
            });
        }
        if self.disabled.contains(&device.id) {
            return Err(ExternalDeviceStatus::Disabled {
                reason: format!(
                    "it crashed Arc, so it is off; delete {} to try it again",
                    disabled_file(&self.marker).display()
                ),
                crashed: true,
            });
        }
        let info = self
            .catalog
            .get_or_insert_with(plugin_catalog)
            .find(external.format, &external.plugin_id)
            .ok_or(ExternalDeviceStatus::Missing)?;
        let captured = self.captures.get(&(device.id, external.state.clone()));
        let saved = match &external.state.sha256 {
            _ if captured.is_some() => captured.map(Arc::clone),
            None => None,
            Some(sha256) => {
                Some(
                    states
                        .share(sha256)
                        .ok_or_else(|| ExternalDeviceStatus::Failed {
                            reason: "its saved state is missing".to_owned(),
                        })?,
                )
            }
        };
        let side_inputs = connected_inputs(state, device.id);
        Ok(node_request(device, external, info, saved, side_inputs))
    }

    /// What every third-party device is doing.
    pub(crate) fn statuses(
        &self,
        state: &ProjectState,
    ) -> BTreeMap<DeviceId, ExternalDeviceStatus> {
        let mut statuses = self.left_out.clone();
        let Some(rack) = &self.rack else {
            return statuses;
        };
        for device in state.devices.keys() {
            let status = match rack.state(*device) {
                Some(RackState::Loading) => ExternalDeviceStatus::Loading,
                Some(RackState::Loaded {
                    latency_samples,
                    note_support,
                    editor,
                }) => ExternalDeviceStatus::Loaded {
                    latency_samples,
                    note_support,
                    editor,
                },
                Some(RackState::Failed { reason }) => ExternalDeviceStatus::Failed { reason },
                None => continue,
            };
            statuses.insert(*device, status);
        }
        statuses
    }

    /// The name of a plugin that is still loading.
    pub(crate) fn loading(&self, state: &ProjectState) -> Option<String> {
        let rack = self.rack.as_ref()?;
        state
            .devices
            .iter()
            .find(|(id, _)| rack.state(**id) == Some(RackState::Loading))
            .and_then(|(_, device)| match &device.kind {
                DeviceKind::External(external) => Some(external.plugin_name.clone()),
                DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
            })
    }

    pub(crate) fn take_events(&mut self) -> Vec<AudioEvent> {
        std::mem::take(&mut self.events)
    }
}
