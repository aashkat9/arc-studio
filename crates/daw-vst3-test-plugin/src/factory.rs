//! The exported entry points and the class list.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::{c_char, c_void};

use vst3::Steinberg::*;
use vst3::{Class, ComWrapper, uid};

use crate::controller::{Controller, ControllerKind};
use crate::effect::{Effect, Variant};
use crate::record;
use crate::synth::Synth;
use crate::twin::{Fault, ModuleTest, TwinGain, TwinSynth};
use crate::view::ViewKind;

pub(crate) const fn class_id(number: u32) -> TUID {
    uid(0x4152_4341, 0x5445_5354, 0, number)
}

/// The controller classes. They are not listed as plugins.
pub(crate) const GAIN_CONTROLLER: u32 = 0x101;
pub(crate) const BROKEN_CONTROLLER_PART: u32 = 0x102;
pub(crate) const WILD_CONTROLLER: u32 = 0x103;
pub(crate) const WAITS_CONTROLLER: u32 = 0x104;
pub(crate) const FALSE_CONTROLLER: u32 = 0x105;

const AUDIO: &str = "Audio Module Class";
const CONTROLLER: &str = "Component Controller Class";

/// Number, category, name, sub-categories.
const CLASSES: [(u32, &str, &str, &str); 53] = [
    (1, AUDIO, "Test Gain", "Fx|Tools"),
    (2, AUDIO, "Test Synth", "Instrument|Synth"),
    (3, AUDIO, "Fails Init", "Fx"),
    (4, AUDIO, "Resets Buses", "Fx"),
    (5, AUDIO, "Quiet Buses", "Fx"),
    (6, AUDIO, "No Controller", "Fx"),
    (7, AUDIO, "Broken Controller", "Fx"),
    (8, AUDIO, "Mono", "Fx"),
    (9, AUDIO, "Refuses Active", "Fx"),
    (10, AUDIO, "Wild Counts", "Fx"),
    (11, AUDIO, "No Set Processing", "Fx"),
    (12, AUDIO, "Aux Buses", "Fx"),
    (13, AUDIO, "Needs Context", "Fx"),
    (14, AUDIO, "Fails Process", "Fx"),
    (15, AUDIO, "Output Flood", "Fx"),
    (16, AUDIO, "Silent Flag", "Fx"),
    (17, AUDIO, "Waits For Blocks", "Fx"),
    (18, AUDIO, "False Results", "Fx"),
    (19, AUDIO, "Refuses State", "Fx"),
    (20, AUDIO, "Calls From Audio", "Fx"),
    (21, AUDIO, "Message Flood", "Fx"),
    (22, AUDIO, "Crashes", "Fx"),
    (23, AUDIO, "Twin Gain", "Fx"),
    (24, AUDIO, "Twin Synth", "Instrument|Synth"),
    (25, AUDIO, "Twin Nan", "Fx"),
    (26, AUDIO, "Twin Flood", "Fx"),
    (27, AUDIO, "Twin Slow", "Fx"),
    (28, AUDIO, "Twin Restart Loop", "Fx"),
    (29, AUDIO, "Twin Crash Activate", "Fx"),
    (30, AUDIO, "Twin Crash Process", "Fx"),
    (31, AUDIO, "Twin Self Edit", "Fx"),
    (32, AUDIO, "Twin Hang Save", "Fx"),
    (33, AUDIO, "Twin Burn", "Fx"),
    (34, AUDIO, "Twin Errors", "Fx"),
    (35, AUDIO, "Twin Hang Activate", "Fx"),
    (36, AUDIO, "Twin Refuses Once", "Fx"),
    (37, AUDIO, "Twin Editor", "Fx"),
    (38, AUDIO, "Twin Editor Fixed", "Fx"),
    (39, AUDIO, "Twin Editor Late Size", "Fx"),
    (40, AUDIO, "Twin Editor Refuses", "Fx"),
    (41, AUDIO, "Twin Editor Attach Fails", "Fx"),
    (42, AUDIO, "Twin Editor Resizes", "Fx"),
    (43, AUDIO, "Twin Editor Leaves Timers", "Fx"),
    (44, AUDIO, "Twin Timer", "Fx"),
    (45, AUDIO, "Twin Fd", "Fx"),
    (46, AUDIO, "Side Input", "Fx"),
    (47, AUDIO, "Side Input Mono", "Fx"),
    (48, AUDIO, "Side Input Quad", "Fx"),
    (GAIN_CONTROLLER, CONTROLLER, "Test Gain Controller", ""),
    (
        BROKEN_CONTROLLER_PART,
        CONTROLLER,
        "Broken Controller Part",
        "",
    ),
    (WILD_CONTROLLER, CONTROLLER, "Wild Controller", ""),
    (WAITS_CONTROLLER, CONTROLLER, "Waits Controller", ""),
    (FALSE_CONTROLLER, CONTROLLER, "False Controller", ""),
];

pub(crate) fn copy_cstring(text: &str, field: &mut [c_char]) {
    field.fill(0);
    for (to, from) in field.iter_mut().zip(text.bytes()) {
        *to = from as c_char;
    }
}

pub(crate) fn copy_wstring(text: &str, field: &mut [u16]) {
    field.fill(0);
    for (to, from) in field.iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory3,);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        // SAFETY: the host gives a struct to fill.
        let info = unsafe { &mut *info };
        copy_cstring("Arc Tests", &mut info.vendor);
        copy_cstring("", &mut info.url);
        copy_cstring("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        CLASSES.len() as int32
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        let Some(&(number, category, name, _)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        // SAFETY: the host gives a struct to fill.
        let info = unsafe { &mut *info };
        info.cid = class_id(number);
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstring(category, &mut info.category);
        copy_cstring(name, &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        obj: *mut *mut c_void,
    ) -> tresult {
        // SAFETY: a class ID is 16 bytes.
        let cid = unsafe { *cid.cast::<TUID>() };
        let Some(number) = CLASSES
            .iter()
            .map(|class| class.0)
            .find(|number| class_id(*number) == cid)
        else {
            return kInvalidArgument;
        };
        let effect = |variant| ComWrapper::new(Effect::new(variant)).to_com_ptr::<FUnknown>();
        let twin = |fault| ComWrapper::new(TwinGain::new(fault)).to_com_ptr::<FUnknown>();
        let editor = |view| ComWrapper::new(TwinGain::with_view(view)).to_com_ptr::<FUnknown>();
        let module =
            |test| ComWrapper::new(TwinGain::with_module_test(test)).to_com_ptr::<FUnknown>();
        let side =
            |channels| ComWrapper::new(TwinGain::with_side(channels)).to_com_ptr::<FUnknown>();
        let controller = |kind| ComWrapper::new(Controller::new(kind)).to_com_ptr::<FUnknown>();
        let instance = match number {
            1 => effect(Variant::Gain),
            2 => ComWrapper::new(Synth::new()).to_com_ptr::<FUnknown>(),
            3 => effect(Variant::FailsInit),
            4 => effect(Variant::ResetsBuses),
            5 => effect(Variant::QuietBuses),
            6 => effect(Variant::NoController),
            7 => effect(Variant::BrokenController),
            8 => effect(Variant::Mono),
            9 => effect(Variant::RefusesActive),
            10 => effect(Variant::WildCounts),
            11 => effect(Variant::NoSetProcessing),
            12 => effect(Variant::AuxBuses),
            13 => effect(Variant::NeedsContext),
            14 => effect(Variant::FailsProcess),
            15 => effect(Variant::OutputFlood),
            16 => effect(Variant::SilentFlag),
            17 => effect(Variant::WaitsForBlocks),
            18 => effect(Variant::FalseResults),
            19 => effect(Variant::RefusesState),
            20 => effect(Variant::CallsFromAudio),
            21 => effect(Variant::MessageFlood),
            22 => effect(Variant::Crashes),
            23 => twin(Fault::None),
            24 => ComWrapper::new(TwinSynth::new()).to_com_ptr::<FUnknown>(),
            25 => twin(Fault::Nan),
            26 => twin(Fault::Flood),
            27 => twin(Fault::Slow),
            28 => twin(Fault::RestartLoop),
            29 => twin(Fault::CrashActivate),
            30 => twin(Fault::CrashProcess),
            31 => twin(Fault::SelfEdit),
            32 => twin(Fault::HangSave),
            33 => twin(Fault::Burn),
            34 => twin(Fault::Errors),
            35 => twin(Fault::HangActivate),
            36 => twin(Fault::RefusesOnce),
            37 => editor(ViewKind::Plain),
            38 => editor(ViewKind::Fixed),
            39 => editor(ViewKind::LateSize),
            40 => editor(ViewKind::Refuses),
            41 => editor(ViewKind::AttachFails),
            42 => editor(ViewKind::Resizes),
            43 => editor(ViewKind::LeavesTimers),
            44 => module(ModuleTest::Timer),
            45 => module(ModuleTest::Fd),
            46 => side(2),
            47 => side(1),
            48 => side(4),
            GAIN_CONTROLLER => controller(ControllerKind::Gain),
            BROKEN_CONTROLLER_PART => controller(ControllerKind::Broken),
            WILD_CONTROLLER => controller(ControllerKind::Wild),
            WAITS_CONTROLLER => controller(ControllerKind::Waits),
            FALSE_CONTROLLER => controller(ControllerKind::FalseResults),
            _ => None,
        };
        let Some(instance) = instance else {
            return kInternalError;
        };
        let pointer = instance.as_ptr();
        // SAFETY: `pointer` is a live object, and the host gives a place for the result.
        unsafe { ((*(*pointer).vtbl).queryInterface)(pointer, iid.cast::<TUID>().cast_mut(), obj) }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        let Some(&(number, category, name, sub_categories)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        // SAFETY: the host gives a struct to fill.
        let info = unsafe { &mut *info };
        info.cid = class_id(number);
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstring(category, &mut info.category);
        copy_cstring(name, &mut info.name);
        info.classFlags = 0;
        copy_cstring(sub_categories, &mut info.subCategories);
        copy_cstring("Arc Tests", &mut info.vendor);
        copy_cstring("1.0.0", &mut info.version);
        copy_cstring("VST 3.8.0", &mut info.sdkVersion);
        kResultOk
    }
}

impl IPluginFactory3Trait for Factory {
    unsafe fn getClassInfoUnicode(&self, _index: int32, _info: *mut PClassInfoW) -> tresult {
        kNotImplemented
    }

    unsafe fn setHostContext(&self, context: *mut FUnknown) -> tresult {
        record("factory.setHostContext");
        #[cfg(target_os = "linux")]
        // SAFETY: the host gives its object, or null.
        unsafe {
            crate::run_loop::remember_module_loop(context);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = context;
        kResultOk
    }
}

#[cfg(target_os = "windows")]
#[unsafe(no_mangle)]
extern "system" fn InitDll() -> bool {
    true
}

#[cfg(target_os = "windows")]
#[unsafe(no_mangle)]
extern "system" fn ExitDll() -> bool {
    true
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
extern "system" fn ModuleEntry(_library_handle: *mut c_void) -> bool {
    true
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
extern "system" fn ModuleExit() -> bool {
    true
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .map_or(std::ptr::null_mut(), |factory| factory.into_raw())
}
