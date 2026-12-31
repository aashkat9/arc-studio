//! Sends a schedule to one device on the audio thread.

use daw_dsp::{Event, EventBuffer, PlayedNoteId};
use daw_model::NoteMode;

use super::schedule::{ControllerPoint, MidiSchedule, NoteRef};
use super::{HOLD_PEDALS, PEDAL_DOWN};

/// Notes a device can hold at once, live keys included (design doc §11.3).
const MAX_HOLDERS: usize = 512;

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

/// What keeps a note down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Clip(NoteRef),
    /// A previewed or typed key.
    Live,
}

/// One thing holding a note. In [`NoteMode::Held`] the holders of one key share an ID.
#[derive(Debug, Clone, Copy)]
struct Holder {
    source: Source,
    channel: u8,
    key: u8,
    id: PlayedNoteId,
    /// The graph time of the note-on, so that notes starting together share one.
    struck: u64,
    /// Whether a new schedule still has this note.
    kept: bool,
}

/// A note of the schedule that covers the start of a block.
#[derive(Debug, Clone, Copy)]
struct Covering {
    note: NoteRef,
    channel: u8,
    key: u8,
    velocity: u8,
    /// Whether a holder stands for it.
    taken: bool,
}

/// Sends a [`MidiSchedule`] to one device. Allocates only when it is built.
#[derive(Debug)]
pub(crate) struct MidiPlayer {
    mode: NoteMode,
    holders: Vec<Holder>,
    /// Scratch for [`MidiPlayer::chase_notes`].
    covering: Vec<Covering>,
    next_id: PlayedNoteId,
    /// The hold pedals that are down.
    pub(super) pedals_down: KeySet,
    /// Sounding IDs plus pedals that are down. Every event buffer keeps this many places
    /// free, so releasing them can never fail.
    pub(super) held: usize,
    /// The keys, one bit each, and the velocity asked to sound from outside the clips.
    audition_wanted: Option<(u128, u8)>,
    /// The audition keys that have a holder.
    audition_holding: u128,
    /// Makes the next block release the live keys, and start them again.
    restart_live: bool,
    /// Where the next block starts if playback runs on without a jump.
    next_position: Option<u64>,
    schedule_changed: bool,
    /// Notes and controller changes that did not fit in a block or in the list of holders.
    dropped: u64,
}

impl Default for MidiPlayer {
    /// Allocates, so build it on the control thread.
    fn default() -> Self {
        Self {
            mode: NoteMode::default(),
            holders: Vec::with_capacity(MAX_HOLDERS),
            covering: Vec::with_capacity(MAX_HOLDERS),
            next_id: PlayedNoteId::FIRST,
            pedals_down: KeySet::default(),
            held: 0,
            audition_wanted: None,
            audition_holding: 0,
            restart_live: false,
            next_position: None,
            schedule_changed: false,
            dropped: 0,
        }
    }
}

impl MidiPlayer {
    /// Makes the next block check the held notes against a new schedule.
    pub(crate) fn mark_schedule_changed(&mut self) {
        self.schedule_changed = true;
    }

    /// Changes how overlapping notes reach the device. The next block releases everything it
    /// holds and starts again, as after a jump.
    pub(crate) fn set_mode(&mut self, mode: NoteMode) {
        if self.mode != mode {
            self.mode = mode;
            self.forget_position();
        }
    }

    /// Makes the next block release what is held and start again from its position. The
    /// processor was reset, so an auditioned note starts again too.
    pub(crate) fn forget_position(&mut self) {
        self.next_position = None;
        self.restart_live = true;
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
    /// what the clips hold, then starts the notes and sets the controllers that apply at the
    /// new position.
    ///
    /// `one_shot` says that a note plays one sound from its start, as a drum hit does. Such a
    /// note is not started when the playhead lands inside it: that would be a late hit.
    pub(crate) fn play(
        &mut self,
        schedule: &MidiSchedule,
        span: BlockSpan,
        one_shot: bool,
        events: &mut EventBuffer,
    ) {
        let jumped = self.next_position != Some(span.position);
        if jumped {
            self.release_clips(events);
        }
        let catch_up = jumped || self.schedule_changed;
        self.schedule_changed = false;
        self.next_position = Some(span.position + span.frames as u64);

        // Live keys sit at the first frame, so they go before anything later in the block.
        self.play_audition(span.position, events);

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
            self.chase_notes(schedule, span, !jumped, one_shot, events);
        }
        let first = schedule
            .notes
            .partition_point(|edge| edge.at + span.delay < span.position);
        for edge in &schedule.notes[first..] {
            let Some(offset) = span.offset_of(edge.at) else {
                break;
            };
            let source = Source::Clip(edge.note);
            match edge.starts {
                Some(velocity) => {
                    // A new schedule can start a note again that is still held.
                    self.end_source(offset, source, events);
                    let now = span.position + u64::from(offset);
                    let key = (edge.channel, edge.key);
                    self.start(now, offset, source, key, velocity, events);
                }
                None => self.end_source(offset, source, events),
            }
        }
    }

    /// Releases every note and pedal of the clips at the start of the block, for a block in
    /// which they do not play.
    pub(crate) fn silence(&mut self, events: &mut EventBuffer) {
        self.release_clips(events);
        self.next_position = None;
        self.play_audition(u64::MAX, events);
    }

    /// Makes the auditioned keys the ones asked for, on channel 0.
    fn play_audition(&mut self, now: u64, events: &mut EventBuffer) {
        if std::mem::take(&mut self.restart_live) {
            self.end_where(0, |holder| holder.source == Source::Live, events);
            self.audition_holding = 0;
        }
        let (wanted, velocity) = self.audition_wanted.unwrap_or_default();
        if wanted == self.audition_holding {
            return;
        }
        for key in 0..128u8 {
            let bit = 1u128 << key;
            if self.audition_holding & bit != 0 && wanted & bit == 0 {
                self.audition_holding &= !bit;
                let released = |holder: &Holder| holder.source == Source::Live && holder.key == key;
                self.end_where(0, released, events);
            } else if self.audition_holding & bit == 0
                && wanted & bit != 0
                && self.start(now, 0, Source::Live, (0, key), velocity, events)
            {
                self.audition_holding |= bit;
            }
        }
    }

    fn release_clips(&mut self, events: &mut EventBuffer) {
        if self.held == 0 {
            return;
        }
        self.end_where(0, |holder| holder.source != Source::Live, events);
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

    /// Makes the clips' held notes the ones that cover the start of the block. After an edit, a
    /// held note stays down when the schedule still has a note for it: the same one, or else
    /// another on its key.
    fn chase_notes(
        &mut self,
        schedule: &MidiSchedule,
        span: BlockSpan,
        edited: bool,
        one_shot: bool,
        events: &mut EventBuffer,
    ) {
        self.collect_covering(schedule, span);
        for holder in &mut self.holders {
            holder.kept = holder.source == Source::Live;
        }
        // The same note first, so that no other takes it.
        self.keep_holders(|holder, note| holder.source == Source::Clip(note.note));
        // Then any note on the key, so that splitting a clip restarts nothing.
        self.keep_holders(|_, _| true);
        self.end_where(0, |holder| !holder.kept, events);

        // The loudest first: of the notes struck together it sets the velocity.
        self.covering
            .sort_unstable_by_key(|note| std::cmp::Reverse(note.velocity));
        for index in 0..self.covering.len() {
            let note = self.covering[index];
            if note.taken {
                continue;
            }
            let source = Source::Clip(note.note);
            let key = (note.channel, note.key);
            // A key that still sounds after an edit is not struck again.
            if edited && self.mode == NoteMode::Held && self.join(source, key) {
                continue;
            }
            if !one_shot {
                self.start(span.position, 0, source, key, note.velocity, events);
            }
        }
    }

    /// Lists the notes of the schedule that cover the start of the block.
    fn collect_covering(&mut self, schedule: &MidiSchedule, span: BlockSpan) {
        // Notes that end exactly here no longer cover it.
        let before = schedule.notes.partition_point(|edge| {
            let at = edge.at + span.delay;
            at < span.position || (at == span.position && edge.starts.is_none())
        });
        self.covering.clear();
        for edge in &schedule.notes[..before] {
            match edge.starts {
                Some(velocity) if self.covering.len() < MAX_HOLDERS => {
                    self.covering.push(Covering {
                        note: edge.note,
                        channel: edge.channel,
                        key: edge.key,
                        velocity,
                        taken: false,
                    });
                }
                Some(_) => self.dropped += 1,
                None => {
                    let ended = self.covering.iter().position(|note| note.note == edge.note);
                    if let Some(index) = ended {
                        self.covering.swap_remove(index);
                    }
                }
            }
        }
    }

    /// Gives each clip holder that is not kept yet a covering note on its key that `matches`.
    fn keep_holders(&mut self, matches: impl Fn(&Holder, &Covering) -> bool) {
        for holder in self.holders.iter_mut().filter(|holder| !holder.kept) {
            let found = self.covering.iter_mut().find(|note| {
                !note.taken
                    && (note.channel, note.key) == (holder.channel, holder.key)
                    && matches(holder, note)
            });
            if let Some(note) = found {
                note.taken = true;
                holder.source = Source::Clip(note.note);
                holder.kept = true;
            }
        }
    }

    /// Adds a holder to a key that already sounds, without striking it. Returns whether the key
    /// did.
    fn join(&mut self, source: Source, (channel, key): (u8, u8)) -> bool {
        let Some(mut holder) = self.holder_on(channel, key) else {
            return false;
        };
        if self.holders.len() < MAX_HOLDERS {
            holder.source = source;
            self.holders.push(holder);
        } else {
            self.dropped += 1;
        }
        true
    }

    fn holder_on(&self, channel: u8, key: u8) -> Option<Holder> {
        self.holders
            .iter()
            .find(|holder| (holder.channel, holder.key) == (channel, key))
            .copied()
    }

    /// Starts `source` holding a key. Returns whether it holds it now.
    fn start(
        &mut self,
        now: u64,
        offset: u32,
        source: Source,
        (channel, key): (u8, u8),
        velocity: u8,
        events: &mut EventBuffer,
    ) -> bool {
        if self.holders.len() == MAX_HOLDERS {
            self.dropped += 1;
            return false;
        }
        let sounding = match self.mode {
            NoteMode::Held => self.holder_on(channel, key),
            NoteMode::Layered => None,
        };
        if let Some(mut holder) = sounding
            && holder.struck == now
        {
            holder.source = source;
            self.holders.push(holder);
            return true;
        }

        let id = self.next_id;
        let on = Event::NoteOn {
            offset,
            channel,
            key,
            velocity,
            id,
        };
        match sounding {
            Some(old) => {
                // Struck again: the release and the new note both need a place.
                if events.free_places() <= self.held + 1 {
                    self.dropped += 1;
                    return false;
                }
                let off = Event::NoteOff {
                    offset,
                    channel,
                    key,
                    id: old.id,
                };
                self.release(off, events);
                if !self.push_if_room(on, 1, events) {
                    return false;
                }
                for holder in self.holders.iter_mut().filter(|held| held.id == old.id) {
                    holder.id = id;
                    holder.struck = now;
                }
            }
            None => {
                if !self.push_if_room(on, 1, events) {
                    return false;
                }
            }
        }
        self.next_id = id.next();
        self.held += 1;
        self.holders.push(Holder {
            source,
            channel,
            key,
            id,
            struck: now,
            kept: true,
        });
        true
    }

    /// Ends the note of `source`, if the device holds it.
    fn end_source(&mut self, offset: u32, source: Source, events: &mut EventBuffer) {
        if let Some(index) = self.holders.iter().position(|held| held.source == source) {
            self.end_holder(offset, index, events);
        }
    }

    fn end_where(&mut self, offset: u32, ends: impl Fn(&Holder) -> bool, events: &mut EventBuffer) {
        let mut index = 0;
        while index < self.holders.len() {
            if ends(&self.holders[index]) {
                self.end_holder(offset, index, events);
            } else {
                index += 1;
            }
        }
    }

    /// Takes a holder away, and releases its note when it was the last one.
    fn end_holder(&mut self, offset: u32, index: usize, events: &mut EventBuffer) {
        let holder = self.holders.remove(index);
        if self.holders.iter().any(|held| held.id == holder.id) {
            return;
        }
        self.release(
            Event::NoteOff {
                offset,
                channel: holder.channel,
                key: holder.key,
                id: holder.id,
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
