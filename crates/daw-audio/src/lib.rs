//! Audio decoding and resampling, and the engine that mixes a project into audio: the graph
//! compiler, delay compensation and offline rendering.

#![warn(missing_docs)]

mod compile;
mod denormals;
mod device;
mod engine;
mod error;
mod graph;
mod media;
mod meter;
mod offline;
mod plugins;
mod status;
mod worker;

pub use compile::{compile, compile_with, compile_with_nodes};
pub use daw_dsp::{AudioProcessor, ProcessConfig};
pub use daw_plugin_host::{
    ScanError, ScanRequest, load_catalog, run_scan_child, scan as scan_plugins, search_paths,
};
pub use device::backend::{
    CpalBackend, DEFAULT_BUFFER_FRAMES, InputDevice, LiveOptions, LiveStream, OutputDevice,
    devices, hosts, input_devices,
};
pub use engine::{
    AudioEngine, EngineController, EngineHealth, EngineInput, FFT_SIZE, FinishedTake, InputFeed,
    PluginNode, QueueSizes, Recorded, SPECTRUM_BINS, SPECTRUM_FLOOR_DB, SpectrumView, TakeSpec,
    TransportState, engine_pair, engine_pair_with_input, simulated_input,
};
pub use error::EngineError;
pub use graph::Graph;
pub use media::{
    AssetCache, AudioInfo, AudioSource, DecodeError, DecodeInfo, Decoded, RAM_WARNING_BYTES,
    RamSource, STREAM_THRESHOLD_BYTES, StreamConfig, StreamMode, decode_bytes,
    decode_bytes_streaming, decode_file, decode_file_streaming, probe_file, resample,
};
pub use meter::{Level, MeterReading};
pub use offline::{
    OFFLINE_BLOCK_FRAMES, RenderedAudio, offline_config, render, render_all,
    render_all_cancellable, render_cancellable, write_wav,
};
pub use plugins::{
    Blamed, NodeHealth, NodeRequest, PluginEdit, PluginHost, PluginHostError, PluginRack,
    RackChange, RackState, take_blame,
};
pub use status::{AudioStatusEvent, ErrorSink};
