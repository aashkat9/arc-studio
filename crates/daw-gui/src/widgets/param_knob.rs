//! Maps a device parameter to the -1..1 range of a knob and back. The range comes from the
//! parameter's spec, so the GUI never hard-codes one.

use daw_model::{DrumParam, EqParam, ParamId, ParamSpec, SynthParam};

/// How a parameter's range is spread over the knob's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Linear,
    /// Equal turns for equal ratios: frequency, Q and envelope times.
    Log,
    /// Finer near the low end, for a range that starts at 0.
    Square,
}

pub fn scale_for(param: ParamId) -> Scale {
    match param {
        ParamId::Eq {
            param: EqParam::FreqHz | EqParam::Q,
            ..
        }
        | ParamId::Synth(
            SynthParam::CutoffHz
            | SynthParam::AmpAttack
            | SynthParam::AmpDecay
            | SynthParam::AmpRelease
            | SynthParam::FilterAttack
            | SynthParam::FilterDecay
            | SynthParam::FilterRelease,
        ) => Scale::Log,
        ParamId::Drum {
            param: DrumParam::DecaySeconds,
            ..
        } => Scale::Square,
        ParamId::Gain(_)
        | ParamId::Eq { .. }
        | ParamId::Synth(_)
        | ParamId::Drum { .. }
        | ParamId::Plugin(_) => Scale::Linear,
    }
}

/// Where `value` sits on the knob: -1 at the spec's minimum, 1 at its maximum.
pub fn to_knob(spec: &ParamSpec, value: f64, scale: Scale) -> f32 {
    let value = value.clamp(spec.min, spec.max);
    let position = match scale {
        Scale::Linear => (value - spec.min) / (spec.max - spec.min),
        Scale::Log => (value / spec.min).ln() / (spec.max / spec.min).ln(),
        Scale::Square => ((value - spec.min) / (spec.max - spec.min)).sqrt(),
    };
    (position * 2.0 - 1.0) as f32
}

/// The parameter value for a knob position, limited to the spec's range.
pub fn from_knob(spec: &ParamSpec, knob: f32, scale: Scale) -> f64 {
    let position = f64::midpoint(f64::from(knob.clamp(-1.0, 1.0)), 1.0);
    let value = match scale {
        Scale::Linear => spec.min + position * (spec.max - spec.min),
        Scale::Log => spec.min * (spec.max / spec.min).powf(position),
        Scale::Square => spec.min + position * position * (spec.max - spec.min),
    };
    spec.clamp(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use daw_model::GainParam;

    fn spec(param: ParamId) -> ParamSpec {
        param.spec().expect("the parameter exists")
    }

    const FREQ: ParamId = ParamId::Eq {
        band: 2,
        param: EqParam::FreqHz,
    };
    const Q: ParamId = ParamId::Eq {
        band: 2,
        param: EqParam::Q,
    };
    const GAIN: ParamId = ParamId::Gain(GainParam::GainDb);
    const PAN: ParamId = ParamId::Gain(GainParam::Pan);

    #[test]
    fn the_ends_of_the_range_are_the_ends_of_the_turn() {
        for param in [FREQ, Q, GAIN, PAN] {
            let (spec, scale) = (spec(param), scale_for(param));
            assert_eq!(to_knob(&spec, spec.min, scale), -1.0, "{param} min");
            assert!(
                (to_knob(&spec, spec.max, scale) - 1.0).abs() < 1e-6,
                "{param} max"
            );
            assert_eq!(from_knob(&spec, -1.0, scale), spec.min, "{param} min");
            assert!(
                (from_knob(&spec, 1.0, scale) - spec.max).abs() < 1e-9,
                "{param} max"
            );
        }
    }

    #[test]
    fn a_value_survives_the_trip_to_the_knob_and_back() {
        for (param, value) in [(FREQ, 2_500.0), (Q, 0.9), (GAIN, -12.5), (PAN, 0.3)] {
            let (spec, scale) = (spec(param), scale_for(param));
            let back = from_knob(&spec, to_knob(&spec, value, scale), scale);
            assert!((back / value - 1.0).abs() < 1e-4, "{param}: {back}");
        }
    }

    #[test]
    fn pan_is_the_knob_position_itself() {
        let (spec, scale) = (spec(PAN), scale_for(PAN));
        assert_eq!(to_knob(&spec, 0.0, scale), 0.0);
        assert_eq!(from_knob(&spec, 0.5, scale), 0.5);
    }

    #[test]
    fn frequency_and_q_turn_by_ratio() {
        assert_eq!(scale_for(FREQ), Scale::Log);
        assert_eq!(scale_for(Q), Scale::Log);
        assert_eq!(scale_for(GAIN), Scale::Linear);
        // 632 Hz is the geometric middle of 20 Hz and 20 kHz, so it sits at the top of the turn.
        assert!(to_knob(&spec(FREQ), 632.455, Scale::Log).abs() < 1e-3);
    }

    #[test]
    fn a_knob_position_never_leaves_the_spec() {
        let spec = spec(GAIN);
        assert_eq!(from_knob(&spec, 5.0, Scale::Linear), spec.max);
        assert_eq!(from_knob(&spec, -5.0, Scale::Linear), spec.min);
        assert_eq!(to_knob(&spec, 1.0e6, Scale::Linear), 1.0);
    }

    #[test]
    fn a_stepped_parameter_snaps_to_a_whole_step() {
        let toggle = ParamId::Gain(GainParam::Mute);
        let spec = spec(toggle);
        assert_eq!(from_knob(&spec, 0.2, Scale::Linear), 1.0);
        assert_eq!(from_knob(&spec, -0.2, Scale::Linear), 0.0);
    }
}
