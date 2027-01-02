//! The main-thread half of a VST3 instance.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Instant;

use daw_dsp::ProcessConfig;
use daw_model::{DeviceCategory, NoteSupport};
use daw_vst3::{
    ActivateConfig, BusDirection, BusKind, ClassId, RenderMode, Requests, StateSource, ViewSize,
    Vst3Error, Vst3Instance, Vst3Module, Vst3Processor,
};

use crate::PluginHostError;
use crate::format::NodeRequest;
use crate::format::Processor;
use crate::format::{Activation, EditorKind};
use crate::platform::{ResizeHints, Size, WindowId};
use crate::requests::{MainRequests, SharedRequests};
use crate::vst3::processor::Vst3NodeProcessor;

/// The size of a window whose view gives none before it is attached.
const UNKNOWN_SIZE: Size = Size {
    width: 800,
    height: 600,
};

/// How often an open window's plugin is looked at, in milliseconds: about 30 times a second.
const UPDATE_PERIOD_MS: u32 = 33;

pub(crate) struct Vst3Backend {
    instance: Vst3Instance,
    /// Meters and the like, sorted. Each processor gets a copy.
    read_only: Box<[u32]>,
    /// The parameters that have a unit. VST3 keeps it apart from the text of a value.
    units: HashMap<u32, String>,
    category: DeviceCategory,
    /// From the scan, as finding out may build the whole window.
    has_editor: bool,
    /// The timer that runs while the window is open.
    update_timer: Option<u32>,
    attached: bool,
    main: Rc<MainRequests>,
    shared: Arc<SharedRequests>,
}

impl Vst3Backend {
    pub(crate) fn create(
        module: Vst3Module,
        request: &NodeRequest,
        offline: bool,
        main: Rc<MainRequests>,
        shared: Arc<SharedRequests>,
    ) -> Result<Self, PluginHostError> {
        let class: ClassId = request
            .plugin_id
            .parse()
            .map_err(|_| PluginHostError::NotFound)?;
        let mode = if offline {
            RenderMode::Offline
        } else {
            RenderMode::Live
        };
        let wake = Arc::clone(&shared);
        let wake = Arc::new(move || wake.request_callback());
        let mut instance =
            Vst3Instance::create(module, class, mode, wake).map_err(|error| match error {
                Vst3Error::UnknownClass(_) => PluginHostError::NotFound,
                other => PluginHostError::Create(other.to_string()),
            })?;

        // A plugin must never play with default settings because its own could not be restored.
        if let Some(bytes) = &request.state {
            instance
                .load_state(bytes, StateSource::Project)
                .map_err(|error| match error {
                    Vst3Error::State(reason) => PluginHostError::State(reason),
                    other => PluginHostError::State(other.to_string()),
                })?;
        }

        let params = instance.params();
        let mut read_only: Box<[u32]> = params
            .iter()
            .filter(|param| param.read_only)
            .map(|param| param.id)
            .collect();
        read_only.sort_unstable();
        let units = params
            .into_iter()
            .filter(|param| !param.units.is_empty())
            .map(|param| (param.id, param.units))
            .collect();
        Ok(Self {
            instance,
            read_only,
            units,
            category: request.category,
            has_editor: request.has_editor,
            update_timer: None,
            attached: false,
            main,
            shared,
        })
    }

    pub(crate) fn activate(
        &mut self,
        config: ProcessConfig,
        params: &[(u32, f64)],
        side_inputs: &[u32],
    ) -> Result<Activation, PluginHostError> {
        let max_frames = u32::try_from(config.max_block_size)
            .map_err(|_| PluginHostError::Activate("the block is too long".to_owned()))?;
        let activate = ActivateConfig {
            sample_rate: config.sample_rate,
            max_frames,
        };

        let mut activation = self.activate_with(activate, params, side_inputs)?;
        let mut requests = self.instance.update();
        // The latency is read before the plugin has its values, so it may have changed.
        if requests.restart {
            drop(activation.processor);
            activation = self.activate_with(activate, params, side_inputs)?;
            requests = self.instance.update();
        }
        // A plugin that still asks goes to the rack, which limits how often it may.
        self.pass_on(requests);

        let buses = self.instance.buses();
        let has_bus = |kind, direction| {
            buses
                .iter()
                .any(|bus| bus.kind == kind && bus.direction == direction)
        };
        let processor = Vst3NodeProcessor::new(
            activation.processor,
            self.read_only.clone(),
            config.sample_rate,
            activation.tail,
            self.category == DeviceCategory::Generator,
        );
        Ok(Activation {
            processor: Processor::Vst3(processor),
            latency: activation.latency,
            receives_midi: has_bus(BusKind::Event, BusDirection::Input),
            note_support: self.note_support(),
            has_output: has_bus(BusKind::Audio, BusDirection::Output),
            switches_inputs: true,
        })
    }

    /// VST3 notes carry IDs, but a plugin has no way to say that it keeps apart two on one key.
    pub(crate) fn note_support(&self) -> NoteSupport {
        let takes_notes = self
            .instance
            .buses()
            .iter()
            .any(|bus| bus.kind == BusKind::Event && bus.direction == BusDirection::Input);
        if takes_notes {
            NoteSupport::Ids
        } else {
            NoteSupport::None
        }
    }

    /// Activates and hands the plugin its values in calls without audio.
    fn activate_with(
        &mut self,
        config: ActivateConfig,
        params: &[(u32, f64)],
        side_inputs: &[u32],
    ) -> Result<daw_vst3::Activation, PluginHostError> {
        let mut activation = self
            .instance
            .activate(config, side_inputs)
            .map_err(|error| PluginHostError::Activate(error.to_string()))?;
        send_values(&mut activation.processor, params);
        Ok(activation)
    }

    pub(crate) fn deactivate(&mut self, processor: Vst3NodeProcessor) {
        drop(processor);
        if let Err(error) = self.instance.deactivate() {
            tracing::warn!(%error, "could not deactivate a plugin");
        }
    }

    pub(crate) fn save_state(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.instance
            .save_state()
            .map_err(|error| error.to_string())
    }

    pub(crate) fn param_values(&mut self) -> Vec<(u32, f64)> {
        let mut values = self.instance.param_values();
        values.retain(|(id, _)| self.read_only.binary_search(id).is_err());
        values
    }

    pub(crate) fn value_text(&mut self, id: u32, value: f64) -> Option<String> {
        let text = self.instance.value_text(id, value)?;
        match self.units.get(&id) {
            Some(unit) if !text.ends_with(unit.as_str()) => Some(format!("{text} {unit}")),
            _ => Some(text),
        }
    }

    pub(crate) fn main_thread_callback(&mut self) {
        let requests = self.instance.update();
        self.pass_on(requests);
    }

    pub(crate) fn timer_fired(&mut self, id: u32) {
        if self.update_timer == Some(id) {
            self.main_thread_callback();
        }
    }

    pub(crate) fn is_bridged(&self) -> bool {
        self.instance.is_bridged()
    }

    pub(crate) fn has_editor(&self) -> bool {
        self.has_editor
    }

    pub(crate) fn create_editor(&mut self) -> Result<EditorKind, String> {
        self.instance
            .open_editor()
            .map_err(|error| error.to_string())?;
        self.update_timer = Some(self.main.add_timer(UPDATE_PERIOD_MS));
        Ok(EditorKind::Embedded)
    }

    /// Returns the size the view has now that it is attached, if it says.
    pub(crate) fn attach_editor(&mut self, window: WindowId) -> Result<Option<Size>, String> {
        // An X11 window id or an `HWND`.
        self.instance
            .attach_editor(window as usize)
            .map_err(|error| error.to_string())?;
        self.attached = true;
        // A size asked for from inside `attached` is the one returned here.
        let mut requests = self.instance.update();
        requests.editor_size = None;
        self.pass_on(requests);
        Ok(self.instance.editor_size().map(Size::from))
    }

    pub(crate) fn close_editor(&mut self) {
        if let Some(timer) = self.update_timer.take() {
            self.main.remove_timer(timer);
        }
        self.instance.close_editor();
        self.attached = false;
    }

    pub(crate) fn set_editor_scale(&mut self, scale: f64) {
        self.instance.set_editor_scale(scale);
    }

    pub(crate) fn editor_size(&self) -> Option<Size> {
        let size = self.instance.editor_size().map(Size::from);
        // A view may give no size before it is attached.
        size.or((!self.attached).then_some(UNKNOWN_SIZE))
    }

    pub(crate) fn set_editor_size(&mut self, size: Size) -> bool {
        self.instance.set_editor_size(size.into())
    }

    pub(crate) fn adjust_editor_size(&self, size: Size) -> Option<Size> {
        self.instance
            .adjust_editor_size(size.into())
            .map(Size::from)
    }

    pub(crate) fn can_resize_editor(&self) -> bool {
        self.instance.can_resize_editor()
    }

    /// Both directions or none: VST3 has no more to say. Proportions are asked for at each
    /// resize.
    pub(crate) fn resize_hints(&self) -> Option<ResizeHints> {
        self.can_resize_editor().then_some(ResizeHints {
            horizontal: true,
            vertical: true,
            aspect: None,
        })
    }

    /// When the open window's next timer is due.
    #[cfg(target_os = "linux")]
    pub(crate) fn window_timer_due(&self) -> Option<Instant> {
        self.instance.editor_run_loop()?.next_due()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn run_window_timers(&self, now: Instant) {
        if let Some(list) = self.instance.editor_run_loop() {
            list.run_due(now);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn window_fds(&self) -> Vec<i32> {
        self.instance
            .editor_run_loop()
            .map_or_else(Vec::new, daw_vst3::RunLoop::fds)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn window_fd_ready(&self, fd: i32) {
        if let Some(list) = self.instance.editor_run_loop() {
            list.fd_ready(fd);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn forget_window_fd(&self, fd: i32) {
        if let Some(list) = self.instance.editor_run_loop() {
            list.forget_fd(fd);
        }
    }

    fn pass_on(&self, requests: Requests) {
        if let Some(size) = requests.editor_size {
            self.shared.editor.resize(size.into());
        }
        if requests.restart {
            self.shared.request_restart();
        }
        if requests.texts_changed {
            self.main.change_texts();
        }
        if requests.values_changed {
            self.main.request_rescan();
        }
        if requests.dirty {
            self.main.mark_dirty();
        }
        if requests.lost_messages > 0 {
            tracing::warn!(
                count = requests.lost_messages,
                "messages between a plugin's parts were lost"
            );
        }
    }
}

impl From<ViewSize> for Size {
    fn from(size: ViewSize) -> Self {
        Self {
            width: size.width,
            height: size.height,
        }
    }
}

impl From<Size> for ViewSize {
    fn from(size: Size) -> Self {
        Self {
            width: size.width,
            height: size.height,
        }
    }
}

/// Sends `values` without audio, in as many calls as the plugin's lists take.
fn send_values(processor: &mut Vst3Processor, values: &[(u32, f64)]) {
    if values.is_empty() {
        return;
    }
    for &(id, value) in values {
        if !processor.set_param(0, id, value) {
            flush(processor);
            processor.set_param(0, id, value);
        }
    }
    flush(processor);
}

fn flush(processor: &mut Vst3Processor) {
    if let Err(error) = processor.flush() {
        tracing::warn!(%error, "a plugin did not take its values");
    }
}
