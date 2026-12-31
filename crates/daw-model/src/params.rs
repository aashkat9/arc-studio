//! Addressing and validating stock-device parameters.
//!
//! Every value crosses the command boundary as an `f64`, as in CLAP. Booleans and the EQ
//! band kind are stepped parameters: 0 or 1, and an index into [`EqBandKind::ALL`].

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::device::{DRUM_CHOKE_GROUPS, EQ_BAND_COUNT, EQ_DEFAULT_FREQS_HZ};
use crate::{EqBandKind, StockDevice, SynthParams, SynthWave};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A parameter of the Gain device.
pub enum GainParam {
    /// Level in dB.
    GainDb,
    /// Position between left and right.
    Pan,
    /// Flips the left channel.
    InvertLeft,
    /// Flips the right channel.
    InvertRight,
    /// Silences the device.
    Mute,
}

impl GainParam {
    /// Every Gain parameter, in display order.
    pub const ALL: [GainParam; 5] = [
        GainParam::GainDb,
        GainParam::Pan,
        GainParam::InvertLeft,
        GainParam::InvertRight,
        GainParam::Mute,
    ];

    fn name(self) -> &'static str {
        match self {
            GainParam::GainDb => "gain_db",
            GainParam::Pan => "pan",
            GainParam::InvertLeft => "invert_left",
            GainParam::InvertRight => "invert_right",
            GainParam::Mute => "mute",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A parameter of one EQ band.
pub enum EqParam {
    /// Whether the band filters.
    Enabled,
    /// The filter shape.
    Kind,
    /// The frequency.
    FreqHz,
    /// The boost or cut.
    GainDb,
    /// The bandwidth.
    Q,
}

impl EqParam {
    /// Every band parameter, in display order.
    pub const ALL: [EqParam; 5] = [
        EqParam::Enabled,
        EqParam::Kind,
        EqParam::FreqHz,
        EqParam::GainDb,
        EqParam::Q,
    ];

    fn name(self) -> &'static str {
        match self {
            EqParam::Enabled => "enabled",
            EqParam::Kind => "kind",
            EqParam::FreqHz => "freq_hz",
            EqParam::GainDb => "gain_db",
            EqParam::Q => "q",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A parameter of the Basic Synth.
pub enum SynthParam {
    /// The first oscillator's waveform.
    Osc1Wave,
    /// The first oscillator's octave.
    Osc1Octave,
    /// The first oscillator's fine tuning.
    Osc1Detune,
    /// The second oscillator's waveform.
    Osc2Wave,
    /// The second oscillator's octave.
    Osc2Octave,
    /// The second oscillator's fine tuning.
    Osc2Detune,
    /// The balance of the oscillators.
    OscMix,
    /// The filter cutoff.
    CutoffHz,
    /// The filter resonance.
    Resonance,
    /// How far the filter envelope moves the cutoff.
    FilterEnv,
    /// Loudness attack time.
    AmpAttack,
    /// Loudness decay time.
    AmpDecay,
    /// Loudness sustain level.
    AmpSustain,
    /// Loudness release time.
    AmpRelease,
    /// Filter envelope attack time.
    FilterAttack,
    /// Filter envelope decay time.
    FilterDecay,
    /// Filter envelope sustain level.
    FilterSustain,
    /// Filter envelope release time.
    FilterRelease,
    /// Output level in dB.
    GainDb,
}

impl SynthParam {
    /// Every synth parameter, in display order.
    pub const ALL: [SynthParam; 19] = [
        SynthParam::Osc1Wave,
        SynthParam::Osc1Octave,
        SynthParam::Osc1Detune,
        SynthParam::Osc2Wave,
        SynthParam::Osc2Octave,
        SynthParam::Osc2Detune,
        SynthParam::OscMix,
        SynthParam::CutoffHz,
        SynthParam::Resonance,
        SynthParam::FilterEnv,
        SynthParam::AmpAttack,
        SynthParam::AmpDecay,
        SynthParam::AmpSustain,
        SynthParam::AmpRelease,
        SynthParam::FilterAttack,
        SynthParam::FilterDecay,
        SynthParam::FilterSustain,
        SynthParam::FilterRelease,
        SynthParam::GainDb,
    ];

    fn name(self) -> &'static str {
        match self {
            SynthParam::Osc1Wave => "osc1_wave",
            SynthParam::Osc1Octave => "osc1_octave",
            SynthParam::Osc1Detune => "osc1_detune",
            SynthParam::Osc2Wave => "osc2_wave",
            SynthParam::Osc2Octave => "osc2_octave",
            SynthParam::Osc2Detune => "osc2_detune",
            SynthParam::OscMix => "osc_mix",
            SynthParam::CutoffHz => "cutoff_hz",
            SynthParam::Resonance => "resonance",
            SynthParam::FilterEnv => "filter_env",
            SynthParam::AmpAttack => "amp_attack",
            SynthParam::AmpDecay => "amp_decay",
            SynthParam::AmpSustain => "amp_sustain",
            SynthParam::AmpRelease => "amp_release",
            SynthParam::FilterAttack => "filter_attack",
            SynthParam::FilterDecay => "filter_decay",
            SynthParam::FilterSustain => "filter_sustain",
            SynthParam::FilterRelease => "filter_release",
            SynthParam::GainDb => "gain_db",
        }
    }

    fn spec(self) -> ParamSpec {
        let highest_wave = (SynthWave::ALL.len() - 1) as f64;
        let saw = SynthWave::Saw.index() as f64;
        let time = |default| ParamSpec::continuous(0.001, 10.0, default);
        let level = |default| ParamSpec::continuous(0.0, 1.0, default);
        match self {
            SynthParam::Osc1Wave | SynthParam::Osc2Wave => ParamSpec::stepped(highest_wave, saw),
            SynthParam::Osc1Octave | SynthParam::Osc2Octave => ParamSpec {
                min: -2.0,
                ..ParamSpec::stepped(2.0, 0.0)
            },
            SynthParam::Osc1Detune => ParamSpec::continuous(-100.0, 100.0, 0.0),
            SynthParam::Osc2Detune => ParamSpec::continuous(-100.0, 100.0, 7.0),
            SynthParam::OscMix => level(0.5),
            SynthParam::CutoffHz => ParamSpec::continuous(20.0, 20_000.0, 8_000.0),
            SynthParam::Resonance => level(0.2),
            SynthParam::FilterEnv => ParamSpec::continuous(-6.0, 6.0, 0.0),
            SynthParam::AmpAttack | SynthParam::FilterAttack => time(0.005),
            SynthParam::AmpDecay => time(0.2),
            SynthParam::FilterDecay => time(0.3),
            SynthParam::AmpSustain => level(0.7),
            SynthParam::FilterSustain => level(0.3),
            SynthParam::AmpRelease | SynthParam::FilterRelease => time(0.2),
            SynthParam::GainDb => ParamSpec::continuous(-60.0, 12.0, 0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// A parameter of one Drum Kit pad.
pub enum DrumParam {
    /// Level in dB.
    GainDb,
    /// Position between left and right.
    Pan,
    /// Pitch.
    TuneSemitones,
    /// The choke group.
    Choke,
    /// Where in the sound a hit starts.
    Start,
    /// How much of the sound plays.
    Length,
    /// The fade to silence, in seconds.
    DecaySeconds,
    /// Whether the note's end stops the sound.
    Gate,
}

impl DrumParam {
    /// Every pad parameter, in display order.
    pub const ALL: [DrumParam; 8] = [
        DrumParam::GainDb,
        DrumParam::Pan,
        DrumParam::TuneSemitones,
        DrumParam::Choke,
        DrumParam::Start,
        DrumParam::Length,
        DrumParam::DecaySeconds,
        DrumParam::Gate,
    ];

    fn name(self) -> &'static str {
        match self {
            DrumParam::GainDb => "gain_db",
            DrumParam::Pan => "pan",
            DrumParam::TuneSemitones => "tune_semitones",
            DrumParam::Choke => "choke",
            DrumParam::Start => "start",
            DrumParam::Length => "length",
            DrumParam::DecaySeconds => "decay_s",
            DrumParam::Gate => "gate",
        }
    }
}

/// Addresses one parameter of a device. Written as `gain.pan`, `eq.2.freq_hz`,
/// `synth.cutoff_hz` or, for a plugin, `plugin.<id>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamId {
    /// A Gain device parameter.
    Gain(GainParam),
    /// A parametric EQ parameter.
    Eq {
        /// The band, from 0.
        band: u8,
        /// The parameter of that band.
        param: EqParam,
    },
    /// A Basic Synth parameter.
    Synth(SynthParam),
    /// A parameter of a Drum Kit pad.
    Drum {
        /// The note of the pad.
        note: u8,
        /// The parameter of that pad.
        param: DrumParam,
    },
    /// A third-party plugin's parameter, by the ID its format gives it.
    Plugin(u32),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
/// Why a parameter was rejected.
pub enum ParamError {
    #[error(
        "invalid parameter id {0:?}, expected `gain.<name>`, `eq.<band>.<name>`, `synth.<name>`, `drum.<note>.<name>` or `plugin.<id>`"
    )]
    /// The text is not a parameter name.
    Unparsable(String),
    #[error("parameter {0} does not belong to this device")]
    /// The device has no such parameter.
    WrongDevice(ParamId),
    #[error("eq band {0} does not exist, bands are 0 to {max}", max = EQ_BAND_COUNT - 1)]
    /// The EQ has no such band.
    BandOutOfRange(u8),
    #[error("the pad on note {0} is empty")]
    /// The pad has no sound, so it has no settings.
    EmptyPad(u8),
    #[error("the plugin has no known parameter {0}")]
    /// Neither the device nor the plugin catalog knows the parameter.
    Unknown(ParamId),
    #[error("parameter {0} is read-only")]
    /// The plugin does not let the host set it.
    ReadOnly(ParamId),
    #[error("parameter value must be finite")]
    /// The value was NaN or infinite.
    NotFinite,
}

impl fmt::Display for ParamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamId::Gain(param) => write!(f, "gain.{}", param.name()),
            ParamId::Eq { band, param } => write!(f, "eq.{band}.{}", param.name()),
            ParamId::Synth(param) => write!(f, "synth.{}", param.name()),
            ParamId::Drum { note, param } => write!(f, "drum.{note}.{}", param.name()),
            ParamId::Plugin(id) => write!(f, "plugin.{id}"),
        }
    }
}

impl FromStr for ParamId {
    type Err = ParamError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let unparsable = || ParamError::Unparsable(text.to_owned());
        let parts: Vec<&str> = text.split('.').collect();
        match parts.as_slice() {
            ["gain", name] => GainParam::ALL
                .into_iter()
                .find(|param| param.name() == *name)
                .map(ParamId::Gain)
                .ok_or_else(unparsable),
            ["eq", band, name] => {
                let band = band.parse().map_err(|_| unparsable())?;
                let param = EqParam::ALL
                    .into_iter()
                    .find(|param| param.name() == *name)
                    .ok_or_else(unparsable)?;
                Ok(ParamId::Eq { band, param })
            }
            ["synth", name] => SynthParam::ALL
                .into_iter()
                .find(|param| param.name() == *name)
                .map(ParamId::Synth)
                .ok_or_else(unparsable),
            ["drum", note, name] => {
                let note = note.parse().map_err(|_| unparsable())?;
                let param = DrumParam::ALL
                    .into_iter()
                    .find(|param| param.name() == *name)
                    .ok_or_else(unparsable)?;
                Ok(ParamId::Drum { note, param })
            }
            ["plugin", id] => id.parse().map(ParamId::Plugin).map_err(|_| unparsable()),
            _ => Err(unparsable()),
        }
    }
}

impl Serialize for ParamId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ParamId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Range and default of one parameter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ParamSpec {
    /// The lowest value.
    pub min: f64,
    /// The highest value.
    pub max: f64,
    /// The value of a new device.
    pub default: f64,
    /// Whether only whole numbers are meaningful.
    pub stepped: bool,
}

impl ParamSpec {
    const fn continuous(min: f64, max: f64, default: f64) -> Self {
        Self {
            min,
            max,
            default,
            stepped: false,
        }
    }

    const fn stepped(max: f64, default: f64) -> Self {
        Self {
            min: 0.0,
            max,
            default,
            stepped: true,
        }
    }

    /// Rounds a stepped value, then limits it to the range.
    #[must_use]
    pub fn clamp(&self, value: f64) -> f64 {
        let value = if self.stepped { value.round() } else { value };
        value.clamp(self.min, self.max)
    }
}

impl ParamId {
    /// `None` when the EQ band does not exist, and for a plugin parameter, whose range is
    /// stored on the device.
    #[must_use]
    pub fn spec(self) -> Option<ParamSpec> {
        match self {
            ParamId::Gain(GainParam::GainDb) => Some(ParamSpec::continuous(-100.0, 24.0, 0.0)),
            ParamId::Gain(GainParam::Pan) => Some(ParamSpec::continuous(-1.0, 1.0, 0.0)),
            ParamId::Gain(_) => Some(ParamSpec::stepped(1.0, 0.0)),
            ParamId::Eq { band, param } => {
                let default_freq = f64::from(*EQ_DEFAULT_FREQS_HZ.get(usize::from(band))?);
                Some(match param {
                    EqParam::Enabled => ParamSpec::stepped(1.0, 0.0),
                    EqParam::Kind => ParamSpec::stepped((EqBandKind::ALL.len() - 1) as f64, 0.0),
                    EqParam::FreqHz => ParamSpec::continuous(20.0, 20_000.0, default_freq),
                    EqParam::GainDb => ParamSpec::continuous(-24.0, 24.0, 0.0),
                    EqParam::Q => ParamSpec::continuous(0.1, 18.0, 0.707),
                })
            }
            ParamId::Synth(param) => Some(param.spec()),
            ParamId::Drum { param, .. } => Some(match param {
                DrumParam::GainDb => ParamSpec::continuous(-60.0, 12.0, 0.0),
                DrumParam::Pan => ParamSpec::continuous(-1.0, 1.0, 0.0),
                DrumParam::TuneSemitones => ParamSpec::continuous(-24.0, 24.0, 0.0),
                DrumParam::Choke => ParamSpec::stepped(f64::from(DRUM_CHOKE_GROUPS), 0.0),
                DrumParam::Start => ParamSpec::continuous(0.0, 0.99, 0.0),
                DrumParam::Length => ParamSpec::continuous(0.01, 1.0, 1.0),
                DrumParam::DecaySeconds => ParamSpec::continuous(0.0, 10.0, 0.0),
                DrumParam::Gate => ParamSpec::stepped(1.0, 0.0),
            }),
            ParamId::Plugin(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
/// A parameter of a device and the values it takes.
pub struct ParamDescriptor {
    /// The parameter.
    pub id: ParamId,
    #[serde(flatten)]
    /// Its range and default.
    pub spec: ParamSpec,
}

/// Every parameter of `device`, in a stable order.
pub fn param_descriptors(device: &StockDevice) -> Vec<ParamDescriptor> {
    let ids: Vec<ParamId> = match device {
        StockDevice::Gain(_) => GainParam::ALL.into_iter().map(ParamId::Gain).collect(),
        StockDevice::ParametricEq(_) => (0..EQ_BAND_COUNT as u8)
            .flat_map(|band| {
                EqParam::ALL
                    .into_iter()
                    .map(move |param| ParamId::Eq { band, param })
            })
            .collect(),
        StockDevice::Synth(_) => SynthParam::ALL.into_iter().map(ParamId::Synth).collect(),
        StockDevice::DrumKit(kit) => kit
            .pads
            .keys()
            .flat_map(|&note| {
                DrumParam::ALL
                    .into_iter()
                    .map(move |param| ParamId::Drum { note, param })
            })
            .collect(),
    };
    ids.into_iter()
        .filter_map(|id| id.spec().map(|spec| ParamDescriptor { id, spec }))
        .collect()
}

/// Reads one parameter back as an `f64`. `None` when the parameter belongs to another kind
/// of device or the EQ band does not exist.
#[must_use]
pub fn get_param(device: &StockDevice, id: ParamId) -> Option<f64> {
    match (device, id) {
        (StockDevice::Gain(params), ParamId::Gain(param)) => Some(match param {
            GainParam::GainDb => f64::from(params.gain_db),
            GainParam::Pan => f64::from(params.pan),
            GainParam::InvertLeft => f64::from(u8::from(params.invert_left)),
            GainParam::InvertRight => f64::from(u8::from(params.invert_right)),
            GainParam::Mute => f64::from(u8::from(params.mute)),
        }),
        (StockDevice::ParametricEq(params), ParamId::Eq { band, param }) => {
            let band = params.bands.get(usize::from(band))?;
            Some(match param {
                EqParam::Enabled => f64::from(u8::from(band.enabled)),
                EqParam::Kind => band.kind.index() as f64,
                EqParam::FreqHz => f64::from(band.freq_hz),
                EqParam::GainDb => f64::from(band.gain_db),
                EqParam::Q => f64::from(band.q),
            })
        }
        (StockDevice::Synth(params), ParamId::Synth(param)) => Some(get_synth_param(params, param)),
        (StockDevice::DrumKit(kit), ParamId::Drum { note, param }) => {
            let pad = kit.pads.get(&note)?;
            Some(match param {
                DrumParam::GainDb => f64::from(pad.gain_db),
                DrumParam::Pan => f64::from(pad.pan),
                DrumParam::TuneSemitones => f64::from(pad.tune_semitones),
                DrumParam::Choke => f64::from(pad.choke),
                DrumParam::Start => f64::from(pad.start),
                DrumParam::Length => f64::from(pad.length),
                DrumParam::DecaySeconds => f64::from(pad.decay_s),
                DrumParam::Gate => f64::from(u8::from(pad.gate)),
            })
        }
        _ => None,
    }
}

fn get_synth_param(params: &SynthParams, param: SynthParam) -> f64 {
    let value = match param {
        SynthParam::Osc1Wave => return params.osc1.wave.index() as f64,
        SynthParam::Osc2Wave => return params.osc2.wave.index() as f64,
        SynthParam::Osc1Octave => return f64::from(params.osc1.octave),
        SynthParam::Osc2Octave => return f64::from(params.osc2.octave),
        SynthParam::Osc1Detune => params.osc1.detune_cents,
        SynthParam::Osc2Detune => params.osc2.detune_cents,
        SynthParam::OscMix => params.osc_mix,
        SynthParam::CutoffHz => params.cutoff_hz,
        SynthParam::Resonance => params.resonance,
        SynthParam::FilterEnv => params.filter_env_octaves,
        SynthParam::AmpAttack => params.amp_envelope.attack_s,
        SynthParam::AmpDecay => params.amp_envelope.decay_s,
        SynthParam::AmpSustain => params.amp_envelope.sustain,
        SynthParam::AmpRelease => params.amp_envelope.release_s,
        SynthParam::FilterAttack => params.filter_envelope.attack_s,
        SynthParam::FilterDecay => params.filter_envelope.decay_s,
        SynthParam::FilterSustain => params.filter_envelope.sustain,
        SynthParam::FilterRelease => params.filter_envelope.release_s,
        SynthParam::GainDb => params.gain_db,
    };
    f64::from(value)
}

impl SynthParams {
    /// Sets one parameter, rounded and limited to its range. Returns the value stored. Does not
    /// allocate, so the audio thread may call it. A value that is not finite is the caller's to
    /// refuse.
    pub fn set(&mut self, param: SynthParam, value: f64) -> f64 {
        let value = param.spec().clamp(value);
        let target = match param {
            SynthParam::Osc1Wave => {
                self.osc1.wave = SynthWave::ALL[value as usize];
                return value;
            }
            SynthParam::Osc2Wave => {
                self.osc2.wave = SynthWave::ALL[value as usize];
                return value;
            }
            SynthParam::Osc1Octave => {
                self.osc1.octave = value as i8;
                return value;
            }
            SynthParam::Osc2Octave => {
                self.osc2.octave = value as i8;
                return value;
            }
            SynthParam::Osc1Detune => &mut self.osc1.detune_cents,
            SynthParam::Osc2Detune => &mut self.osc2.detune_cents,
            SynthParam::OscMix => &mut self.osc_mix,
            SynthParam::CutoffHz => &mut self.cutoff_hz,
            SynthParam::Resonance => &mut self.resonance,
            SynthParam::FilterEnv => &mut self.filter_env_octaves,
            SynthParam::AmpAttack => &mut self.amp_envelope.attack_s,
            SynthParam::AmpDecay => &mut self.amp_envelope.decay_s,
            SynthParam::AmpSustain => &mut self.amp_envelope.sustain,
            SynthParam::AmpRelease => &mut self.amp_envelope.release_s,
            SynthParam::FilterAttack => &mut self.filter_envelope.attack_s,
            SynthParam::FilterDecay => &mut self.filter_envelope.decay_s,
            SynthParam::FilterSustain => &mut self.filter_envelope.sustain,
            SynthParam::FilterRelease => &mut self.filter_envelope.release_s,
            SynthParam::GainDb => &mut self.gain_db,
        };
        *target = value as f32;
        value
    }
}

/// Sets one parameter. Stepped values are rounded and every value is limited to its range.
/// Returns the value that was stored.
///
/// # Errors
///
/// Fails when `value` is not finite, the parameter belongs to another kind of device, or
/// the EQ band does not exist.
///
/// # Panics
///
/// Never in practice: every gain parameter has a range.
pub fn set_param(device: &mut StockDevice, id: ParamId, value: f64) -> Result<f64, ParamError> {
    if !value.is_finite() {
        return Err(ParamError::NotFinite);
    }
    match (device, id) {
        (StockDevice::Gain(params), ParamId::Gain(param)) => {
            let spec = id.spec().expect("gain parameters always have a spec");
            let value = spec.clamp(value);
            match param {
                GainParam::GainDb => params.gain_db = value as f32,
                GainParam::Pan => params.pan = value as f32,
                GainParam::InvertLeft => params.invert_left = value >= 0.5,
                GainParam::InvertRight => params.invert_right = value >= 0.5,
                GainParam::Mute => params.mute = value >= 0.5,
            }
            Ok(value)
        }
        (StockDevice::ParametricEq(params), ParamId::Eq { band, param }) => {
            let spec = id.spec().ok_or(ParamError::BandOutOfRange(band))?;
            let value = spec.clamp(value);
            let band_params = &mut params.bands[usize::from(band)];
            match param {
                EqParam::Enabled => band_params.enabled = value >= 0.5,
                EqParam::Kind => band_params.kind = EqBandKind::ALL[value as usize],
                EqParam::FreqHz => band_params.freq_hz = value as f32,
                EqParam::GainDb => band_params.gain_db = value as f32,
                EqParam::Q => band_params.q = value as f32,
            }
            Ok(value)
        }
        (StockDevice::Synth(params), ParamId::Synth(param)) => Ok(params.set(param, value)),
        (StockDevice::DrumKit(kit), ParamId::Drum { note, param }) => {
            let pad = kit.pads.get_mut(&note).ok_or(ParamError::EmptyPad(note))?;
            let spec = id.spec().expect("drum parameters always have a spec");
            let value = spec.clamp(value);
            match param {
                DrumParam::GainDb => pad.gain_db = value as f32,
                DrumParam::Pan => pad.pan = value as f32,
                DrumParam::TuneSemitones => pad.tune_semitones = value as f32,
                DrumParam::Choke => pad.choke = value as u8,
                DrumParam::Start => pad.start = value as f32,
                DrumParam::Length => pad.length = value as f32,
                DrumParam::DecaySeconds => pad.decay_s = value as f32,
                DrumParam::Gate => pad.gate = value >= 0.5,
            }
            Ok(value)
        }
        _ => Err(ParamError::WrongDevice(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GainParams, ParametricEqParams};

    fn eq() -> StockDevice {
        StockDevice::ParametricEq(ParametricEqParams::default())
    }

    #[test]
    fn param_ids_round_trip_through_text() {
        for id in [
            ParamId::Gain(GainParam::Pan),
            ParamId::Eq {
                band: 2,
                param: EqParam::FreqHz,
            },
            ParamId::Plugin(7),
        ] {
            assert_eq!(id.to_string().parse::<ParamId>().unwrap(), id);
        }
    }

    #[test]
    fn unknown_param_names_are_rejected() {
        for text in [
            "",
            "gain",
            "gain.volume",
            "eq.x.q",
            "eq.1",
            "reverb.mix",
            "plugin.x",
            "clap",
        ] {
            assert!(text.parse::<ParamId>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn set_param_clamps_to_the_descriptor_range() {
        let mut device = eq();
        let id = "eq.2.freq_hz".parse().unwrap();

        let stored = set_param(&mut device, id, 1.0e9).unwrap();

        assert_eq!(stored, 20_000.0);
    }

    #[test]
    fn set_param_rounds_stepped_values() {
        let mut device = eq();

        set_param(&mut device, "eq.0.kind".parse().unwrap(), 3.6).unwrap();

        let StockDevice::ParametricEq(params) = device else {
            unreachable!()
        };
        assert_eq!(params.bands[0].kind, EqBandKind::HighPass);
    }

    #[test]
    fn set_param_rejects_non_finite_wrong_device_and_missing_band() {
        let mut gain = StockDevice::Gain(GainParams::default());
        let mut eq = eq();

        assert_eq!(
            set_param(&mut gain, ParamId::Gain(GainParam::Pan), f64::NAN),
            Err(ParamError::NotFinite)
        );
        assert!(matches!(
            set_param(&mut gain, "eq.0.q".parse().unwrap(), 1.0),
            Err(ParamError::WrongDevice(_))
        ));
        assert_eq!(
            set_param(&mut eq, "eq.8.q".parse().unwrap(), 1.0),
            Err(ParamError::BandOutOfRange(8))
        );
    }

    #[test]
    fn get_param_reads_back_what_set_param_stored() {
        let mut device = eq();
        let id = "eq.3.gain_db".parse().unwrap();

        let stored = set_param(&mut device, id, -7.5).unwrap();

        assert_eq!(get_param(&device, id), Some(stored));
    }

    #[test]
    fn every_synth_parameter_starts_at_its_default_and_reads_back_both_ends() {
        let mut device = StockDevice::Synth(SynthParams::default());

        for descriptor in param_descriptors(&device) {
            let ParamDescriptor { id, spec } = descriptor;
            let initial = get_param(&device, id).unwrap();
            assert!((initial - spec.default).abs() < 1e-6, "{id}: {initial}");
            assert_eq!(id.to_string().parse::<ParamId>(), Ok(id));
            for end in [spec.min, spec.max] {
                let stored = set_param(&mut device, id, end).unwrap();
                let read = get_param(&device, id).unwrap();
                assert!((read - stored).abs() < 1e-6, "{id}: {read}");
            }
        }
    }

    #[test]
    fn a_synth_octave_rounds_and_clamps_below_zero() {
        let mut device = StockDevice::Synth(SynthParams::default());
        let octave = ParamId::Synth(SynthParam::Osc1Octave);

        assert_eq!(set_param(&mut device, octave, -1.4), Ok(-1.0));
        assert_eq!(set_param(&mut device, octave, -9.0), Ok(-2.0));
    }

    #[test]
    fn descriptors_list_every_parameter_once() {
        assert_eq!(param_descriptors(&eq()).len(), EQ_BAND_COUNT * 5);
        assert_eq!(
            param_descriptors(&StockDevice::Gain(GainParams::default())).len(),
            5
        );
    }

    #[test]
    fn every_parameter_reads_back_what_was_set_and_serializes_as_its_name() {
        let gain = GainParam::ALL.map(ParamId::Gain);
        let eq_params = EqParam::ALL.map(|param| ParamId::Eq { band: 7, param });
        let devices = [
            (StockDevice::Gain(GainParams::default()), gain),
            (eq(), eq_params),
        ];
        for (mut device, ids) in devices {
            for id in ids {
                let highest = id.spec().unwrap().max;

                let applied = set_param(&mut device, id, highest).unwrap();

                assert_eq!(get_param(&device, id), Some(applied), "{id}");
                assert_eq!(
                    serde_json::to_value(id).unwrap(),
                    serde_json::Value::String(id.to_string())
                );
            }
        }
    }
}

#[cfg(test)]
mod drum_tests {
    use super::*;
    use crate::{AssetId, DeviceKind, DrumKit, EditCommand, Pad, PadLayer};

    fn kit() -> StockDevice {
        let pad = Pad {
            name: "Kick".to_owned(),
            layers: vec![PadLayer {
                asset: AssetId::new(3),
                file: "Kick.flac".to_owned(),
                from: 1,
            }],
            gain_db: 0.0,
            pan: 0.0,
            tune_semitones: 0.0,
            choke: 0,
            start: 0.0,
            length: 1.0,
            decay_s: 0.0,
            gate: false,
        };
        StockDevice::DrumKit(DrumKit {
            pads: [(36, pad)].into_iter().collect(),
        })
    }

    #[test]
    fn a_filled_pad_has_parameters_and_an_empty_one_refuses() {
        let mut device = kit();
        let id: ParamId = "drum.36.choke".parse().unwrap();
        assert_eq!(set_param(&mut device, id, 9.0), Ok(4.0));
        assert_eq!(get_param(&device, id), Some(4.0));
        assert_eq!(id.to_string(), "drum.36.choke");
        assert_eq!(param_descriptors(&device).len(), DrumParam::ALL.len());

        let empty: ParamId = "drum.37.pan".parse().unwrap();
        assert_eq!(
            set_param(&mut device, empty, 0.0),
            Err(ParamError::EmptyPad(37))
        );
    }

    #[test]
    fn a_kit_survives_a_tagged_command() {
        let command = EditCommand::GeneratorReplace {
            target: crate::DeviceTarget::Track(crate::TrackId::new(1)),
            device: DeviceKind::Stock(kit()),
        };
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<EditCommand>(&json).unwrap(), command);
    }
}
