//! Which parameter each MIDI controller moves, as the controller of a plugin says.
#![allow(unsafe_code)]

use std::collections::BTreeSet;

use vst3::ComPtr;
use vst3::Steinberg::Vst::{
    BusDirections, BusDirections_, IEditController, IMidiMapping, IMidiMapping2,
    IMidiMapping2Trait, IMidiMappingTrait, Midi1ControllerParamIDAssignment,
    Midi1ControllerParamIDAssignmentList, kNoParamId,
};
use vst3::Steinberg::kResultOk;

use crate::shared::{CHANNELS, CONTROLLERS, Shared};

/// The most entries taken from `IMidiMapping2`.
const MAX_ASSIGNMENTS: u32 = 16_384;

/// The map of the first event bus, `None` when the plugin has none.
fn read(controller: &ComPtr<IEditController>) -> Option<Vec<u32>> {
    from_list(controller).or_else(|| from_questions(controller))
}

/// Asks for the map and stores it.
pub(crate) fn update(shared: &Shared, controller: &ComPtr<IEditController>) {
    let map = read(controller);
    let none = [kNoParamId; CHANNELS * CONTROLLERS];
    shared.set_midi_map(map.as_deref().unwrap_or(&none));
}

/// Every parameter that some MIDI controller moves.
pub(crate) fn mapped_params(controller: &ComPtr<IEditController>) -> BTreeSet<u32> {
    read(controller)
        .into_iter()
        .flatten()
        .filter(|&id| id != kNoParamId)
        .collect()
}

/// `None` when the plugin has no `IMidiMapping2`, or it gives nothing.
fn from_list(controller: &ComPtr<IEditController>) -> Option<Vec<u32>> {
    let mapping = controller.cast::<IMidiMapping2>()?;
    let input = BusDirections_::kInput as BusDirections;
    // SAFETY: the controller is live.
    let count = unsafe { mapping.getNumMidi1ControllerAssignments(input) }.min(MAX_ASSIGNMENTS);
    if count == 0 {
        return None;
    }
    // SAFETY: an entry is plain data, and all zeros is one.
    let empty: Midi1ControllerParamIDAssignment = unsafe { std::mem::zeroed() };
    let mut entries = vec![empty; count as usize];
    let list = Midi1ControllerParamIDAssignmentList {
        count,
        map: entries.as_mut_ptr(),
    };
    // SAFETY: the list has room for `count` entries.
    if unsafe { mapping.getMidi1ControllerAssignments(input, &list) } != kResultOk {
        return None;
    }
    let mut map = vec![kNoParamId; CHANNELS * CONTROLLERS];
    for entry in entries.iter().filter(|entry| entry.busIndex == 0) {
        let channel = usize::from(entry.channel);
        let number = usize::try_from(entry.controller).ok();
        if let (0..CHANNELS, Some(number @ 0..CONTROLLERS)) = (channel, number) {
            map[channel * CONTROLLERS + number] = entry.pId;
        }
    }
    Some(map)
}

fn from_questions(controller: &ComPtr<IEditController>) -> Option<Vec<u32>> {
    let mapping = controller.cast::<IMidiMapping>()?;
    let mut map = vec![kNoParamId; CHANNELS * CONTROLLERS];
    for (index, entry) in map.iter_mut().enumerate() {
        let channel = (index / CONTROLLERS) as i16;
        let number = (index % CONTROLLERS) as i16;
        let mut id = kNoParamId;
        // SAFETY: the controller is live, and there is room for one ID.
        if unsafe { mapping.getMidiControllerAssignment(0, channel, number, &mut id) } == kResultOk
        {
            *entry = id;
        }
    }
    Some(map)
}
