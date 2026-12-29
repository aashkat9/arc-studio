//! The separate controller classes.
#![allow(unsafe_code, non_snake_case)]

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef};

use crate::audio::BLOCKS;
use crate::factory::copy_wstring;
use crate::handler::{self, HandlerCall, Values};
use crate::{Alive, messages, record, state};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControllerKind {
    Gain,
    Broken,
    Wild,
    Waits,
    FalseResults,
}

pub(crate) struct Controller {
    kind: ControllerKind,
    host: Mutex<Option<ComPtr<IHostApplication>>>,
    peer: Mutex<Option<ComPtr<IConnectionPoint>>>,
    /// Gain, Mode and Meter.
    values: Values,
    _alive: Alive,
}

impl Controller {
    pub(crate) fn new(kind: ControllerKind) -> Self {
        Self {
            kind,
            host: Mutex::new(None),
            peer: Mutex::new(None),
            values: handler::values([0.5, 0.0, 0.0]),
            _alive: Alive::new(),
        }
    }

    fn answer(&self, result: tresult) -> tresult {
        if self.kind == ControllerKind::FalseResults {
            kResultFalse
        } else {
            result
        }
    }

    /// Sends `hello 42` in a message made by the host, as JUCE does to find its processor.
    unsafe fn greet(&self, other: *mut IConnectionPoint) {
        let host = self
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // SAFETY: the host passed `other`, which lives for this call.
        let (Some(host), Some(other)) = (host, unsafe { ComRef::from_raw(other) }) else {
            return;
        };
        if let Some(message) = messages::create(&host, c"hello", 42) {
            // SAFETY: both are live.
            unsafe { other.notify(message.as_ptr()) };
        }
    }

    /// Sends `answer` to the component from a thread of its own.
    fn answer_from_another_thread(&self) {
        let host = self.host.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = self.peer.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some(host), Some(peer)) = (host.as_ref(), peer.as_ref()) else {
            return;
        };
        // Addresses, as the pointers may not cross threads by type.
        let (host, peer) = (host.as_ptr() as usize, peer.as_ptr() as usize);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                // SAFETY: both are held by this controller while it waits for the thread.
                let (host, peer) = unsafe {
                    (
                        ComRef::from_raw(host as *mut IHostApplication),
                        ComRef::from_raw(peer as *mut IConnectionPoint),
                    )
                };
                if let (Some(host), Some(peer)) = (host, peer)
                    && let Some(message) = messages::create(&host.to_com_ptr(), c"answer", 0)
                {
                    // SAFETY: both are live.
                    unsafe { peer.notify(message.as_ptr()) };
                }
            });
        });
    }
}

/// Whether 100 more blocks run while this call waits; gives up after ten seconds.
fn wait_for_blocks() -> bool {
    let start = BLOCKS.load(Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    while BLOCKS.load(Ordering::SeqCst) < start + 100 {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

impl Class for Controller {
    type Interfaces = (IEditController, IConnectionPoint, IMidiMapping2, IUnitInfo);
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        record("controller.initialize");
        if self.kind == ControllerKind::Broken {
            return kInternalError;
        }
        // SAFETY: the context is null or a live object of the host.
        let host = unsafe { ComRef::from_raw(context) }.and_then(|c| c.cast::<IHostApplication>());
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = host;
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        record("controller.terminate");
        handler::forget();
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = None;
        kResultOk
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        let Some(value) = (unsafe { state::read(stream) }) else {
            return kResultFalse;
        };
        record(format!("controller.setComponentState {value}"));
        handler::set_value(&self.values, 0, value);
        self.answer(kResultOk)
    }

    /// The controller's own state is the Mode parameter.
    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        let Some(value) = (unsafe { state::read(stream) }) else {
            return kResultFalse;
        };
        record(format!("controller.setState {value}"));
        handler::set_value(&self.values, 1, value);
        kResultOk
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        // SAFETY: the host gives a live stream.
        unsafe { state::write(stream, handler::value(&self.values, 1)) }
    }

    unsafe fn getParameterCount(&self) -> int32 {
        match self.kind {
            ControllerKind::Wild => int32::MAX,
            ControllerKind::Gain => 4,
            _ => 3,
        }
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        use ParameterInfo_::ParameterFlags_::{kCanAutomate, kIsHidden, kIsReadOnly};
        let wild = self.kind == ControllerKind::Wild;
        let (title, steps, default, flags) = match index {
            0 => ("Gain", 0, 0.5, kCanAutomate),
            1 => ("Mode", 3, 0.0, kCanAutomate),
            2 if !wild => ("Meter", 0, 0.0, kIsHidden | kIsReadOnly),
            // Only the MIDI map uses it, and it is not marked hidden.
            3 if self.kind == ControllerKind::Gain => ("CC 3", 0, 0.0, 0),
            _ => return kInvalidArgument,
        };
        // SAFETY: the host gives a struct to fill.
        let info = unsafe { &mut *info };
        info.id = index as ParamID;
        copy_wstring(title, &mut info.title);
        if wild && index == 0 {
            info.title.fill(u16::from(b'x'));
        }
        copy_wstring(title, &mut info.shortTitle);
        copy_wstring(if index == 0 { "dB" } else { "" }, &mut info.units);
        info.stepCount = steps;
        info.defaultNormalizedValue = default;
        // Mode is in the inner of the two units.
        info.unitId = if index == 1 && self.kind == ControllerKind::Gain {
            2
        } else {
            0
        };
        info.flags = flags as int32;
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        _: ParamID,
        value: ParamValue,
        text: *mut String128,
    ) -> tresult {
        if self.kind == ControllerKind::Waits && !wait_for_blocks() {
            return kResultFalse;
        }
        // SAFETY: the host gives a `String128`.
        unsafe { copy_wstring(&value.to_string(), &mut *text) };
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
        handler::value(&self.values, id)
    }

    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        record(format!("controller.setParamNormalized {id} {value}"));
        if handler::set_value(&self.values, id, value) {
            self.answer(kResultOk)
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

/// Controller 1 of every channel moves Gain. Two more entries are ones a host must skip. The
/// gain effect also maps controller 3 to a parameter of its own.
impl IMidiMapping2Trait for Controller {
    unsafe fn getNumMidi2ControllerAssignments(&self, _: BusDirections) -> uint32 {
        0
    }

    unsafe fn getMidi2ControllerAssignments(
        &self,
        _: BusDirections,
        _: *const Midi2ControllerParamIDAssignmentList,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getNumMidi1ControllerAssignments(&self, _: BusDirections) -> uint32 {
        match self.kind {
            ControllerKind::Gain => 19,
            _ => 18,
        }
    }

    unsafe fn getMidi1ControllerAssignments(
        &self,
        _: BusDirections,
        list: *const Midi1ControllerParamIDAssignmentList,
    ) -> tresult {
        // SAFETY: the host gives a list with room for `count` entries.
        let entries = unsafe {
            let list = &*list;
            std::slice::from_raw_parts_mut(list.map, list.count as usize)
        };
        for (number, entry) in entries.iter_mut().enumerate() {
            let (bus, channel, controller, param) = match number {
                0..16 => (0, number, 1, 0),
                // Another bus, and a channel that does not exist.
                16 => (1, 0, 2, 0),
                17 => (0, 200, 2, 0),
                _ => (0, 0, 3, 3),
            };
            entry.pId = param;
            entry.busIndex = bus;
            entry.channel = channel as _;
            entry.controller = controller;
        }
        kResultOk
    }
}

/// Two units, "Outer" and inside it "Inner", for the gain effect only.
impl IUnitInfoTrait for Controller {
    unsafe fn getUnitCount(&self) -> int32 {
        match self.kind {
            ControllerKind::Gain => 2,
            _ => 0,
        }
    }

    unsafe fn getUnitInfo(&self, index: int32, unit: *mut UnitInfo) -> tresult {
        let (id, parent, name) = match index {
            0 => (1, kRootUnitId, "Outer"),
            1 => (2, 1, "Inner"),
            _ => return kInvalidArgument,
        };
        // SAFETY: the host gives a struct to fill.
        let unit = unsafe { &mut *unit };
        unit.id = id;
        unit.parentUnitId = parent;
        copy_wstring(name, &mut unit.name);
        unit.programListId = kNoProgramListId;
        kResultOk
    }

    unsafe fn getProgramListCount(&self) -> int32 {
        0
    }

    unsafe fn getProgramListInfo(&self, _: int32, _: *mut ProgramListInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramName(&self, _: ProgramListID, _: int32, _: *mut String128) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramInfo(
        &self,
        _: ProgramListID,
        _: int32,
        _: vst3::Steinberg::Vst::CString,
        _: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: int32) -> tresult {
        kNotImplemented
    }

    unsafe fn getProgramPitchName(
        &self,
        _: ProgramListID,
        _: int32,
        _: int16,
        _: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getSelectedUnit(&self) -> UnitID {
        kRootUnitId
    }

    unsafe fn selectUnit(&self, _: UnitID) -> tresult {
        kNotImplemented
    }

    unsafe fn getUnitByBus(
        &self,
        _: MediaType,
        _: BusDirection,
        _: int32,
        _: int32,
        _: *mut UnitID,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn setUnitProgramData(&self, _: int32, _: int32, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
}

impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        record("controller.connect");
        // SAFETY: `other` comes from the host.
        let peer = unsafe { ComRef::from_raw(other) }.map(|other| other.to_com_ptr());
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = peer;
        // SAFETY: as above.
        unsafe { self.greet(other) };
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        record("controller.disconnect");
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = None;
        kResultOk
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        // SAFETY: the message is null or live for this call.
        let Some((id, value)) = (unsafe { messages::read(message) }) else {
            return kInvalidArgument;
        };
        record(format!("controller.notify {id} {value}"));
        if id == "restart" {
            let flags = RestartFlags_::kLatencyChanged as u32;
            handler::call(HandlerCall::Restart as u32, flags, 0.0);
        }
        if id == "audio" && value == 2 {
            self.answer_from_another_thread();
        }
        kResultOk
    }
}
