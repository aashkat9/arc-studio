//! An attack, decay, sustain, release envelope with exponential segments. Each segment aims a
//! little past its end level, so it arrives there after a finite time instead of only
//! approaching it.

use daw_model::EnvelopeParams;

/// How far past the end level the attack aims. A large value makes it nearly straight.
const ATTACK_OVERSHOOT: f64 = 0.3;
/// How far past the end level decay and release aim: -80 dB.
const FALL_OVERSHOOT: f64 = 0.000_1;
/// Time to reach silence when the sound is cut off.
const CUT_SECONDS: f64 = 0.005;
/// How fast a held note follows a change of the sustain level.
const SUSTAIN_GLIDE_SECONDS: f64 = 0.005;

/// One segment, as `level = base + level * factor` per frame.
#[derive(Debug, Clone, Copy)]
struct Segment {
    base: f64,
    factor: f64,
}

impl Segment {
    /// A segment that covers a distance of 1 in `frames` frames toward `end`.
    fn new(end: f64, overshoot: f64, frames: f64) -> Self {
        let factor = (-((1.0 + overshoot) / overshoot).ln() / frames).exp();
        Self {
            base: (end + overshoot.copysign(end - 0.5)) * (1.0 - factor),
            factor,
        }
    }

    fn step(self, level: f64) -> f64 {
        self.base + level * self.factor
    }
}

/// Whole frames in `seconds`, at least 1.
pub(super) fn frames_in(seconds: f64, sample_rate: f64) -> f64 {
    (seconds * sample_rate).round().max(1.0)
}

/// What every voice shares: the segments of one envelope at one sample rate.
#[derive(Debug, Clone, Copy)]
pub(super) struct EnvelopeSettings {
    attack: Segment,
    decay: Segment,
    release: Segment,
    cut: Segment,
    sustain: f64,
    sustain_glide: f64,
}

impl EnvelopeSettings {
    pub(super) fn new(params: &EnvelopeParams, sample_rate: f64) -> Self {
        let sustain = f64::from(params.sustain);
        let frames = |seconds: f32| frames_in(f64::from(seconds), sample_rate);
        // Decay aims below the sustain level, and its time is that of a fall to silence.
        let decay_factor = Segment::new(0.0, FALL_OVERSHOOT, frames(params.decay_s)).factor;
        Self {
            attack: Segment::new(1.0, ATTACK_OVERSHOOT, frames(params.attack_s)),
            decay: Segment {
                base: (sustain - FALL_OVERSHOOT) * (1.0 - decay_factor),
                factor: decay_factor,
            },
            release: Segment::new(0.0, FALL_OVERSHOOT, frames(params.release_s)),
            cut: Segment::new(0.0, FALL_OVERSHOOT, frames_in(CUT_SECONDS, sample_rate)),
            sustain,
            sustain_glide: 1.0 / frames_in(SUSTAIN_GLIDE_SECONDS, sample_rate),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
    /// A fast release, for "all sound off".
    Cut,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Envelope {
    stage: Stage,
    level: f64,
}

impl Envelope {
    /// Starts the attack from the current level, so a retriggered voice does not click.
    pub(super) fn start(&mut self) {
        self.stage = Stage::Attack;
    }

    pub(super) fn release(&mut self) {
        if !matches!(self.stage, Stage::Idle | Stage::Cut) {
            self.stage = Stage::Release;
        }
    }

    pub(super) fn cut(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Cut;
        }
    }

    pub(super) fn stage(&self) -> Stage {
        self.stage
    }

    pub(super) fn level(&self) -> f32 {
        self.level as f32
    }

    /// Moves one frame and returns the new level.
    pub(super) fn next(&mut self, settings: &EnvelopeSettings) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                self.level = settings.attack.step(self.level);
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = settings.decay.step(self.level);
                if self.level <= settings.sustain {
                    self.level = settings.sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => {
                self.level += (settings.sustain - self.level) * settings.sustain_glide;
            }
            Stage::Release => self.fall(settings.release),
            Stage::Cut => self.fall(settings.cut),
        }
        self.level as f32
    }

    fn fall(&mut self, segment: Segment) {
        self.level = segment.step(self.level);
        if self.level <= 0.0 {
            self.level = 0.0;
            self.stage = Stage::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 1_000.0;

    fn settings(sustain: f32) -> EnvelopeSettings {
        let params = EnvelopeParams {
            attack_s: 0.1,
            decay_s: 0.2,
            sustain,
            release_s: 0.3,
        };
        EnvelopeSettings::new(&params, RATE)
    }

    /// Steps until the stage is left, and returns how many frames that took.
    fn frames_in_stage(envelope: &mut Envelope, settings: &EnvelopeSettings) -> usize {
        let stage = envelope.stage();
        let mut frames = 0;
        while envelope.stage() == stage {
            envelope.next(settings);
            frames += 1;
        }
        frames
    }

    #[test]
    fn attack_and_release_take_their_set_times() {
        let settings = settings(1.0);
        let mut envelope = Envelope::default();
        envelope.start();

        assert!((100..=101).contains(&frames_in_stage(&mut envelope, &settings)));
        assert_eq!(envelope.level(), 1.0);
        envelope.next(&settings);
        envelope.release();
        assert!((300..=301).contains(&frames_in_stage(&mut envelope, &settings)));
        assert_eq!((envelope.stage(), envelope.level()), (Stage::Idle, 0.0));
    }

    #[test]
    fn decay_stops_at_the_sustain_level() {
        let settings = settings(0.5);
        let mut envelope = Envelope::default();
        envelope.start();
        frames_in_stage(&mut envelope, &settings);

        frames_in_stage(&mut envelope, &settings);

        assert_eq!(envelope.stage(), Stage::Sustain);
        assert_eq!(envelope.level(), 0.5);
    }
}
