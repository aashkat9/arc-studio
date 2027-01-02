//! Twins of the CLAP test plugins, so that one host test can run for both formats: a gain with
//! a delay, a sine synth, and one gain for each fault. Each is its own controller, so each
//! instance keeps its own handler.
#![allow(unsafe_code, non_snake_case)]

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef};

use crate::factory::copy_wstring;
use crate::handler;
use crate::view::{self, ViewKind};
use crate::{Alive, audio, commands, record};

/// What goes wrong with a twin gain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    None,
    Nan,
    Flood,
    Slow,
    RestartLoop,
    CrashActivate,
    CrashProcess,
    SelfEdit,
    HangSave,
    Burn,
    Errors,
    HangActivate,
    RefusesOnce,
}

/// What a twin does with the factory's run loop.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModuleTest {
    Timer,
    Fd,
}

const GAIN_PARAM: ParamID = 0;
const LATENCY_PARAM: ParamID = 1;
const METER_PARAM: ParamID = 2;
/// Set in a process where the gain that crashes on activation does so.
pub const CRASH_ENV: &str = "ARC_TEST_CRASH_ACTIVATE";
/// Asking a gain for the text of this value makes its window turn the knob to it.
pub const GESTURE_VALUE: f64 = 0.3125;
/// The flood class has this many parameters more, and changes each in every block.
const FLOOD_PARAMS: u32 = 1_000;
const MAX_DELAY: u32 = 4_096;
const TAIL: u32 = 1_000;
const RELEASE_FRAMES: u32 = 480;
const SUSTAIN_CONTROLLER: CtrlNumber = 64;
const STATE_MAGIC: &[u8; 4] = b"ATST";
const STATE_BYTES: usize = 17;

/// The twin gain's normalized value for a gain in dB, from -60 to 12.
#[must_use]
pub fn gain_value(db: f64) -> f64 {
    (db + 60.0) / 72.0
}

/// The twin gain's normalized value for a delay in frames, up to 4,096.
#[must_use]
pub fn latency_value(frames: u32) -> f64 {
    f64::from(frames) / f64::from(MAX_DELAY)
}

fn latency_frames(value: f64) -> u32 {
    // The clamp keeps the cast in bounds.
    (value.clamp(0.0, 1.0) * f64::from(MAX_DELAY)).round() as u32
}

/// The `.vstpreset` file a host makes of the twin gain class `class`, as printed. `inverted` is
/// a value no parameter shows.
#[must_use]
pub fn preset(class: &str, gain_db: f64, latency: u32, inverted: bool) -> Vec<u8> {
    let state = component_state(gain_value(gain_db), latency, inverted);
    let mut out = b"VST3".to_vec();
    out.extend(1_i32.to_le_bytes());
    out.extend(class.as_bytes());
    let list_offset = 48 + state.len() as i64;
    out.extend(list_offset.to_le_bytes());
    out.extend(&state);
    out.extend(b"List");
    out.extend(1_i32.to_le_bytes());
    out.extend(b"Comp");
    out.extend(48_i64.to_le_bytes());
    out.extend((state.len() as i64).to_le_bytes());
    out
}

fn component_state(gain: f64, latency: u32, inverted: bool) -> Vec<u8> {
    let mut bytes = STATE_MAGIC.to_vec();
    bytes.extend(gain.to_le_bytes());
    bytes.extend(latency.to_le_bytes());
    bytes.push(u8::from(inverted));
    bytes
}

/// # Safety
///
/// `stream` must be null or a live stream.
unsafe fn read_component_state(stream: *mut IBStream) -> Option<(f64, u32, bool)> {
    // SAFETY: the caller's promise, and there is room for every byte asked for.
    let bytes = unsafe {
        let stream = ComRef::from_raw(stream)?;
        let mut bytes = [0_u8; STATE_BYTES + 1];
        let mut count = 0;
        let result = stream.read(bytes.as_mut_ptr().cast(), bytes.len() as int32, &mut count);
        (result == kResultOk && count == STATE_BYTES as int32).then_some(bytes)?
    };
    if !bytes.starts_with(STATE_MAGIC) {
        return None;
    }
    let gain = f64::from_le_bytes(bytes[4..12].try_into().ok()?);
    let latency = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    Some((gain, latency.min(MAX_DELAY), bytes[16] != 0))
}

fn load(value: &AtomicU64) -> f64 {
    f64::from_bits(value.load(Ordering::SeqCst))
}

fn store(value: &AtomicU64, new: f64) {
    value.store(new.to_bits(), Ordering::SeqCst);
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Fills in one bus. `channels` is 2 for audio and 16 for events.
unsafe fn fill_bus(
    bus: *mut BusInfo,
    kind: MediaType,
    direction: BusDirection,
    channels: int32,
    name: &str,
) -> tresult {
    // SAFETY: the host gives a struct to fill.
    let bus = unsafe { &mut *bus };
    bus.mediaType = kind;
    bus.direction = direction;
    bus.channelCount = channels;
    copy_wstring(name, &mut bus.name);
    bus.busType = BusTypes_::kMain as BusType;
    bus.flags = BusInfo_::BusFlags_::kDefaultActive as uint32;
    kResultOk
}

unsafe fn fill_param(info: *mut ParameterInfo, id: u32, title: &str, units: &str, default: f64) {
    // SAFETY: the host gives a struct to fill.
    let info = unsafe { &mut *info };
    info.id = id;
    copy_wstring(title, &mut info.title);
    copy_wstring(title, &mut info.shortTitle);
    copy_wstring(units, &mut info.units);
    info.stepCount = 0;
    info.defaultNormalizedValue = default;
    info.unitId = 0;
    info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate as int32;
}

/// Where the processor's state lives, apart from the values the controller shows.
pub(crate) struct TwinGain {
    fault: Fault,
    view: Option<ViewKind>,
    /// The channels of the side input. With one, the output is what arrives there.
    side: Option<u32>,
    side_on: AtomicBool,
    /// Windows has no run loop to use.
    #[cfg_attr(not(target_os = "linux"), expect(dead_code))]
    module_test: Option<ModuleTest>,
    #[cfg(target_os = "linux")]
    registered: Mutex<Option<crate::run_loop::Registered>>,
    #[cfg(windows)]
    command_timer: Mutex<Option<commands::CommandTimer>>,
    /// The processor's gain, normalized.
    gain: Arc<AtomicU64>,
    latency: AtomicU32,
    active_latency: AtomicU32,
    inverted: Arc<AtomicBool>,
    restart_asked: AtomicBool,
    refused: AtomicBool,
    blocks: AtomicU32,
    /// The controller's gain and delay.
    /// What the controller shows, shared with the calls a test makes on the handler.
    shown: handler::Values,
    handler: Mutex<Option<ComPtr<IComponentHandler>>>,
    /// A delay line for each channel, and where it is written next.
    lines: Mutex<([Vec<f32>; 2], usize)>,
    _alive: Alive,
}

impl TwinGain {
    pub(crate) fn new(fault: Fault) -> Self {
        let line = || vec![0.0; MAX_DELAY as usize + 1];
        Self {
            fault,
            view: None,
            side: None,
            side_on: AtomicBool::new(false),
            module_test: None,
            #[cfg(target_os = "linux")]
            registered: Mutex::new(None),
            #[cfg(windows)]
            command_timer: Mutex::new(None),
            gain: Arc::new(AtomicU64::new(gain_value(0.0).to_bits())),
            latency: AtomicU32::new(64),
            active_latency: AtomicU32::new(64),
            inverted: Arc::default(),
            restart_asked: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            blocks: AtomicU32::new(0),
            shown: handler::values([gain_value(0.0), latency_value(64), 0.0]),
            handler: Mutex::new(None),
            lines: Mutex::new(([line(), line()], 0)),
            _alive: Alive::new(),
        }
    }

    /// A sound gain with a window.
    pub(crate) fn with_view(view: ViewKind) -> Self {
        Self {
            view: Some(view),
            ..Self::new(Fault::None)
        }
    }

    /// The "Side Input" effect: a second input of `channels`, which is all it puts out.
    pub(crate) fn with_side(channels: u32) -> Self {
        Self {
            side: Some(channels),
            ..Self::new(Fault::None)
        }
    }

    /// A sound gain that uses the factory's run loop.
    pub(crate) fn with_module_test(test: ModuleTest) -> Self {
        Self {
            module_test: Some(test),
            ..Self::new(Fault::None)
        }
    }

    fn start_module_test(&self) {
        #[cfg(target_os = "linux")]
        {
            use crate::run_loop::Registered;
            let registered = match self.module_test {
                Some(ModuleTest::Timer) => Registered::timer(self.gain.clone()),
                Some(ModuleTest::Fd) => Registered::pipe(self.gain.clone()),
                None => None,
            };
            *locked(&self.registered) = registered;
        }
    }

    fn handler(&self) -> Option<ComPtr<IComponentHandler>> {
        locked(&self.handler).clone()
    }

    fn ask_for_restart(&self) {
        if let Some(handler) = self.handler() {
            // SAFETY: we hold a reference to the handler.
            unsafe { handler.restartComponent(RestartFlags_::kLatencyChanged as int32) };
        }
    }

    fn mark_dirty(&self) {
        if let Some(handler) = self
            .handler()
            .and_then(|handler| handler.cast::<IComponentHandler2>())
        {
            // SAFETY: as above.
            unsafe { handler.setDirty(1) };
        }
    }

    /// Takes the block's parameter changes, and answers what a change of each leads to.
    ///
    /// # Safety
    ///
    /// `data` must be what a host passes to `process`.
    unsafe fn apply_params(&self, data: &ProcessData) {
        // SAFETY: the caller's promise.
        let (gain, latency) = unsafe {
            (
                audio::points(data.inputParameterChanges, GAIN_PARAM),
                audio::points(data.inputParameterChanges, LATENCY_PARAM),
            )
        };
        // What the host sent, as the CLAP gain writes it down.
        if self.view.is_some() {
            for &(_, value) in &gain {
                record(format!("param {GAIN_PARAM} {value}"));
            }
        }
        if let Some(&(_, value)) = gain.last() {
            store(&self.gain, value);
        }
        if let Some(&(_, value)) = latency.last() {
            self.latency.store(latency_frames(value), Ordering::SeqCst);
        }
        if self.fault == Fault::SelfEdit
            && load(&self.gain) == gain_value(-12.0)
            && !self.inverted.swap(true, Ordering::SeqCst)
        {
            self.mark_dirty();
        }
        let changed =
            self.latency.load(Ordering::SeqCst) != self.active_latency.load(Ordering::SeqCst);
        if changed && !self.restart_asked.swap(true, Ordering::SeqCst) {
            self.ask_for_restart();
        }
    }

    /// # Safety
    ///
    /// As [`Self::apply_params`].
    unsafe fn run_audio(&self, data: &ProcessData) {
        if self.side.is_some() {
            // SAFETY: the caller's promise.
            unsafe { self.run_side(data) };
            return;
        }
        let db = load(&self.gain) * 72.0 - 60.0;
        let sign = if self.inverted.load(Ordering::SeqCst) {
            -1.0
        } else {
            1.0
        };
        let factor = sign * 10.0_f32.powf(db as f32 / 20.0);
        let delay = self.active_latency.load(Ordering::SeqCst) as usize;
        let frames = data.numSamples.max(0) as usize;
        let length = MAX_DELAY as usize + 1;
        let mut lines = locked(&self.lines);
        let (lines, write) = &mut *lines;
        // SAFETY: the caller's promise; every channel holds `frames` samples.
        unsafe {
            let input = audio::channels(data.inputs, data.numInputs, 0);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            for ((line, from), to) in lines.iter_mut().zip(input).zip(output) {
                for frame in 0..frames {
                    let at = (*write + frame) % length;
                    line[at] = from.add(frame).read() * factor;
                    let mut sample = line[(at + length - delay) % length];
                    if self.fault == Fault::Nan {
                        sample = f32::NAN;
                    }
                    to.add(frame).write(sample);
                }
            }
        }
        *write = (*write + frames) % length;
    }

    /// The side input, delayed as the gain delays: even channels on the left, odd ones on the
    /// right, and a mono one on both. Silence while the input is off.
    ///
    /// # Safety
    ///
    /// As [`Self::apply_params`].
    unsafe fn run_side(&self, data: &ProcessData) {
        let on = self.side_on.load(Ordering::SeqCst);
        let delay = self.active_latency.load(Ordering::SeqCst) as usize;
        let frames = data.numSamples.max(0) as usize;
        let length = MAX_DELAY as usize + 1;
        let mut lines = locked(&self.lines);
        let (lines, write) = &mut *lines;
        // SAFETY: the caller's promise; every channel holds `frames` samples.
        unsafe {
            let side = audio::channels(data.inputs, data.numInputs, 1);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            for (index, (line, to)) in lines.iter_mut().zip(output).enumerate() {
                for frame in 0..frames {
                    let at = (*write + frame) % length;
                    line[at] = if !on {
                        0.0
                    } else if let [mono] = side {
                        mono.add(frame).read()
                    } else {
                        side.iter()
                            .skip(index)
                            .step_by(2)
                            .map(|channel| channel.add(frame).read())
                            .sum()
                    };
                    to.add(frame).write(line[(at + length - delay) % length]);
                }
            }
        }
        *write = (*write + frames) % length;
    }

    /// The meter, which moves in every block, and what the flood class adds to it.
    ///
    /// # Safety
    ///
    /// As [`Self::apply_params`].
    unsafe fn report(&self, data: &ProcessData) {
        let block = self.blocks.fetch_add(1, Ordering::SeqCst);
        // SAFETY: the caller's promise; a queue lives as long as its list.
        unsafe {
            let Some(changes) = ComRef::from_raw(data.outputParameterChanges) else {
                return;
            };
            let add = |id: ParamID, value: f64| {
                let mut index = 0;
                if let Some(queue) = ComRef::from_raw(changes.addParameterData(&id, &mut index)) {
                    queue.addPoint(0, value, &mut index);
                }
            };
            add(METER_PARAM, f64::from(block % 100) / 100.0);
            if self.fault == Fault::Flood {
                let gain = load(&self.gain);
                add(GAIN_PARAM, gain);
                for id in 0..FLOOD_PARAMS {
                    add(METER_PARAM + 1 + id, gain);
                }
            }
        }
    }
}

impl Class for TwinGain {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IEditController,
        IProcessContextRequirements,
    );
}

impl IPluginBaseTrait for TwinGain {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        self.start_module_test();
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        #[cfg(target_os = "linux")]
        drop(locked(&self.registered).take());
        #[cfg(windows)]
        drop(locked(&self.command_timer).take());
        // Released outside the lock, since releasing runs host code.
        let handler = locked(&self.handler).take();
        drop(handler);
        handler::forget();
        if self.view.is_some() {
            record("twin.terminate");
        }
        kResultOk
    }
}

impl IComponentTrait for TwinGain {
    unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kNotImplemented
    }

    unsafe fn getBusCount(&self, kind: MediaType, direction: BusDirection) -> int32 {
        if kind != MediaTypes_::kAudio as MediaType {
            return 0;
        }
        let side = self.side.is_some() && direction == BusDirections_::kInput as BusDirection;
        1 + int32::from(side)
    }

    unsafe fn getBusInfo(
        &self,
        kind: MediaType,
        direction: BusDirection,
        index: int32,
        bus: *mut BusInfo,
    ) -> tresult {
        // SAFETY: `self` answers for itself.
        if index < 0 || index >= unsafe { self.getBusCount(kind, direction) } {
            return kInvalidArgument;
        }
        let Some(channels) = self.side.filter(|_| index == 1) else {
            // SAFETY: the host gives a struct to fill.
            return unsafe { fill_bus(bus, kind, direction, 2, "Main") };
        };
        // SAFETY: as above.
        unsafe {
            fill_bus(bus, kind, direction, channels as int32, "Sidechain");
            (*bus).busType = BusTypes_::kAux as BusType;
            (*bus).flags = 0;
        }
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        kind: MediaType,
        direction: BusDirection,
        index: int32,
        state: TBool,
    ) -> tresult {
        if self.side.is_some()
            && index == 1
            && kind == MediaTypes_::kAudio as MediaType
            && direction == BusDirections_::kInput as BusDirection
        {
            self.side_on.store(state != 0, Ordering::SeqCst);
            record(if state != 0 { "side on" } else { "side off" });
        }
        kResultOk
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        if state == 0 {
            return kResultOk;
        }
        match self.fault {
            Fault::Slow => std::thread::sleep(Duration::from_secs(1)),
            // Only where the test says so, so that the same class can load on a later try.
            Fault::CrashActivate if std::env::var_os(CRASH_ENV).is_some() => std::process::abort(),
            Fault::HangActivate => loop {
                std::thread::sleep(Duration::from_secs(1));
            },
            _ => {}
        }
        let latency = self.latency.load(Ordering::SeqCst);
        self.active_latency.store(latency, Ordering::SeqCst);
        self.restart_asked.store(false, Ordering::SeqCst);
        kResultOk
    }

    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        let Some((gain, latency, inverted)) = (unsafe { read_component_state(stream) }) else {
            return kResultFalse;
        };
        store(&self.gain, gain);
        self.latency.store(latency, Ordering::SeqCst);
        self.inverted.store(inverted, Ordering::SeqCst);
        kResultOk
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        if self.fault == Fault::HangSave {
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let mut bytes = component_state(
            load(&self.gain),
            self.latency.load(Ordering::SeqCst),
            self.inverted.load(Ordering::SeqCst),
        );
        // SAFETY: the host gives a live stream, which only reads the bytes.
        unsafe {
            let Some(stream) = ComRef::from_raw(stream) else {
                return kInvalidArgument;
            };
            let mut count = 0;
            stream.write(bytes.as_mut_ptr().cast(), STATE_BYTES as int32, &mut count)
        }
    }
}

impl IAudioProcessorTrait for TwinGain {
    unsafe fn setBusArrangements(
        &self,
        _: *mut SpeakerArrangement,
        _: int32,
        _: *mut SpeakerArrangement,
        _: int32,
    ) -> tresult {
        kResultOk
    }

    unsafe fn getBusArrangement(
        &self,
        direction: BusDirection,
        index: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        let side = self
            .side
            .filter(|_| index == 1 && direction == BusDirections_::kInput as BusDirection);
        // SAFETY: the host gives room for one arrangement.
        unsafe {
            *arrangement = match side {
                // One speaker for each channel.
                Some(channels) if channels != 2 => (1 << channels) - 1,
                _ => SpeakerArr::kStereo,
            };
        }
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as int32 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        self.active_latency.load(Ordering::SeqCst)
    }

    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        if state != 0 {
            if self.fault == Fault::RefusesOnce && !self.refused.swap(true, Ordering::SeqCst) {
                return kResultFalse;
            }
            // A reset is processing switched off and on.
            for line in &mut locked(&self.lines).0 {
                line.fill(0.0);
            }
        }
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host gives a whole `ProcessData`, and everything in it lives for this
        // call.
        unsafe {
            let data = &*data;
            if data.numSamples <= 0 {
                record("twin.flush");
                self.apply_params(data);
                return kResultOk;
            }
            match self.fault {
                Fault::CrashProcess => std::process::abort(),
                Fault::Errors => return kInternalError,
                Fault::Burn => {
                    let began = Instant::now();
                    while began.elapsed() < Duration::from_millis(500) {
                        std::hint::spin_loop();
                    }
                }
                _ => {}
            }
            self.apply_params(data);
            if self.fault == Fault::RestartLoop {
                self.ask_for_restart();
            }
            self.run_audio(data);
            self.report(data);
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        TAIL
    }
}

impl IProcessContextRequirementsTrait for TwinGain {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        0
    }
}

impl IEditControllerTrait for TwinGain {
    unsafe fn setComponentState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        let Some((gain, latency, _)) = (unsafe { read_component_state(stream) }) else {
            return kResultFalse;
        };
        store(&self.shown[0], gain);
        store(&self.shown[1], latency_value(latency));
        kResultOk
    }

    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getParameterCount(&self) -> int32 {
        if self.fault == Fault::Flood {
            (METER_PARAM + 1 + FLOOD_PARAMS) as int32
        } else {
            METER_PARAM as int32 + 1
        }
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        use ParameterInfo_::ParameterFlags_::kIsReadOnly;
        // SAFETY: `self` answers for itself, and the host gives a struct to fill.
        unsafe {
            if !(0..self.getParameterCount()).contains(&index) {
                return kInvalidArgument;
            }
            match index as u32 {
                GAIN_PARAM => fill_param(info, GAIN_PARAM, "gain", "dB", gain_value(0.0)),
                LATENCY_PARAM => {
                    fill_param(info, LATENCY_PARAM, "latency", "", latency_value(64));
                }
                METER_PARAM => {
                    fill_param(info, METER_PARAM, "meter", "", 0.0);
                    (*info).flags = kIsReadOnly as int32;
                }
                id => fill_param(info, id, "extra", "", 0.0),
            }
        }
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        value: ParamValue,
        text: *mut String128,
    ) -> tresult {
        record("twin.text");
        // A window's knob, turned on the main thread, as the handler demands.
        if id == GAIN_PARAM
            && value == GESTURE_VALUE
            && let Some(handler) = self.handler()
        {
            // SAFETY: we hold a reference to the handler.
            unsafe {
                handler.beginEdit(id);
                handler.performEdit(id, value);
                handler.endEdit(id);
            }
        }
        let shown = match id {
            GAIN_PARAM => format!("{:.1}", value * 72.0 - 60.0),
            LATENCY_PARAM => latency_frames(value).to_string(),
            _ => value.to_string(),
        };
        // SAFETY: the host gives a `String128`.
        unsafe { copy_wstring(&shown, &mut *text) };
        kResultOk
    }

    unsafe fn getParamValueByString(
        &self,
        _: ParamID,
        _: *mut TChar,
        _: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        self.shown.get(id as usize).map_or(0.0, load)
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        if self.view.is_some() {
            record(format!("controller {id} {value}"));
        }
        match self.shown.get(id as usize) {
            Some(slot) => {
                store(slot, value);
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        // SAFETY: the host gives its handler, or null.
        unsafe { handler::remember(handler, &self.shown) };
        if self.view.is_some() && !handler.is_null() {
            commands::remember(&self.gain, &self.inverted);
            #[cfg(windows)]
            {
                *locked(&self.command_timer) = Some(commands::CommandTimer::start());
            }
        }
        // SAFETY: the host gives its handler.
        let new = unsafe { ComRef::from_raw(handler) }.map(|handler| handler.to_com_ptr());
        let old = std::mem::replace(&mut *locked(&self.handler), new);
        drop(old);
        kResultOk
    }

    unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
        self.view.map_or(std::ptr::null_mut(), view::create)
    }
}

#[derive(Clone, Copy, Default)]
struct Voice {
    amplitude: f32,
    phase: f32,
    /// The key is down.
    held: bool,
    /// Frames left of the release, once it has started.
    release_left: u32,
}

struct Voices {
    voices: [Voice; 128],
    sustain: bool,
    sample_rate: f32,
}

impl Voices {
    fn note_off(&mut self, key: usize) {
        let sustain = self.sustain;
        let voice = &mut self.voices[key % 128];
        voice.held = false;
        if !sustain && voice.amplitude > 0.0 {
            voice.release_left = RELEASE_FRAMES;
        }
    }

    fn set_sustain(&mut self, down: bool) {
        self.sustain = down;
        if down {
            return;
        }
        for voice in &mut self.voices {
            if !voice.held && voice.amplitude > 0.0 && voice.release_left == 0 {
                voice.release_left = RELEASE_FRAMES;
            }
        }
    }

    fn handle(&mut self, event: &Event) {
        if u32::from(event.r#type) == Event_::EventTypes_::kNoteOnEvent as u32 {
            // SAFETY: the type says which member the host filled.
            let note = unsafe { event.__field0.noteOn };
            self.voices[note.pitch as usize % 128] = Voice {
                amplitude: 0.25 * note.velocity,
                phase: 0.0,
                held: true,
                release_left: 0,
            };
        } else if u32::from(event.r#type) == Event_::EventTypes_::kNoteOffEvent as u32 {
            // SAFETY: as above.
            let note = unsafe { event.__field0.noteOff };
            self.note_off(note.pitch as usize);
        }
    }

    fn next_sample(&mut self) -> f32 {
        let mut sum = 0.0;
        for (key, voice) in self.voices.iter_mut().enumerate() {
            if voice.amplitude == 0.0 {
                continue;
            }
            let mut level = voice.amplitude;
            if voice.release_left > 0 {
                level *= voice.release_left as f32 / RELEASE_FRAMES as f32;
                voice.release_left -= 1;
                if voice.release_left == 0 {
                    voice.amplitude = 0.0;
                }
            }
            // A cosine, so the first frame of a note is not silent.
            sum += level * voice.phase.cos();
            let frequency = 440.0 * ((key as f32 - 69.0) / 12.0).exp2();
            voice.phase = (voice.phase + TAU * frequency / self.sample_rate) % TAU;
        }
        sum
    }
}

/// An instrument with one sine per held key and a short linear release. Its one parameter is
/// the sustain pedal, which MIDI controller 64 moves.
pub(crate) struct TwinSynth {
    voices: Mutex<Voices>,
    shown: AtomicU64,
    _alive: Alive,
}

impl TwinSynth {
    pub(crate) fn new() -> Self {
        Self {
            voices: Mutex::new(Voices {
                voices: [Voice::default(); 128],
                sustain: false,
                sample_rate: 48_000.0,
            }),
            shown: AtomicU64::new(0.0_f64.to_bits()),
            _alive: Alive::new(),
        }
    }
}

impl Class for TwinSynth {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IEditController,
        IMidiMapping,
        IProcessContextRequirements,
    );
}

impl IPluginBaseTrait for TwinSynth {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for TwinSynth {
    unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kNotImplemented
    }

    unsafe fn getBusCount(&self, kind: MediaType, direction: BusDirection) -> int32 {
        let event = kind == MediaTypes_::kEvent as MediaType;
        let input = direction == BusDirections_::kInput as BusDirection;
        int32::from(event == input)
    }

    unsafe fn getBusInfo(
        &self,
        kind: MediaType,
        direction: BusDirection,
        index: int32,
        bus: *mut BusInfo,
    ) -> tresult {
        // SAFETY: `self` answers for itself.
        if index != 0 || unsafe { self.getBusCount(kind, direction) } == 0 {
            return kInvalidArgument;
        }
        let event = kind == MediaTypes_::kEvent as MediaType;
        let (channels, name) = if event { (16, "Notes") } else { (2, "Main") };
        // SAFETY: the host gives a struct to fill.
        unsafe { fill_bus(bus, kind, direction, channels, name) }
    }

    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: int32, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
}

impl IAudioProcessorTrait for TwinSynth {
    unsafe fn setBusArrangements(
        &self,
        _: *mut SpeakerArrangement,
        _: int32,
        _: *mut SpeakerArrangement,
        _: int32,
    ) -> tresult {
        kResultOk
    }

    unsafe fn getBusArrangement(
        &self,
        _: BusDirection,
        _: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        // SAFETY: the host gives room for one arrangement.
        unsafe { *arrangement = SpeakerArr::kStereo };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as int32 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        0
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        // SAFETY: the host gives the setup.
        locked(&self.voices).sample_rate = unsafe { (*setup).sampleRate as f32 };
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        if state != 0 {
            let mut voices = locked(&self.voices);
            voices.voices = [Voice::default(); 128];
            voices.sustain = false;
        }
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host gives a whole `ProcessData`, and everything in it lives for this
        // call.
        unsafe {
            let data = &*data;
            let events = audio::events(data.inputEvents);
            let pedal = audio::points(data.inputParameterChanges, 0);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            let mut voices = locked(&self.voices);
            let mut events = events.iter().peekable();
            let mut pedal = pedal.iter().peekable();
            for frame in 0..data.numSamples.max(0) as usize {
                while let Some(&(_, value)) = pedal.next_if(|point| point.0 as usize <= frame) {
                    voices.set_sustain(value >= 0.5);
                }
                while let Some(event) = events.next_if(|e| e.sampleOffset as usize <= frame) {
                    voices.handle(event);
                }
                let sample = voices.next_sample();
                for channel in output {
                    channel.add(frame).write(sample);
                }
            }
            // What no frame reached, as in a call without audio.
            for &(_, value) in pedal {
                voices.set_sustain(value >= 0.5);
            }
            for event in events {
                voices.handle(event);
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        RELEASE_FRAMES
    }
}

impl IProcessContextRequirementsTrait for TwinSynth {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        0
    }
}

impl IMidiMappingTrait for TwinSynth {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: int32,
        _: int16,
        controller: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if bus != 0 || controller != SUSTAIN_CONTROLLER {
            return kResultFalse;
        }
        // SAFETY: the host gives room for one ID.
        unsafe { *id = 0 };
        kResultOk
    }
}

impl IEditControllerTrait for TwinSynth {
    unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }

    unsafe fn getParameterCount(&self) -> int32 {
        1
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        // SAFETY: the host gives a struct to fill.
        unsafe { fill_param(info, 0, "sustain", "", 0.0) };
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        _: ParamID,
        _: ParamValue,
        _: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(
        &self,
        _: ParamID,
        _: *mut TChar,
        _: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn plainParamToNormalized(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }

    unsafe fn getParamNormalized(&self, _: ParamID) -> ParamValue {
        load(&self.shown)
    }

    unsafe fn setParamNormalized(&self, _: ParamID, value: ParamValue) -> tresult {
        store(&self.shown, value);
        kResultOk
    }

    unsafe fn setComponentHandler(&self, _: *mut IComponentHandler) -> tresult {
        kResultOk
    }

    unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
        std::ptr::null_mut()
    }
}
