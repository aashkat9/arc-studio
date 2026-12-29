//! An instrument that is its own controller. It has one note input and one audio output.
#![allow(unsafe_code, non_snake_case)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use vst3::Class;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;

use crate::audio;
use crate::factory::copy_wstring;
use crate::handler::{self, MAPPED_CONTROLLER, Values};
use crate::{Alive, record};

pub(crate) struct Synth {
    /// Channel, key and velocity of every held note.
    held: Mutex<Vec<(i16, i16, f32)>>,
    /// The Level parameter, as the controller has it and as the processor does.
    values: Values,
    level: AtomicU64,
    _alive: Alive,
}

impl Synth {
    pub(crate) fn new() -> Self {
        Self {
            held: Mutex::new(Vec::new()),
            values: handler::values([1.0, 0.0, 0.0]),
            level: AtomicU64::new(1.0_f64.to_bits()),
            _alive: Alive::new(),
        }
    }
}

/// Records a note event and applies it to the held notes.
fn apply(held: &mut Vec<(i16, i16, f32)>, event: &Event) {
    let offset = event.sampleOffset;
    if u32::from(event.r#type) == Event_::EventTypes_::kNoteOnEvent as u32 {
        // SAFETY: the type says which member the host filled.
        let note = unsafe { event.__field0.noteOn };
        let NoteOnEvent {
            channel,
            pitch,
            velocity,
            noteId,
            ..
        } = note;
        record(format!(
            "synth.noteOn {offset} {channel} {pitch} {velocity} {noteId}"
        ));
        held.push((channel, pitch, velocity));
    } else if u32::from(event.r#type) == Event_::EventTypes_::kNoteOffEvent as u32 {
        // SAFETY: as above.
        let note = unsafe { event.__field0.noteOff };
        let NoteOffEvent {
            channel,
            pitch,
            velocity,
            noteId,
            ..
        } = note;
        record(format!(
            "synth.noteOff {offset} {channel} {pitch} {velocity} {noteId}"
        ));
        held.retain(|note| (note.0, note.1) != (channel, pitch));
    }
}

impl Class for Synth {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IEditController,
        IMidiMapping,
        IProcessContextRequirements,
        IConnectionPoint,
    );
}

impl IPluginBaseTrait for Synth {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        record("component.initialize");
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        record("component.terminate");
        handler::forget();
        kResultOk
    }
}

impl IComponentTrait for Synth {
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
        // SAFETY: the host gives a struct to fill.
        let bus = unsafe { &mut *bus };
        let event = kind == MediaTypes_::kEvent as MediaType;
        bus.mediaType = kind;
        bus.direction = direction;
        bus.channelCount = if event { 16 } else { 2 };
        copy_wstring(if event { "Notes" } else { "Output" }, &mut bus.name);
        bus.busType = BusTypes_::kMain as BusType;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as uint32;
        kResultOk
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

impl IAudioProcessorTrait for Synth {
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

    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        kResultOk
    }

    unsafe fn setProcessing(&self, state: TBool) -> tresult {
        audio::set_processing(state);
        kResultOk
    }

    /// Output = the sum of the velocities of the held notes, so that a test sees each note's
    /// exact frame.
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host gives a whole `ProcessData`, and everything in it lives for this
        // call.
        unsafe {
            let data = &*data;
            if audio::flush_shows_channels(data) {
                return kInternalError;
            }
            let events = audio::events(data.inputEvents);
            let output = audio::channels(data.outputs, data.numOutputs, 0);
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            let mut next = events.iter().peekable();
            let points = audio::points(data.inputParameterChanges, 0);
            let mut points = points.iter().peekable();
            let mut volume = f64::from_bits(self.level.load(Ordering::Relaxed));
            for frame in 0..data.numSamples.max(0) as usize {
                while let Some(event) = next.next_if(|event| event.sampleOffset as usize <= frame) {
                    apply(&mut held, event);
                }
                while let Some(&(_, value)) = points.next_if(|point| point.0 as usize <= frame) {
                    volume = value;
                }
                let level = held.iter().map(|note| note.2).sum::<f32>() * volume as f32;
                for channel in output {
                    channel.add(frame).write(level);
                }
            }
            for event in next {
                apply(&mut held, event);
            }
            // Points that no frame reached, as in a call without audio.
            if let Some(&(_, value)) = points.last() {
                volume = value;
            }
            self.level.store(volume.to_bits(), Ordering::Relaxed);
            audio::count_block(data);
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

impl IProcessContextRequirementsTrait for Synth {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        0
    }
}

impl IMidiMappingTrait for Synth {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: int32,
        _: int16,
        controller: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if bus != 0 || controller as u32 != MAPPED_CONTROLLER.load(Ordering::SeqCst) {
            return kResultFalse;
        }
        // SAFETY: the host gives room for one ID.
        unsafe { *id = 0 };
        kResultOk
    }
}

impl IEditControllerTrait for Synth {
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
        let info = unsafe { &mut *info };
        info.id = 0;
        copy_wstring("Level", &mut info.title);
        copy_wstring("Level", &mut info.shortTitle);
        copy_wstring("", &mut info.units);
        info.stepCount = 0;
        info.defaultNormalizedValue = 1.0;
        info.unitId = 0;
        info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate as int32;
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

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        handler::value(&self.values, id)
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        if handler::set_value(&self.values, id, value) {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        record("controller.setComponentHandler");
        // SAFETY: the host gives its handler.
        unsafe { handler::remember(handler, &self.values) };
        kResultOk
    }

    unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
        std::ptr::null_mut()
    }
}

impl IConnectionPointTrait for Synth {
    unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
        record("component.connect");
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        record("component.disconnect");
        kResultOk
    }

    unsafe fn notify(&self, _: *mut IMessage) -> tresult {
        kResultOk
    }
}
