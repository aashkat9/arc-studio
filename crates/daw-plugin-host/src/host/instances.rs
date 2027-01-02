//! The instances on `daw-plugin-main`, and what a message does to them.

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use daw_dsp::ProcessConfig;
use daw_model::DeviceId;

use crate::PluginHostError;
use crate::blame::{Caller, Mark};
use crate::events::PluginEdits;
use crate::format::Processor;
use crate::format::{Backend, Module, NodeRequest};
use crate::node::{NodeHealth, NodeSetup, PluginAudioNode};
use crate::platform::Windows;
use crate::requests::{MainRequests, SharedRequests};

use super::{Activate, Mailbox, Message, Open, Reply};
use super::{Instance, Instances, Timed};

/// The loading marker, removed again unless the process dies first.
struct Marker(Option<PathBuf>);

impl Marker {
    fn write(file: Option<PathBuf>, device: DeviceId) -> Self {
        if let Some(file) = &file
            && let Err(error) = fs::write(file, device.get().to_string())
        {
            tracing::warn!(%error, "could not write the loading marker");
        }
        Self(file)
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        if let Some(file) = &self.0
            && let Err(error) = fs::remove_file(file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "could not remove the loading marker");
        }
    }
}

impl Instances {
    pub(super) fn handle(&mut self, message: Message) {
        let instance = message.key().and_then(|key| self.live.get(&key));
        // Only loading, activating and reading have to end; `open` times itself.
        let timed = matches!(
            message,
            Message::Activate(_) | Message::Capture { .. } | Message::Rescan { .. }
        );
        let _guard = instance.map(|instance| instance.guard(timed.then_some(&self.busy)));
        match message {
            Message::Open(open) => self.open(*open),
            Message::Activate(activate) => {
                let Activate {
                    key,
                    config,
                    params,
                    side_inputs,
                    marker,
                    blame,
                } = *activate;
                if let Some(instance) = self.live.get_mut(&key) {
                    instance.marker = marker;
                    instance.mark =
                        blame.map(|blame| Mark::new(blame, Caller::Main, instance.device));
                }
                self.activate(key, config, params, &side_inputs);
            }
            Message::Capture { key, replies } => self.capture(key, &replies),
            Message::Texts {
                key,
                values,
                replies,
            } => self.texts(key, &values, &replies),
            Message::Rescan { key } => self.rescan(key),
            Message::OpenEditor { key, title } => self.open_editor(key, &title),
            Message::CloseEditor { key } => self.close_editor(key),
            Message::Close { key } => self.close(key),
            Message::Retire { key, processor } => self.retire(key, processor),
            Message::RestartRequested { key } => self.restart_requested(key),
            Message::Callback { key } => self.callback(key),
            Message::Flush { done } => {
                let _ = done.send(());
            }
        }
    }

    fn open(&mut self, open: Open) {
        let Open {
            key,
            request,
            config,
            marker,
            blame,
            replies,
            offline,
        } = open;
        let mark = blame.map(|blame| Mark::new(blame, Caller::Main, request.device));
        let _running = mark.as_ref().map(Mark::enter);
        let _timed = Timed::start(&self.busy, request.device, &request.bundle);
        let created = {
            let _marker = Marker::write(marker.clone(), request.device);
            self.create(key, &request, marker.clone(), replies.clone(), offline)
        };
        match created {
            Ok(mut instance) => {
                instance.mark = mark;
                self.live.insert(key, instance);
                self.activate(key, config, request.params, &request.side_inputs);
            }
            Err(error) => {
                let _ = replies.send(Reply::Failed { key, error });
            }
        }
    }

    fn create(
        &mut self,
        key: u64,
        request: &NodeRequest,
        marker: Option<PathBuf>,
        replies: Sender<Reply>,
        offline: bool,
    ) -> Result<Instance, PluginHostError> {
        let module = match self.entries.get(&request.bundle) {
            Some(module) => module,
            None => {
                let module = Module::load(&request.bundle).map_err(PluginHostError::Load)?;
                self.entries.entry(request.bundle.clone()).or_insert(module)
            }
        };
        let shared = Arc::new(SharedRequests::new(key, self.mailbox.clone()));
        let requests = Rc::new(MainRequests::default());
        let backend = Backend::create(
            module,
            request,
            offline,
            Rc::clone(&requests),
            Arc::clone(&shared),
        )?;

        Ok(Instance {
            backend,
            requests,
            shared,
            device: request.device,
            bundle: request.bundle.clone(),
            category: request.category,
            editor: None,
            editor_open: Arc::default(),
            marker,
            mark: None,
            editor_record: None,
            replies,
            offline,
            active: false,
            closing: false,
        })
    }

    /// Sends the parameter values, activates, and replies with a node. An instance that cannot
    /// be activated is destroyed.
    fn activate(
        &mut self,
        key: u64,
        config: ProcessConfig,
        params: Vec<(u32, f64)>,
        side_inputs: &[u32],
    ) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        if instance.active || instance.closing {
            return;
        }
        let marker = Marker::write(instance.marker.clone(), instance.device);
        if instance.backend.has_editor() && self.windows.is_none() {
            self.windows = connect_windows();
        }
        match activate(instance, key, config, &params, side_inputs, &self.mailbox) {
            Ok((node, health, edits, switches_inputs)) => {
                instance.active = true;
                let values = instance.backend.param_values();
                let editor = instance.editor_state(self.windows.is_some());
                // Setting a plugin up is not a change the user made.
                instance.requests.take_dirty();
                instance.requests.take_rescan();
                // Before the node can run: a crash from then on is not a crash while loading.
                drop(marker);
                // A caller that gave up drops the node, which retires it.
                let _ = instance.replies.send(Reply::Node {
                    key,
                    node,
                    health,
                    params,
                    values,
                    editor,
                    edits,
                    switches_inputs,
                });
            }
            Err(error) => {
                let _ = instance.replies.send(Reply::Failed { key, error });
                self.remove(key);
            }
        }
    }

    fn capture(&mut self, key: u64, replies: &Sender<Reply>) {
        // A preset chosen before the capture is reported before it, so that nobody takes what
        // is captured for the state before the preset.
        let rescan = self
            .live
            .get(&key)
            .and_then(|instance| instance.requests.rescan_due());
        if rescan.is_some() {
            self.rescan(key);
        }
        let state = match self.live.get_mut(&key) {
            Some(instance) => save_state(instance),
            None => Ok(None),
        };
        let _ = replies.send(Reply::Captured { key, state });
    }

    fn texts(&mut self, key: u64, values: &[(u32, f64)], replies: &Sender<Reply>) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        let texts = values
            .iter()
            .map(|&(id, value)| (id, instance.backend.value_text(id, value)))
            .collect();
        let _ = replies.send(Reply::Texts { key, texts });
    }

    /// Reads everything in one go, so that the values and the state belong together.
    fn rescan(&mut self, key: u64) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        instance.requests.take_rescan();
        let read_at = Instant::now();
        let values = instance.backend.param_values();
        let state = save_state(instance).unwrap_or_else(|error| {
            tracing::warn!(%error, "a plugin did not save its state after a change");
            None
        });
        let _ = instance.replies.send(Reply::Rescanned {
            key,
            read_at,
            values,
            state,
            texts_changed: instance.requests.take_texts_changed(),
        });
    }

    pub(super) fn run_rescans(&mut self) {
        let now = Instant::now();
        let due: Vec<u64> = self
            .live
            .iter()
            .filter(|(_, instance)| {
                let due = instance.requests.rescan_due();
                due.is_some_and(|due| due <= now)
            })
            .map(|(&key, _)| key)
            .collect();
        for key in due {
            let _guard = self
                .live
                .get(&key)
                .map(|instance| instance.guard(Some(&self.busy)));
            self.rescan(key);
        }
    }

    /// Passes on what plugins said changed: their state, or how they take notes.
    pub(super) fn report_changes(&mut self) {
        for (&key, instance) in &mut self.live {
            if instance.requests.take_dirty() {
                let _ = instance.replies.send(Reply::Dirty { key });
            }
            // An inactive one is asked when it is next activated.
            if instance.requests.take_note_support_changed() && instance.active {
                let support = instance.backend.note_support();
                let _ = instance.replies.send(Reply::NoteSupport { key, support });
            }
        }
    }

    fn close(&mut self, key: u64) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        if instance.active {
            instance.closing = true;
            self.close_editor(key);
            return;
        }
        self.remove(key);
    }

    /// Destroys an instance, its editor first.
    fn remove(&mut self, key: u64) {
        self.close_editor(key);
        self.live.remove(&key);
    }

    fn retire(&mut self, key: u64, processor: Box<Processor>) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        instance.backend.deactivate(*processor);
        instance.active = false;
        if instance.closing || instance.offline {
            self.remove(key);
            return;
        }
        let _ = instance.replies.send(Reply::Retired { key });
    }

    fn restart_requested(&mut self, key: u64) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        instance.shared.restart_received();
        let _ = instance.replies.send(Reply::RestartRequested { key });
    }

    fn callback(&mut self, key: u64) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        instance.shared.callback_started();
        instance.backend.main_thread_callback();
    }
}

fn connect_windows() -> Option<Windows> {
    match Windows::connect() {
        Ok(windows) => Some(windows),
        Err(error) => {
            tracing::info!(%error, "plugin editors cannot be opened");
            None
        }
    }
}

fn activate(
    instance: &mut Instance,
    key: u64,
    config: ProcessConfig,
    params: &[(u32, f64)],
    side_inputs: &[u32],
    mailbox: &Mailbox,
) -> Result<(Box<PluginAudioNode>, NodeHealth, PluginEdits, bool), PluginHostError> {
    let activation = instance.backend.activate(config, params, side_inputs)?;
    let caller = if instance.offline {
        Caller::Render
    } else {
        Caller::Audio
    };

    let switches_inputs = activation.switches_inputs;
    let (node, health, edits) = PluginAudioNode::new(NodeSetup {
        mark: instance.mark.as_ref().map(|mark| mark.for_caller(caller)),
        key,
        processor: activation.processor,
        mailbox: mailbox.clone(),
        config,
        receives_midi: activation.receives_midi,
        note_support: activation.note_support,
        has_output: activation.has_output,
        category: instance.category,
        latency: activation.latency,
        editor_open: Arc::clone(&instance.editor_open),
    });
    Ok((node, health, edits, switches_inputs))
}

fn save_state(instance: &mut Instance) -> Result<Option<Vec<u8>>, String> {
    let state = instance.backend.save_state();
    // Some plugins mark themselves dirty while saving, which would never end.
    if !matches!(state, Ok(None)) {
        instance.requests.take_dirty();
    }
    state
}
