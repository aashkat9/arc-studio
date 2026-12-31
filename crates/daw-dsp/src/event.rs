//! Sample-accurate events delivered to a processor with each block.

use std::num::NonZeroI32;

use daw_model::ParamId;

/// Which sounding note a note-on and its note-off belong to, 1 to `i32::MAX`. A plugin can tell
/// two notes on one key apart by it. It is not the ID a clip stores a note under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayedNoteId(NonZeroI32);

impl PlayedNoteId {
    /// The first ID.
    pub const FIRST: Self = Self(NonZeroI32::new(1).unwrap());

    /// The ID after this one, back at [`Self::FIRST`] after the last.
    #[must_use]
    pub fn next(self) -> Self {
        let next = self.0.get().checked_add(1).and_then(NonZeroI32::new);
        next.map_or(Self::FIRST, Self)
    }

    /// The raw ID, as CLAP and VST3 take it.
    #[must_use]
    pub fn get(self) -> i32 {
        self.0.get()
    }
}

/// One event inside a block, following CLAP's event model.
///
/// Events at the same offset keep the order they were pushed in, so a note that ends where the
/// same key starts again needs its `NoteOff` pushed first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// Sets a parameter from frame `offset` of the block on.
    ParamChange {
        /// The frame within the block at which the change applies.
        offset: u32,
        /// Which parameter changes.
        param: ParamId,
        /// Its new value.
        value: f64,
    },
    /// Starts a note.
    NoteOn {
        /// The frame within the block at which the note starts.
        offset: u32,
        /// The MIDI channel, 0 to 15.
        channel: u8,
        /// The MIDI key, 0 to 127.
        key: u8,
        /// How hard the key was struck, 1 to 127.
        velocity: u8,
        /// Which note this is.
        id: PlayedNoteId,
    },
    /// Releases a note.
    NoteOff {
        /// The frame within the block at which the note ends.
        offset: u32,
        /// The MIDI channel, 0 to 15.
        channel: u8,
        /// The MIDI key, 0 to 127.
        key: u8,
        /// The ID of the note-on it answers.
        id: PlayedNoteId,
    },
    /// A MIDI control change.
    MidiCc {
        /// The frame within the block at which the value applies.
        offset: u32,
        /// The MIDI channel, 0 to 15.
        channel: u8,
        /// The controller number, 0 to 127.
        controller: u8,
        /// The new value, 0 to 127.
        value: u8,
    },
}

impl Event {
    /// The frame of the block where the event takes effect.
    #[must_use]
    pub fn offset(&self) -> u32 {
        match self {
            Event::ParamChange { offset, .. }
            | Event::NoteOn { offset, .. }
            | Event::NoteOff { offset, .. }
            | Event::MidiCc { offset, .. } => *offset,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the event buffer is full")]
/// The event did not fit in the buffer.
pub struct EventBufferFull;

/// A buffer of events sorted by offset, whose capacity is fixed when it is created so that
/// pushing never allocates on the audio thread.
#[derive(Debug, Clone)]
pub struct EventBuffer {
    events: Vec<Event>,
    capacity: usize,
}

impl EventBuffer {
    /// An empty buffer that holds up to `capacity` events without allocating.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            events: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Adds `event` after every event with the same or a smaller offset.
    ///
    /// # Errors
    ///
    /// Returns [`EventBufferFull`] when the buffer already holds `capacity` events. The
    /// event is dropped, not stored, and the buffer never grows.
    pub fn push(&mut self, event: Event) -> Result<(), EventBufferFull> {
        if self.events.len() == self.capacity {
            return Err(EventBufferFull);
        }
        let index = self
            .events
            .partition_point(|existing| existing.offset() <= event.offset());
        self.events.insert(index, event);
        Ok(())
    }

    /// Queues a parameter change for the start of the block. It replaces an earlier one for the
    /// same parameter, so a buffer that waits for its processor to run holds only the latest
    /// values.
    ///
    /// # Errors
    ///
    /// Returns [`EventBufferFull`] when the parameter has no change queued and the buffer
    /// already holds `capacity` events.
    pub fn set_param(&mut self, param: ParamId, value: f64) -> Result<(), EventBufferFull> {
        let queued = self.events.iter_mut().find_map(|event| match event {
            Event::ParamChange {
                offset: 0,
                param: queued_param,
                value,
            } if *queued_param == param => Some(value),
            _ => None,
        });
        if let Some(queued) = queued {
            *queued = value;
            return Ok(());
        }
        self.push(Event::ParamChange {
            offset: 0,
            param,
            value,
        })
    }

    /// How many more events fit.
    #[must_use]
    pub fn free_places(&self) -> usize {
        self.capacity - self.events.len()
    }

    /// Removes every event, keeping the capacity.
    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// The events in the order they were pushed.
    #[must_use]
    pub fn as_slice(&self) -> &[Event] {
        &self.events
    }

    /// How many events are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Whether no events are held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// One stretch of a block between two event times: the events that take effect at its first
/// frame, and the frames `start..end` to process after applying them.
#[derive(Debug)]
pub(crate) struct Chunk<'a> {
    pub events: &'a [Event],
    pub start: usize,
    pub end: usize,
}

/// Splits a block at its event offsets, so a processor applies each event exactly at its frame.
pub(crate) struct Chunks<'a> {
    events: &'a [Event],
    frames: usize,
    position: usize,
    next_event: usize,
}

impl<'a> Chunks<'a> {
    pub fn new(events: &'a EventBuffer, frames: usize) -> Self {
        Self {
            events: events.as_slice(),
            frames,
            position: 0,
            next_event: 0,
        }
    }

    /// The next stretch, at most `max_len` frames long, or `None` once the block is done.
    /// An event whose offset lies past the block takes effect at the last frame.
    pub fn next_chunk(&mut self, max_len: usize) -> Option<Chunk<'a>> {
        if self.position >= self.frames {
            return None;
        }
        let last_frame = self.frames - 1;
        let first_due = self.next_event;
        while self
            .events
            .get(self.next_event)
            .is_some_and(|event| (event.offset() as usize).min(last_frame) <= self.position)
        {
            self.next_event += 1;
        }

        let next_event_frame = self
            .events
            .get(self.next_event)
            .map_or(self.frames, |event| {
                (event.offset() as usize).min(last_frame)
            });
        let end = next_event_frame.min(self.position.saturating_add(max_len.max(1)));
        let chunk = Chunk {
            events: &self.events[first_due..self.next_event],
            start: self.position,
            end,
        };
        self.position = end;
        Some(chunk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daw_model::{GainParam, ParamId};

    fn change(offset: u32) -> Event {
        Event::ParamChange {
            offset,
            param: ParamId::Gain(GainParam::Pan),
            value: 0.0,
        }
    }

    fn collect(buffer: &EventBuffer, frames: usize, max_len: usize) -> Vec<(usize, usize, usize)> {
        let mut chunks = Chunks::new(buffer, frames);
        let mut seen = Vec::new();
        while let Some(chunk) = chunks.next_chunk(max_len) {
            seen.push((chunk.start, chunk.end, chunk.events.len()));
        }
        seen
    }

    #[test]
    fn played_note_ids_wrap_to_one() {
        assert_eq!(PlayedNoteId::FIRST.next().get(), 2);
        let last = PlayedNoteId(NonZeroI32::MAX);
        assert_eq!(last.next(), PlayedNoteId::FIRST);
    }

    #[test]
    fn push_keeps_events_sorted_by_offset() {
        let mut buffer = EventBuffer::new(8);

        for offset in [30, 10, 20, 10] {
            buffer.push(change(offset)).unwrap();
        }

        let offsets: Vec<u32> = buffer.as_slice().iter().map(Event::offset).collect();
        assert_eq!(offsets, [10, 10, 20, 30]);
    }

    #[test]
    fn push_refuses_past_capacity_without_growing() {
        let mut buffer = EventBuffer::new(2);
        buffer.push(change(0)).unwrap();
        buffer.push(change(1)).unwrap();

        assert_eq!(buffer.push(change(2)), Err(EventBufferFull));

        assert_eq!(buffer.len(), 2);
        assert_eq!(buffer.events.capacity(), 2);
    }

    #[test]
    fn midi_events_sort_by_offset_and_keep_push_order_at_the_same_frame() {
        let off = Event::NoteOff {
            offset: 20,
            channel: 0,
            key: 60,
            id: PlayedNoteId::FIRST,
        };
        let on = Event::NoteOn {
            offset: 20,
            channel: 0,
            key: 60,
            velocity: 100,
            id: PlayedNoteId::FIRST,
        };
        let cc = Event::MidiCc {
            offset: 5,
            channel: 0,
            controller: 64,
            value: 127,
        };
        let mut buffer = EventBuffer::new(4);

        for event in [off, on, cc, change(10)] {
            buffer.push(event).unwrap();
        }

        assert_eq!(buffer.as_slice(), [cc, change(10), off, on]);
    }

    #[test]
    fn a_full_buffer_refuses_a_note() {
        let mut buffer = EventBuffer::new(0);
        let off = Event::NoteOff {
            offset: 0,
            channel: 0,
            key: 60,
            id: PlayedNoteId::FIRST,
        };

        assert_eq!(buffer.push(off), Err(EventBufferFull));
        assert!(buffer.is_empty());
    }

    #[test]
    fn a_block_without_events_is_one_chunk() {
        assert_eq!(
            collect(&EventBuffer::new(4), 100, usize::MAX),
            [(0, 100, 0)]
        );
    }

    #[test]
    fn chunks_split_at_event_offsets() {
        let mut buffer = EventBuffer::new(4);
        buffer.push(change(0)).unwrap();
        buffer.push(change(40)).unwrap();
        buffer.push(change(40)).unwrap();

        assert_eq!(
            collect(&buffer, 100, usize::MAX),
            [(0, 40, 1), (40, 100, 2)]
        );
    }

    #[test]
    fn long_stretches_are_capped_and_late_events_land_on_the_last_frame() {
        let mut buffer = EventBuffer::new(4);
        buffer.push(change(500)).unwrap();

        assert_eq!(
            collect(&buffer, 70, 32),
            [(0, 32, 0), (32, 64, 0), (64, 69, 0), (69, 70, 1)]
        );
    }
}
