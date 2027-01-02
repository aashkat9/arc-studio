//! The running mix: a [`ProcessorPool`] of device processors and a [`Schedule`] that says how
//! tracks, buses and the master are mixed. They are separate so a new schedule can be swapped
//! in without rebuilding the processors it shares with the old one (see `compile`).

mod delay;
mod midi;
mod node;
mod pool;
mod render;
mod schedule;
mod swap;

use daw_dsp::{ProcessConfig, ramp_frames};
use daw_model::{ChainId, DeviceId, GAIN_DB_RANGE, GroupId, PAN_RANGE, ParamId, TrackId};
use std::time::Instant;

use crate::engine::HeldNotes;

pub(crate) use self::delay::DelayLine;
use self::midi::MidiPlayer;
pub(crate) use self::midi::MidiSchedule;
pub(crate) use self::node::{
    ChainEntry, ClipRegion, Node, NodeInput, NodeKey, NodeOwner, Output, PieceStart, RowGain,
};
pub(crate) use self::pool::{PoolSlot, ProcessorPool};
pub(crate) use self::render::InputBlock;
pub(crate) use self::schedule::Schedule;
pub(crate) use self::swap::SwapPacket;
use crate::error::EngineError;

/// A compiled mix. Build one with [`compile`](crate::compile()); it owns every buffer it uses.
pub struct Graph {
    pool: ProcessorPool,
    schedule: Box<Schedule>,
}

impl Graph {
    /// A graph that plays silence until the first swap.
    pub(crate) fn silent(config: ProcessConfig, sample_rate: u32) -> Self {
        Self {
            pool: ProcessorPool::default(),
            schedule: Box::new(Schedule::silent(config, sample_rate)),
        }
    }

    /// Builds a graph from a packet and the pool size the packet was planned for.
    pub(crate) fn from_packet(mut packet: SwapPacket, pool_size: usize) -> Self {
        let mut pool = ProcessorPool {
            slots: ProcessorPool::vacant(pool_size),
        };
        for (slot, new_slot) in packet.new_slots.drain(..) {
            pool.slots[slot] = new_slot;
        }
        swap::set_note_modes(&mut pool.slots, &packet.note_modes);
        let schedule = packet
            .new_schedule
            .take()
            .expect("a fresh packet holds its schedule");
        Self { pool, schedule }
    }

    /// The end of the last clip, in project time. Zero for an empty project.
    #[must_use]
    pub fn length_samples(&self) -> u64 {
        self.schedule.length_samples
    }

    /// The length of an offline render: [`Graph::length_samples`], and then the longest tail
    /// of a device that runs, so that a synth's release is not cut off.
    #[must_use]
    pub fn render_length_samples(&self) -> u64 {
        let longest_tail = self
            .schedule
            .nodes
            .iter()
            .filter(|node| node.heard)
            .flat_map(|node| node.chain.iter().map(move |entry| (node, entry)))
            .filter_map(|(node, entry)| {
                let processor = self.pool.slots.get(entry.slot)?.processor.as_ref()?;
                // An instrument with nothing to play has nothing to release.
                if processor.receives_midi() && node.midi.has_no_notes() {
                    return None;
                }
                Some(processor.tail_samples())
            })
            .max()
            .unwrap_or(0);
        self.length_samples() + u64::from(longest_tail)
    }

    /// How many frames the master output trails project time, after delay compensation.
    #[must_use]
    pub fn latency_samples(&self) -> u64 {
        self.schedule.latency_samples
    }

    /// The rate the graph renders at, in Hz.
    #[must_use]
    pub fn sample_rate(&self) -> u32 {
        self.schedule.sample_rate
    }

    /// Queues a parameter change for the next block the device runs, replacing one that still
    /// waits. Does not allocate.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::UnknownDevice`] when the device is not in the graph, and [`EngineError::EventBufferFull`] when too many
    /// parameters of the device have a change waiting.
    pub fn set_param(
        &mut self,
        device: DeviceId,
        param: ParamId,
        value: f64,
    ) -> Result<(), EngineError> {
        let slot = *self
            .schedule
            .device_slots
            .get(&device)
            .ok_or(EngineError::UnknownDevice(device))?;
        self.pool.slots[slot]
            .set_param(param, value)
            .map_err(|_| EngineError::EventBufferFull)
    }

    /// Moves a track's fader and pan to new values, gliding there over the usual ramp time.
    /// Values outside the fader and pan ranges are clamped. Does not allocate. Mute and solo
    /// are fixed until the next swap.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::UnknownTrack`] when the track is not in the graph and
    /// [`EngineError::NotFinite`] when a value is NaN or infinite.
    pub fn set_track_mixer(
        &mut self,
        track: TrackId,
        gain_db: f32,
        pan: f32,
    ) -> Result<(), EngineError> {
        let owner = NodeOwner::Track(track);
        if !self.schedule.last_nodes.contains_key(&owner) {
            return Err(EngineError::UnknownTrack(track));
        }
        self.set_mixer(owner, gain_db, pan)
    }

    /// Moves a group's fader and pan, like [`Graph::set_track_mixer`]. At the centre the pan
    /// leaves the level alone.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::UnknownGroup`] when the group is not in the graph and
    /// [`EngineError::NotFinite`] when a value is NaN or infinite.
    pub fn set_group_mixer(
        &mut self,
        group: GroupId,
        gain_db: f32,
        pan: f32,
    ) -> Result<(), EngineError> {
        let owner = NodeOwner::Group(group);
        if !self.schedule.last_nodes.contains_key(&owner) {
            return Err(EngineError::UnknownGroup(group));
        }
        self.set_mixer(owner, gain_db, pan)
    }

    /// Moves a chain's fader and pan, like [`Graph::set_track_mixer`]. At the centre the pan
    /// leaves the level alone.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::UnknownChain`] when the chain is not in the graph, which is also
    /// so while its container is bypassed, and [`EngineError::NotFinite`] when a value is NaN
    /// or infinite.
    pub fn set_chain_mixer(
        &mut self,
        chain: ChainId,
        gain_db: f32,
        pan: f32,
    ) -> Result<(), EngineError> {
        let owner = NodeOwner::Chain(chain);
        if !self.schedule.last_nodes.contains_key(&owner) {
            return Err(EngineError::UnknownChain(chain));
        }
        self.set_mixer(owner, gain_db, pan)
    }

    /// Moves the master fader to a new level. Clamped and smoothed like a track fader.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::NotFinite`] when the value is NaN or infinite.
    pub fn set_master_gain(&mut self, gain_db: f32) -> Result<(), EngineError> {
        self.set_mixer(NodeOwner::Master, gain_db, 0.0)
    }

    /// Glides the fader of `owner`, on its last piece, to new values.
    fn set_mixer(&mut self, owner: NodeOwner, gain_db: f32, pan: f32) -> Result<(), EngineError> {
        if !gain_db.is_finite() || !pan.is_finite() {
            return Err(EngineError::NotFinite);
        }
        let (left, right) = owner.fader_gains(
            gain_db.clamp(GAIN_DB_RANGE.0, GAIN_DB_RANGE.1),
            pan.clamp(PAN_RANGE.0, PAN_RANGE.1),
        );
        let frames = ramp_frames(self.schedule.config.sample_rate);
        if let Some(&index) = self.schedule.last_nodes.get(&owner) {
            let node = &mut self.schedule.nodes[index];
            node.fader_left.set_target(left, frames);
            node.fader_right.set_target(right, frames);
        }
        Ok(())
    }

    /// Sounds `notes` on the instruments of their track that play their part, in place of the notes sounded from
    /// outside the clips before. Does not allocate.
    pub(crate) fn set_audition(&mut self, notes: Option<HeldNotes>) {
        for midi in self.pool.slots.iter_mut().filter_map(|s| s.midi.as_mut()) {
            midi.set_audition(None);
        }
        let Some(notes) = notes else {
            return;
        };
        let pieces = self
            .schedule
            .nodes
            .iter()
            .filter(|node| node.track == Some(notes.track) && node.midi.has_part(notes.part));
        for entry in pieces.flat_map(|node| &node.chain) {
            let midi = self
                .pool
                .slots
                .get_mut(entry.slot)
                .and_then(|slot| slot.midi.as_mut());
            if let Some(midi) = midi {
                midi.set_audition(Some((notes.keys, notes.velocity)));
            }
        }
    }

    /// Whether any device can make sound while the song is stopped. Does not allocate.
    pub(crate) fn wants_to_run(&self) -> bool {
        self.pool
            .slots
            .iter()
            .filter_map(|slot| slot.processor.as_ref())
            .any(|processor| processor.wants_to_run())
    }

    /// How long an instrument can sound on after its note is released, including delay
    /// compensation.
    pub(crate) fn audition_tail_samples(&self) -> u64 {
        let longest = self
            .pool
            .slots
            .iter()
            .filter(|slot| slot.midi.is_some())
            .filter_map(|slot| slot.processor.as_ref())
            .map(|processor| u64::from(processor.tail_samples()))
            .max()
            .unwrap_or(0);
        longest + self.schedule.latency_samples
    }

    /// The number of notes and controller changes that did not fit in a block since the last
    /// call.
    pub fn take_dropped_midi_events(&mut self) -> u64 {
        self.pool
            .slots
            .iter_mut()
            .filter_map(|slot| slot.midi.as_mut())
            .map(MidiPlayer::take_dropped)
            .sum()
    }

    /// Clears every processor's history, the delay lines and the faders' glides. Used when the
    /// transport stops or jumps. Held notes get their note-off in the next block that runs.
    /// Does not allocate.
    pub(crate) fn reset(&mut self) {
        for slot in &mut self.pool.slots {
            if let Some(processor) = slot.processor.as_mut() {
                processor.reset();
            }
            if let Some(midi) = slot.midi.as_mut() {
                midi.forget_position();
            }
        }
        self.clear_delays();
        for node in &mut self.schedule.nodes {
            node.fader_left.snap();
            node.fader_right.snap();
        }
        self.snap_rows();
    }

    /// Puts every row's mute where it is heading. Does not allocate.
    pub(crate) fn snap_rows(&mut self) {
        for node in &mut self.schedule.nodes {
            node.snap_rows();
        }
    }

    pub(crate) fn clear_delays(&mut self) {
        for node in &mut self.schedule.nodes {
            for output in &mut node.outputs {
                output.delay.clear();
            }
        }
    }

    /// Whether some processor may still sound from before the last [`Graph::reset`].
    pub(crate) fn is_ringing(&self) -> bool {
        self.pool
            .slots
            .iter()
            .filter_map(|slot| slot.processor.as_ref())
            .any(|processor| processor.is_ringing())
    }

    /// Runs the ringing processors on silence until none is left or another round would pass
    /// `deadline`, and returns whether one still is. Does not allocate.
    pub(crate) fn drain(&mut self, deadline: Instant) -> bool {
        loop {
            let began = Instant::now();
            let mut ringing = false;
            for slot in &mut self.pool.slots {
                if let Some(processor) = slot.processor.as_mut()
                    && processor.is_ringing()
                {
                    processor.drain();
                    ringing |= processor.is_ringing();
                }
            }
            let now = Instant::now();
            if !ringing || now + (now - began) >= deadline {
                return ringing;
            }
        }
    }
}
