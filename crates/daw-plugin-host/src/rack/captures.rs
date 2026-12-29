//! Asking the rack's plugins for their state.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use daw_model::{DeviceId, PluginStateRef};

use crate::host::Message;

use super::{PluginRack, RackChange};

/// Captures asked for and not answered yet, for one instance.
struct Asked {
    device: DeviceId,
    origin: PluginStateRef,
    name: String,
    pending: u32,
}

/// The captures the rack is waiting for. Kept after an instance is closed, until the answer is in.
#[derive(Default)]
pub(super) struct Captures {
    /// By instance key.
    asked: BTreeMap<u64, Asked>,
    /// Set when an answer did not come in time, so the next wait does not repeat it.
    stalled: bool,
}

impl Captures {
    pub(super) fn ask(&mut self, key: u64, device: DeviceId, origin: PluginStateRef, name: &str) {
        self.asked
            .entry(key)
            .or_insert_with(|| Asked {
                device,
                origin,
                name: name.to_owned(),
                pending: 0,
            })
            .pending += 1;
    }

    /// Counts one answer and says whose it is: the device, the state it was opened from and the
    /// plugin's name. `None` when nothing was asked of that instance.
    fn answered(&mut self, key: u64) -> Option<(DeviceId, PluginStateRef, String)> {
        let asked = self.asked.get_mut(&key)?;
        asked.pending -= 1;
        let whose = (asked.device, asked.origin.clone(), asked.name.clone());
        if asked.pending == 0 {
            self.asked.remove(&key);
        }
        Some(whose)
    }

    /// Whether there is an answer still worth waiting for.
    fn is_waiting(&self) -> bool {
        !self.asked.is_empty() && !self.stalled
    }

    /// Stops waiting until something answers, and names what did not.
    fn give_up(&mut self) -> Vec<(DeviceId, String)> {
        self.stalled = true;
        self.asked
            .values()
            .map(|asked| (asked.device, asked.name.clone()))
            .collect()
    }

    /// The plugin thread answered something, so it is worth waiting again.
    pub(super) fn heard(&mut self) {
        self.stalled = false;
    }

    /// The instance now starts from `origin`, and so does every answer still to come.
    pub(super) fn adopt(&mut self, key: u64, origin: &PluginStateRef) {
        if let Some(asked) = self.asked.get_mut(&key) {
            asked.origin = origin.clone();
        }
    }

    /// Whether a closed instance, one not in `live`, still owes the state that `device` is to
    /// be opened from.
    pub(super) fn owes(&self, device: DeviceId, origin: &PluginStateRef, live: &[u64]) -> bool {
        self.asked.iter().any(|(key, asked)| {
            !live.contains(key) && asked.device == device && asked.origin == *origin
        })
    }
}

impl PluginRack {
    /// Asks every loaded plugin for its state. The answers come from [`PluginRack::poll`].
    pub fn request_captures(&mut self) {
        let devices: Vec<DeviceId> = self.slots.keys().copied().collect();
        for device in devices {
            self.capture(device);
        }
        self.send_waiting();
    }

    /// Waits until every capture asked for is answered. One that does not come by `deadline`
    /// is reported as failed, and later calls do not wait again until something answers.
    pub fn wait_captures(&mut self, deadline: Instant) {
        self.send_waiting();
        while self.captures.is_waiting() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            // A full queue is emptied by the plugin thread, so look again soon.
            let step = remaining.min(Duration::from_millis(10));
            match self.answers.recv_timeout(step) {
                Ok(reply) => self.handle(reply),
                Err(_) if remaining.is_zero() => {
                    for (device, name) in self.captures.give_up() {
                        self.changes.push(RackChange::CaptureFailed {
                            device,
                            name,
                            reason: "it did not answer".to_owned(),
                        });
                    }
                }
                Err(_) => {}
            }
            self.send_waiting();
        }
    }

    pub(super) fn capture(&mut self, device: DeviceId) {
        let Some(slot) = self.slots.get(&device) else {
            return;
        };
        if !slot.can_capture() {
            return;
        }
        let origin = slot.request.origin.clone();
        self.captures
            .ask(slot.key, device, origin, &slot.request.name);
        self.outbox.push_back(Message::Capture {
            key: slot.key,
            replies: self.replies.clone(),
        });
    }

    pub(super) fn captured(&mut self, key: u64, state: Result<Option<Vec<u8>>, String>) {
        let Some((device, origin, name)) = self.captures.answered(key) else {
            return;
        };
        match state {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                let state: Arc<[u8]> = bytes.into();
                self.give_to_waiting_open(device, &origin, &state);
                self.changes.push(RackChange::Captured {
                    device,
                    name,
                    origin,
                    state,
                });
            }
            Err(reason) => self.changes.push(RackChange::CaptureFailed {
                device,
                name,
                reason,
            }),
        }
    }

    /// An instance that is waiting to be opened again starts from what was just captured.
    fn give_to_waiting_open(
        &mut self,
        device: DeviceId,
        origin: &PluginStateRef,
        state: &Arc<[u8]>,
    ) {
        let Some(slot) = self.slots.get_mut(&device) else {
            return;
        };
        if let Some(Message::Open(open)) = slot.unsent.as_mut()
            && slot.request.origin == *origin
        {
            open.request.state = Some(Arc::clone(state));
            slot.request.state = Some(Arc::clone(state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: DeviceId = DeviceId::new(1);

    fn origin() -> PluginStateRef {
        PluginStateRef::default()
    }

    #[test]
    fn an_instance_is_waited_for_until_each_ask_is_answered() {
        let mut captures = Captures::default();
        captures.ask(7, DEVICE, origin(), "Gain");
        captures.ask(7, DEVICE, origin(), "Gain");

        assert!(captures.answered(7).is_some());
        assert!(captures.is_waiting());
        assert!(captures.answered(7).is_some());
        assert!(!captures.is_waiting());
        assert!(captures.answered(7).is_none());
    }

    #[test]
    fn giving_up_ends_the_wait_until_something_answers() {
        let mut captures = Captures::default();
        captures.ask(7, DEVICE, origin(), "Gain");

        assert_eq!(captures.give_up(), [(DEVICE, "Gain".to_owned())]);
        assert!(!captures.is_waiting());
        captures.heard();
        assert!(captures.is_waiting());
    }

    #[test]
    fn only_a_closed_instance_owes_the_next_one_its_state() {
        let mut captures = Captures::default();
        captures.ask(7, DEVICE, origin(), "Gain");

        assert!(captures.owes(DEVICE, &origin(), &[]));
        assert!(!captures.owes(DEVICE, &origin(), &[7]));
    }
}
