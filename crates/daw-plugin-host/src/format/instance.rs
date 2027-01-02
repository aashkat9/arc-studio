//! The main-thread half of one plugin instance, in any format.

use std::rc::Rc;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Instant;

use daw_dsp::ProcessConfig;
use daw_model::NoteSupport;

use crate::PluginHostError;
use crate::clap::instance::ClapInstance;
use crate::format::{Activation, EditorKind, Module, NodeRequest, Processor};
#[cfg(target_os = "linux")]
use crate::platform::Ready;
use crate::platform::{ResizeHints, Size, WindowId};
use crate::requests::{MainRequests, SharedRequests};
use crate::vst3::instance::Vst3Backend;

pub(crate) enum Backend {
    Clap(ClapInstance),
    Vst3(Vst3Backend),
}

impl Backend {
    pub(crate) fn create(
        module: &Module,
        request: &NodeRequest,
        offline: bool,
        main: Rc<MainRequests>,
        shared: Arc<SharedRequests>,
    ) -> Result<Self, PluginHostError> {
        match module {
            Module::Clap(module) => {
                ClapInstance::create(module, request, offline, main, shared).map(Self::Clap)
            }
            Module::Vst3(module) => {
                Vst3Backend::create(*module, request, offline, main, shared).map(Self::Vst3)
            }
        }
    }

    pub(crate) fn activate(
        &mut self,
        config: ProcessConfig,
        params: &[(u32, f64)],
        side_inputs: &[u32],
    ) -> Result<Activation, PluginHostError> {
        match self {
            Self::Clap(instance) => instance.activate(config, params, side_inputs),
            Self::Vst3(instance) => instance.activate(config, params, side_inputs),
        }
    }

    /// Only for an active plugin.
    pub(crate) fn note_support(&mut self) -> NoteSupport {
        match self {
            Self::Clap(instance) => instance.note_support(),
            Self::Vst3(instance) => instance.note_support(),
        }
    }

    pub(crate) fn deactivate(&mut self, processor: Processor) {
        match (self, processor) {
            (Self::Clap(instance), Processor::Clap(processor)) => instance.deactivate(processor),
            (Self::Vst3(instance), Processor::Vst3(processor)) => instance.deactivate(processor),
            // Never happens. The instance stays active rather than get the other format's.
            (Self::Clap(_), Processor::Vst3(_)) | (Self::Vst3(_), Processor::Clap(_)) => {
                tracing::error!("a processor reached a plugin of the other format");
            }
        }
    }

    /// `Ok(None)` when the plugin cannot save its state, and so was not asked.
    pub(crate) fn save_state(&mut self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Clap(instance) => instance.save_state(),
            Self::Vst3(instance) => instance.save_state(),
        }
    }

    /// The value of every parameter that can be set.
    pub(crate) fn param_values(&mut self) -> Vec<(u32, f64)> {
        match self {
            Self::Clap(instance) => instance.param_values(),
            Self::Vst3(instance) => instance.param_values(),
        }
    }

    pub(crate) fn value_text(&mut self, id: u32, value: f64) -> Option<String> {
        match self {
            Self::Clap(instance) => instance.value_text(id, value),
            Self::Vst3(instance) => instance.value_text(id, value),
        }
    }

    pub(crate) fn main_thread_callback(&mut self) {
        match self {
            Self::Clap(instance) => instance.main_thread_callback(),
            Self::Vst3(instance) => instance.main_thread_callback(),
        }
    }

    pub(crate) fn timer_fired(&mut self, id: u32) {
        match self {
            Self::Clap(instance) => instance.timer_fired(id),
            Self::Vst3(instance) => instance.timer_fired(id),
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn fd_ready(&mut self, fd: i32, ready: Ready) {
        match self {
            Self::Clap(instance) => instance.fd_ready(fd, ready),
            // Its descriptors are in run loops, not in `MainRequests`.
            Self::Vst3(_) => {}
        }
    }

    /// Whether the plugin has an editor this system can show.
    pub(crate) fn has_editor(&self) -> bool {
        match self {
            Self::Clap(instance) => instance.has_editor(),
            Self::Vst3(instance) => instance.has_editor(),
        }
    }

    /// A floating editor is shown too. A failure leaves nothing open.
    pub(crate) fn create_editor(&mut self, title: &str) -> Result<EditorKind, String> {
        match self {
            Self::Clap(instance) => instance.create_editor(title),
            Self::Vst3(instance) => instance.create_editor(),
        }
    }

    /// Puts an embedded editor into `window` and shows it. Returns the size it has from then
    /// on, when that may differ from before.
    pub(crate) fn attach_editor(&mut self, window: WindowId) -> Result<Option<Size>, String> {
        match self {
            Self::Clap(instance) => instance.attach_editor(window).map(|()| None),
            Self::Vst3(instance) => instance.attach_editor(window),
        }
    }

    /// Whether the plugin is a Windows one that runs through a bridge.
    pub(crate) fn is_bridged(&self) -> bool {
        match self {
            Self::Clap(_) => false,
            Self::Vst3(instance) => instance.is_bridged(),
        }
    }

    /// Destroys an editor that never got to be open, without hiding it first.
    pub(crate) fn discard_editor(&mut self) {
        match self {
            Self::Clap(instance) => instance.discard_editor(),
            Self::Vst3(instance) => instance.close_editor(),
        }
    }

    /// Hides an open editor, then destroys it.
    pub(crate) fn destroy_editor(&mut self) {
        match self {
            Self::Clap(instance) => instance.destroy_editor(),
            Self::Vst3(instance) => instance.close_editor(),
        }
    }

    pub(crate) fn set_editor_scale(&mut self, scale: f64) {
        match self {
            Self::Clap(instance) => instance.set_editor_scale(scale),
            Self::Vst3(instance) => instance.set_editor_scale(scale),
        }
    }

    pub(crate) fn editor_size(&mut self) -> Option<Size> {
        match self {
            Self::Clap(instance) => instance.editor_size(),
            Self::Vst3(instance) => instance.editor_size(),
        }
    }

    /// `false` when the editor refuses the size.
    pub(crate) fn set_editor_size(&mut self, size: Size) -> bool {
        match self {
            Self::Clap(instance) => instance.set_editor_size(size),
            Self::Vst3(instance) => instance.set_editor_size(size),
        }
    }

    /// The size nearest to `size` that the editor would take.
    pub(crate) fn adjust_editor_size(&mut self, size: Size) -> Option<Size> {
        match self {
            Self::Clap(instance) => instance.adjust_editor_size(size),
            Self::Vst3(instance) => instance.adjust_editor_size(size),
        }
    }

    pub(crate) fn can_resize_editor(&mut self) -> bool {
        match self {
            Self::Clap(instance) => instance.can_resize_editor(),
            Self::Vst3(instance) => instance.can_resize_editor(),
        }
    }

    /// How the user may resize the editor, `None` for not at all.
    pub(crate) fn resize_hints(&mut self) -> Option<ResizeHints> {
        match self {
            Self::Clap(instance) => instance.resize_hints(),
            Self::Vst3(instance) => instance.resize_hints(),
        }
    }

    // The timers and descriptors that only an open window of a VST3 plugin has.

    #[cfg(target_os = "linux")]
    pub(crate) fn window_timer_due(&self) -> Option<Instant> {
        match self {
            Self::Clap(_) => None,
            Self::Vst3(instance) => instance.window_timer_due(),
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn run_window_timers(&self, now: Instant) {
        if let Self::Vst3(instance) = self {
            instance.run_window_timers(now);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn window_fds(&self) -> Vec<i32> {
        match self {
            Self::Clap(_) => Vec::new(),
            Self::Vst3(instance) => instance.window_fds(),
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn window_fd_ready(&self, fd: i32) {
        if let Self::Vst3(instance) = self {
            instance.window_fd_ready(fd);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn forget_window_fd(&self, fd: i32) {
        if let Self::Vst3(instance) = self {
            instance.forget_window_fd(fd);
        }
    }
}
