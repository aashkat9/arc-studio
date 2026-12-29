//! Pure maths for the EQ canvas: the log frequency axis, the dB axis, the summed response of
//! the enabled bands and the spectrum bars. Nothing here touches iced or the session.

use daw_math::{biquad_coeffs, magnitude_db};
use daw_model::{EQ_BAND_COUNT, EqBand, EqBandKind, EqParam, ParamId, Spectrum};

/// Frequencies that get a vertical grid line, in Hz.
pub const GRID_FREQS_HZ: [f32; 8] = [
    50.0, 100.0, 200.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
];

/// The level shown as an empty bar.
const SPECTRUM_FLOOR_DB: f32 = -90.0;

/// Maps the EQ canvas to frequency and gain. The ranges come from the parameter specs, so the
/// canvas reaches every value the engine accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqAxes {
    pub width: f32,
    pub height: f32,
    freq_hz: (f32, f32),
    gain_db: (f32, f32),
}

impl EqAxes {
    pub fn new(width: f32, height: f32) -> Self {
        let band = ParamId::Eq {
            band: 0,
            param: EqParam::FreqHz,
        };
        let gain = ParamId::Eq {
            band: 0,
            param: EqParam::GainDb,
        };
        let freq_spec = band.spec().expect("band 0 always exists");
        let gain_spec = gain.spec().expect("band 0 always exists");
        Self {
            width,
            height,
            freq_hz: (freq_spec.min as f32, freq_spec.max as f32),
            gain_db: (gain_spec.min as f32, gain_spec.max as f32),
        }
    }

    pub fn freq_to_x(&self, freq_hz: f32) -> f32 {
        let (min, max) = self.freq_hz;
        let position = (freq_hz.clamp(min, max) / min).ln() / (max / min).ln();
        position * self.width
    }

    /// The frequency under column `x`, limited to the axis.
    pub fn x_to_freq(&self, x: f32) -> f32 {
        let (min, max) = self.freq_hz;
        let position = (x / self.width).clamp(0.0, 1.0);
        min * (max / min).powf(position)
    }

    /// The top of the canvas is the highest gain.
    pub fn db_to_y(&self, gain_db: f32) -> f32 {
        let (min, max) = self.gain_db;
        (max - gain_db.clamp(min, max)) / (max - min) * self.height
    }

    pub fn y_to_db(&self, y: f32) -> f32 {
        let (min, max) = self.gain_db;
        let position = (y / self.height).clamp(0.0, 1.0);
        max - position * (max - min)
    }
}

/// Pass filters have no gain: their node sits on the 0 dB line and only moves sideways.
pub fn has_gain(kind: EqBandKind) -> bool {
    match kind {
        EqBandKind::Bell | EqBandKind::LowShelf | EqBandKind::HighShelf => true,
        EqBandKind::LowPass | EqBandKind::HighPass => false,
    }
}

/// The summed response of the enabled bands at `freq_hz`, in dB.
pub fn response_db(bands: &[EqBand; EQ_BAND_COUNT], freq_hz: f32, sample_rate: u32) -> f32 {
    bands
        .iter()
        .filter(|band| band.enabled)
        .map(|band| {
            let coeffs = biquad_coeffs(
                band.kind.filter_kind(),
                band.freq_hz,
                band.gain_db,
                band.q,
                f64::from(sample_rate),
            );
            magnitude_db(&coeffs, freq_hz, f64::from(sample_rate))
        })
        .sum()
}

/// The response curve as points across the canvas, one every `step_px`.
pub fn response_curve(
    bands: &[EqBand; EQ_BAND_COUNT],
    axes: &EqAxes,
    sample_rate: u32,
    step_px: f32,
) -> Vec<(f32, f32)> {
    let columns = (axes.width / step_px).ceil() as usize;
    (0..=columns)
        .map(|column| {
            let x = (column as f32 * step_px).min(axes.width);
            let db = response_db(bands, axes.x_to_freq(x), sample_rate);
            (x, axes.db_to_y(db))
        })
        .collect()
}

/// The height of a spectrum bar for `level_db`, from nothing at the floor to the full canvas
/// at 0 dB.
pub fn bar_height(level_db: f32, height: f32) -> f32 {
    let position = (level_db - SPECTRUM_FLOOR_DB) / -SPECTRUM_FLOOR_DB;
    position.clamp(0.0, 1.0) * height
}

/// The loudest bin under each `step_px` wide column, in dB. A column narrower than a bin takes
/// the bin at its centre.
pub fn spectrum_columns(spectrum: &Spectrum, axes: &EqAxes, step_px: f32) -> Vec<f32> {
    let columns = (axes.width / step_px).floor() as usize;
    let last_bin = spectrum.bins_db.len().saturating_sub(1);
    (0..columns)
        .map(|column| {
            let left = axes.x_to_freq(column as f32 * step_px);
            let right = axes.x_to_freq((column + 1) as f32 * step_px);
            let first = (left / spectrum.bin_width_hz).ceil() as usize;
            let end = (right / spectrum.bin_width_hz).floor() as usize;
            let bins = if first <= end {
                first.min(last_bin)..=end.min(last_bin)
            } else {
                let centre = (f32::midpoint(left, right) / spectrum.bin_width_hz).round() as usize;
                centre.min(last_bin)..=centre.min(last_bin)
            };
            spectrum
                .bins_db
                .get(bins)
                .into_iter()
                .flatten()
                .copied()
                .fold(SPECTRUM_FLOOR_DB, f32::max)
        })
        .collect()
}

/// The label under a grid line: "100", "1k", "10k".
pub fn grid_label(freq_hz: f32) -> Option<&'static str> {
    match freq_hz as u32 {
        100 => Some("100"),
        1_000 => Some("1k"),
        10_000 => Some("10k"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daw_model::ParametricEqParams;

    const RATE: u32 = 48_000;

    fn axes() -> EqAxes {
        EqAxes::new(596.0, 156.0)
    }

    fn bands_with_a_bell(freq_hz: f32, gain_db: f32) -> [EqBand; EQ_BAND_COUNT] {
        let mut bands = ParametricEqParams::default().bands;
        bands[4].enabled = true;
        bands[4].kind = EqBandKind::Bell;
        bands[4].freq_hz = freq_hz;
        bands[4].gain_db = gain_db;
        bands
    }

    #[test]
    fn the_frequency_axis_is_logarithmic_from_end_to_end() {
        let axes = axes();
        assert_eq!(axes.freq_to_x(20.0), 0.0);
        assert!((axes.freq_to_x(20_000.0) - 596.0).abs() < 1e-3);
        // 632 Hz is the geometric middle of 20 Hz and 20 kHz.
        assert!((axes.freq_to_x(632.455) - 298.0).abs() < 0.1);
        for freq in [20.0, 100.0, 1_000.0, 12_345.0, 20_000.0] {
            let round_trip = axes.x_to_freq(axes.freq_to_x(freq));
            assert!((round_trip / freq - 1.0).abs() < 1e-4, "{freq}");
        }
    }

    #[test]
    fn positions_outside_the_canvas_stay_on_the_axis() {
        let axes = axes();
        assert_eq!(axes.x_to_freq(-50.0), 20.0);
        assert!((axes.x_to_freq(10_000.0) - 20_000.0).abs() < 1e-1);
        assert_eq!(axes.y_to_db(-40.0), 24.0);
        assert_eq!(axes.y_to_db(10_000.0), -24.0);
    }

    #[test]
    fn the_gain_axis_runs_from_the_highest_gain_at_the_top() {
        let axes = axes();
        assert_eq!(axes.db_to_y(24.0), 0.0);
        assert_eq!(axes.db_to_y(-24.0), 156.0);
        assert_eq!(axes.db_to_y(0.0), 78.0);
        for gain in [-24.0, -6.5, 0.0, 4.0, 24.0] {
            assert!((axes.y_to_db(axes.db_to_y(gain)) - gain).abs() < 1e-4);
        }
    }

    #[test]
    fn a_bell_peaks_at_its_centre_and_leaves_the_far_ends_alone() {
        let bands = bands_with_a_bell(1_000.0, 6.0);
        assert!((response_db(&bands, 1_000.0, RATE) - 6.0).abs() < 0.1);
        assert!(response_db(&bands, 20.0, RATE).abs() < 0.1);
        assert!(response_db(&bands, 20_000.0, RATE).abs() < 0.5);
    }

    #[test]
    fn a_disabled_band_adds_nothing() {
        let mut bands = bands_with_a_bell(1_000.0, 12.0);
        bands[4].enabled = false;
        assert_eq!(response_db(&bands, 1_000.0, RATE), 0.0);
    }

    #[test]
    fn two_enabled_bands_add_their_responses() {
        let mut bands = bands_with_a_bell(1_000.0, 6.0);
        bands[5].enabled = true;
        bands[5].kind = EqBandKind::Bell;
        bands[5].freq_hz = 1_000.0;
        bands[5].gain_db = 3.0;
        assert!((response_db(&bands, 1_000.0, RATE) - 9.0).abs() < 0.1);
    }

    #[test]
    fn the_curve_covers_the_canvas_and_sits_on_the_zero_line_when_flat() {
        let axes = axes();
        let flat = ParametricEqParams::default().bands;
        let curve = response_curve(&flat, &axes, RATE, 2.0);
        assert_eq!(curve.first().unwrap().0, 0.0);
        assert_eq!(curve.last().unwrap().0, 596.0);
        assert!(curve.iter().all(|(_, y)| (*y - 78.0).abs() < 1e-3));
    }

    #[test]
    fn a_pass_filter_has_no_gain_to_move() {
        assert!(has_gain(EqBandKind::Bell));
        assert!(has_gain(EqBandKind::LowShelf));
        assert!(!has_gain(EqBandKind::LowPass));
        assert!(!has_gain(EqBandKind::HighPass));
    }

    #[test]
    fn bar_heights_run_from_the_floor_to_the_full_canvas() {
        assert_eq!(bar_height(-120.0, 156.0), 0.0);
        assert_eq!(bar_height(-90.0, 156.0), 0.0);
        assert!((bar_height(-45.0, 156.0) - 78.0).abs() < 1e-4);
        assert_eq!(bar_height(6.0, 156.0), 156.0);
    }

    #[test]
    fn a_spectrum_spike_shows_in_the_column_that_holds_its_frequency() {
        let axes = axes();
        // 1 Hz bins, so every column holds at least one.
        let mut bins_db = vec![-80.0; 24_001];
        bins_db[1_000] = -10.0;
        let spectrum = Spectrum {
            bins_db,
            bin_width_hz: 1.0,
        };
        let columns = spectrum_columns(&spectrum, &axes, 4.0);
        assert_eq!(columns.len(), 149);
        let spike_column = (axes.freq_to_x(1_000.0) / 4.0) as usize;
        assert_eq!(columns[spike_column], -10.0);
        assert_eq!(columns.iter().filter(|level| **level > -80.0).count(), 1);
    }

    #[test]
    fn a_column_narrower_than_a_bin_takes_the_bin_at_its_centre() {
        let axes = axes();
        // 1 kHz bins: the lowest columns hold no bin edge.
        let spectrum = Spectrum {
            bins_db: vec![-20.0; 25],
            bin_width_hz: 1_000.0,
        };
        let columns = spectrum_columns(&spectrum, &axes, 4.0);
        assert!(columns.iter().all(|level| *level == -20.0));
    }

    #[test]
    fn only_three_grid_lines_are_labelled() {
        let labelled: Vec<_> = GRID_FREQS_HZ
            .iter()
            .filter_map(|freq| grid_label(*freq))
            .collect();
        assert_eq!(labelled, ["100", "1k", "10k"]);
    }
}
