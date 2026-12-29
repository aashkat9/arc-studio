//! A value that moves in a straight line to its target, so parameter changes do not click.

use daw_model::ParamId;

/// Length of every parameter ramp, in milliseconds.
pub(crate) const RAMP_MS: f64 = 20.0;

/// Frames in a ramp at `sample_rate`. At least 1, so a ramp always ends.
#[must_use]
pub fn ramp_frames(sample_rate: f64) -> u32 {
    (sample_rate * RAMP_MS / 1000.0).round().max(1.0) as u32
}

/// A parameter value from an event, clamped to its range. `None` when the value is not finite
/// or the parameter does not exist.
pub(crate) fn checked_value(param: ParamId, value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    Some(param.spec()?.clamp(value))
}

#[derive(Debug, Clone, Copy, PartialEq)]
/// A value that moves to its target in a straight line, so changes do not click.
pub struct Ramp {
    current: f32,
    target: f32,
    step: f32,
    frames_left: u32,
}

impl Ramp {
    /// A ramp resting at `value`.
    #[must_use]
    pub fn new(value: f32) -> Self {
        Self {
            current: value,
            target: value,
            step: 0.0,
            frames_left: 0,
        }
    }

    /// Moves toward `target` over `frames` frames from wherever the ramp is now. Zero frames
    /// jumps there at once.
    pub fn set_target(&mut self, target: f32, frames: u32) {
        self.target = target;
        if frames == 0 {
            self.snap();
            return;
        }
        self.step = (target - self.current) / frames as f32;
        self.frames_left = frames;
    }

    /// Jumps to the target.
    pub fn snap(&mut self) {
        self.current = self.target;
        self.step = 0.0;
        self.frames_left = 0;
    }

    /// The value now.
    #[must_use]
    pub fn value(&self) -> f32 {
        self.current
    }

    /// Where the value is heading.
    #[must_use]
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Whether the value has not arrived yet.
    #[must_use]
    pub fn is_ramping(&self) -> bool {
        self.frames_left > 0
    }

    /// Moves one frame and returns the new value.
    pub fn next_frame(&mut self) -> f32 {
        self.advance(1);
        self.current
    }

    /// Moves `frames` frames at once.
    pub fn advance(&mut self, frames: u32) {
        if self.frames_left == 0 {
            return;
        }
        if frames >= self.frames_left {
            self.snap();
            return;
        }
        self.current += self.step * frames as f32;
        self.frames_left -= frames;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_the_target_exactly_after_the_set_frames() {
        let mut ramp = Ramp::new(1.0);
        ramp.set_target(0.5, 100);

        for _ in 0..100 {
            ramp.next_frame();
        }

        assert_eq!(ramp.value(), 0.5);
        assert!(!ramp.is_ramping());
    }

    #[test]
    fn moves_in_equal_steps() {
        let mut ramp = Ramp::new(0.0);
        ramp.set_target(1.0, 4);

        let values: Vec<f32> = (0..4).map(|_| ramp.next_frame()).collect();

        assert_eq!(values, [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn retargeting_mid_ramp_starts_from_the_current_value() {
        let mut ramp = Ramp::new(0.0);
        ramp.set_target(1.0, 10);
        ramp.advance(5);

        ramp.set_target(0.0, 5);

        assert_eq!(ramp.value(), 0.5);
        ramp.advance(5);
        assert_eq!(ramp.value(), 0.0);
    }

    #[test]
    fn advancing_past_the_end_stops_at_the_target() {
        let mut ramp = Ramp::new(0.0);
        ramp.set_target(2.0, 10);

        ramp.advance(1_000);

        assert_eq!(ramp.value(), 2.0);
    }

    #[test]
    fn zero_frames_jumps_at_once() {
        let mut ramp = Ramp::new(0.0);

        ramp.set_target(3.0, 0);

        assert_eq!(ramp.value(), 3.0);
        assert!(!ramp.is_ramping());
    }

    #[test]
    fn checked_value_clamps_and_refuses_bad_input() {
        let pan: ParamId = "gain.pan".parse().unwrap();
        let missing_band: ParamId = "eq.9.q".parse().unwrap();

        assert_eq!(checked_value(pan, 5.0), Some(1.0));
        assert_eq!(checked_value(pan, f64::NAN), None);
        assert_eq!(checked_value(missing_band, 1.0), None);
    }
}
