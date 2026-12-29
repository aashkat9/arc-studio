//! Sample rate conversion of whole clips.

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use super::decode::{DecodeError, Decoded};

const RESAMPLE_CHUNK_FRAMES: usize = 1024;

/// Resamples a whole clip on the calling (control) thread. Returns the input untouched when
/// the rate already matches.
///
/// # Errors
///
/// Returns [`DecodeError::Resample`] when the resampler rejects the rates or the buffer.
pub fn resample(decoded: Decoded, target_rate: u32) -> Result<Decoded, DecodeError> {
    if decoded.sample_rate == target_rate {
        return Ok(decoded);
    }

    let channels = decoded.channels;
    let frames = decoded.frames();
    let mut resampler = Fft::<f32>::new(
        decoded.sample_rate as usize,
        target_rate as usize,
        RESAMPLE_CHUNK_FRAMES,
        channels,
        FixedSync::Both,
    )
    .map_err(|e| DecodeError::Resample(e.to_string()))?;

    let input = InterleavedSlice::new(&decoded.samples, channels, frames)
        .map_err(|e| DecodeError::Resample(e.to_string()))?;
    let output = resampler
        .process_all(&input, frames, None)
        .map_err(|e| DecodeError::Resample(e.to_string()))?;

    Ok(Decoded {
        samples: output.take_data(),
        channels,
        sample_rate: target_rate,
    })
}
