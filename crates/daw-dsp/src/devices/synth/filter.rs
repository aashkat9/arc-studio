//! A resonant low-pass: Andrew Simper's trapezoidal state-variable filter, which stays stable
//! while its cutoff moves.

use std::f64::consts::{PI, SQRT_2};

/// The damping at full resonance, a Q of 20. At 0 resonance it is √2, a flat response.
const LEAST_DAMPING: f64 = 0.05;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FilterCoeffs {
    a1: f64,
    a2: f64,
    a3: f64,
}

impl FilterCoeffs {
    /// `cutoff_hz` must be below half of `sample_rate`. `resonance` runs from 0 to 1.
    pub(super) fn low_pass(cutoff_hz: f64, resonance: f64, sample_rate: f64) -> Self {
        let g = (PI * cutoff_hz / sample_rate).tan();
        let damping = SQRT_2 + (LEAST_DAMPING - SQRT_2) * resonance;
        let a1 = 1.0 / (1.0 + g * (g + damping));
        let a2 = g * a1;
        Self { a1, a2, a3: g * a2 }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Filter {
    ic1: f64,
    ic2: f64,
}

impl Filter {
    pub(super) fn next(&mut self, input: f32, coeffs: FilterCoeffs) -> f32 {
        let v3 = f64::from(input) - self.ic2;
        let v1 = coeffs.a1 * self.ic1 + coeffs.a2 * v3;
        let v2 = self.ic2 + coeffs.a2 * self.ic1 + coeffs.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2 as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    #[test]
    fn passes_a_steady_level_and_removes_the_highest_frequency() {
        let coeffs = FilterCoeffs::low_pass(1_000.0, 0.0, RATE);
        let (mut steady, mut alternating) = (Filter::default(), Filter::default());
        let (mut passed, mut removed) = (0.0, 0.0);

        for frame in 0..4_800 {
            passed = steady.next(1.0, coeffs);
            let sign = if frame % 2 == 0 { 1.0 } else { -1.0 };
            removed = alternating.next(sign, coeffs);
        }

        assert!((passed - 1.0).abs() < 1e-4, "{passed}");
        assert!(removed.abs() < 1e-3, "{removed}");
    }

    #[test]
    fn stays_bounded_at_full_resonance_with_a_jumping_cutoff() {
        let mut filter = Filter::default();

        for frame in 0..48_000 {
            let cutoff = if (frame / 32) % 2 == 0 {
                20.0
            } else {
                21_600.0
            };
            let coeffs = FilterCoeffs::low_pass(cutoff, 1.0, RATE);
            let sign = if (frame / 50) % 2 == 0 { 1.0 } else { -1.0 };

            let output = filter.next(sign, coeffs);

            assert!(output.abs() < 100.0, "{output} at frame {frame}");
        }
    }
}
