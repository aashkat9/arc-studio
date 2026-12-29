//! The processors of every device, each in a slot with its event buffers.

use daw_dsp::{AudioProcessor, EventBuffer, EventBufferFull};
use daw_model::ParamId;

use super::midi::MidiPlayer;

/// Parameters of one device that can have a change queued for its next block.
pub(crate) const DEVICE_EVENT_CAPACITY: usize = 1024;

/// Places for MIDI events in one block, on top of the parameter changes, for a device that
/// receives MIDI.
const DEVICE_MIDI_EVENT_CAPACITY: usize = 1024;

const DEVICE_OUTPUT_EVENT_CAPACITY: usize = 16;

/// One device processor with the event buffers it needs.
pub(crate) struct PoolSlot {
    pub(super) processor: Option<Box<dyn AudioProcessor>>,
    pub(super) events: EventBuffer,
    pub(super) events_out: EventBuffer,
    /// Sends the track's MIDI, for a processor that receives it. It stays with the processor
    /// through swaps, so it always knows which notes the processor holds.
    pub(super) midi: Option<MidiPlayer>,
    /// Whether the processor ran since the last [`Graph::flush_idle`](super::Graph::flush_idle).
    pub(super) ran: bool,
}

impl PoolSlot {
    /// Allocates the event buffers, so build it on the control thread.
    pub(crate) fn new(processor: Box<dyn AudioProcessor>) -> Self {
        let midi = processor.receives_midi().then(MidiPlayer::default);
        let midi_capacity = if midi.is_some() {
            DEVICE_MIDI_EVENT_CAPACITY
        } else {
            0
        };
        Self {
            processor: Some(processor),
            events: EventBuffer::new(DEVICE_EVENT_CAPACITY + midi_capacity),
            events_out: EventBuffer::new(DEVICE_OUTPUT_EVENT_CAPACITY),
            midi,
            ran: false,
        }
    }

    /// Queues a parameter change for the next block the processor runs, which can be much
    /// later: a bypassed device or a muted track does not run.
    pub(super) fn set_param(&mut self, param: ParamId, value: f64) -> Result<(), EventBufferFull> {
        // Changes never use the places kept for MIDI.
        if self.events.len() >= DEVICE_EVENT_CAPACITY {
            return Err(EventBufferFull);
        }
        self.events.set_param(param, value)
    }

    /// An empty slot. Holds no heap memory, so the audio thread may create one.
    pub(crate) fn vacant() -> Self {
        Self {
            processor: None,
            events: EventBuffer::new(0),
            events_out: EventBuffer::new(0),
            midi: None,
            ran: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct ProcessorPool {
    pub(crate) slots: Vec<PoolSlot>,
}

impl ProcessorPool {
    pub(crate) fn vacant(size: usize) -> Vec<PoolSlot> {
        (0..size).map(|_| PoolSlot::vacant()).collect()
    }
}
