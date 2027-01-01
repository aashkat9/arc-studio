//! What the control thread tells the audio thread, and the sizes of the queues.

use std::sync::Arc;

use daw_model::{ChainId, DeviceId, GroupId, ParamId, PartNumber, TrackId};

use crate::graph::SwapPacket;

/// Capacities of the queues between the two halves.
#[derive(Debug, Clone, Copy)]
pub struct QueueSizes {
    /// Commands, control to audio.
    pub commands: usize,
    /// Retired packets, audio to control.
    pub garbage: usize,
    /// Retired packets the audio thread can hold while the garbage queue is full.
    pub staging: usize,
    /// Status events from the audio callback and from the stream's error callback.
    pub status: usize,
}

impl Default for QueueSizes {
    fn default() -> Self {
        Self {
            commands: 1024,
            garbage: 256,
            staging: 64,
            status: 64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TransportCommand {
    Play,
    Pause,
    Stop,
    Seek(u64),
    SetLoop(Option<(u64, u64)>),
}

/// Notes held on a track from outside its clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeldNotes {
    pub(crate) track: TrackId,
    pub(crate) part: PartNumber,
    /// One bit for each MIDI key, the lowest for key 0.
    pub(crate) keys: u128,
    pub(crate) velocity: u8,
}

pub(crate) enum EngineCommand {
    SetParam {
        device: DeviceId,
        param: ParamId,
        value: f64,
    },
    SetTrackMixer {
        track: TrackId,
        gain_db: f32,
        pan: f32,
    },
    SetGroupMixer {
        group: GroupId,
        gain_db: f32,
        pan: f32,
    },
    SetChainMixer {
        chain: ChainId,
        gain_db: f32,
        pan: f32,
    },
    SetMasterGain {
        gain_db: f32,
    },
    Transport(TransportCommand),
    /// Starts capturing the input, from the first block that plays after this.
    StartRecording,
    StopRecording,
    Audition(Option<HeldNotes>),
    /// Plays a sound outside the song, at the output rate, or stops the last one for `None`.
    Preview {
        samples: Option<Arc<[f32]>>,
        gain: f32,
    },
    Swap(Box<SwapPacket>),
    Reset,
}
