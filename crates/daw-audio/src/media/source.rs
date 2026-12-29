//! Where clip audio comes from. The graph reads through [`AudioSource`], so RAM-backed
//! sources can later be swapped for disk streaming without touching the graph (design doc §4).

use std::sync::Arc;

use crate::Decoded;

/// Where the graph reads a clip's audio from. Reading happens on the audio thread, so it must not block or allocate.
pub trait AudioSource: Send + Sync {
    /// Fills `left` and `right` (equal lengths) with the frames starting at source frame
    /// `offset`. Frames past the end of the source are silence. Runs on the audio thread, so
    /// it must not allocate or block.
    fn read_frames(&self, offset: u64, left: &mut [f32], right: &mut [f32]);
}

/// Decoded audio held in RAM, interleaved `f32`. Mono plays on both sides, and files with more
/// than two channels play their first two.
#[derive(Debug, Clone)]
pub struct RamSource {
    samples: Arc<[f32]>,
    channels: usize,
}

impl RamSource {
    /// A source over interleaved samples already in memory.
    #[must_use]
    pub fn new(samples: Arc<[f32]>, channels: usize) -> Self {
        Self {
            samples,
            channels: channels.max(1),
        }
    }

    /// A source over decoded audio.
    #[must_use]
    pub fn from_decoded(decoded: Decoded) -> Self {
        Self::new(decoded.samples.into(), decoded.channels)
    }

    /// The length in frames.
    #[must_use]
    pub fn frames(&self) -> u64 {
        (self.samples.len() / self.channels) as u64
    }

    /// The RAM the samples take.
    #[must_use]
    pub fn size_bytes(&self) -> usize {
        std::mem::size_of_val(&*self.samples)
    }
}

impl AudioSource for RamSource {
    fn read_frames(&self, offset: u64, left: &mut [f32], right: &mut [f32]) {
        let frames = self.frames();
        for (index, (left_sample, right_sample)) in
            left.iter_mut().zip(right.iter_mut()).enumerate()
        {
            let frame = offset.saturating_add(index as u64);
            let first = if frame < frames {
                self.samples.get(frame as usize * self.channels)
            } else {
                None
            };
            let Some(first) = first else {
                *left_sample = 0.0;
                *right_sample = 0.0;
                continue;
            };
            *left_sample = *first;
            *right_sample = if self.channels >= 2 {
                self.samples
                    .get(frame as usize * self.channels + 1)
                    .copied()
                    .unwrap_or(0.0)
            } else {
                *first
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(samples: &[f32], channels: usize) -> RamSource {
        RamSource::new(samples.into(), channels)
    }

    fn read(source: &RamSource, offset: u64, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![9.0; frames];
        let mut right = vec![9.0; frames];
        source.read_frames(offset, &mut left, &mut right);
        (left, right)
    }

    #[test]
    fn stereo_frames_are_deinterleaved() {
        let (left, right) = read(&source(&[1.0, -1.0, 2.0, -2.0], 2), 0, 2);

        assert_eq!(left, [1.0, 2.0]);
        assert_eq!(right, [-1.0, -2.0]);
    }

    #[test]
    fn mono_plays_on_both_sides() {
        let (left, right) = read(&source(&[0.25, 0.5], 1), 0, 2);

        assert_eq!(left, [0.25, 0.5]);
        assert_eq!(right, [0.25, 0.5]);
    }

    #[test]
    fn extra_channels_are_ignored() {
        let (left, right) = read(&source(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 3), 0, 2);

        assert_eq!(left, [1.0, 4.0]);
        assert_eq!(right, [2.0, 5.0]);
    }

    #[test]
    fn reading_past_the_end_gives_silence() {
        let (left, right) = read(&source(&[1.0, 1.0, 2.0, 2.0], 2), 1, 4);

        assert_eq!(left, [2.0, 0.0, 0.0, 0.0]);
        assert_eq!(right, [2.0, 0.0, 0.0, 0.0]);
        assert_eq!(read(&source(&[1.0, 1.0], 2), u64::MAX, 2).0, [0.0, 0.0]);
    }
}
