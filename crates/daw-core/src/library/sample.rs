//! One sound, decoded for a preview.

use super::Sample;
use crate::PeakBucket;
use crate::error::CoreError;
use daw_audio::{Decoded, decode_file, probe_file};
use std::path::Path;

/// A preview is held in memory whole, so long files are refused.
const MAX_SECONDS: u64 = 30;

/// How many bars the waveform of a [`Sample`] has.
pub(super) const PEAK_COUNT: usize = 54;

/// Decodes a sound for a preview.
///
/// # Errors
///
/// Returns [`CoreError::SampleTooLong`] for a file over 30 seconds, and [`CoreError::Decode`]
/// when it cannot be read.
pub fn load_sample(path: &Path) -> Result<Sample, CoreError> {
    check_length(path)?;
    let audio = decode_file(path)?;
    let peaks = peaks_of(&audio);
    Ok(Sample { audio, peaks })
}

/// Refuses a file too long to hold in memory, as a preview or a pad does.
pub(crate) fn check_length(path: &Path) -> Result<(), CoreError> {
    let info = probe_file(path)?;
    if info.frames > MAX_SECONDS * u64::from(info.sample_rate) {
        return Err(CoreError::SampleTooLong {
            path: path.to_path_buf(),
            seconds: MAX_SECONDS,
        });
    }
    Ok(())
}

fn peaks_of(audio: &Decoded) -> Vec<PeakBucket> {
    let frames_per_bar = audio.frames().div_ceil(PEAK_COUNT).max(1);
    audio
        .samples
        .chunks(frames_per_bar * audio.channels)
        .map(|chunk| PeakBucket {
            min: chunk.iter().copied().fold(0.0, f32::min),
            max: chunk.iter().copied().fold(0.0, f32::max),
        })
        .collect()
}
