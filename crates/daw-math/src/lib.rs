//! Pure, stateless audio math shared by `daw-dsp` and `daw-gui`: decibel conversion, the pan
//! law, and biquad filter coefficients with their frequency response.

#![warn(missing_docs)]

use std::f64::consts::{FRAC_PI_2, PI, SQRT_2};

/// At or below this level a signal counts as silence. It is also the fader floor.
pub const SILENCE_DB: f32 = -100.0;

/// Converts decibels to a linear amplitude factor. [`SILENCE_DB`] and below give exactly 0.
///
/// # Examples
///
/// ```
/// use daw_math::{db_to_gain, gain_to_db};
///
/// assert_eq!(db_to_gain(0.0), 1.0);
/// assert!((gain_to_db(db_to_gain(-6.0)) + 6.0).abs() < 1e-4);
/// ```
#[must_use]
pub fn db_to_gain(db: f32) -> f32 {
    if db <= SILENCE_DB {
        return 0.0;
    }
    10.0_f32.powf(db / 20.0)
}

/// Converts a linear amplitude factor to decibels. Zero and negative factors give
/// [`SILENCE_DB`].
#[must_use]
pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 0.0 {
        return SILENCE_DB;
    }
    (20.0 * gain.log10()).max(SILENCE_DB)
}

/// Left and right factors for a pan position from -1.0 (hard left) to 1.0 (hard right).
///
/// Constant-power law: the two factors always satisfy `left² + right² = 1`, so the centre is
/// -3 dB on each side. Values outside the range are limited to it.
#[must_use]
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let (left, right) = constant_power(pan);
    (left as f32, right as f32)
}

/// [`pan_gains`] raised by 3 dB: exactly 1.0 on both sides at the centre, and +3 dB on the near
/// side when panned fully.
#[must_use]
pub fn chain_pan_gains(pan: f32) -> (f32, f32) {
    // Raised before rounding to f32, so that the centre changes no sample.
    let (left, right) = constant_power(pan);
    ((left * SQRT_2) as f32, (right * SQRT_2) as f32)
}

fn constant_power(pan: f32) -> (f64, f64) {
    let angle = f64::midpoint(f64::from(pan.clamp(-1.0, 1.0)), 1.0) * FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// The filter shapes of the parametric EQ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    /// Boosts or cuts around the centre frequency.
    Bell,
    /// Boosts or cuts below the corner frequency.
    LowShelf,
    /// Boosts or cuts above the corner frequency.
    HighShelf,
    /// Removes what is above the corner frequency.
    LowPass,
    /// Removes what is below the corner frequency.
    HighPass,
}

/// Normalized biquad coefficients (`a0` is 1), for
/// `y[n] = b0 x[n] + b1 x[n-1] + b2 x[n-2] - a1 y[n-1] - a2 y[n-2]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    /// Gain on the current input.
    pub b0: f64,
    /// Gain on the input one sample back.
    pub b1: f64,
    /// Gain on the input two samples back.
    pub b2: f64,
    /// Feedback from the output one sample back.
    pub a1: f64,
    /// Feedback from the output two samples back.
    pub a2: f64,
}

impl BiquadCoeffs {
    /// Passes the signal through unchanged.
    pub const IDENTITY: BiquadCoeffs = BiquadCoeffs {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };
}

/// Highest centre frequency used, as a fraction of the sample rate. Keeps the filter stable
/// when a project runs at a low sample rate.
const MAX_FREQ_FRACTION: f64 = 0.49;

/// Smallest Q used. The EQ's own range starts at 0.1.
const MIN_Q: f64 = 0.01;

/// Biquad coefficients from the RBJ audio EQ cookbook. `gain_db` only affects the bell and
/// the shelves.
#[must_use]
pub fn biquad_coeffs(
    kind: FilterKind,
    freq_hz: f32,
    gain_db: f32,
    q: f32,
    sample_rate: f64,
) -> BiquadCoeffs {
    let freq = f64::from(freq_hz).clamp(1.0, sample_rate * MAX_FREQ_FRACTION);
    let q = f64::from(q).max(MIN_Q);
    let amplitude = 10.0_f64.powf(f64::from(gain_db) / 40.0);
    let omega = 2.0 * PI * freq / sample_rate;
    let (sin, cos) = omega.sin_cos();
    let alpha = sin / (2.0 * q);

    let (b0, b1, b2, a0, a1, a2) = match kind {
        FilterKind::Bell => (
            1.0 + alpha * amplitude,
            -2.0 * cos,
            1.0 - alpha * amplitude,
            1.0 + alpha / amplitude,
            -2.0 * cos,
            1.0 - alpha / amplitude,
        ),
        FilterKind::LowShelf => {
            let root = 2.0 * amplitude.sqrt() * alpha;
            (
                amplitude * ((amplitude + 1.0) - (amplitude - 1.0) * cos + root),
                2.0 * amplitude * ((amplitude - 1.0) - (amplitude + 1.0) * cos),
                amplitude * ((amplitude + 1.0) - (amplitude - 1.0) * cos - root),
                (amplitude + 1.0) + (amplitude - 1.0) * cos + root,
                -2.0 * ((amplitude - 1.0) + (amplitude + 1.0) * cos),
                (amplitude + 1.0) + (amplitude - 1.0) * cos - root,
            )
        }
        FilterKind::HighShelf => {
            let root = 2.0 * amplitude.sqrt() * alpha;
            (
                amplitude * ((amplitude + 1.0) + (amplitude - 1.0) * cos + root),
                -2.0 * amplitude * ((amplitude - 1.0) + (amplitude + 1.0) * cos),
                amplitude * ((amplitude + 1.0) + (amplitude - 1.0) * cos - root),
                (amplitude + 1.0) - (amplitude - 1.0) * cos + root,
                2.0 * ((amplitude - 1.0) - (amplitude + 1.0) * cos),
                (amplitude + 1.0) - (amplitude - 1.0) * cos - root,
            )
        }
        FilterKind::LowPass => (
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        FilterKind::HighPass => (
            f64::midpoint(1.0, cos),
            -(1.0 + cos),
            f64::midpoint(1.0, cos),
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
    };

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

/// The filter's gain in decibels at `freq_hz`. `daw-gui` draws the EQ curve with this.
#[must_use]
pub fn magnitude_db(coeffs: &BiquadCoeffs, freq_hz: f32, sample_rate: f64) -> f32 {
    let omega = 2.0 * PI * f64::from(freq_hz) / sample_rate;
    let (sin1, cos1) = omega.sin_cos();
    let (sin2, cos2) = (2.0 * omega).sin_cos();

    // H(z) at z = e^{jω}, numerator and denominator as complex numbers (real, imaginary).
    let numerator_re = coeffs.b0 + coeffs.b1 * cos1 + coeffs.b2 * cos2;
    let numerator_im = -(coeffs.b1 * sin1 + coeffs.b2 * sin2);
    let denominator_re = 1.0 + coeffs.a1 * cos1 + coeffs.a2 * cos2;
    let denominator_im = -(coeffs.a1 * sin1 + coeffs.a2 * sin2);

    let numerator_power = numerator_re * numerator_re + numerator_im * numerator_im;
    let denominator_power = denominator_re * denominator_re + denominator_im * denominator_im;
    (10.0 * (numerator_power / denominator_power).log10()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn close(actual: f32, expected: f32, tolerance: f32) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "expected {expected} ± {tolerance}, got {actual}"
        );
    }

    #[test]
    fn a_chain_pan_leaves_the_centre_alone_and_raises_the_near_side() {
        assert_eq!(chain_pan_gains(0.0), (1.0, 1.0));
        let (left, right) = chain_pan_gains(-1.0);
        assert!((gain_to_db(left) - 3.01).abs() < 0.01, "{left}");
        assert!(right.abs() < 1e-6, "{right}");
    }

    #[test]
    fn db_and_gain_round_trip() {
        for db in [-60.0, -12.0, -6.0, 0.0, 6.0, 24.0] {
            close(gain_to_db(db_to_gain(db)), db, 1e-4);
        }
    }

    #[test]
    fn silence_floor_is_exactly_zero_gain() {
        assert_eq!(db_to_gain(SILENCE_DB), 0.0);
        assert_eq!(db_to_gain(-200.0), 0.0);
        assert_eq!(gain_to_db(0.0), SILENCE_DB);
    }

    #[test]
    fn centre_pan_is_minus_three_db_on_each_side() {
        let (left, right) = pan_gains(0.0);

        close(gain_to_db(left), -3.01, 0.01);
        close(gain_to_db(right), -3.01, 0.01);
    }

    #[test]
    fn pan_law_keeps_constant_power_and_reaches_the_sides() {
        for pan in [-1.0, -0.5, 0.0, 0.25, 1.0] {
            let (left, right) = pan_gains(pan);
            close(left * left + right * right, 1.0, 1e-6);
        }
        let (left, right) = pan_gains(-1.0);
        close(left, 1.0, 1e-6);
        close(right, 0.0, 1e-6);
        assert_eq!(pan_gains(5.0), pan_gains(1.0));
    }

    #[test]
    fn bell_gain_at_its_centre_equals_the_set_gain() {
        for gain_db in [-12.0, -3.0, 6.0, 18.0] {
            let coeffs = biquad_coeffs(FilterKind::Bell, 1_000.0, gain_db, 1.0, RATE);

            close(magnitude_db(&coeffs, 1_000.0, RATE), gain_db, 0.01);
        }
    }

    #[test]
    fn low_pass_is_three_db_down_at_its_cutoff() {
        let coeffs = biquad_coeffs(
            FilterKind::LowPass,
            1_000.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            RATE,
        );

        close(magnitude_db(&coeffs, 1_000.0, RATE), -3.01, 0.02);
        assert!(magnitude_db(&coeffs, 10_000.0, RATE) < -30.0);
        close(magnitude_db(&coeffs, 20.0, RATE), 0.0, 0.01);
    }

    #[test]
    fn high_pass_cuts_the_low_end() {
        let coeffs = biquad_coeffs(
            FilterKind::HighPass,
            1_000.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            RATE,
        );

        assert!(magnitude_db(&coeffs, 100.0, RATE) < -30.0);
        close(magnitude_db(&coeffs, 15_000.0, RATE), 0.0, 0.1);
    }

    #[test]
    fn shelves_boost_their_own_side_only() {
        let low = biquad_coeffs(FilterKind::LowShelf, 200.0, 9.0, 0.707, RATE);
        let high = biquad_coeffs(FilterKind::HighShelf, 5_000.0, 9.0, 0.707, RATE);

        close(magnitude_db(&low, 20.0, RATE), 9.0, 0.3);
        close(magnitude_db(&low, 10_000.0, RATE), 0.0, 0.3);
        close(magnitude_db(&high, 20_000.0, RATE), 9.0, 0.5);
        close(magnitude_db(&high, 100.0, RATE), 0.0, 0.1);
    }

    #[test]
    fn a_shelf_or_bell_at_zero_db_is_flat() {
        for kind in [
            FilterKind::Bell,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
        ] {
            let coeffs = biquad_coeffs(kind, 800.0, 0.0, 1.2, RATE);

            for freq in [30.0, 800.0, 12_000.0] {
                close(magnitude_db(&coeffs, freq, RATE), 0.0, 1e-4);
            }
        }
    }

    #[test]
    fn extreme_settings_stay_finite() {
        for kind in [
            FilterKind::Bell,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
            FilterKind::LowPass,
            FilterKind::HighPass,
        ] {
            let coeffs = biquad_coeffs(kind, 100_000.0, 24.0, 0.0, 44_100.0);

            assert!(coeffs.b0.is_finite() && coeffs.a1.is_finite() && coeffs.a2.is_finite());
        }
    }
}
