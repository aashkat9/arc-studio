use std::path::PathBuf;

use daw_model::{AssetId, ChainId, DeviceId, GroupId, TrackId};

use crate::DecodeError;

#[derive(Debug, thiserror::Error)]
/// Why the engine could not do something.
pub enum EngineError {
    #[error("cannot load asset {asset} ({path}): {source}")]
    /// An asset could not be read or decoded.
    Asset {
        /// The asset that failed.
        asset: AssetId,
        /// Its path as the project stores it.
        path: String,
        /// What went wrong.
        source: DecodeError,
    },
    #[error("a clip uses asset {0}, which was not loaded")]
    /// A clip names an asset that is not in the cache.
    MissingAsset(AssetId),
    #[error("the routing contains a cycle")]
    /// Outputs and sends form a circle.
    RoutingCycle,
    #[error("the project is inconsistent: {0}")]
    /// The project data contradicts itself.
    InvalidProject(String),
    #[error("track {0} is not in the audio graph")]
    /// The graph has no such track.
    UnknownTrack(TrackId),
    #[error("group {0} is not in the audio graph")]
    /// The graph has no such group.
    UnknownGroup(GroupId),
    #[error("chain {0} is not in the running graph")]
    /// The chain is not in the running graph.
    UnknownChain(ChainId),
    #[error("a mixer value must be a finite number")]
    /// A value was NaN or infinite.
    NotFinite,
    #[error("device {0} is not in the audio graph")]
    /// The graph has no such device.
    UnknownDevice(DeviceId),
    #[error("the device's event buffer is full")]
    /// Too many parameter changes are queued for one block.
    EventBufferFull,
    #[error("there is no audio output device")]
    /// There is no output device to open.
    NoOutputDevice,
    #[error("there is no output device named {0:?}")]
    /// No output device has this name.
    DeviceNotFound(String),
    #[error("the output device offers no 32-bit float stereo format: {0}")]
    /// The output device offers no format the engine can use.
    NoUsableFormat(String),
    #[error("there is no input device named {0:?}")]
    /// No input device has this name.
    InputDeviceNotFound(String),
    #[error("the input device offers no usable format: {0}")]
    /// The input device offers no format the engine can use.
    NoUsableInputFormat(String),
    #[error(
        "the input needs the sound card to run at the project rate ({project} Hz), but it runs at {output} Hz"
    )]
    /// The input cannot run because the output is not at the project rate.
    InputRate {
        /// The output rate, in Hz.
        output: u32,
        /// The project rate, in Hz.
        project: u32,
    },
    #[error("no input device is open")]
    /// The engine has no sound card input.
    NoInput,
    #[error("a recording is already running")]
    /// A recording is already running.
    AlreadyRecording,
    #[error("no recording is running")]
    /// No recording is running.
    NotRecording,
    #[error("there is nothing to record: no track is armed")]
    /// No track is armed.
    NothingToRecord,
    #[error("the recorder is not available")]
    /// An earlier recorder failure lost the capture buffer; restarting audio brings it back.
    RecorderUnavailable,
    #[error("the engine's command queue is full, try again")]
    /// The audio thread is not taking commands.
    CommandQueueFull,
    #[error("the audio backend failed: {0}")]
    /// The audio system reported an error.
    Backend(String),
    #[error("cannot start the output resampler: {0}")]
    /// The sample rate converter could not be built or run.
    Resampler(String),
    #[error("cannot write {path}: {source}")]
    /// A WAV file could not be written.
    WriteWav {
        /// The file that failed.
        path: PathBuf,
        /// What went wrong.
        source: hound::Error,
    },
    #[error("cannot write {path}: {source}")]
    /// A file or thread operation failed.
    Io {
        /// What was being accessed.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
}
