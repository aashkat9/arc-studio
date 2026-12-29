//! How a level meter moves. A bar jumps up to a new peak and falls back at a steady rate, so a
//! short peak stays readable. A hold line marks the recent maximum for a moment, then falls
//! with the bar. Pure, so it is tested without a window.

use daw_math::gain_to_db;

/// The bottom of every meter, in dB below full scale.
pub const METER_FLOOR_DB: f32 = -60.0;
const FALL_DB_PER_SECOND: f32 = 20.0;
const HOLD_SECONDS: f32 = 1.0;
/// A meter this close to the floor counts as resting.
const REST_MARGIN_DB: f32 = 0.05;

/// Where `db` sits between the floor (0) and full scale (1).
pub fn meter_fraction(db: f32) -> f32 {
    ((db - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
}

/// One channel: the falling bar and the hold line above it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelMeter {
    pub level_db: f32,
    pub hold_db: f32,
    seconds_held: f32,
}

impl Default for ChannelMeter {
    fn default() -> Self {
        Self {
            level_db: METER_FLOOR_DB,
            hold_db: METER_FLOOR_DB,
            seconds_held: 0.0,
        }
    }
}

impl ChannelMeter {
    /// Moves on by `seconds`, having heard `peak_gain` (linear) since the last update.
    pub fn update(&mut self, peak_gain: f32, seconds: f32) {
        let fall = FALL_DB_PER_SECOND * seconds;
        let peak_db = gain_to_db(peak_gain).max(METER_FLOOR_DB);
        self.level_db = peak_db.max(self.level_db - fall).max(METER_FLOOR_DB);

        if peak_db >= self.hold_db {
            self.hold_db = peak_db;
            self.seconds_held = 0.0;
            return;
        }
        self.seconds_held += seconds;
        if self.seconds_held > HOLD_SECONDS {
            // The hold line never drops below the bar it marks.
            self.hold_db = (self.hold_db - fall).max(self.level_db);
        }
    }

    pub fn is_resting(&self) -> bool {
        self.level_db <= METER_FLOOR_DB + REST_MARGIN_DB
            && self.hold_db <= METER_FLOOR_DB + REST_MARGIN_DB
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StereoMeter {
    pub left: ChannelMeter,
    pub right: ChannelMeter,
    /// Over both channels. The engine already smooths it, so it only needs the same fall
    /// as the peaks to settle after playback stops.
    pub rms_db: f32,
}

impl Default for StereoMeter {
    fn default() -> Self {
        Self {
            left: ChannelMeter::default(),
            right: ChannelMeter::default(),
            rms_db: METER_FLOOR_DB,
        }
    }
}

impl StereoMeter {
    pub fn update(&mut self, left_peak: f32, right_peak: f32, rms: f32, seconds: f32) {
        self.left.update(left_peak, seconds);
        self.right.update(right_peak, seconds);
        let fall = FALL_DB_PER_SECOND * seconds;
        self.rms_db = gain_to_db(rms)
            .max(METER_FLOOR_DB)
            .max(self.rms_db - fall)
            .max(METER_FLOOR_DB);
    }

    pub fn is_resting(&self) -> bool {
        self.left.is_resting()
            && self.right.is_resting()
            && self.rms_db <= METER_FLOOR_DB + REST_MARGIN_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;

    fn run(meter: &mut ChannelMeter, seconds: f32) {
        let frames = (seconds / FRAME).round() as usize;
        for _ in 0..frames {
            meter.update(0.0, FRAME);
        }
    }

    #[test]
    fn a_new_peak_lifts_the_bar_and_the_hold_at_once() {
        let mut meter = ChannelMeter::default();
        meter.update(0.5, FRAME);
        let expected = gain_to_db(0.5);
        assert!((meter.level_db - expected).abs() < 1e-4);
        assert!((meter.hold_db - expected).abs() < 1e-4);
    }

    #[test]
    fn the_bar_falls_at_the_set_rate() {
        let mut meter = ChannelMeter::default();
        meter.update(1.0, FRAME);
        run(&mut meter, 1.0);
        assert!((meter.level_db - (0.0 - FALL_DB_PER_SECOND)).abs() < 0.5);
    }

    #[test]
    fn the_hold_line_waits_then_falls() {
        let mut meter = ChannelMeter::default();
        meter.update(1.0, FRAME);

        run(&mut meter, HOLD_SECONDS * 0.9);
        assert_eq!(meter.hold_db, 0.0);

        run(&mut meter, 0.6);
        assert!(meter.hold_db < 0.0);
    }

    #[test]
    fn the_hold_line_never_drops_below_the_bar() {
        let mut meter = ChannelMeter::default();
        meter.update(1.0, FRAME);
        for _ in 0..600 {
            meter.update(0.5, FRAME);
            assert!(meter.hold_db >= meter.level_db);
        }
    }

    #[test]
    fn a_higher_peak_restarts_the_hold() {
        let mut meter = ChannelMeter::default();
        meter.update(0.25, FRAME);
        run(&mut meter, HOLD_SECONDS * 0.9);
        meter.update(0.5, FRAME);
        run(&mut meter, HOLD_SECONDS * 0.9);
        assert!((meter.hold_db - gain_to_db(0.5)).abs() < 1e-4);
    }

    #[test]
    fn silence_settles_on_the_floor_and_rests() {
        let mut meter = StereoMeter::default();
        meter.update(1.0, 0.7, 0.5, FRAME);
        assert!(!meter.is_resting());

        for _ in 0..600 {
            meter.update(0.0, 0.0, 0.0, FRAME);
        }
        assert_eq!(meter.left.level_db, METER_FLOOR_DB);
        assert_eq!(meter.right.hold_db, METER_FLOOR_DB);
        assert_eq!(meter.rms_db, METER_FLOOR_DB);
        assert!(meter.is_resting());
    }

    #[test]
    fn the_rms_level_rises_at_once_and_falls_at_the_set_rate() {
        let mut meter = StereoMeter::default();
        meter.update(1.0, 1.0, 0.5, FRAME);
        assert!((meter.rms_db - gain_to_db(0.5)).abs() < 1e-4);

        for _ in 0..60 {
            meter.update(0.0, 0.0, 0.0, FRAME);
        }
        assert!((meter.rms_db - (gain_to_db(0.5) - FALL_DB_PER_SECOND)).abs() < 0.5);
    }

    #[test]
    fn a_meter_still_showing_rms_is_not_resting() {
        let mut meter = StereoMeter::default();
        meter.update(0.0, 0.0, 0.5, FRAME);
        meter.left = ChannelMeter::default();
        meter.right = ChannelMeter::default();
        assert!(!meter.is_resting());
    }

    #[test]
    fn the_fraction_maps_the_floor_to_zero_and_full_scale_to_one() {
        assert_eq!(meter_fraction(METER_FLOOR_DB), 0.0);
        assert_eq!(meter_fraction(0.0), 1.0);
        assert_eq!(meter_fraction(-100.0), 0.0);
        assert_eq!(meter_fraction(6.0), 1.0);
        assert!((meter_fraction(-30.0) - 0.5).abs() < 1e-6);
    }
}
