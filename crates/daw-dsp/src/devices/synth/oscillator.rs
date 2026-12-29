//! A band-limited oscillator. The naive waveforms alias badly, so each sharp edge is rounded
//! with a two-sample polynomial: PolyBLEP for the jumps of the saw and square, PolyBLAMP for the
//! corners of the triangle.

use std::f64::consts::TAU;

use daw_model::SynthWave;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Oscillator {
    /// The position in the cycle, 0 up to 1.
    phase: f64,
}

impl Oscillator {
    /// The sample at the current phase, then moves on by `step` cycles. `step` must be above 0
    /// and below 0.5.
    pub(super) fn next(&mut self, wave: SynthWave, step: f64) -> f32 {
        let phase = self.phase;
        let half_later = (phase + 0.5).fract();
        let sample = match wave {
            SynthWave::Sine => (phase * TAU).sin(),
            SynthWave::Saw => 2.0 * phase - 1.0 - blep(phase, step),
            SynthWave::Square => {
                let naive = if phase < 0.5 { 1.0 } else { -1.0 };
                naive + blep(phase, step) - blep(half_later, step)
            }
            SynthWave::Triangle => {
                let naive = 1.0 - 4.0 * (phase - 0.5).abs();
                // The slope changes by 8 per cycle at each corner.
                naive + 4.0 * step * (blamp(phase, step) - blamp(half_later, step))
            }
        };
        self.phase = (phase + step).fract();
        sample as f32
    }
}

/// What to add to a naive waveform around an upward jump of 2 at phase 0.
fn blep(phase: f64, step: f64) -> f64 {
    if phase < step {
        let after = phase / step - 1.0;
        return -after * after;
    }
    if phase > 1.0 - step {
        let before = (phase - 1.0) / step + 1.0;
        return before * before;
    }
    0.0
}

/// The integral of [`blep`], for a corner at phase 0.
fn blamp(phase: f64, step: f64) -> f64 {
    if phase < step {
        let after = phase / step - 1.0;
        return -after * after * after / 3.0;
    }
    if phase > 1.0 - step {
        let before = (phase - 1.0) / step + 1.0;
        return before * before * before / 3.0;
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    /// The strength of one frequency in `samples`.
    fn level_at(samples: &[f32], freq_hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (frame, sample) in samples.iter().enumerate() {
            let angle = TAU * freq_hz * frame as f64 / RATE;
            re += f64::from(*sample) * angle.cos();
            im += f64::from(*sample) * angle.sin();
        }
        2.0 * re.hypot(im) / samples.len() as f64
    }

    fn one_second(wave: SynthWave, freq_hz: f64) -> Vec<f32> {
        let mut oscillator = Oscillator::default();
        (0..RATE as usize)
            .map(|_| oscillator.next(wave, freq_hz / RATE))
            .collect()
    }

    #[test]
    fn every_wave_has_its_pitch_and_stays_near_full_scale() {
        for wave in SynthWave::ALL {
            let samples = one_second(wave, 440.0);

            assert!(level_at(&samples, 440.0) > 0.6, "{wave:?}");
            assert!(
                samples.iter().all(|sample| sample.abs() <= 1.05),
                "{wave:?}"
            );
        }
    }

    #[test]
    fn a_high_saw_aliases_far_less_than_a_naive_one() {
        // The 6th harmonic of 5 kHz is 30 kHz, which folds back to 18 kHz.
        let freq = 5_000.0;
        let naive: Vec<f32> = (0..RATE as usize)
            .map(|frame| (2.0 * (frame as f64 * freq / RATE).fract() - 1.0) as f32)
            .collect();

        let smoothed = one_second(SynthWave::Saw, freq);

        let (alias, naive_alias) = (level_at(&smoothed, 18_000.0), level_at(&naive, 18_000.0));
        assert!(alias < naive_alias * 0.3, "{alias} against {naive_alias}");
    }
}
