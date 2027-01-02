//! The live plugins of one session. The rack keeps an instance open for every device that
//! wants one and hands out a node each time the engine needs a new one. Nothing here waits
//! for `daw-plugin-main`, except dropping the rack.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use daw_dsp::ProcessConfig;
use daw_model::{DeviceId, EditorState, PluginStateRef};

use crate::blame::Blame;
use crate::format::NodeRequest;
use crate::host::{Message, Open, PluginHost, Reply, next_key};

mod captures;
mod change;
mod editors;
mod replies;
mod slot;

use captures::Captures;
pub use change::{RackChange, RackState};
use slot::{Phase, Slot};

/// How long dropping a rack waits for its plugins to be destroyed.
const CLOSE_DEADLINE: Duration = Duration::from_secs(5);

pub struct PluginRack {
    config: ProcessConfig,
    /// Written while a plugin is being set up.
    marker: Option<PathBuf>,
    /// Where calls into the plugins are recorded, beside the marker.
    blame: Option<Arc<Blame>>,
    replies: Sender<Reply>,
    answers: Receiver<Reply>,
    slots: BTreeMap<DeviceId, Slot>,
    /// Captures and closes the plugin thread had no room for yet, in order.
    outbox: VecDeque<Message>,
    captures: Captures,
    /// How many hung threads have been dealt with.
    hung_seen: usize,
    changes: Vec<RackChange>,
}

impl std::fmt::Debug for PluginRack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginRack")
            .field("devices", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl PluginRack {
    /// A rack whose nodes run at `config`. `marker` is the file that names the plugin being
    /// loaded, for finding it again after a crash.
    #[must_use]
    pub fn new(config: ProcessConfig, marker: Option<PathBuf>) -> Self {
        let (replies, answers) = channel();
        Self {
            config,
            blame: marker.as_deref().and_then(Blame::beside),
            marker,
            replies,
            answers,
            slots: BTreeMap::new(),
            outbox: VecDeque::new(),
            captures: Captures::default(),
            hung_seen: PluginHost::global().replaced(),
            changes: Vec::new(),
        }
    }

    /// Names another file for plugins opened or activated from now on.
    pub fn set_marker(&mut self, marker: Option<PathBuf>) {
        self.blame = marker.as_deref().and_then(Blame::beside);
        self.marker = marker;
    }

    /// The devices that should have a plugin. New ones are opened and the rest closed. The
    /// changes this causes come from the next [`PluginRack::poll`].
    pub fn set_wanted(&mut self, wanted: Vec<NodeRequest>) {
        let mut wanted: BTreeMap<DeviceId, NodeRequest> = wanted
            .into_iter()
            .map(|request| (request.device, request))
            .collect();
        let gone: Vec<DeviceId> = self
            .slots
            .iter()
            .filter(|(device, slot)| {
                wanted
                    .get(device)
                    .is_none_or(|request| slot.is_replaced_by(request))
            })
            .map(|(device, _)| *device)
            .collect();
        let mut titles = BTreeMap::new();
        for device in gone {
            let slot = self.slots.get_mut(&device);
            if let Some(title) = slot.and_then(|slot| slot.editor_title.take()) {
                titles.insert(device, title);
            }
            self.close(device);
        }
        let mut kept = Vec::new();
        for (device, slot) in &mut self.slots {
            if let Some(request) = wanted.remove(device) {
                slot.request = request;
                kept.push(*device);
            }
        }
        for device in kept {
            self.restart_if_inputs_changed(device);
        }
        for (device, request) in wanted {
            self.open(request);
            if let Some(slot) = self.slots.get_mut(&device) {
                slot.editor_title = titles.remove(&device);
            }
        }
        self.send_waiting();
    }

    /// Has a running plugin activated again when other side inputs have a source than it was
    /// activated with. The instance stays, with its state and its window. This is the user's
    /// doing, so it does not count against the restarts a plugin may ask for.
    fn restart_if_inputs_changed(&mut self, device: DeviceId) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        if matches!(slot.phase, Phase::Active { .. })
            && slot.switches_inputs
            && slot.sent_inputs != slot.request.side_inputs
        {
            slot.phase = Phase::Restarting;
            self.changes.push(RackChange::Withdraw { device });
        }
    }

    /// The device now starts from `origin`, which its plugin already has: these are its values.
    /// Without this, the next [`PluginRack::set_wanted`] would load it again.
    pub fn adopt(&mut self, device: DeviceId, origin: PluginStateRef, values: Vec<(u32, f64)>) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        // Every answer still to come was given after the change.
        self.captures.adopt(slot.key, &origin);
        slot.request.origin = origin;
        slot.values = values.into_iter().collect();
    }

    /// Opens a failed device's plugin again.
    pub fn retry(&mut self, device: DeviceId) {
        let Some(request) = self.slots.get(&device).map(|slot| slot.request.clone()) else {
            return;
        };
        self.close(device);
        self.open(request);
        self.send_waiting();
    }

    /// A new engine has none of the nodes handed out so far. Each plugin counts as loading
    /// until its old node is dropped and a new one is ready.
    pub fn engine_replaced(&mut self) {
        for slot in self.slots.values_mut() {
            if matches!(slot.phase, Phase::Active { .. }) {
                slot.phase = Phase::Restarting;
            }
        }
    }

    /// The name of a plugin that lately took, or is taking, far too long over a block.
    #[must_use]
    pub fn slow_plugin(&self) -> Option<String> {
        self.slots.values().find_map(|slot| match &slot.phase {
            Phase::Active { health, .. } if health.take_slow() => Some(slot.request.name.clone()),
            _ => None,
        })
    }

    #[must_use]
    pub fn state(&self, device: DeviceId) -> Option<RackState> {
        let slot = self.slots.get(&device)?;
        let state = match &slot.phase {
            Phase::Loading | Phase::Restarting => RackState::Loading,
            Phase::Active {
                latency_samples,
                note_support,
                ..
            } => RackState::Loaded {
                latency_samples: *latency_samples,
                note_support: *note_support,
                editor: slot.editor,
            },
            Phase::Failed(reason) => RackState::Failed {
                reason: reason.clone(),
            },
        };
        Some(state)
    }

    /// The value a device's parameter had when the plugin opened from `origin` was last
    /// activated.
    #[must_use]
    pub fn value(&self, device: DeviceId, origin: &PluginStateRef, param: u32) -> Option<f64> {
        let slot = self.slots.get(&device)?;
        if slot.request.origin != *origin {
            return None;
        }
        slot.values.get(&param).copied()
    }

    /// Asks a loaded plugin to word the values of `params`; [`PluginRack::texts`] has the
    /// answers after a later [`PluginRack::poll`]. A `None` value means the one the plugin
    /// was activated with. Only values that changed are asked about.
    pub fn show_texts(&mut self, device: DeviceId, params: &[(u32, Option<f64>)]) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        if !slot.can_capture() {
            return;
        }
        let mut values = Vec::new();
        for &(id, value) in params {
            let Some(value) = value.or_else(|| slot.values.get(&id).copied()) else {
                continue;
            };
            if slot.asked_texts.insert(id, value.to_bits()) != Some(value.to_bits()) {
                values.push((id, value));
            }
        }
        if values.is_empty() {
            return;
        }
        self.outbox.push_back(Message::Texts {
            key: slot.key,
            values,
            replies: self.replies.clone(),
        });
        self.send_waiting();
    }

    /// The texts answered so far for a device, by parameter.
    pub fn texts(&self, device: DeviceId) -> impl Iterator<Item = (u32, &str)> {
        self.slots
            .get(&device)
            .into_iter()
            .flat_map(|slot| slot.texts.iter().map(|(id, text)| (*id, text.as_str())))
    }

    fn open(&mut self, request: NodeRequest) {
        let key = next_key();
        let open = Open {
            key,
            request: request.clone(),
            config: self.config,
            marker: self.marker.clone(),
            blame: self.blame.clone(),
            replies: self.replies.clone(),
            offline: false,
        };
        self.slots.insert(
            request.device,
            Slot {
                key,
                sent_inputs: request.side_inputs.clone(),
                switches_inputs: false,
                request,
                generation: key,
                phase: Phase::Loading,
                unsent: Some(Message::Open(Box::new(open))),
                restarts: VecDeque::new(),
                ignore_restarts_until: None,
                loaded: false,
                values: BTreeMap::new(),
                asked_texts: BTreeMap::new(),
                texts: BTreeMap::new(),
                editor: EditorState::Absent,
                editor_title: None,
                edits: VecDeque::new(),
                rescanning: false,
            },
        );
    }

    fn close(&mut self, device: DeviceId) {
        // Queued before the close, so the instance still exists when it is asked.
        self.capture(device);
        let Some(slot) = self.slots.remove(&device) else {
            return;
        };
        self.changes.push(RackChange::Withdraw { device });
        // An instance that was never asked for needs no closing.
        if !matches!(slot.unsent, Some(Message::Open(_))) {
            self.outbox.push_back(Message::Close { key: slot.key });
        }
    }

    fn send_waiting(&mut self) {
        let host = PluginHost::global();
        while let Some(message) = self.outbox.pop_front() {
            if let Err(message) = host.try_send(message) {
                self.outbox.push_front(message);
                break;
            }
        }
        let live: Vec<u64> = self.slots.values().map(|slot| slot.key).collect();
        for (device, slot) in &mut self.slots {
            // Opening waits for the state being captured from the instance it replaces.
            let capturing = matches!(slot.unsent, Some(Message::Open(_)))
                && self.captures.owes(*device, &slot.request.origin, &live);
            if !capturing
                && let Some(message) = slot.unsent.take()
                && let Err(message) = host.try_send(message)
            {
                slot.unsent = Some(message);
            }
        }
    }
}

impl Drop for PluginRack {
    fn drop(&mut self) {
        let devices: Vec<DeviceId> = self.slots.keys().copied().collect();
        for device in devices {
            self.close(device);
        }
        // Nodes waiting in the queue retire now.
        self.changes.clear();
        while self.answers.try_recv().is_ok() {}
        self.send_waiting();
        if let Err(error) = PluginHost::global().flush(Instant::now() + CLOSE_DEADLINE) {
            tracing::warn!(%error, "could not close the session's plugins");
        }
    }
}
