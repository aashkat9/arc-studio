//! Logic-free, serializable project data: IDs, musical time, the normalized
//! `ProjectState`, device parameters, and the command enums.

#![warn(missing_docs)]

/// The product's names: the DAW, its project file extension and its command-line tool.
pub mod brand;
mod command;
mod device;
mod id;
mod midi;
mod params;
mod plugin;
mod project;
mod telemetry;
mod time;

pub use command::{EditCommand, RuntimeAction};
pub use device::{
    Chain, Container, DRUM_CHOKE_GROUPS, DRUM_FIRST_NOTE, DRUM_MAX_LAYERS, DeviceCategory,
    DeviceInstance, DeviceKind, DrumKit, EQ_BAND_COUNT, EQ_DEFAULT_FREQS_HZ, EnvelopeParams,
    EqBand, EqBandKind, ExternalDevice, ExternalParam, GainParams, MAX_CONTAINER_DEPTH,
    MAX_PINNED_PARAMS, NoteMode, NoteSupport, OscillatorParams, Pad, PadLayer, ParametricEqParams,
    PluginStateRef, StockDevice, SynthParams, SynthWave,
};
pub use id::{
    AssetId, ChainId, ClipId, DeviceId, GroupId, NoteId, PlacementId, SubTrackId, TrackId,
};
pub use midi::{
    AuditionNote, LoopPass, MAX_LOOP_PASSES, MidiClip, MidiController, MidiNote, MidiPart,
    PartNumber, loop_passes, loops,
};
pub use params::{
    DrumParam, EqParam, GainParam, ParamDescriptor, ParamError, ParamId, ParamSpec, SynthParam,
    get_param, param_descriptors, set_param,
};
pub use plugin::{
    BlockedBundle, PluginCatalog, PluginFormat, PluginInfo, PluginParamInfo, PluginRole,
    ScanSummary, SideInput,
};
pub use project::{
    Asset, AudioClip, Clip, DEFAULT_BPM, DEFAULT_SAMPLE_RATE, DeviceTarget, EmptyClip,
    GAIN_DB_RANGE, Group, LayoutItem, MasterTrack, MixerChannel, MonitorMode, OutputTarget,
    PAN_RANGE, Placement, ProjectState, RoutingGraph, SAMPLE_RATE_RANGE, SCHEMA_VERSION, SendEdge,
    SidechainEdge, SidechainSource, SubTrack, Track, TrackInput, TrackKind,
};
pub use telemetry::{
    AudioEvent, AudioOutputSettings, DEFAULT_BUFFER_FRAMES, EditorState, ExternalDeviceStatus,
    HealthTelemetry, InputTelemetry, MeterLevel, RecordingProgress, Spectrum, Telemetry,
    TransportTelemetry,
};
pub use time::{
    BPM_RANGE, BarPosition, MAX_TICK, PPQN, TempoMap, Tick, TickRange, TimeSignature,
    TimeSignatureMap, bar_beat_sixteenth, bar_start, frames_to_project_samples, sample_to_tick,
    tick_to_sample, ticks_per_beat,
};

/// Why a value cannot be stored in the model.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ModelError {
    #[error("tempo must be from 1 to 1000 BPM, got {0}")]
    /// The tempo is out of range.
    InvalidBpm(f64),
    #[error(
        "time signature {numerator}/{denominator} is invalid: the numerator must be above zero and the denominator a power of two"
    )]
    /// The time signature is not one the app supports.
    InvalidTimeSignature {
        /// Beats per bar.
        numerator: u8,
        /// The note value of one beat.
        denominator: u8,
    },
    #[error("the {0} needs a point at tick 0")]
    /// A map has no point at tick 0.
    MissingInitialPoint(&'static str),
    #[error("MIDI {field} must be from {min} to {max}, got {value}")]
    /// A MIDI value is out of range.
    MidiValueOutOfRange {
        /// Which value.
        field: &'static str,
        /// What was given.
        value: u8,
        /// The lowest allowed.
        min: u8,
        /// The highest allowed.
        max: u8,
    },
    #[error("a MIDI note or clip needs a length above zero")]
    /// A note or clip has no length.
    EmptyMidiLength,
    #[error("that position is past the end of the timeline")]
    /// A position is past [`MAX_TICK`].
    PastMaxTick,
    #[error("sample rate must be between 8000 and 384000 Hz, got {0}")]
    /// The sample rate is out of range.
    InvalidSampleRate(u32),
}
