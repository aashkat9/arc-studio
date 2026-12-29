//! What running plugins say about themselves: the states they saved and the values they show.

use super::LivePlugins;
use crate::engine::EngineHandle;
use crate::plugins::states::PluginStateStore;
use crate::{CoreError, plugin_catalog};
use daw_model::{
    DeviceId, DeviceKind, ExternalDevice, PluginParamInfo, PluginStateRef, ProjectState,
};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A value sent to a plugin may take this long to show when the plugin is read.
const SETTLE_TIME: Duration = Duration::from_millis(200);

/// What a plugin had when it said that its values changed.
#[derive(Debug)]
pub(crate) struct Reading {
    pub(crate) device: DeviceId,
    /// The state the plugin was opened from.
    pub(crate) origin: PluginStateRef,
    pub(super) read_at: Instant,
    pub(crate) values: Vec<(u32, f64)>,
    /// `None` when the plugin cannot save its state.
    pub(crate) state: Option<Arc<[u8]>>,
    /// Whether somebody asked for the plugin's state meanwhile, so that `state` answers that too.
    pub(super) captured: bool,
}

impl LivePlugins {
    pub(crate) fn take_readings(&mut self) -> Vec<Reading> {
        std::mem::take(&mut self.readings)
    }

    /// Whether everything done to the device had reached its plugin when it was read.
    pub(crate) fn is_settled(&self, reading: &Reading) -> bool {
        self.changed
            .get(&reading.device)
            .into_iter()
            .chain(&self.synced)
            .all(|changed| *changed + SETTLE_TIME <= reading.read_at)
    }

    pub(crate) fn read_again(&mut self, reading: Reading) {
        if let Some(rack) = self.rack.as_mut() {
            rack.rescan(reading.device);
        }
        self.keep_capture(reading);
    }

    /// The reading says nothing new, except to whoever asked for the plugin's state.
    pub(crate) fn keep_capture(&mut self, reading: Reading) {
        if let Some(state) = reading.state
            && reading.captured
        {
            self.captures
                .insert((reading.device, reading.origin), state);
        }
    }

    /// The device's plugin already has the state that the project now names.
    pub(crate) fn adopt(
        &mut self,
        device: DeviceId,
        origin: PluginStateRef,
        values: Vec<(u32, f64)>,
    ) {
        self.shown.retain(|(shown, _), _| *shown != device);
        if let Some(rack) = self.rack.as_mut() {
            rack.adopt(device, origin, values);
        }
    }

    /// One of the device's values changed just now.
    pub(crate) fn note_change(&mut self, device: DeviceId) {
        self.changed.insert(device, Instant::now());
    }

    /// The plugins may be about to get other values.
    pub(crate) fn note_sync(&mut self) {
        self.synced = Some(Instant::now());
    }

    pub(crate) fn shown(&self, device: DeviceId, param: u32) -> Option<f64> {
        self.shown.get(&(device, param)).copied()
    }

    pub(crate) fn show_value(&mut self, device: DeviceId, param: u32, value: f64) {
        self.shown.insert((device, param), value);
    }

    pub(crate) fn forget_shown(&mut self, device: DeviceId, param: u32) {
        self.shown.remove(&(device, param));
    }

    pub(crate) fn forget_all_shown(&mut self) {
        self.shown.clear();
    }

    /// What is known about a parameter, if it can be set.
    pub(crate) fn param_info(
        &mut self,
        external: &ExternalDevice,
        param: u32,
    ) -> Option<PluginParamInfo> {
        let info = match external.params.get(&param) {
            Some(stored) => &stored.info,
            None => self
                .catalog
                .get_or_insert_with(plugin_catalog)
                .find(external.format, &external.plugin_id)?
                .params
                .iter()
                .find(|info| info.id == param)?,
        };
        (!info.read_only).then(|| info.clone())
    }

    pub(crate) fn dirty(&self) -> bool {
        self.dirty
    }

    pub(crate) fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// The device now starts from a newly loaded state, so nothing captured before counts.
    pub(crate) fn forget_capture(&mut self, device: DeviceId, origin: &PluginStateRef) {
        self.captures.remove(&(device, origin.clone()));
    }

    pub(crate) fn forget_captures(&mut self) {
        self.captures.clear();
    }

    pub(crate) fn request_captures(&mut self) {
        if let Some(rack) = self.rack.as_mut() {
            rack.request_captures();
        }
    }

    /// Asks every plugin for its state and waits for the answers until `deadline`.
    pub(crate) fn capture_now(&mut self, engine: Option<&mut EngineHandle>, deadline: Instant) {
        if let Some(rack) = self.rack.as_mut() {
            rack.request_captures();
            rack.wait_captures(deadline);
        }
        self.apply_changes(engine);
    }

    /// The value a plugin had for a parameter that the project does not set.
    pub(crate) fn value(
        &self,
        device: DeviceId,
        origin: &PluginStateRef,
        param: u32,
    ) -> Option<f64> {
        self.rack.as_ref()?.value(device, origin, param)
    }

    /// The captured state of each device that has one for the state it now starts from.
    pub(crate) fn captured(&self, state: &ProjectState) -> BTreeMap<DeviceId, Arc<[u8]>> {
        state
            .devices
            .values()
            .filter_map(|device| {
                let DeviceKind::External(external) = &device.kind else {
                    return None;
                };
                let capture = self.captures.get(&(device.id, external.state.clone()))?;
                Some((device.id, Arc::clone(capture)))
            })
            .collect()
    }

    /// What to write to a project file: each captured state takes the place of the one the
    /// device started from. The project in memory keeps its own, so undo still works.
    pub(crate) fn written<'a>(
        &self,
        state: &'a ProjectState,
        states: &'a PluginStateStore,
    ) -> Result<(Cow<'a, ProjectState>, Cow<'a, PluginStateStore>), CoreError> {
        let captured = self.captured(state);
        if captured.is_empty() {
            return Ok((Cow::Borrowed(state), Cow::Borrowed(states)));
        }
        let mut state = state.clone();
        let mut states = states.clone();
        for (device, bytes) in captured {
            let sha256 = states.insert(bytes.to_vec())?;
            if let Some(instance) = state.devices.get_mut(&device)
                && let DeviceKind::External(external) = &mut instance.kind
            {
                external.state.sha256 = Some(sha256);
            }
        }
        Ok((Cow::Owned(state), Cow::Owned(states)))
    }

    /// Has the rack word the values of the pinned parameters.
    pub(super) fn show_texts(&mut self, state: &ProjectState) {
        let Some(rack) = self.rack.as_mut() else {
            return;
        };
        for device in state.devices.values() {
            let DeviceKind::External(external) = &device.kind else {
                continue;
            };
            let pinned: Vec<(u32, Option<f64>)> = external
                .pinned_params
                .iter()
                .map(|id| {
                    let shown = self.shown.get(&(device.id, *id)).copied();
                    let stored = external.params.get(id).and_then(|param| param.value);
                    (*id, shown.or(stored))
                })
                .collect();
            rack.show_texts(device.id, &pinned);
        }
    }

    /// The texts of the pinned parameters that the plugins have answered.
    pub(crate) fn texts(&self, state: &ProjectState) -> BTreeMap<(DeviceId, u32), String> {
        let Some(rack) = &self.rack else {
            return BTreeMap::new();
        };
        let mut texts = BTreeMap::new();
        for device in state.devices.values() {
            let DeviceKind::External(external) = &device.kind else {
                continue;
            };
            texts.extend(
                rack.texts(device.id)
                    .filter(|(id, _)| external.pinned_params.contains(id))
                    .map(|(id, text)| ((device.id, id), text.to_owned())),
            );
        }
        texts
    }
}
