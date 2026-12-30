//! Sends a schedule to one device on the audio thread.

use daw_dsp::{Event, EventBuffer};

use super::schedule::{ControllerPoint, MidiSchedule};
use super::{HOLD_PEDALS, PEDAL_DOWN};

/// One bit for every key of every channel, or every controller of every channel.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct KeySet([u128; 16]);

impl KeySet {
    // The masks keep a value that no project may hold from panicking on the audio thread.
    fn row_and_bit(channel: u8, key: u8) -> (usize, u128) {
        (usize::from(channel & 15), 1 << (key & 127))
    }

    fn contains(&self, channel: u8, key: u8) -> bool {
        let (row, bit) = Self::row_and_bit(channel, key);
        self.0[row] & bit != 0
    }

    /// Adds a key. Returns whether it was missing.
    fn insert(&mut self, channel: u8, key: u8) -> bool {
        let was_missing = !self.contains(channel, key);
        let (row, bit) = Self::row_and_bit(channel, key);
        self.0[row] |= bit;
        was_missing
    }

    fn remove(&mut self, channel: u8, key: u8) {
        let (row, bit) = Self::row_and_bit(channel, key);
        self.0[row] &= !bit;
    }

    pub(super) fn iter(self) -> impl Iterator<Item = (u8, u8)> {
        (0..16_u8).flat_map(move |channel| {
            let mut bits = self.0[usize::from(channel)];
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let key = bits.trailing_zeros() as u8;
                bits &= bits - 1;
                Some((channel, key))
            })
        })
    }
}

/// The stretch of graph time one block covers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BlockSpan {
    pub(crate) position: u64,
    pub(crate) frames: usize,
    /// How far the device runs behind project time.
    pub(crate) delay: u64,
}

/// Sends a [`MidiSchedule`] to one device. Holds no heap memory.
#[derive(Debug, Default)]
pub(crate) struct MidiPlayer {
    sounding: KeySet,
    /// The hold pedals that are down.
    pub(super) pedals_down: KeySet,
    /// Sounding notes plus pedals that are down. Every event buffer keeps this many places
    /// free, so releasing them can never fail.
    pub(super) held: usize,
    /// The keys, one bit each, and the velocity asked to sound from outside the clips.
    audition_wanted: Option<(u128, u8)>,
    /// The audition keys the device holds. They are kept apart from `sounding`, which a jump or
    /// a silent block releases.
    audition_sounding: u128,
    /// Where the next block starts if playback runs on without a jump.
    next_position: Option<u64>,
    schedule_changed: bool,
    /// Notes and controller changes that did not fit in a block.
    dropped: u64,
}

impl MidiPlayer {
    /// Makes the next block check the held notes against a new schedule.
    pub(crate) fn mark_schedule_changed(&mut self) {
        self.schedule_changed = true;
    }

    /// Makes the next block release what is held and start again from its position. The
    /// processor was reset, so an auditioned note starts again too.
    pub(crate) fn forget_position(&mut self) {
        self.next_position = None;
        self.held -= std::mem::take(&mut self.audition_sounding).count_ones() as usize;
    }

    /// Sets the notes to sound outside the clips, as `(keys, velocity)`. The next block sends
    /// the change.
    pub(crate) fn set_audition(&mut self, notes: Option<(u128, u8)>) {
        self.audition_wanted = notes;
    }

    /// How many events were dropped since the last call.
    pub(crate) fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }

    /// Adds the events of one block to `events`. After a jump, or the first time, it releases
    /// what is held, then starts the notes and sets the controllers that apply at the new
    /// position.
    pub(crate) fn play(
        &mut self,
        schedule: &MidiSchedule,
        span: BlockSpan,
        events: &mut EventBuffer,
    ) {
        let jumped = self.next_position != Some(span.position);
        if jumped {
            self.release_all(events);
        }
        let catch_up = jumped || self.schedule_changed;
        self.schedule_changed = false;
        self.next_position = Some(span.position + span.frames as u64);

        // Controllers go first, so that a note starts with the values set at the same frame.
        if catch_up {
            self.chase_controllers(schedule, span, events);
        }
        let first = schedule
            .controllers
            .partition_point(|point| point.at + span.delay < span.position);
        for point in &schedule.controllers[first..] {
            let Some(offset) = span.offset_of(point.at) else {
                break;
            };
            self.set_controller(offset, *point, events);
        }

        if catch_up {
            self.chase_notes(schedule, span, events);
        }
        let first = schedule
            .notes
            .partition_point(|edge| edge.at + span.delay < span.position);
        for edge in &schedule.notes[first..] {
            let Some(offset) = span.offset_of(edge.at) else {
                break;
            };
            match edge.starts {
                Some(velocity) => {
                    self.start_note(offset, edge.channel, edge.key, velocity, events);
                }
                None => self.end_note(offset, edge.channel, edge.key, events),
            }
        }
        self.play_audition(events);
    }

    /// Releases every held note and pedal at the start of the block, for a block in which the
    /// clips do not play.
    pub(crate) fn silence(&mut self, events: &mut EventBuffer) {
        self.release_all(events);
        self.next_position = None;
        self.play_audition(events);
    }

    /// Makes the auditioned keys the ones asked for, on channel 0.
    fn play_audition(&mut self, events: &mut EventBuffer) {
        let (wanted, velocity) = self.audition_wanted.unwrap_or_default();
        for key in 0..128u8 {
            let bit = 1u128 << key;
            if self.audition_sounding & bit != 0 && wanted & bit == 0 {
                self.audition_sounding &= !bit;
                if self.sounding.contains(0, key) {
                    // The clip holds the key too, and ends it in its own time.
                    self.held -= 1;
                } else {
                    let off = Event::NoteOff {
                        offset: 0,
                        channel: 0,
                        key,
                    };
                    self.release(off, events);
                }
            } else if self.audition_sounding & bit == 0 && wanted & bit != 0 {
                let on = Event::NoteOn {
                    offset: 0,
                    channel: 0,
                    key,
                    velocity,
                };
                if self.push_if_room(on, 1, events) {
                    self.audition_sounding |= bit;
                    self.held += 1;
                }
            }
        }
    }

    fn release_all(&mut self, events: &mut EventBuffer) {
        if self.held == 0 {
            return;
        }
        for (channel, key) in self.sounding.iter() {
            self.end_note(0, channel, key, events);
        }
        for (channel, pedal) in self.pedals_down.iter() {
            self.lift_pedal(0, channel, pedal, 0, events);
        }
    }

    /// Sends the value each controller has just before the block.
    ///
    /// shortcut: this and `chase_notes` read every event before the playhead. Index the
    /// schedule if a track ever holds hundreds of thousands of them.
    fn chase_controllers(
        &mut self,
        schedule: &MidiSchedule,
        span: BlockSpan,
        events: &mut EventBuffer,
    ) {
        let before = schedule
            .controllers
            .partition_point(|point| point.at + span.delay < span.position);
        let mut seen = KeySet::default();
        for point in schedule.controllers[..before].iter().rev() {
            if seen.insert(point.channel, point.controller) {
                self.set_controller(0, *point, events);
            }
        }
        // An edit can remove the point that put a pedal down.
        for (channel, pedal) in self.pedals_down.iter() {
            if !seen.contains(channel, pedal) {
                self.lift_pedal(0, channel, pedal, 0, events);
            }
        }
    }

    /// Makes the held notes the ones that cover the start of the block.
    fn chase_notes(&mut self, schedule: &MidiSchedule, span: BlockSpan, events: &mut EventBuffer) {
        // Notes that end exactly here no longer cover it.
        let before = schedule.notes.partition_point(|edge| {
            let at = edge.at + span.delay;
            at < span.position || (at == span.position && edge.starts.is_none())
        });
        let mut seen = KeySet::default();
        for edge in schedule.notes[..before].iter().rev() {
            if !seen.insert(edge.channel, edge.key) {
                continue;
            }
            let is_sounding = self.sounding.contains(edge.channel, edge.key);
            match edge.starts {
                Some(velocity) if !is_sounding && !schedule.one_shot => {
                    self.start_note(0, edge.channel, edge.key, velocity, events);
                }
                Some(_) => {}
                None => self.end_note(0, edge.channel, edge.key, events),
            }
        }
        for (channel, key) in self.sounding.iter() {
            if !seen.contains(channel, key) {
                self.end_note(0, channel, key, events);
            }
        }
    }

    fn start_note(
        &mut self,
        offset: u32,
        channel: u8,
        key: u8,
        velocity: u8,
        events: &mut EventBuffer,
    ) {
        // A new schedule can start a key again that is still held.
        self.end_note(offset, channel, key, events);
        let event = Event::NoteOn {
            offset,
            channel,
            key,
            velocity,
        };
        if self.push_if_room(event, 1, events) {
            self.sounding.insert(channel, key);
            self.held += 1;
        }
    }

    /// Ends a note if the device holds it.
    fn end_note(&mut self, offset: u32, channel: u8, key: u8, events: &mut EventBuffer) {
        if !self.sounding.contains(channel, key) {
            return;
        }
        self.sounding.remove(channel, key);
        self.release(
            Event::NoteOff {
                offset,
                channel,
                key,
            },
            events,
        );
    }

    fn set_controller(&mut self, offset: u32, point: ControllerPoint, events: &mut EventBuffer) {
        let was_down = self.pedals_down.contains(point.channel, point.controller);
        let is_down = HOLD_PEDALS.contains(&point.controller) && point.value >= PEDAL_DOWN;
        if was_down && !is_down {
            self.lift_pedal(offset, point.channel, point.controller, point.value, events);
            return;
        }

        let newly_held = is_down && !was_down;
        let event = Event::MidiCc {
            offset,
            channel: point.channel,
            controller: point.controller,
            value: point.value,
        };
        if self.push_if_room(event, usize::from(newly_held), events) && newly_held {
            self.pedals_down.insert(point.channel, point.controller);
            self.held += 1;
        }
    }

    /// Moves `pedal`, which must be down, to `value`, which means "up".
    fn lift_pedal(
        &mut self,
        offset: u32,
        channel: u8,
        pedal: u8,
        value: u8,
        events: &mut EventBuffer,
    ) {
        self.pedals_down.remove(channel, pedal);
        self.release(
            Event::MidiCc {
                offset,
                channel,
                controller: pedal,
                value,
            },
            events,
        );
    }

    /// Pushes the event that releases something held, into the place kept free for it.
    fn release(&mut self, event: Event, events: &mut EventBuffer) {
        self.held -= 1;
        let pushed = events.push(event);
        debug_assert!(pushed.is_ok(), "a release always has a place");
    }

    /// Pushes `event` if every release still fits after it, with `newly_held` more to come.
    fn push_if_room(&mut self, event: Event, newly_held: usize, events: &mut EventBuffer) -> bool {
        let has_room = events.free_places() > self.held + newly_held;
        if has_room && events.push(event).is_ok() {
            return true;
        }
        self.dropped += 1;
        false
    }
}

impl BlockSpan {
    /// The frame of the block at project time `at`, or `None` when that is after the block.
    /// `at` must not be before it.
    fn offset_of(&self, at: u64) -> Option<u32> {
        let offset = at + self.delay - self.position;
        (offset < self.frames as u64).then_some(offset as u32)
    }
}
