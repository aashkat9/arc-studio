//! One track, bus or the master as the schedule runs it.

use std::sync::Arc;

use daw_dsp::Ramp;
use daw_model::{MonitorMode, TrackId, TrackInput};

use super::delay::DelayLine;
use super::midi::MidiSchedule;
use crate::media::AudioSource;

pub(crate) struct Node {
    /// The track this node is, or `None` for the master.
    pub(crate) track: Option<TrackId>,
    pub(crate) regions: Vec<ClipRegion>,
    /// What the track's MIDI clips play, in project time.
    pub(crate) midi: MidiSchedule,
    pub(crate) chain: Vec<ChainEntry>,
    pub(crate) outputs: Vec<Output>,
    pub(crate) left: Vec<f32>,
    pub(crate) right: Vec<f32>,
    pub(crate) fader_left: Ramp,
    pub(crate) fader_right: Ramp,
    pub(crate) audible: bool,
    /// The length in frames of the longest region, which bounds how far back a region that
    /// is still playing can have started.
    pub(crate) longest_region: u64,
    /// The index of this node's meter in the schedule's bank.
    pub(crate) meter: usize,
    /// The sound card input channels that feed this node, for a track.
    pub(crate) input: Option<TrackInput>,
    pub(crate) monitor: MonitorMode,
    pub(crate) armed: bool,
}

impl Node {
    pub(crate) fn new(chain: Vec<ChainEntry>, meter: usize, max_block_size: usize) -> Self {
        Self {
            track: None,
            regions: Vec::new(),
            midi: MidiSchedule::default(),
            chain,
            outputs: Vec::new(),
            left: vec![0.0; max_block_size],
            right: vec![0.0; max_block_size],
            fader_left: Ramp::new(1.0),
            fader_right: Ramp::new(1.0),
            audible: true,
            longest_region: 0,
            meter,
            input: None,
            monitor: MonitorMode::Auto,
            armed: false,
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

/// A device in a node's chain.
pub(crate) struct ChainEntry {
    pub(crate) slot: usize,
    /// The meter after this device.
    pub(crate) meter: usize,
    /// How far the audio that reaches this device trails project time.
    pub(crate) input_latency: u64,
}

pub(crate) struct Output {
    pub(crate) to: usize,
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
}
