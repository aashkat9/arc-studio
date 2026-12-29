//! Reading audio files into interleaved `f32`.

use std::path::{Path, PathBuf};

use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_FLAC, CODEC_ID_PCM_MULAW, CODEC_ID_PCM_S32LE,
};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

/// Why an audio file could not be decoded or resampled.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("cannot open {path}: {source}")]
    /// An audio file could not be opened.
    Open {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    #[error("cannot read the audio from the project file: {0}")]
    /// The decoded audio could not be written to the cache.
    Store(std::io::Error),
    #[error("unsupported audio container: {0}")]
    /// The bytes are not a container the decoder knows.
    UnsupportedContainer(SymphoniaError),
    #[error("file has no audio track")]
    /// The file holds no audio.
    NoAudioTrack,
    #[error("audio track is missing its {0}")]
    /// The file does not say something that decoding needs.
    MissingParameter(&'static str),
    #[error("unsupported audio codec: {0}")]
    /// The audio's codec is not supported.
    UnsupportedCodec(SymphoniaError),
    #[error("cannot read audio data: {0}")]
    /// Reading or decoding failed part way.
    Read(SymphoniaError),
    #[error("resampling failed: {0}")]
    /// The sample rate conversion failed.
    Resample(String),
}

/// Decoded audio held fully in RAM, interleaved `f32`.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// Interleaved samples, `channels` per frame.
    pub samples: Vec<f32>,
    /// Samples per frame.
    pub channels: usize,
    /// Frames per second.
    pub sample_rate: u32,
}

impl Decoded {
    /// The audio as interleaved stereo. Mono plays on both sides, and files with more than two
    /// channels play their first two.
    pub(crate) fn to_stereo(&self) -> std::sync::Arc<[f32]> {
        self.samples
            .chunks_exact(self.channels)
            .flat_map(|frame| [frame[0], frame[frame.len().min(2) - 1]])
            .collect()
    }
}

impl Decoded {
    /// The length in frames.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }
}

/// The format of an audio file, as needed to describe an imported asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    /// Frames per second.
    pub sample_rate: u32,
    /// Samples per frame.
    pub channels: usize,
    /// The length in frames.
    pub frames: u64,
}

/// An opened file positioned at its first audio packet.
struct AudioTrack {
    format: Box<dyn FormatReader>,
    track_id: u32,
    codec_params: AudioCodecParameters,
    sample_rate: u32,
    channels: usize,
    /// Playable frames according to the container, which can be missing or an estimate.
    header_frames: Option<u64>,
}

fn open_audio_file(path: &Path) -> Result<AudioTrack, DecodeError> {
    let file = std::fs::File::open(path).map_err(|source| DecodeError::Open {
        path: path.to_path_buf(),
        source,
    })?;
    let extension = path.extension().and_then(|e| e.to_str());
    open_audio_track(Box::new(file), extension)
}

fn open_audio_bytes(bytes: Vec<u8>, extension: Option<&str>) -> Result<AudioTrack, DecodeError> {
    open_audio_track(Box::new(std::io::Cursor::new(bytes)), extension)
}

/// `extension` is only a hint for the format probe, which also looks at the content.
fn open_audio_track(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
) -> Result<AudioTrack, DecodeError> {
    let stream = MediaSourceStream::new(source, Default::default());

    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }

    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(DecodeError::UnsupportedContainer)?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or(DecodeError::NoAudioTrack)?;
    let track_id = track.id;
    let header_frames = track.num_frames;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or(DecodeError::MissingParameter("codec parameters"))?
        .clone();

    let sample_rate = codec_params
        .sample_rate
        .ok_or(DecodeError::MissingParameter("sample rate"))?;
    let channels = codec_params
        .channels
        .as_ref()
        .map(|c| c.count())
        .ok_or(DecodeError::MissingParameter("channel layout"))?;

    Ok(AudioTrack {
        format,
        track_id,
        codec_params,
        sample_rate,
        channels,
        header_frames,
    })
}

/// Reads a file's sample rate, channel count and length without decoding it when the header
/// is exact (PCM and FLAC). Other codecs, such as MP3 and Vorbis, can state an estimated or no
/// length, so those files are decoded to count their frames.
///
/// # Errors
///
/// See [`decode_file`].
pub fn probe_file(path: &Path) -> Result<AudioInfo, DecodeError> {
    let track = open_audio_file(path)?;
    let codec = track.codec_params.codec;
    let is_pcm = (CODEC_ID_PCM_S32LE..=CODEC_ID_PCM_MULAW).contains(&codec);
    let header_is_exact = is_pcm || codec == CODEC_ID_FLAC;
    if let Some(frames) = track.header_frames
        && header_is_exact
    {
        return Ok(AudioInfo {
            sample_rate: track.sample_rate,
            channels: track.channels,
            frames,
        });
    }

    let mut samples = 0_u64;
    let info = decode_track(track, |chunk| samples += chunk.len() as u64)?;
    Ok(AudioInfo {
        sample_rate: info.sample_rate,
        channels: info.channels,
        frames: samples / info.channels as u64,
    })
}

/// Decodes a whole audio file into memory.
///
/// # Errors
///
/// Returns a [`DecodeError`] when the file cannot be opened, is not a supported audio
/// format, or a packet cannot be read. A corrupt packet is skipped, not reported.
pub fn decode_file(path: &Path) -> Result<Decoded, DecodeError> {
    collect(open_audio_file(path)?)
}

/// Decodes an audio file that is already in memory, such as one stored in a project file.
/// `extension` (for example `"wav"`) is a hint for the format probe.
///
/// # Errors
///
/// See [`decode_file`]. There is no file to open, so [`DecodeError::Open`] cannot occur.
pub fn decode_bytes(bytes: Vec<u8>, extension: Option<&str>) -> Result<Decoded, DecodeError> {
    collect(open_audio_bytes(bytes, extension)?)
}

fn collect(track: AudioTrack) -> Result<Decoded, DecodeError> {
    let mut samples = Vec::new();
    let info = decode_track(track, |chunk| samples.extend_from_slice(chunk))?;
    Ok(Decoded {
        samples,
        channels: info.channels,
        sample_rate: info.sample_rate,
    })
}

/// The format of a stream that was decoded without being kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeInfo {
    /// Frames per second.
    pub sample_rate: u32,
    /// Samples per frame.
    pub channels: usize,
}

/// Decodes a file one packet at a time, handing each run of interleaved samples to `on_samples`
/// instead of keeping it, so memory stays at one packet however long the file is. The chunks
/// joined together are exactly what [`decode_file`] returns.
///
/// # Errors
///
/// See [`decode_file`].
pub fn decode_file_streaming(
    path: &Path,
    on_samples: impl FnMut(&[f32]),
) -> Result<DecodeInfo, DecodeError> {
    decode_track(open_audio_file(path)?, on_samples)
}

/// [`decode_file_streaming`] for audio that is already in memory.
///
/// # Errors
///
/// See [`decode_bytes`].
pub fn decode_bytes_streaming(
    bytes: Vec<u8>,
    extension: Option<&str>,
    on_samples: impl FnMut(&[f32]),
) -> Result<DecodeInfo, DecodeError> {
    decode_track(open_audio_bytes(bytes, extension)?, on_samples)
}

fn decode_track(
    track: AudioTrack,
    mut on_samples: impl FnMut(&[f32]),
) -> Result<DecodeInfo, DecodeError> {
    let AudioTrack {
        mut format,
        track_id,
        codec_params,
        sample_rate,
        channels,
        header_frames: _,
    } = track;

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(DecodeError::UnsupportedCodec)?;

    // copy_to_vec_interleaved overwrites its target, so each packet goes through a scratch vec.
    let mut packet_samples: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(error) => return Err(DecodeError::Read(error)),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                buffer.copy_to_vec_interleaved(&mut packet_samples);
                on_samples(&packet_samples);
            }
            // One bad packet should not abort an import.
            Err(SymphoniaError::DecodeError(_) | SymphoniaError::IoError(_)) => continue,
            Err(error) => return Err(DecodeError::Read(error)),
        }
    }

    Ok(DecodeInfo {
        sample_rate,
        channels,
    })
}
