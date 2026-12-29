//! What the processing classes share: reading the host's `ProcessData`.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering};

use vst3::ComRef;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;

use crate::record;

/// Blocks with audio that any class has run.
pub(crate) static BLOCKS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn set_processing(state: TBool) {
    record(format!("processor.setProcessing {state}"));
}

/// A call without audio must show no channels. The standard allows buses without them.
///
/// # Safety
///
/// `data` must be what a host passes to `process`.
pub(crate) unsafe fn flush_shows_channels(data: &ProcessData) -> bool {
    if data.numSamples != 0 {
        return false;
    }
    let sides = [
        (data.inputs, data.numInputs),
        (data.outputs, data.numOutputs),
    ];
    sides.into_iter().any(|(buses, count)| {
        // SAFETY: the caller's promise.
        (0..count.max(0) as usize).any(|index| !unsafe { channels(buses, count, index) }.is_empty())
    })
}

/// The channel pointers of bus `index`; empty if there is no such bus.
///
/// # Safety
///
/// `buses` must be null or point to `count` buses that are valid for this call.
pub(crate) unsafe fn channels<'a>(
    buses: *mut AudioBusBuffers,
    count: int32,
    index: usize,
) -> &'a [*mut f32] {
    if buses.is_null() || index >= count.max(0) as usize {
        return &[];
    }
    // SAFETY: the caller's promise; `index` is below `count`.
    unsafe {
        let bus = &*buses.add(index);
        let pointers = bus.__field0.channelBuffers32;
        if pointers.is_null() {
            return &[];
        }
        std::slice::from_raw_parts(pointers, bus.numChannels.max(0) as usize)
    }
}

/// # Safety
///
/// `list` must be null or a live event list.
pub(crate) unsafe fn events(list: *mut IEventList) -> Vec<Event> {
    // SAFETY: the caller's promise.
    let Some(list) = (unsafe { ComRef::from_raw(list) }) else {
        return Vec::new();
    };
    // SAFETY: the list is live, and there is room for one event.
    unsafe {
        (0..list.getEventCount())
            .filter_map(|index| {
                let mut event: Event = std::mem::zeroed();
                (list.getEvent(index, &mut event) == kResultOk).then_some(event)
            })
            .collect()
    }
}

/// The points of parameter `id`, in time order.
///
/// # Safety
///
/// `changes` must be null or a live parameter list.
pub(crate) unsafe fn points(changes: *mut IParameterChanges, id: ParamID) -> Vec<(i32, f64)> {
    // SAFETY: the caller's promise.
    let Some(changes) = (unsafe { ComRef::from_raw(changes) }) else {
        return Vec::new();
    };
    let mut points = Vec::new();
    // SAFETY: the list and its queues are live, and there is room for one point.
    unsafe {
        for index in 0..changes.getParameterCount() {
            let Some(queue) = ComRef::from_raw(changes.getParameterData(index)) else {
                continue;
            };
            if queue.getParameterId() != id {
                continue;
            }
            for point in 0..queue.getPointCount() {
                let (mut offset, mut value) = (0, 0.0);
                if queue.getPoint(point, &mut offset, &mut value) == kResultOk {
                    points.push((offset, value));
                }
            }
        }
    }
    points
}

pub(crate) fn count_block(data: &ProcessData) {
    if data.numSamples > 0 {
        BLOCKS.fetch_add(1, Ordering::SeqCst);
    }
}
