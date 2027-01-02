//! A track, bus, chain or the master as the schedule runs it, or the piece of one between two
//! containers.

use std::sync::Arc;

use daw_dsp::{Ramp, SideBuffer};
use daw_math::{chain_pan_gains, db_to_gain, pan_gains};
use daw_model::{
    ChainId, DeviceId, GroupId, MixerChannel, MonitorMode, SubTrackId, TrackId, TrackInput,
};

use super::delay::DelayLine;
use super::midi::MidiSchedule;
use crate::media::AudioSource;

/// What a fader belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NodeOwner {
    Track(TrackId),
    Group(GroupId),
    Chain(ChainId),
    Master,
}

impl From<MixerChannel> for NodeOwner {
    fn from(channel: MixerChannel) -> Self {
        match channel {
            MixerChannel::Track(id) => NodeOwner::Track(id),
            MixerChannel::Group(id) => NodeOwner::Group(id),
        }
    }
}

impl NodeOwner {
    /// The left and right factors of its fader. A chain's or group's pan leaves the level
    /// alone at the centre, so that putting a device in a container, or tracks in a group,
    /// does not make them quieter. The master
    /// has no pan.
    pub(crate) fn fader_gains(self, gain_db: f32, pan: f32) -> (f32, f32) {
        let gain = db_to_gain(gain_db);
        let (left, right) = match self {
            NodeOwner::Track(_) => pan_gains(pan),
            NodeOwner::Group(_) | NodeOwner::Chain(_) => chain_pan_gains(pan),
            NodeOwner::Master => (1.0, 1.0),
        };
        (gain * left, gain * right)
    }
}

/// Where a piece of an owner begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PieceStart {
    /// The first piece.
    Owner,
    /// The piece behind a container, which has the container's meter.
    After(DeviceId),
    /// The piece that starts with a device that has a side signal, so that the delay planner
    /// can line the two up.
    At(DeviceId),
}

/// Names a node from one schedule to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NodeKey {
    pub(crate) owner: NodeOwner,
    /// Named by a device and not by a position, which would rename every later piece when a
    /// container is added.
    pub(crate) start: PieceStart,
}

pub(crate) struct Node {
    pub(crate) key: NodeKey,
    /// The track this node is on, however deep in containers, or `None` on the master.
    pub(crate) track: Option<TrackId>,
    pub(crate) regions: Vec<ClipRegion>,
    /// The gain of each row of the track, the main row first and the sub-tracks by ID. Only
    /// the first piece of a track, which has the regions, holds any.
    pub(crate) rows: Vec<RowGain>,
    /// What the track's MIDI clips play in the parts this node gets, in project time. Nodes
    /// that get the same parts share it.
    pub(crate) midi: Arc<MidiSchedule>,
    pub(crate) chain: Vec<ChainEntry>,
    pub(crate) outputs: Vec<Output>,
    pub(crate) left: Vec<f32>,
    pub(crate) right: Vec<f32>,
    pub(crate) fader_left: Ramp,
    pub(crate) fader_right: Ramp,
    /// Whether mute and solo let its sound be heard.
    pub(crate) heard: bool,
    /// Whether it is processed at all: it is heard, or a sidechain needs it.
    pub(crate) runs: bool,
    /// What the side inputs of the device it starts with get.
    pub(crate) side: Vec<SideBuffer>,
    /// The length in frames of the longest region, which bounds how far back a region that
    /// is still playing can have started.
    pub(crate) longest_region: u64,
    /// The index in the schedule's bank of the meter after the fader. Only the last piece of
    /// its owner has one.
    pub(crate) meter: Option<usize>,
    /// The meter of the container this piece comes after: what it gets is what the container
    /// put out.
    pub(crate) input_meter: Option<usize>,
    /// The sound card input channels that feed this node, for a track.
    pub(crate) input: Option<TrackInput>,
    pub(crate) monitor: MonitorMode,
    pub(crate) armed: bool,
}

impl Node {
    pub(crate) fn new(key: NodeKey, chain: Vec<ChainEntry>, max_block_size: usize) -> Self {
        Self {
            key,
            track: None,
            regions: Vec::new(),
            rows: Vec::new(),
            midi: Arc::default(),
            chain,
            outputs: Vec::new(),
            left: vec![0.0; max_block_size],
            right: vec![0.0; max_block_size],
            fader_left: Ramp::new(1.0),
            fader_right: Ramp::new(1.0),
            heard: true,
            runs: true,
            side: Vec::new(),
            longest_region: 0,
            meter: None,
            input_meter: None,
            input: None,
            monitor: MonitorMode::Auto,
            armed: false,
        }
    }

    /// Ends every row's glide. A row nothing is heard through must not fade later instead.
    pub(crate) fn snap_rows(&mut self) {
        for row in &mut self.rows {
            row.gain.snap();
        }
    }

    /// Whether the live input plays through this node instead of its clips.
    pub(crate) fn monitors_input(&self, playing: bool, recording: bool) -> bool {
        if self.input.is_none() {
            return false;
        }
        match self.monitor {
            MonitorMode::Off => false,
            MonitorMode::On => true,
            MonitorMode::Auto => self.armed && (!playing || recording),
        }
    }
}

/// The gain of one row, 0 when it is not heard, or on its way to a new one.
pub(crate) struct RowGain {
    pub(crate) row: Option<SubTrackId>,
    pub(crate) gain: Ramp,
}

/// A device in a node's chain.
pub(crate) struct ChainEntry {
    pub(crate) slot: usize,
    /// The meter after this device.
    pub(crate) meter: usize,
    /// How far the audio that reaches this device trails project time.
    pub(crate) input_latency: u64,
    /// Whether each note is one sound from its start, as in a Drum Kit.
    pub(crate) one_shot: bool,
    /// Whether the node's side buffers are this device's.
    pub(crate) takes_side: bool,
}

/// Which buffers of a node a connection adds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeInput {
    Main,
    /// A side input, by its port.
    Side(u32),
}

pub(crate) struct Output {
    pub(crate) to: usize,
    pub(crate) input: NodeInput,
    /// Whether anything needs what it carries. Its delay is planned either way, so that muting
    /// never shifts the timing.
    pub(crate) carries: bool,
    pub(crate) gain: f32,
    pub(crate) pre_fader: bool,
    pub(crate) delay: DelayLine,
}

/// Audio from one placement, positioned in graph time (project time plus the node's input
/// latency).
pub(crate) struct ClipRegion {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) source: Arc<dyn AudioSource>,
    pub(crate) source_offset: u64,
    pub(crate) gain: f32,
    /// Which of the node's `rows` it is on.
    pub(crate) row: usize,
}
