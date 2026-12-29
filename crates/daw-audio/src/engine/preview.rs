//! Sounds heard from outside the song, such as a file picked in the library browser. It runs
//! on the audio thread, so nothing here allocates or frees: the controller keeps a second
//! `Arc` to every sound, and dropping a voice only lowers a count.

use std::sync::Arc;

/// How long a replaced or stopped sound takes to fade out, in milliseconds.
const FADE_MILLIS: u32 = 5;

struct Voice {
    /// Interleaved stereo at the output rate.
    samples: Arc<[f32]>,
    /// The next frame to play.
    position: usize,
    gain: f32,
    /// Frames left of the fade out, once the voice is on its way out.
    fade_left: Option<u32>,
}

impl Voice {
    /// Adds the next frames to the buffers. Returns `true` once the voice has nothing left.
    fn mix(&mut self, left: &mut [f32], right: &mut [f32], fade_frames: u32) -> bool {
        let (frames, _) = self.samples.as_chunks::<2>();
        for (left, right) in left.iter_mut().zip(right) {
            let Some([sample_left, sample_right]) = frames.get(self.position) else {
                return true;
            };
            let mut gain = self.gain;
            if let Some(remaining) = self.fade_left {
                if remaining == 0 {
                    return true;
                }
                gain *= remaining as f32 / fade_frames as f32;
                self.fade_left = Some(remaining - 1);
            }
            *left += sample_left * gain;
            *right += sample_right * gain;
            self.position += 1;
        }
        false
    }
}

/// One sound at a time, plus the one before it while it fades out.
pub(super) struct PreviewPlayer {
    current: Option<Voice>,
    fading: Option<Voice>,
    fade_frames: u32,
}

impl PreviewPlayer {
    pub(super) fn new(output_rate: u32) -> Self {
        Self {
            current: None,
            fading: None,
            fade_frames: (output_rate * FADE_MILLIS / 1000).max(1),
        }
    }

    /// Fades out what is playing and starts `samples`, or only fades out for `None`.
    pub(super) fn play(&mut self, samples: Option<Arc<[f32]>>, gain: f32) {
        if let Some(mut old) = self.current.take() {
            old.fade_left = Some(self.fade_frames);
            self.fading = Some(old);
        }
        self.current = samples.map(|samples| Voice {
            samples,
            position: 0,
            gain,
            fade_left: None,
        });
    }

    pub(super) fn mix(&mut self, left: &mut [f32], right: &mut [f32]) {
        for slot in [&mut self.current, &mut self.fading] {
            if let Some(voice) = slot
                && voice.mix(left, right, self.fade_frames)
            {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ones(frames: usize) -> Arc<[f32]> {
        vec![1.0; frames * 2].into()
    }

    /// What the next `frames` of the player sound like on the left.
    fn play_out(player: &mut PreviewPlayer, frames: usize) -> Vec<f32> {
        let mut left = vec![0.0; frames];
        let mut right = vec![0.0; frames];
        player.mix(&mut left, &mut right);
        assert_eq!(left, right);
        left
    }

    #[test]
    fn a_sound_plays_once_at_its_gain_and_ends() {
        let mut player = PreviewPlayer::new(1000);
        let samples = ones(3);
        player.play(Some(Arc::clone(&samples)), 0.5);

        assert_eq!(play_out(&mut player, 5), [0.5, 0.5, 0.5, 0.0, 0.0]);
        assert_eq!(Arc::strong_count(&samples), 1);
    }

    #[test]
    fn a_new_sound_and_a_stop_fade_the_old_one() {
        // 1000 Hz makes the fade 5 frames long.
        let mut player = PreviewPlayer::new(1000);
        player.play(Some(ones(100)), 1.0);
        play_out(&mut player, 2);

        player.play(Some(ones(100)), 2.0);
        assert_eq!(play_out(&mut player, 6), [3.0, 2.8, 2.6, 2.4, 2.2, 2.0]);

        player.play(None, 0.0);
        let faded = play_out(&mut player, 6);
        assert_eq!(faded[0], 2.0);
        assert!(faded[4] > 0.0 && faded[4] < 1.0);
        assert_eq!(faded[5], 0.0);
    }
}
