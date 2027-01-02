//! One plugin, from creation to its ordered teardown.
#![allow(unsafe_code, non_upper_case_globals)]

use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::sync::Arc;

use vst3::Steinberg::Vst::{
    IAudioProcessor, IAudioProcessorTrait, IComponent, IComponent_iid, IComponentHandler,
    IComponentTrait, IConnectionPoint, IConnectionPointTrait, IEditController, IEditController_iid,
    IEditControllerTrait, IoModes_, ProcessModes_, ProcessSetup, RestartFlags_, SpeakerArr,
    SymbolicSampleSizes_, ViewType, kInfiniteTail, kNoTail,
};
use vst3::Steinberg::{
    FIDString, FUnknown, IBStream, IPluginBaseTrait, IPluginFactoryTrait, TUID, kNotImplemented,
    kResultOk, tresult,
};
use vst3::{ComPtr, ComWrapper, Interface};

use crate::buffers::Buffers;
use crate::editor::Editor;
use crate::edits::{self, ParamEdit};
use crate::handler::ComponentHandler;
use crate::host_app::HostApp;
use crate::info::{self, Bus, BusDirection, BusInfo, BusKind, ParamInfo};
use crate::messages::{ConnectionProxy, MessagePool};
use crate::midi_map;
use crate::preset;
use crate::processor::Vst3Processor;
use crate::shared::{Shared, Wake};
use crate::stream::MemoryStream;
use crate::text::vst_string_to_string;
use crate::{ClassId, ViewSize, Vst3Error, Vst3Module};

/// Whether a plugin renders for the speakers or for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Live,
    Offline,
}

/// What the plugin asked for since the last [`Vst3Instance::update`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Requests {
    /// Its latency or its buses changed, so it has to be activated again.
    pub restart: bool,
    pub values_changed: bool,
    pub texts_changed: bool,
    /// Its state changed in a way no parameter shows.
    pub dirty: bool,
    pub lost_messages: u32,
    /// The window asked to be this large.
    pub editor_size: Option<ViewSize>,
}

/// Where a state being loaded comes from. Plugins may treat the two differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateSource {
    Project,
    Preset,
}

/// What a plugin is activated for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActivateConfig {
    pub sample_rate: f64,
    /// The largest block it will be given.
    pub max_frames: u32,
}

/// What a plugin reports once it is active, and its audio half.
#[derive(Debug)]
pub struct Activation {
    /// In samples.
    pub latency: u32,
    pub tail: Tail,
    pub processor: Vst3Processor,
}

/// How long a plugin keeps sounding after its input ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tail {
    None,
    Samples(u32),
    Infinite,
}

struct Controller {
    edit: ComPtr<IEditController>,
    /// An object of its own, to initialize and terminate apart from the component.
    separate: bool,
}

/// The two connection points, and the proxies between them if there are any.
struct Connection {
    component: ComPtr<IConnectionPoint>,
    controller: ComPtr<IConnectionPoint>,
    proxies: Option<Proxies>,
}

struct Proxies {
    to_controller: ComWrapper<ConnectionProxy>,
    to_component: ComWrapper<ConnectionProxy>,
}

impl Proxies {
    fn close(&self) {
        self.to_controller.close();
        self.to_component.close();
    }
}

impl Connection {
    /// What the component is connected to, and what the controller is.
    fn peers(&self) -> Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)> {
        match &self.proxies {
            Some(proxies) => Some((
                proxies.to_controller.to_com_ptr::<IConnectionPoint>()?,
                proxies.to_component.to_com_ptr::<IConnectionPoint>()?,
            )),
            None => Some((self.controller.clone(), self.component.clone())),
        }
    }
}

/// One plugin, owned by the thread that created it. Dropping it closes the plugin in order.
///
/// It cannot move to another thread:
///
/// ```compile_fail,E0277
/// fn move_away(instance: daw_vst3::Vst3Instance) {
///     std::thread::spawn(move || drop(instance));
/// }
/// ```
pub struct Vst3Instance {
    // The order of these fields is the order of release.
    pub(crate) editor: Option<Editor>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<Controller>,
    component: ComPtr<IComponent>,
    connection: Option<Connection>,
    handler: ComWrapper<ComponentHandler>,
    shared: Arc<Shared>,
    pool: Arc<MessagePool>,
    host: ComWrapper<HostApp>,
    class: ClassId,
    mode: RenderMode,
    bridged: bool,
    active: bool,
    /// The processor holds a clone for as long as it lives.
    in_use: Arc<()>,
    _main_thread: PhantomData<*const ()>,
}

/// Asks the factory for an object of class `class`.
fn create_object<I: Interface>(module: Vst3Module, class: &TUID, iid: &TUID) -> Option<ComPtr<I>> {
    let mut object = std::ptr::null_mut();
    // SAFETY: both IDs are 16 bytes and `iid` is the ID of `I`, so a result is an `I` whose
    // reference is ours.
    unsafe {
        let result = module.factory().createInstance(
            class.as_ptr() as FIDString,
            iid.as_ptr() as FIDString,
            &mut object,
        );
        if result != kResultOk {
            return None;
        }
        ComPtr::from_raw(object.cast::<I>())
    }
}

/// Gives `object` the host, and says whether it accepted.
fn initialize(object: &impl IPluginBaseTrait, host: &ComWrapper<HostApp>) -> bool {
    let Some(context) = host.to_com_ptr::<FUnknown>() else {
        return false;
    };
    // SAFETY: the context is our host object, which outlives the instance.
    unsafe { object.initialize(context.as_ptr()) == kResultOk }
}

/// Lends `stream` to `call` as the interface plugins take.
fn with_stream(stream: MemoryStream, call: impl FnOnce(*mut IBStream) -> tresult) -> tresult {
    let stream = ComWrapper::new(stream);
    let pointer = stream
        .as_com_ref::<IBStream>()
        .map_or(std::ptr::null_mut(), |stream| stream.as_ptr());
    call(pointer)
}

/// Runs `write` on an empty stream and returns what it wrote.
fn read_state(write: impl FnOnce(*mut IBStream) -> tresult) -> (tresult, Vec<u8>) {
    let stream = ComWrapper::new(MemoryStream::new(Vec::new(), "Project"));
    let pointer = stream
        .as_com_ref::<IBStream>()
        .map_or(std::ptr::null_mut(), |stream| stream.as_ptr());
    let result = write(pointer);
    (result, stream.take())
}

fn set_component_state(controller: &ComPtr<IEditController>, state: Vec<u8>) {
    let stream = MemoryStream::new(state, "Project");
    // SAFETY: the controller is live, and the stream lives for the call.
    with_stream(stream, |stream| unsafe {
        controller.setComponentState(stream)
    });
}

impl Vst3Instance {
    /// Creates the plugin `class`, with its controller if it has one. The plugin's requests
    /// call `wake`; then call [`Self::update`].
    ///
    /// # Errors
    ///
    /// Returns an error when the library has no such plugin, or it cannot be set up.
    pub fn create(
        module: Vst3Module,
        class: ClassId,
        mode: RenderMode,
        wake: Wake,
    ) -> Result<Self, Vst3Error> {
        if !module.classes().iter().any(|info| info.id == class) {
            return Err(Vst3Error::UnknownClass(class));
        }
        let failed = |reason: &str| Vst3Error::Create(reason.to_owned());
        let component: ComPtr<IComponent> =
            create_object(module, &class.tuid(), &IComponent_iid)
                .ok_or_else(|| failed("the factory returned no instance"))?;
        let processor = component
            .cast::<IAudioProcessor>()
            .ok_or_else(|| failed("it has no audio processor"))?;
        if mode == RenderMode::Offline {
            // SAFETY: the component is live. Many plugins do not implement this.
            unsafe { component.setIoMode(IoModes_::kOfflineProcessing as i32) };
        }
        let shared = Shared::new(wake);
        let pool = MessagePool::new(&shared);
        let host = ComWrapper::new(HostApp::new(Some(Arc::clone(&pool))));
        // Never terminated if this fails.
        if !initialize(&component, &host) {
            return Err(failed("`initialize` failed"));
        }

        // What the plugin reports while it is set up is not news.
        let _quiet = shared.quiet();
        // From here on `Drop` undoes what has been done, also when a step below fails.
        let mut instance = Self {
            editor: None,
            processor,
            controller: None,
            component,
            connection: None,
            handler: ComWrapper::new(ComponentHandler::new(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            pool,
            host,
            class,
            mode,
            bridged: module.bridged,
            active: false,
            in_use: Arc::new(()),
            _main_thread: PhantomData,
        };
        // SAFETY: the processor is live.
        let sample32 = unsafe {
            instance
                .processor
                .canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32)
        };
        if sample32 != kResultOk {
            return Err(failed("it cannot process 32-bit audio"));
        }
        instance.add_controller(module);
        instance.connect(module);
        instance.copy_default_state();
        let ids = instance.params().iter().map(|param| param.id).collect();
        instance.shared.set_params(ids);
        Ok(instance)
    }

    pub(crate) fn controller(&self) -> Option<&ComPtr<IEditController>> {
        self.controller.as_ref().map(|controller| &controller.edit)
    }

    pub(crate) fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    /// Finds the controller. A plugin without one still loads.
    fn add_controller(&mut self, module: Vst3Module) {
        self.controller = if let Some(edit) = self.component.cast::<IEditController>() {
            Some(Controller {
                edit,
                separate: false,
            })
        } else {
            self.separate_controller(module)
        };
        let Some(controller) = &self.controller else {
            return;
        };
        if let Some(handler) = self.handler.to_com_ptr::<IComponentHandler>() {
            // SAFETY: both are live, and the handler outlives the controller.
            unsafe { controller.edit.setComponentHandler(handler.as_ptr()) };
        }
    }

    fn separate_controller(&self, module: Vst3Module) -> Option<Controller> {
        let mut class: TUID = [0; 16];
        // SAFETY: the component is live, and `class` is room for one ID.
        if unsafe { self.component.getControllerClassId(&mut class) } != kResultOk {
            return None;
        }
        let Some(edit) = create_object::<IEditController>(module, &class, &IEditController_iid)
        else {
            tracing::warn!("the plugin's controller could not be created");
            return None;
        };
        // Never terminated if this fails.
        if !initialize(&edit, &self.host) {
            tracing::warn!("the plugin's controller failed to initialize");
            return None;
        }
        Some(Controller {
            edit,
            separate: true,
        })
    }

    /// Connects a separate controller with its component.
    fn connect(&mut self, module: Vst3Module) {
        let Some(controller) = self.controller.as_ref().filter(|c| c.separate) else {
            return;
        };
        let (Some(component), Some(controller)) = (
            self.component.cast::<IConnectionPoint>(),
            controller.edit.cast::<IConnectionPoint>(),
        ) else {
            return;
        };
        // vstbridge runs `dynamic_cast` on what it is given, and only its own objects survive
        // that, so a bridged plugin's halves get each other.
        let proxies = (!module.bridged).then(|| Proxies {
            to_controller: ComWrapper::new(ConnectionProxy::new(
                Some(controller.clone()),
                Arc::clone(&self.pool),
                true,
            )),
            to_component: ComWrapper::new(ConnectionProxy::new(
                Some(component.clone()),
                Arc::clone(&self.pool),
                false,
            )),
        });
        let connection = Connection {
            component,
            controller,
            proxies,
        };
        let Some((to_controller, to_component)) = connection.peers() else {
            return;
        };
        // SAFETY: all four are live, and `connection` keeps them so until they are disconnected.
        unsafe {
            if connection.component.connect(to_controller.as_ptr()) != kResultOk {
                tracing::warn!("the plugin's component refused to connect");
            } else if connection.controller.connect(to_component.as_ptr()) != kResultOk {
                tracing::warn!("the plugin's controller refused to connect");
                connection.component.disconnect(to_controller.as_ptr());
            } else {
                self.connection = Some(connection);
                return;
            }
        }
        if let Some(proxies) = &connection.proxies {
            proxies.close();
        }
    }

    /// A separate controller starts from the component's state, not from its own defaults.
    fn copy_default_state(&self) {
        let Some(controller) = self.controller.as_ref().filter(|c| c.separate) else {
            return;
        };
        let (result, state) = self.component_state();
        if result == kResultOk {
            set_component_state(&controller.edit, state);
        }
    }

    fn component_state(&self) -> (tresult, Vec<u8>) {
        // SAFETY: the component is live, and the stream lives for the call.
        read_state(|stream| unsafe { self.component.getState(stream) })
    }

    fn disconnect(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        if let Some((to_controller, to_component)) = connection.peers() {
            // SAFETY: all four are live.
            unsafe {
                connection.component.disconnect(to_controller.as_ptr());
                connection.controller.disconnect(to_component.as_ptr());
            }
        }
        if let Some(proxies) = &connection.proxies {
            proxies.close();
        }
        self.pool.drop_waiting();
    }

    /// Delivers the messages that the plugin's parts sent off the main thread.
    fn deliver_messages(&self) {
        let Some(proxies) = self.connection.as_ref().and_then(|c| c.proxies.as_ref()) else {
            return;
        };
        // Those waiting now: an answer sent from another thread waits for the next call.
        for waiting in self.pool.waiting() {
            let proxy = if waiting.to_controller {
                &proxies.to_controller
            } else {
                &proxies.to_component
            };
            self.pool.deliver(&waiting, |message| {
                proxy.pass_on(message);
            });
        }
    }

    /// Sets the buses and the processing up and switches the plugin on. An active plugin is
    /// deactivated first. `side_inputs` are the bus indexes of the auxiliary inputs to switch
    /// on; the others are switched off.
    ///
    /// # Errors
    ///
    /// Returns an error when the plugin refuses the setup or refuses to become active, and
    /// [`Vst3Error::InUse`] while a processor of an earlier activation exists.
    pub fn activate(
        &mut self,
        config: ActivateConfig,
        side_inputs: &[u32],
    ) -> Result<Activation, Vst3Error> {
        self.deactivate()?;
        self.arrange_buses();
        let buses = info::buses(&self.component);
        let max_frames = i32::try_from(config.max_frames).unwrap_or(i32::MAX);
        let buffers = Buffers::new(&buses, max_frames as usize, side_inputs)?;

        let process_mode = match self.mode {
            RenderMode::Live => ProcessModes_::kRealtime,
            RenderMode::Offline => ProcessModes_::kOffline,
        };
        let mut setup = ProcessSetup {
            processMode: process_mode as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: max_frames,
            sampleRate: config.sample_rate,
        };
        // SAFETY: the processor is live and inactive.
        if unsafe { self.processor.setupProcessing(&mut setup) } != kResultOk {
            return Err(Vst3Error::Activate("it refused the setup".to_owned()));
        }
        self.activate_buses(&buses, side_inputs);
        // SAFETY: the component is live.
        if unsafe { self.component.setActive(1) } != kResultOk {
            return Err(Vst3Error::Activate("`setActive` failed".to_owned()));
        }
        self.active = true;

        // SAFETY: the processor is live and active.
        let (latency, tail) = unsafe {
            (
                self.processor.getLatencySamples(),
                self.processor.getTailSamples(),
            )
        };
        let tail = match tail {
            kNoTail => Tail::None,
            kInfiniteTail => Tail::Infinite,
            samples => Tail::Samples(samples),
        };
        if let Some(controller) = &self.controller {
            midi_map::update(&self.shared, &controller.edit);
        }
        let (sender, edits) = edits::channel();
        self.handler.connect(sender);
        let processor = Vst3Processor::new(
            self.processor.clone(),
            buffers,
            &setup,
            Arc::clone(&self.shared),
            edits,
            Arc::clone(&self.in_use),
        );
        Ok(Activation {
            latency,
            tail,
            processor,
        })
    }

    /// Does nothing when the plugin is not active.
    ///
    /// # Errors
    ///
    /// Returns [`Vst3Error::InUse`] while the processor exists.
    pub fn deactivate(&mut self) -> Result<(), Vst3Error> {
        // `get_mut` also makes what the processor's thread did visible to this one.
        if Arc::get_mut(&mut self.in_use).is_none() {
            return Err(Vst3Error::InUse);
        }
        if std::mem::take(&mut self.active) {
            // SAFETY: the component is live and active.
            unsafe { self.component.setActive(0) };
        }
        Ok(())
    }

    /// Keeps every object of the plugin alive for good, because another thread may be inside
    /// it.
    fn leak(&mut self) {
        std::mem::forget(self.processor.clone());
        std::mem::forget(self.component.clone());
        std::mem::forget(self.controller.take());
        std::mem::forget(self.connection.take());
        std::mem::forget(self.handler.clone());
        std::mem::forget(Arc::clone(&self.shared));
        std::mem::forget(Arc::clone(&self.pool));
        std::mem::forget(self.host.clone());
    }

    /// Asks for stereo main buses and leaves the others as they are. A plugin may refuse.
    fn arrange_buses(&self) {
        let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
        for bus in info::buses(&self.component) {
            if bus.info.kind != BusKind::Audio {
                continue;
            }
            let mut arrangement = SpeakerArr::kStereo;
            if !bus.info.main {
                // SAFETY: the processor is live, and there is room for one arrangement.
                unsafe {
                    self.processor
                        .getBusArrangement(bus.direction, bus.index, &mut arrangement);
                }
            }
            match bus.info.direction {
                BusDirection::Input => inputs.push(arrangement),
                BusDirection::Output => outputs.push(arrangement),
            }
        }
        // SAFETY: each pointer comes with its own length, at most 64.
        let result = unsafe {
            self.processor.setBusArrangements(
                inputs.as_mut_ptr(),
                inputs.len() as i32,
                outputs.as_mut_ptr(),
                outputs.len() as i32,
            )
        };
        if result != kResultOk {
            tracing::debug!("the plugin keeps its own bus arrangement");
        }
    }

    /// Switches on the first main audio bus each way, whether or not they say they are on by
    /// default, the listed auxiliary inputs and the first event input. The other auxiliary
    /// inputs are told to be off, and every other bus stays as it is.
    fn activate_buses(&self, buses: &[Bus], side_inputs: &[u32]) {
        for bus in buses {
            let state = match (bus.info.kind, bus.info.direction) {
                (BusKind::Audio, direction)
                    if info::main_audio_bus(buses, direction) == Some(bus.index) =>
                {
                    Some(1)
                }
                (BusKind::Audio, BusDirection::Input) => {
                    Some(u8::from(side_inputs.contains(&bus.index.unsigned_abs())))
                }
                (BusKind::Event, BusDirection::Input) if bus.index == 0 => Some(1),
                _ => None,
            };
            let Some(state) = state else {
                continue;
            };
            // SAFETY: the component is live, and it reported this bus.
            let result = unsafe {
                self.component
                    .activateBus(bus.media, bus.direction, bus.index, state)
            };
            if result != kResultOk {
                tracing::warn!(bus = %bus.info.name, state, "the plugin refused to switch a bus");
            }
        }
    }

    /// Does what the plugin asked for and brings its controller up to date. Call it after
    /// each wake, and about 30 times a second while the plugin's window is open.
    pub fn update(&mut self) -> Requests {
        self.shared.allow_wake();
        // Before the requests, as a message may be what raises one.
        self.deliver_messages();
        self.sync_controller();
        let flags = self.shared.take_restart();
        let has = |flag| flags & flag as i32 != 0;
        if has(RestartFlags_::kMidiCCAssignmentChanged)
            && let Some(controller) = &self.controller
        {
            midi_map::update(&self.shared, &controller.edit);
        }
        Requests {
            restart: has(RestartFlags_::kLatencyChanged) || has(RestartFlags_::kIoChanged),
            values_changed: has(RestartFlags_::kParamValuesChanged),
            texts_changed: has(RestartFlags_::kParamTitlesChanged),
            dirty: self.shared.take_dirty(),
            lost_messages: self.shared.take_lost_messages(),
            editor_size: self.take_asked_editor_size(),
        }
    }

    /// Gives the controller every value it has not heard of. A parameter whose newest edit in
    /// the window has not reached the processor waits.
    fn sync_controller(&mut self) {
        let Some(params) = self.shared.params() else {
            return;
        };
        let Some(controller) = &self.controller else {
            return;
        };
        let _quiet = self.shared.quiet();
        // The controller may ignore or refuse a value; Dexed answers `kResultFalse` and takes it.
        // SAFETY: the controller is live.
        let set = |id, value| unsafe {
            controller.edit.setParamNormalized(id, value);
        };
        params.late_edits.take(
            |_| true,
            |index| {
                let (id, value) = (params.ids.id(index), params.late_edits.get(index));
                self.handler.edit(ParamEdit::Value { id, value });
                set(id, value);
                true
            },
        );
        params.to_controller.take(
            |index| params.edits_applied(index),
            |index| {
                set(params.ids.id(index), params.to_controller.get(index));
                true
            },
        );
    }

    /// The plugin's state as a `.vstpreset` file, or `None` if it has none.
    ///
    /// # Errors
    ///
    /// Returns [`Vst3Error::State`] when the plugin fails to write it.
    pub fn save_state(&mut self) -> Result<Option<Vec<u8>>, Vst3Error> {
        self.sync_controller();
        let (result, component) = self.component_state();
        if result == kNotImplemented {
            return Ok(None);
        }
        if result != kResultOk {
            return Err(Vst3Error::State(format!("`getState` failed ({result})")));
        }
        let controller = self
            .controller
            .as_ref()
            .filter(|c| c.separate)
            .and_then(|controller| {
                // SAFETY: the controller is live, and the stream lives for the call.
                let (result, state) =
                    read_state(|stream| unsafe { controller.edit.getState(stream) });
                (result == kResultOk).then_some(state)
            });
        preset::build(self.class, &component, controller.as_deref()).map(Some)
    }

    /// Loads a `.vstpreset` file of this plugin and leaves it inactive.
    ///
    /// # Errors
    ///
    /// Returns [`Vst3Error::InUse`] while the processor exists, and [`Vst3Error::State`] when
    /// the file is damaged, belongs to another plugin, or the plugin refuses it.
    pub fn load_state(&mut self, preset: &[u8], source: StateSource) -> Result<(), Vst3Error> {
        let parsed = preset::parse(preset)?;
        if parsed.class != self.class {
            return Err(Vst3Error::State(format!(
                "the preset belongs to the plugin {}",
                parsed.class
            )));
        }
        self.deactivate()?;
        let _quiet = self.shared.quiet();
        // What waits belongs to the state being replaced.
        if let Some(params) = self.shared.params() {
            params.forget_values();
        }
        let kind = match source {
            StateSource::Project => "Project",
            StateSource::Preset => "TrackPreset",
        };

        let stream = MemoryStream::new(parsed.component.to_vec(), kind);
        // SAFETY: the component is live and inactive, and the stream lives for the call.
        let result = with_stream(stream, |stream| unsafe { self.component.setState(stream) });
        if result != kResultOk && result != kNotImplemented {
            return Err(Vst3Error::State("the plugin refused it".to_owned()));
        }
        let Some(controller) = &self.controller else {
            return Ok(());
        };
        // Only the component's answer counts: Steinberg lets the controller say no.
        set_component_state(&controller.edit, parsed.component.to_vec());
        if let Some(state) = parsed.controller {
            let stream = MemoryStream::new(state.to_vec(), kind);
            // SAFETY: the controller is live, and the stream lives for the call.
            with_stream(stream, |stream| unsafe { controller.edit.setState(stream) });
        }
        Ok(())
    }

    /// The normalized value of every parameter, as the controller has it.
    pub fn param_values(&mut self) -> Vec<(u32, f64)> {
        self.sync_controller();
        let Some(controller) = &self.controller else {
            return Vec::new();
        };
        info::params(&controller.edit)
            .into_iter()
            // SAFETY: the controller is live.
            .map(|param| {
                (param.id, unsafe {
                    controller.edit.getParamNormalized(param.id)
                })
            })
            .collect()
    }

    /// The plugin's text for a value, such as "-6.0". `None` if it gives none.
    pub fn value_text(&mut self, id: u32, value: f64) -> Option<String> {
        self.sync_controller();
        let controller = self.controller.as_ref()?;
        let mut text = [0; 128];
        // SAFETY: the controller is live, and `text` is a whole `String128`.
        let result = unsafe { controller.edit.getParamStringByValue(id, value, &mut text) };
        (result == kResultOk).then(|| vst_string_to_string(&text))
    }

    #[must_use]
    pub fn has_controller(&self) -> bool {
        self.controller.is_some()
    }

    #[must_use]
    pub fn buses(&self) -> Vec<BusInfo> {
        info::buses(&self.component)
            .into_iter()
            .map(|bus| bus.info)
            .collect()
    }

    /// Empty for a plugin without a controller.
    #[must_use]
    /// The audio inputs beside the main one, by bus index.
    pub fn side_inputs(&self) -> Vec<(u32, BusInfo)> {
        let buses = info::buses(&self.component);
        let main = info::main_audio_bus(&buses, BusDirection::Input);
        buses
            .into_iter()
            .filter(|bus| {
                bus.info.kind == BusKind::Audio
                    && bus.info.direction == BusDirection::Input
                    && Some(bus.index) != main
            })
            .map(|bus| (bus.index.unsigned_abs(), bus.info))
            .collect()
    }

    pub fn params(&self) -> Vec<ParamInfo> {
        self.controller
            .as_ref()
            .map_or_else(Vec::new, |controller| info::params(&controller.edit))
    }

    /// The parameters that MIDI controllers move.
    #[must_use]
    pub fn midi_params(&self) -> BTreeSet<u32> {
        self.controller
            .as_ref()
            .map_or_else(BTreeSet::new, |controller| {
                midi_map::mapped_params(&controller.edit)
            })
    }

    /// Whether this is a Windows plugin on Linux, run through vstbridge or yabridge.
    #[must_use]
    pub fn is_bridged(&self) -> bool {
        self.bridged
    }

    /// Whether the plugin has a window of its own. Finding out may build the whole window.
    #[must_use]
    pub fn has_editor(&self) -> bool {
        let Some(controller) = &self.controller else {
            return false;
        };
        // SAFETY: the controller is live, and the name is a constant C string. A view that comes
        // back is ours to release, which dropping it does; it was attached to nothing.
        let view = unsafe { ComPtr::from_raw(controller.edit.createView(ViewType::kEditor)) };
        view.is_some()
    }
}

impl Drop for Vst3Instance {
    fn drop(&mut self) {
        // Before anything the view may use.
        self.close_editor();
        if self.deactivate().is_err() {
            tracing::error!("a plugin was closed while its processor lives, so it stays loaded");
            self.leak();
            return;
        }
        self.disconnect();
        // SAFETY: both were initialized, and each object is terminated once.
        unsafe {
            if let Some(controller) = self.controller.as_ref().filter(|c| c.separate) {
                controller.edit.terminate();
            }
            self.component.terminate();
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_vst3_test_plugin as plugin;
    use vst3::Class;

    use super::*;
    use crate::{ActivateConfig, Modules, Transport};

    fn references<C: Class>(object: &ComWrapper<C>) -> u32 {
        let unknown = object.as_com_ref::<FUnknown>().unwrap().as_ptr();
        // SAFETY: the object is live, and the reference added is released at once.
        unsafe {
            ((*(*unknown).vtbl).addRef)(unknown);
            ((*(*unknown).vtbl).release)(unknown)
        }
    }

    #[test]
    fn bridged_halves_are_connected_to_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = plugin::install(dir.path(), "test").unwrap();
        let probe = plugin::Probe::open(&bundle).unwrap();
        let mut module = Modules::default().load(&bundle).unwrap();
        assert!(!module.bridged);
        module.bridged = true;
        let mut instance = Vst3Instance::create(
            module,
            plugin::CALLS_FROM_AUDIO.parse().unwrap(),
            RenderMode::Live,
            Arc::new(|| {}),
        )
        .unwrap();
        let mut processor = instance
            .activate(
                ActivateConfig {
                    sample_rate: 48_000.0,
                    max_frames: 512,
                },
                &[],
            )
            .unwrap()
            .processor;
        let _ = probe.take_calls();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (mut left, mut right) = ([0.0; 512], [0.0; 512]);
                processor
                    .process(
                        &Transport::default(),
                        &mut left,
                        &mut right,
                        std::iter::empty(),
                    )
                    .unwrap();
            });
        });

        // Through proxies, these would wait for an `update`.
        let calls = probe.take_calls();
        for expected in [
            "controller.notify audio 1",
            "controller.notify audio 2",
            "component.notify answer 0",
        ] {
            assert!(calls.iter().any(|call| call == expected), "{calls:?}");
        }

        drop(processor);
        drop(instance);
        let calls = probe.take_calls();
        let ends: Vec<&str> = calls
            .iter()
            .filter_map(|call| call.split_once('.'))
            .map(|(_, method)| method)
            .filter(|method| ["disconnect", "terminate"].contains(method))
            .collect();
        assert_eq!(
            ends,
            ["disconnect", "disconnect", "terminate", "terminate"],
            "{calls:?}"
        );
        assert_eq!(probe.live_objects(), 0);
    }

    #[test]
    fn a_hundred_loads_leave_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = plugin::install(dir.path(), "test").unwrap();
        let probe = plugin::Probe::open(&bundle).unwrap();
        let module = Modules::default().load(&bundle).unwrap();
        let config = ActivateConfig {
            sample_rate: 48_000.0,
            max_frames: 512,
        };

        for class in [
            plugin::GAIN,
            plugin::SYNTH,
            plugin::FAILS_INIT,
            plugin::CALLS_FROM_AUDIO,
            plugin::MESSAGE_FLOOD,
            plugin::TWIN_EDITOR,
        ] {
            let class: ClassId = class.parse().unwrap();
            for _ in 0..100 {
                if let Ok(mut instance) =
                    Vst3Instance::create(module, class, RenderMode::Live, Arc::new(|| {}))
                {
                    let mut processor = instance.activate(config, &[]).unwrap().processor;
                    // On a thread of its own, so that messages wait in the pool.
                    std::thread::scope(|scope| {
                        scope.spawn(|| {
                            let (mut left, mut right) = ([0.0; 512], [0.0; 512]);
                            processor
                                .process(
                                    &Transport::default(),
                                    &mut left,
                                    &mut right,
                                    std::iter::empty(),
                                )
                                .unwrap();
                        });
                    });
                    instance.update();
                    let lists = processor.lists();
                    drop(processor);
                    assert_eq!(references(&lists.0), 1);
                    assert_eq!(references(&lists.1), 1);
                    assert_eq!(references(&lists.2), 1);
                    assert_eq!(references(&lists.3), 1);
                    if let Some(state) = instance.save_state().unwrap() {
                        instance.load_state(&state, StateSource::Project).unwrap();
                    }
                    if instance.open_editor().is_ok() {
                        instance.attach_editor(1).unwrap();
                        instance.close_editor();
                    }
                    let shared = Arc::clone(&instance.shared);
                    let pool = Arc::clone(&instance.pool);
                    let host = instance.host.clone();
                    let handler = instance.handler.clone();
                    let proxies = instance
                        .connection
                        .as_ref()
                        .and_then(|c| c.proxies.as_ref())
                        .map(|p| (p.to_controller.clone(), p.to_component.clone()));
                    drop(instance);

                    assert_eq!(references(&host), 1);
                    assert_eq!(references(&handler), 1);
                    if let Some((to_controller, to_component)) = &proxies {
                        assert_eq!(references(to_controller), 1);
                        assert_eq!(references(to_component), 1);
                    }
                    drop((host, handler, proxies));
                    assert_eq!(Arc::strong_count(&pool), 1);
                    assert!(pool.references().iter().all(|held| *held == (1, 1)));
                    drop(pool);
                    assert_eq!(Arc::strong_count(&shared), 1);
                }
                assert_eq!(probe.live_objects(), 0);
            }
        }
    }
}
