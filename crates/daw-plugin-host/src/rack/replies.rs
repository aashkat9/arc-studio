//! What `daw-plugin-main` answers, and what the rack makes of it.

use std::sync::Arc;
use std::time::Instant;

use daw_model::{DeviceId, EditorState};

use crate::host::{Activate, Message, PluginHost, Reply, next_key};

use super::{Captures, Phase, PluginRack, RackChange};

impl PluginRack {
    /// Takes what `daw-plugin-main` has answered. Never waits.
    pub fn poll(&mut self) -> Vec<RackChange> {
        while let Ok(reply) = self.answers.try_recv() {
            self.handle(reply);
        }
        let host = PluginHost::global();
        host.replace_if_hung();
        let hung = host.hung_after(self.hung_seen);
        if !hung.is_empty() {
            self.hung_seen += hung.len();
            self.lose_instances(&hung);
        }
        for (device, slot) in &mut self.slots {
            let failed = matches!(&slot.phase, Phase::Active { health, .. } if health.has_failed());
            if !failed {
                continue;
            }
            let reason = "it stopped working".to_owned();
            slot.phase = Phase::Failed(reason.clone());
            self.changes.push(RackChange::Failed {
                device: *device,
                name: slot.request.name.clone(),
                reason,
            });
        }
        self.send_waiting();
        std::mem::take(&mut self.changes)
    }

    /// Every instance stayed behind on a hung thread. The devices that hung it are failed and
    /// stay so until tried again; the rest are forgotten, to be opened again.
    fn lose_instances(&mut self, hung: &[DeviceId]) {
        // All of it was meant for the old thread.
        self.outbox.clear();
        self.captures = Captures::default();
        let changes = &mut self.changes;
        self.slots.retain(|&device, slot| {
            changes.push(RackChange::Withdraw { device });
            slot.unsent = None;
            slot.editor_title = None;
            slot.editor = EditorState::Absent;
            slot.loaded = false;
            slot.rescanning = false;
            if hung.contains(&device) {
                let reason = "it is not responding; if other plugins do not load either, \
                              restart Arc"
                    .to_owned();
                slot.phase = Phase::Failed(reason.clone());
                changes.push(RackChange::Failed {
                    device,
                    name: slot.request.name.clone(),
                    reason,
                });
                return true;
            }
            matches!(slot.phase, Phase::Failed(_))
        });
        changes.push(RackChange::Lost);
    }

    pub(super) fn handle(&mut self, reply: Reply) {
        self.captures.heard();
        let key = match reply {
            // Answered for closed instances too.
            Reply::Captured { key, state } => return self.captured(key, state),
            Reply::Node { key, .. }
            | Reply::Failed { key, .. }
            | Reply::Dirty { key }
            | Reply::NoteSupport { key, .. }
            | Reply::Texts { key, .. }
            | Reply::Editor { key, .. }
            | Reply::Rescanned { key, .. }
            | Reply::EditorFailed { key, .. }
            | Reply::Key { key, .. }
            | Reply::Retired { key }
            | Reply::RestartRequested { key } => key,
        };
        // An answer about a closed instance is dropped, and its node with it.
        let Some((&device, slot)) = self.slots.iter_mut().find(|(_, slot)| slot.key == key) else {
            return;
        };
        match reply {
            Reply::Node {
                node,
                health,
                params,
                values,
                editor,
                edits,
                switches_inputs,
                ..
            } => {
                slot.loaded = true;
                slot.switches_inputs = switches_inputs;
                slot.values = values.into_iter().collect();
                // Another activation may show them as other text.
                slot.asked_texts.clear();
                slot.editor = editor;
                slot.edits.push_back(edits);
                slot.phase = Phase::Active {
                    health,
                    latency_samples: daw_dsp::AudioProcessor::latency_samples(&*node),
                    note_support: daw_dsp::AudioProcessor::note_support(&*node),
                };
                self.changes.push(RackChange::Ready {
                    device,
                    node,
                    generation: slot.generation,
                    params: params.into_iter().collect(),
                });
                // For an input connected while it was loading.
                self.restart_if_inputs_changed(device);
                self.send_editor(device);
            }
            Reply::Editor { state, .. } => {
                slot.editor = state;
                // Closed by the user or the plugin, so it stays closed.
                if state != EditorState::Open {
                    slot.editor_title = None;
                    self.changes.push(RackChange::EditorClosed { device });
                }
            }
            Reply::Rescanned {
                read_at,
                values,
                state,
                texts_changed,
                ..
            } => {
                slot.rescanning = false;
                if texts_changed {
                    slot.asked_texts.clear();
                }
                self.changes.push(RackChange::Rescanned {
                    device,
                    origin: slot.request.origin.clone(),
                    read_at,
                    values,
                    state: state.map(Arc::from),
                });
            }
            Reply::EditorFailed { reason, .. } => {
                slot.editor_title = None;
                self.changes.push(RackChange::EditorFailed {
                    name: slot.request.name.clone(),
                    reason,
                });
            }
            Reply::Captured { .. } => {}
            Reply::Key { typed, pressed, .. } => self.changes.push(RackChange::Key {
                device,
                key: typed,
                pressed,
            }),
            Reply::Texts { texts, .. } => {
                for (id, text) in texts {
                    match text {
                        Some(text) => slot.texts.insert(id, text),
                        None => slot.texts.remove(&id),
                    };
                }
            }
            Reply::Dirty { .. } => self.changes.push(RackChange::Dirty),
            Reply::NoteSupport { support, .. } => {
                if let Phase::Active { note_support, .. } = &mut slot.phase {
                    *note_support = support;
                    self.changes
                        .push(RackChange::NoteSupport { device, support });
                }
            }
            Reply::Failed { error, .. } => {
                let reason = error.to_string();
                slot.phase = Phase::Failed(reason.clone());
                self.changes.push(RackChange::Failed {
                    device,
                    name: slot.request.name.clone(),
                    reason,
                });
            }
            // Whatever dropped the node, a wanted plugin gets a new one.
            Reply::Retired { .. } => {
                if matches!(slot.phase, Phase::Failed(_)) {
                    return;
                }
                slot.phase = Phase::Loading;
                slot.generation = next_key();
                slot.sent_inputs = slot.request.side_inputs.clone();
                slot.unsent = Some(Message::Activate(Box::new(Activate {
                    key,
                    config: self.config,
                    params: slot.request.params.clone(),
                    side_inputs: slot.sent_inputs.clone(),
                    marker: self.marker.clone(),
                    blame: self.blame.clone(),
                })));
            }
            Reply::RestartRequested { .. } => {
                if !matches!(slot.phase, Phase::Active { .. })
                    || !slot.allow_restart(Instant::now())
                {
                    return;
                }
                slot.phase = Phase::Restarting;
                self.changes.push(RackChange::Withdraw { device });
            }
        }
    }
}
