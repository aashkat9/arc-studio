//! The effect classes: one type, whose variant picks the fault.
#![allow(unsafe_code, non_snake_case)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef};

use crate::audio;
use crate::factory::{
    BROKEN_CONTROLLER_PART, FALSE_CONTROLLER, GAIN_CONTROLLER, WAITS_CONTROLLER, WILD_CONTROLLER,
    class_id, copy_wstring,
};
use crate::handler::HandlerCall;
use crate::{Alive, handler, messages, record, state};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    Gain,
    FailsInit,
    ResetsBuses,
    QuietBuses,
    NoController,
    BrokenController,
    Mono,
    RefusesActive,
    WildCounts,
    NoSetProcessing,
    AuxBuses,
    NeedsContext,
    FailsProcess,
    OutputFlood,
    SilentFlag,
    WaitsForBlocks,
    FalseResults,
    RefusesState,
    CallsFromAudio,
    MessageFlood,
    Crashes,
}

const GAIN_PARAM: ParamID = 0;
const METER_PARAM: ParamID = 2;

pub(crate) struct Effect {
    variant: Variant,
    /// Whether the main input and output are activated.
    buses: [AtomicBool; 2],
    /// Normalized, as `f64` bits. It lasts between blocks.
    gain: AtomicU64,
    /// The host and the other part, to send messages with.
    host: Mutex<Option<ComPtr<IHostApplication>>>,
    peer: Mutex<Option<ComPtr<IConnectionPoint>>>,
    _alive: Alive,
}

impl Effect {
    pub(crate) fn new(variant: Variant) -> Self {
        Self {
            variant,
            buses: Default::default(),
            gain: AtomicU64::new(0.5_f64.to_bits()),
            host: Mutex::new(None),
            peer: Mutex::new(None),
            _alive: Alive::new(),
        }
    }

    /// Audio buses each way.
    fn bus_count(&self) -> i32 {
        if self.variant == Variant::AuxBuses {
            2
        } else {
            1
        }
    }

    /// Output = input times twice the Gain parameter, changed exactly at each point's frame.
    ///
    /// # Safety
    ///
    /// `data` must be what a host passes to `process`.
    unsafe fn apply_gain(&self, data: &ProcessData) {
        // SAFETY: the caller's promise covers every pointer used here.
        unsafe {
            let points = audio::points(data.inputParameterChanges, GAIN_PARAM);
            let input = audio::channels(data.inputs, data.numInputs, 0);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            let mut gain = f64::from_bits(self.gain.load(Ordering::Relaxed));
            let mut next = points.iter().peekable();
            let mut peak = 0.0_f32;
            for frame in 0..data.numSamples.max(0) as usize {
                while let Some(&(_, value)) = next.next_if(|point| point.0 as usize <= frame) {
                    gain = value;
                }
                for (from, to) in input.iter().zip(output) {
                    let sample = from.add(frame).read() * (2.0 * gain) as f32;
                    to.add(frame).write(sample);
                    peak = peak.max(sample.abs());
                }
            }
            // Points that no frame reached, as in a call without audio.
            if let Some(&(_, value)) = next.last() {
                gain = value;
            }
            self.gain.store(gain.to_bits(), Ordering::Relaxed);
            if data.numSamples > 0 {
                add_output_point(data.outputParameterChanges, METER_PARAM, f64::from(peak));
            }
        }
    }

    /// What the two classes that talk from inside `process` do in one call.
    fn talk(&self) {
        let host = self.host.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = self.peer.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some(host), Some(peer)) = (host.as_ref(), peer.as_ref()) else {
            return;
        };
        match self.variant {
            Variant::CallsFromAudio => {
                messages::send_twice(host, peer, c"audio");
                handler::call(HandlerCall::Perform as u32, GAIN_PARAM, 0.25);
                handler::call(
                    HandlerCall::Restart as u32,
                    RestartFlags_::kLatencyChanged as u32,
                    0.0,
                );
                handler::call(HandlerCall::Dirty as u32, 0, 0.0);
            }
            Variant::MessageFlood => messages::flood(host, peer),
            _ => {}
        }
    }

    fn arrangement(&self) -> SpeakerArrangement {
        if self.variant == Variant::Mono {
            SpeakerArr::kMono
        } else {
            SpeakerArr::kStereo
        }
    }
}

impl Class for Effect {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IProcessContextRequirements,
        IConnectionPoint,
    );
}

/// Whether the host object answers `getName`, as u-he and Waves plugins require.
unsafe fn host_has_a_name(context: *mut FUnknown) -> bool {
    // SAFETY: the context is null or a live object of the host.
    let Some(context) = (unsafe { ComRef::from_raw(context) }) else {
        return false;
    };
    let Some(host) = context.cast::<IHostApplication>() else {
        return false;
    };
    let mut name: String128 = [0; 128];
    // SAFETY: `name` is a whole `String128`.
    unsafe { host.getName(&mut name) == kResultOk && name[0] != 0 }
}

/// # Safety
///
/// `changes` must be null or a live parameter list.
unsafe fn add_output_point(changes: *mut IParameterChanges, id: ParamID, value: f64) {
    // SAFETY: the caller's promise; the queue lives as long as the list.
    unsafe {
        let Some(changes) = ComRef::from_raw(changes) else {
            return;
        };
        let mut index = 0;
        if let Some(queue) = ComRef::from_raw(changes.addParameterData(&id, &mut index)) {
            queue.addPoint(0, value, &mut index);
        }
    }
}

/// # Safety
///
/// Every pointer of `channels` must be valid for `frames` samples.
unsafe fn fill(channels: &[*mut f32], frames: usize, value: f32) {
    for channel in channels {
        for frame in 0..frames {
            // SAFETY: the caller's promise.
            unsafe { channel.add(frame).write(value) };
        }
    }
}

/// Whether the context has everything a host can always give.
fn context_is_complete(context: *mut ProcessContext) -> bool {
    use ProcessContext_::StatesAndFlags_::*;
    let needed =
        (kTempoValid | kTimeSigValid | kProjectTimeMusicValid | kBarPositionValid | kContTimeValid)
            as u32;
    // SAFETY: the host passes null or a context that lives for this call.
    let Some(context) = (unsafe { context.as_ref() }) else {
        return false;
    };
    context.state & needed == needed
        && context.tempo > 0.0
        && context.timeSigNumerator > 0
        && context.timeSigDenominator > 0
}

/// More events and parameters than the host's lists hold.
///
/// # Safety
///
/// `data` must be what a host passes to `process`.
unsafe fn flood(data: &ProcessData) {
    // SAFETY: the caller's promise; an event is plain data, and all zeros is one.
    unsafe {
        if let Some(events) = ComRef::from_raw(data.outputEvents) {
            let mut event: Event = std::mem::zeroed();
            for _ in 0..3000 {
                events.addEvent(&mut event);
            }
        }
        for id in 0..2000 {
            add_output_point(data.outputParameterChanges, id, 0.5);
        }
    }
}

impl IPluginBaseTrait for Effect {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        record("component.initialize");
        if self.variant == Variant::Crashes {
            std::process::abort();
        }
        // SAFETY: the context comes from the host.
        if self.variant == Variant::FailsInit || !unsafe { host_has_a_name(context) } {
            return kInternalError;
        }
        // SAFETY: as above.
        let host = unsafe { ComRef::from_raw(context) }.and_then(|c| c.cast::<IHostApplication>());
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = host;
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        record("component.terminate");
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = None;
        kResultOk
    }
}

impl IComponentTrait for Effect {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        let number = match self.variant {
            Variant::NoController => return kNotImplemented,
            Variant::BrokenController => BROKEN_CONTROLLER_PART,
            Variant::WildCounts => WILD_CONTROLLER,
            Variant::WaitsForBlocks => WAITS_CONTROLLER,
            Variant::FalseResults => FALSE_CONTROLLER,
            _ => GAIN_CONTROLLER,
        };
        // SAFETY: the host gives room for one ID.
        unsafe { *id = class_id(number) };
        kResultOk
    }

    unsafe fn setIoMode(&self, mode: IoMode) -> tresult {
        record(format!("component.setIoMode {mode}"));
        kResultOk
    }

    unsafe fn getBusCount(&self, kind: MediaType, direction: BusDirection) -> int32 {
        if kind == MediaTypes_::kAudio as MediaType {
            self.bus_count()
        } else if self.variant == Variant::WildCounts
            && direction == BusDirections_::kInput as BusDirection
        {
            -1
        } else {
            0
        }
    }

    unsafe fn getBusInfo(
        &self,
        kind: MediaType,
        direction: BusDirection,
        index: int32,
        bus: *mut BusInfo,
    ) -> tresult {
        if kind != MediaTypes_::kAudio as MediaType || !(0..self.bus_count()).contains(&index) {
            return kInvalidArgument;
        }
        // SAFETY: the host gives a struct to fill.
        let bus = unsafe { &mut *bus };
        bus.mediaType = kind;
        bus.direction = direction;
        bus.channelCount = if self.variant == Variant::Mono { 1 } else { 2 };
        let input = direction == BusDirections_::kInput as BusDirection;
        copy_wstring(if input { "Input" } else { "Output" }, &mut bus.name);
        let aux = index > 0;
        bus.busType = if aux {
            BusTypes_::kAux
        } else {
            BusTypes_::kMain
        } as BusType;
        bus.flags = if aux || self.variant == Variant::QuietBuses {
            0
        } else {
            BusInfo_::BusFlags_::kDefaultActive as uint32
        };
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
        let input = direction == BusDirections_::kInput as BusDirection;
        let side = if input { "input" } else { "output" };
        record(format!("component.activateBus {side} {index} {state}"));
        if kind != MediaTypes_::kAudio as MediaType || !(0..self.bus_count()).contains(&index) {
            return kInvalidArgument;
        }
        if self.variant == Variant::QuietBuses && input {
            return kResultFalse;
        }
        if index == 0 {
            self.buses[usize::from(!input)].store(state != 0, Ordering::Relaxed);
        }
        kResultOk
    }

    unsafe fn setActive(&self, state: TBool) -> tresult {
        record(format!("component.setActive {state}"));
        let output_is_off = !self.buses[1].load(Ordering::Relaxed);
        match self.variant {
            Variant::RefusesActive if state != 0 => kResultFalse,
            Variant::ResetsBuses | Variant::QuietBuses if state != 0 && output_is_off => {
                kResultFalse
            }
            _ => kResultOk,
        }
    }

    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        let (kind, value) = unsafe { (state::kind(stream), state::read(stream)) };
        let Some(value) = value else {
            return kResultFalse;
        };
        record(format!("component.setState {value} {kind}"));
        if self.variant == Variant::RefusesState {
            return kResultFalse;
        }
        self.gain.store(value.to_bits(), Ordering::Relaxed);
        kResultOk
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        let gain = f64::from_bits(self.gain.load(Ordering::Relaxed));
        // SAFETY: the host gives a live stream.
        unsafe { state::write(stream, gain) }
    }
}

impl IAudioProcessorTrait for Effect {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        input_count: int32,
        outputs: *mut SpeakerArrangement,
        output_count: int32,
    ) -> tresult {
        record("processor.setBusArrangements");
        if self.variant == Variant::ResetsBuses {
            for bus in &self.buses {
                bus.store(false, Ordering::Relaxed);
            }
        }
        if input_count != self.bus_count() || output_count != self.bus_count() {
            return kResultFalse;
        }
        // SAFETY: the host gives as many arrangements as it says.
        let asked = unsafe { [*inputs, *outputs] };
        if asked == [self.arrangement(); 2] {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getBusArrangement(
        &self,
        _: BusDirection,
        index: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        if !(0..self.bus_count()).contains(&index) {
            return kInvalidArgument;
        }
        // SAFETY: the host gives room for one arrangement.
        unsafe { *arrangement = self.arrangement() };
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
        64
    }

    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        record("processor.setupProcessing");
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        audio::set_processing(state);
        if self.variant == Variant::NoSetProcessing {
            kNotImplemented
        } else {
            kResultOk
        }
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host gives a whole `ProcessData`, and everything in it lives for this
        // call.
        unsafe {
            let data = &mut *data;
            if audio::flush_shows_channels(data) {
                return kInternalError;
            }
            let frames = data.numSamples.max(0) as usize;
            let input = audio::channels(data.inputs, data.numInputs, 0);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            match self.variant {
                Variant::FailsProcess => {
                    let events = audio::events(data.inputEvents).len();
                    let parameters = ComRef::from_raw(data.inputParameterChanges)
                        .map_or(0, |changes| changes.getParameterCount());
                    record(format!("processor.process {events} {parameters}"));
                    fill(output, frames, 0.75);
                    return kInternalError;
                }
                Variant::NeedsContext if !context_is_complete(data.processContext) => {
                    return kInternalError;
                }
                Variant::AuxBuses if frames > 0 => {
                    let extra_in = audio::channels(data.inputs, data.numInputs, 1);
                    let extra_out = audio::channels(data.outputs, data.numOutputs, 1);
                    let all = [input, output, extra_in, extra_out];
                    let null = all.iter().any(|bus| bus.iter().any(|c| c.is_null()));
                    let heard = extra_in
                        .iter()
                        .any(|c| (0..frames).any(|f| c.add(f).read() != 0.0));
                    if null || extra_in.len() != 2 || extra_out.len() != 2 || heard {
                        return kInternalError;
                    }
                }
                _ => {}
            }
            audio::count_block(data);
            self.apply_gain(data);
            if frames > 0 {
                self.talk();
            }
            match self.variant {
                Variant::AuxBuses => {
                    fill(input, frames, 0.75);
                    fill(
                        audio::channels(data.inputs, data.numInputs, 1),
                        frames,
                        0.75,
                    );
                    fill(
                        audio::channels(data.outputs, data.numOutputs, 1),
                        frames,
                        0.75,
                    );
                }
                Variant::OutputFlood => flood(data),
                Variant::SilentFlag if data.numOutputs > 0 => {
                    fill(output, frames, 0.75);
                    (*data.outputs).silenceFlags = 0b11;
                }
                _ => {}
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        4800
    }
}

impl IProcessContextRequirementsTrait for Effect {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        0
    }
}

impl IConnectionPointTrait for Effect {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        record("component.connect");
        // SAFETY: `other` comes from the host.
        let peer = unsafe { ComRef::from_raw(other) }.map(|other| other.to_com_ptr());
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = peer;
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        record("component.disconnect");
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = None;
        kResultOk
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        // SAFETY: the message is null or live for this call.
        let Some((id, value)) = (unsafe { messages::read(message) }) else {
            return kInvalidArgument;
        };
        record(format!("component.notify {id} {value}"));
        kResultOk
    }
}
