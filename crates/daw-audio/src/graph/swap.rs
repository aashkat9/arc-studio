//! The packet that changes a running graph, and applying it on the audio thread.

use std::mem;

use daw_model::{NoteMode, ParamId};

use super::Graph;
use super::pool::PoolSlot;
use super::schedule::Schedule;

/// A new schedule and the pool changes that go with it. The control thread builds it, the
/// audio thread applies it with [`Graph::apply_swap`], and it travels back to the control
/// thread carrying everything that was retired, so nothing is freed on the audio thread.
pub struct SwapPacket {
    pub(crate) new_schedule: Option<Box<Schedule>>,
    /// A larger pool to move the slots into, when the new schedule needs more slots.
    pub(crate) grown_pool: Option<Vec<PoolSlot>>,
    pub(crate) new_slots: Vec<(usize, PoolSlot)>,
    pub(crate) removed_slots: Vec<usize>,
    /// Changed parameters of devices that stay.
    pub(crate) param_updates: Vec<(usize, Vec<(ParamId, f64)>)>,
    /// How overlapping notes reach the processor of each slot.
    pub(crate) note_modes: Vec<(usize, NoteMode)>,
    /// Filled by the audio thread with what it replaces. Its capacity is reserved up front.
    pub(crate) retired_schedule: Option<Box<Schedule>>,
    pub(crate) retired_slots: Vec<PoolSlot>,
    pub(crate) retired_pool: Option<Vec<PoolSlot>>,
}

impl SwapPacket {
    pub(crate) fn new(new_schedule: Box<Schedule>) -> Self {
        Self {
            new_schedule: Some(new_schedule),
            grown_pool: None,
            new_slots: Vec::new(),
            removed_slots: Vec::new(),
            param_updates: Vec::new(),
            note_modes: Vec::new(),
            retired_schedule: None,
            retired_slots: Vec::new(),
            retired_pool: None,
        }
    }
}

impl Graph {
    /// Puts a packet's schedule and processors in place. Does not allocate or free: whatever
    /// is replaced goes into the packet, which the caller sends back to the control thread.
    pub(crate) fn apply_swap(&mut self, packet: &mut SwapPacket) -> u64 {
        let mut dropped_events = 0;
        if let Some(mut grown) = packet.grown_pool.take() {
            for (new_slot, old_slot) in grown.iter_mut().zip(self.pool.slots.iter_mut()) {
                mem::swap(new_slot, old_slot);
            }
            mem::swap(&mut grown, &mut self.pool.slots);
            packet.retired_pool = Some(grown);
        }
        for (slot, new_slot) in packet.new_slots.drain(..) {
            let Some(target) = self.pool.slots.get_mut(slot) else {
                continue;
            };
            packet.retired_slots.push(mem::replace(target, new_slot));
        }
        for (slot, updates) in &packet.param_updates {
            let Some(target) = self.pool.slots.get_mut(*slot) else {
                continue;
            };
            for (param, value) in updates {
                // shortcut: a change that does not fit is counted, not retried. It takes changes
                // to more than DEVICE_EVENT_CAPACITY parameters of one device; resend with a swap
                // if a plugin ever has that many.
                if target.set_param(*param, *value).is_err() {
                    dropped_events += 1;
                }
            }
        }
        set_note_modes(&mut self.pool.slots, &packet.note_modes);
        for slot in packet.removed_slots.drain(..) {
            let Some(target) = self.pool.slots.get_mut(slot) else {
                continue;
            };
            packet
                .retired_slots
                .push(mem::replace(target, PoolSlot::vacant()));
        }
        if let Some(mut new_schedule) = packet.new_schedule.take() {
            new_schedule.carry_state_from(&mut self.schedule);
            packet.retired_schedule = Some(mem::replace(&mut self.schedule, new_schedule));
            for midi in self.pool.slots.iter_mut().filter_map(|s| s.midi.as_mut()) {
                midi.mark_schedule_changed();
            }
        }
        dropped_events
    }
}

pub(super) fn set_note_modes(slots: &mut [PoolSlot], modes: &[(usize, NoteMode)]) {
    for &(slot, mode) in modes {
        if let Some(midi) = slots.get_mut(slot).and_then(|slot| slot.midi.as_mut()) {
            midi.set_mode(mode);
        }
    }
}
