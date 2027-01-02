//! The main-thread half of a CLAP instance.

use std::ffi::CString;
use std::rc::Rc;
use std::sync::Arc;

use clack_extensions::audio_ports::PluginAudioPorts;
use clack_extensions::audio_ports_activation::{PluginAudioPortsActivation, SampleSize};
use clack_extensions::gui::PluginGui;
use clack_extensions::latency::PluginLatency;
use clack_extensions::note_ports::{NoteDialect, NotePortInfoBuffer, PluginNotePorts};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
#[cfg(target_os = "linux")]
use clack_extensions::posix_fd::PluginPosixFd;
use clack_extensions::render::{PluginRender, RenderMode};
use clack_extensions::state::PluginState;
use clack_extensions::tail::PluginTail;
use clack_extensions::timer::{PluginTimer, TimerId};
use clack_extensions::voice_info::{PluginVoiceInfo, VoiceInfoFlags};
use clack_host::events::event_types::ParamValueEvent;
use clack_host::events::io::EventBuffer;
use clack_host::prelude::*;
use daw_dsp::ProcessConfig;
use daw_model::brand::APP_NAME;
use daw_model::{DeviceCategory, NoteSupport};

use crate::PluginHostError;
use crate::clap::events::{DiscardEvents, NoteDialectInUse, NoteInput};
use crate::clap::gui;
use crate::clap::handlers::{ArcHost, ClapMain, ClapShared};
use crate::clap::loader::ClapModule;
use crate::clap::ports::MAX_CHANNELS_PER_PORT;
use crate::clap::processor::{ClapProcessor, ClapSetup};
use crate::clap::scan::{can_be_effect, port_channels, side_inputs};
use crate::format::NodeRequest;
use crate::format::Processor;
use crate::format::{Activation, EditorKind};
#[cfg(target_os = "linux")]
use crate::platform::Ready;
use crate::platform::{ResizeHints, Size, WindowId};
use crate::requests::{MainRequests, SharedRequests};
use crate::scan::{MAX_FEATURES, clean};

pub(crate) struct ClapInstance {
    plugin: PluginInstance<ArcHost>,
    input_channels: Vec<u32>,
    output_channels: Vec<u32>,
    /// The input ports beside the main one.
    side_ports: Vec<u32>,
    /// `None` for a plugin whose inputs cannot be switched.
    activation: Option<PluginAudioPortsActivation>,
    notes: NoteInput,
    params: Option<PluginParams>,
    latency: Option<PluginLatency>,
    tail: Option<PluginTail>,
    timer: Option<PluginTimer>,
    #[cfg(target_os = "linux")]
    posix_fd: Option<PluginPosixFd>,
    /// `None` also when the plugin supports nothing this system has.
    gui: Option<PluginGui>,
    state: Option<PluginState>,
    voice_info: Option<PluginVoiceInfo>,
}

impl ClapInstance {
    pub(crate) fn create(
        module: &ClapModule,
        request: &NodeRequest,
        offline: bool,
        main_requests: Rc<MainRequests>,
        shared_requests: Arc<SharedRequests>,
    ) -> Result<Self, PluginHostError> {
        let entry = module.entry();
        let not_found = || PluginHostError::NotFound;
        let plugin_id = CString::new(request.plugin_id.as_str()).map_err(|_| not_found())?;
        let features: Vec<String> = entry
            .get_plugin_factory()
            .and_then(|factory| {
                factory
                    .plugin_descriptors()
                    .find(|descriptor| descriptor.id() == Some(plugin_id.as_c_str()))
                    .map(|descriptor| {
                        descriptor
                            .features()
                            .take(MAX_FEATURES)
                            .map(|feature| clean(feature.to_bytes()))
                            .collect()
                    })
            })
            .ok_or_else(not_found)?;

        let info = HostInfo::new(APP_NAME, APP_NAME, "", env!("CARGO_PKG_VERSION"))
            .map_err(|error| PluginHostError::Create(error.to_string()))?;
        let mut plugin = PluginInstance::<ArcHost>::new(
            move |_| ClapShared(shared_requests),
            move |_| ClapMain(main_requests),
            entry,
            &plugin_id,
            &info,
        )
        .map_err(|error| PluginHostError::Create(error.to_string()))?;

        let shared = plugin.plugin_shared_handle();
        let audio_ports = shared.get_extension::<PluginAudioPorts>();
        let note_ports = shared.get_extension::<PluginNotePorts>();
        let params = shared.get_extension::<PluginParams>();
        let state = shared.get_extension::<PluginState>();
        let voice_info = shared.get_extension::<PluginVoiceInfo>();
        let render = shared.get_extension::<PluginRender>();
        let activation = shared.get_extension::<PluginAudioPortsActivation>();
        let latency = shared.get_extension::<PluginLatency>();
        let tail = shared.get_extension::<PluginTail>();
        let timer = shared.get_extension::<PluginTimer>();
        let gui = shared.get_extension::<PluginGui>();
        #[cfg(target_os = "linux")]
        let posix_fd = shared.get_extension::<PluginPosixFd>();

        let handle = plugin.plugin_handle();
        let gui = gui.filter(|gui| !offline && gui::is_supported(*gui, &handle));
        let channels = |is_input| {
            audio_ports.map_or_else(Vec::new, |ports| port_channels(ports, &handle, is_input))
        };
        let input_channels = channels(true);
        let output_channels = channels(false);
        if input_channels
            .iter()
            .chain(&output_channels)
            .any(|&count| count > MAX_CHANNELS_PER_PORT)
        {
            return Err(PluginHostError::Unsupported(
                "a port has too many channels".to_owned(),
            ));
        }
        let effect = can_be_effect(
            &features,
            !input_channels.is_empty(),
            !output_channels.is_empty(),
        );
        let side_ports = audio_ports.map_or_else(Vec::new, |ports| {
            side_inputs(ports, &handle, effect)
                .into_iter()
                .map(|input| input.port)
                .collect()
        });
        let notes = note_ports.map_or_else(NoteInput::default, |ports| note_input(ports, &handle));
        if request.category == DeviceCategory::Generator && notes.notes.is_none() {
            tracing::warn!(plugin = %request.plugin_id, "takes no notes Arc can send");
        }

        // A plugin must never play with default settings because its own could not be restored.
        if let Some(bytes) = &request.state {
            let extension = state.ok_or_else(|| {
                PluginHostError::State("it cannot restore a saved state".to_owned())
            })?;
            extension
                .load(&plugin.plugin_handle(), &mut &bytes[..])
                .map_err(|error| PluginHostError::State(error.to_string()))?;
        }
        if let Some(extension) = render
            && offline
        {
            // Declining only means it renders as it would live.
            let _ = extension.set(&plugin.plugin_handle(), RenderMode::Offline);
        }

        Ok(Self {
            plugin,
            input_channels,
            output_channels,
            side_ports,
            activation,
            notes,
            params,
            latency,
            tail,
            timer,
            #[cfg(target_os = "linux")]
            posix_fd,
            gui,
            state,
            voice_info,
        })
    }

    pub(crate) fn activate(
        &mut self,
        config: ProcessConfig,
        params: &[(u32, f64)],
        side_inputs: &[u32],
    ) -> Result<Activation, PluginHostError> {
        if let (Some(extension), false) = (self.params, params.is_empty()) {
            flush_params(&mut self.plugin, extension, params);
        }
        self.switch_inputs(side_inputs);
        let max_frames = u32::try_from(config.max_block_size)
            .map_err(|_| PluginHostError::Activate("the block is too long".to_owned()))?;
        let processor = self
            .plugin
            .activate(
                |_, _| Default::default(),
                PluginAudioConfiguration {
                    sample_rate: config.sample_rate,
                    min_frames_count: 1,
                    max_frames_count: max_frames,
                },
            )
            .map_err(|error| PluginHostError::Activate(error.to_string()))?;
        // Read after activating, when the plugin knows it.
        let latency = self
            .latency
            .map_or(0, |extension| extension.get(&self.plugin.plugin_handle()));

        let note_support = self.note_support();
        let has_output = self.output_channels.first().is_some_and(|&count| count > 0);
        let processor = ClapProcessor::new(ClapSetup {
            processor,
            input_channels: self.input_channels.clone(),
            output_channels: self.output_channels.clone(),
            notes: self.notes,
            params: self.params,
            tail: self.tail,
            max_frames: config.max_block_size,
        });
        Ok(Activation {
            processor: Processor::Clap(processor),
            latency,
            receives_midi: self.notes.notes.is_some() || self.notes.midi,
            note_support,
            has_output,
            switches_inputs: self.activation.is_some(),
        })
    }

    /// Switches each side input on or off. Ports are on until told otherwise, so an off has
    /// to be sent too. Only while the plugin is not active.
    fn switch_inputs(&mut self, connected: &[u32]) {
        let Some(extension) = self.activation else {
            return;
        };
        let Some(mut handle) = self.plugin.inactive_plugin_handle() else {
            return;
        };
        for &port in &self.side_ports {
            let on = connected.contains(&port);
            if !extension.set_active_audio_inactive(
                &mut handle,
                true,
                port,
                on,
                SampleSize::Float32,
            ) {
                tracing::warn!(port, on, "a plugin did not switch a side input");
            }
        }
    }

    /// How the active plugin takes notes that overlap on one key.
    pub(crate) fn note_support(&mut self) -> NoteSupport {
        match self.notes.notes {
            None => NoteSupport::None,
            Some(NoteDialectInUse::Midi) => NoteSupport::Midi,
            Some(NoteDialectInUse::Clap) => {
                let overlapping = self
                    .voice_info
                    .and_then(|extension| extension.get(&self.plugin.plugin_handle()))
                    .is_some_and(|info| {
                        info.flags
                            .contains(VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES)
                    });
                if overlapping {
                    NoteSupport::Overlapping
                } else {
                    NoteSupport::Ids
                }
            }
        }
    }

    pub(crate) fn deactivate(&mut self, processor: ClapProcessor) {
        drop(processor);
        if let Err(error) = self.plugin.try_deactivate() {
            tracing::warn!(%error, "could not deactivate a plugin");
        }
    }

    pub(crate) fn save_state(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(extension) = self.state else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        match extension.save(&self.plugin.plugin_handle(), &mut bytes) {
            Ok(()) => Ok(Some(bytes)),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(crate) fn param_values(&mut self) -> Vec<(u32, f64)> {
        let Some(extension) = self.params else {
            return Vec::new();
        };
        let handle = self.plugin.plugin_handle();
        let mut buffer = ParamInfoBuffer::new();
        (0..extension.count(&handle))
            .filter_map(|index| {
                let info = extension.get_info(&handle, index, &mut buffer)?;
                // Meters and the like, which change all the time.
                if info.flags.contains(ParamInfoFlags::IS_READONLY) {
                    return None;
                }
                let id = info.id;
                Some((id.get(), extension.get_value(&handle, id)?))
            })
            .collect()
    }

    pub(crate) fn value_text(&mut self, id: u32, value: f64) -> Option<String> {
        let extension = self.params?;
        let mut buffer = [0_u8; 128];
        let handle = self.plugin.plugin_handle();
        let text = extension
            .value_to_text(&handle, ClapId::from_raw(id)?, value, &mut buffer)
            .ok()?;
        Some(String::from_utf8_lossy(text).into_owned())
    }

    pub(crate) fn main_thread_callback(&mut self) {
        self.plugin.call_on_main_thread_callback();
    }

    pub(crate) fn timer_fired(&mut self, id: u32) {
        if let Some(extension) = self.timer {
            extension.on_timer(&self.plugin.plugin_handle(), TimerId(id));
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn fd_ready(&mut self, fd: i32, ready: Ready) {
        if let Some(extension) = self.posix_fd {
            extension.on_fd(&self.plugin.plugin_handle(), fd, ready.into());
        }
    }

    pub(crate) fn has_editor(&self) -> bool {
        self.gui.is_some()
    }

    pub(crate) fn create_editor(&mut self, title: &str) -> Result<EditorKind, String> {
        let extension = self.gui.ok_or("the plugin has no editor")?;
        gui::create(extension, &self.plugin.plugin_handle(), title)
    }

    pub(crate) fn attach_editor(&mut self, window: WindowId) -> Result<(), String> {
        let extension = self.gui.ok_or("the plugin has no editor")?;
        let handle = self.plugin.plugin_handle();
        gui::set_parent(extension, &handle, window)?;
        extension.show(&handle).map_err(|error| error.to_string())
    }

    pub(crate) fn discard_editor(&mut self) {
        if let Some(extension) = self.gui {
            extension.destroy(&self.plugin.plugin_handle());
        }
    }

    pub(crate) fn destroy_editor(&mut self) {
        if let Some(extension) = self.gui {
            // Not every plugin can hide, and it goes away next.
            let _ = extension.hide(&self.plugin.plugin_handle());
            extension.destroy(&self.plugin.plugin_handle());
        }
    }

    pub(crate) fn set_editor_scale(&mut self, scale: f64) {
        if let Some(extension) = self.gui {
            // Plugins that work out the scale themselves refuse it.
            let _ = extension.set_scale(&self.plugin.plugin_handle(), scale);
        }
    }

    pub(crate) fn editor_size(&mut self) -> Option<Size> {
        let size = self.gui?.get_size(&self.plugin.plugin_handle())?;
        Some(size.into())
    }

    pub(crate) fn set_editor_size(&mut self, size: Size) -> bool {
        self.gui.is_some_and(|extension| {
            extension
                .set_size(&self.plugin.plugin_handle(), size.into())
                .is_ok()
        })
    }

    pub(crate) fn adjust_editor_size(&mut self, size: Size) -> Option<Size> {
        let adjusted = self
            .gui?
            .adjust_size(&self.plugin.plugin_handle(), size.into())?;
        Some(adjusted.into())
    }

    pub(crate) fn can_resize_editor(&mut self) -> bool {
        self.gui
            .is_some_and(|extension| extension.can_resize(&self.plugin.plugin_handle()))
    }

    pub(crate) fn resize_hints(&mut self) -> Option<ResizeHints> {
        gui::resize_hints(self.gui?, &self.plugin.plugin_handle())
    }
}

fn note_input(ports: PluginNotePorts, handle: &PluginMainThreadHandle) -> NoteInput {
    let mut buffer = NotePortInfoBuffer::new();
    let Some(port) = (ports.count(handle, true) > 0)
        .then(|| ports.get(handle, 0, true, &mut buffer))
        .flatten()
    else {
        return NoteInput::default();
    };
    let clap = port.supported_dialects.supports(NoteDialect::Clap);
    let midi = port.supported_dialects.supports(NoteDialect::Midi);
    let notes = match port.preferred_dialect {
        Some(NoteDialect::Clap) if clap => Some(NoteDialectInUse::Clap),
        Some(NoteDialect::Midi) if midi => Some(NoteDialectInUse::Midi),
        _ if clap => Some(NoteDialectInUse::Clap),
        _ if midi => Some(NoteDialectInUse::Midi),
        _ => None,
    };
    NoteInput { notes, midi }
}

/// Sets parameters on a plugin that is not active yet, so that its latency reflects them.
fn flush_params(
    instance: &mut PluginInstance<ArcHost>,
    extension: PluginParams,
    values: &[(u32, f64)],
) {
    let mut events = EventBuffer::with_capacity(values.len());
    for &(id, value) in values {
        if let Some(id) = ClapId::from_raw(id) {
            events.push(&ParamValueEvent::new(0, id, Pckn::match_all(), value));
        }
    }
    let Some(mut handle) = instance.inactive_plugin_handle() else {
        return;
    };
    extension.flush(
        &mut handle,
        &InputEvents::from_buffer(&events),
        &mut OutputEvents::from_buffer(&mut DiscardEvents),
    );
}
