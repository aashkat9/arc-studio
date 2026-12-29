//! The audio that clips play: decoding and resampling files, caching them, and streaming long
//! ones from disk.

mod assets;
mod decode;
pub(crate) mod decoded_file;
pub(crate) mod prefetch;
mod resample;
mod source;
pub(crate) mod stream;

pub use assets::{AssetCache, RAM_WARNING_BYTES, STREAM_THRESHOLD_BYTES, StreamConfig, StreamMode};
pub use decode::{
    AudioInfo, DecodeError, DecodeInfo, Decoded, decode_bytes, decode_bytes_streaming, decode_file,
    decode_file_streaming, probe_file,
};
pub use resample::resample;
pub use source::{AudioSource, RamSource};
