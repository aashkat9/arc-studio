//! Device instances and the stock devices' persisted parameters.

use std::fmt::Display;
use std::str::FromStr;

use daw_math::FilterKind;
use imbl::OrdMap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    AssetId, ChainId, DeviceId, ParamError, ParamId, PartNumber, PluginFormat, PluginInfo,
    PluginParamInfo,
};

/// The most parameters a card shows as knobs.
pub const MAX_PINNED_PARAMS: usize = 8;

/// Number of bands in the stock parametric EQ.
pub const EQ_BAND_COUNT: usize = 8;

/// The note of a Drum Kit's lowest pad in its first bank, C2.
pub const DRUM_FIRST_NOTE: u8 = 36;

/// How many choke groups a Drum Kit has.
pub const DRUM_CHOKE_GROUPS: u8 = 4;

/// Persisted domain state of one device. UI-only state (collapsed, window open) lives in
/// `daw-gui`, never here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceInstance {
    /// The device's ID.
    pub id: DeviceId,
    /// The name shown to the user.
    pub name: String,
    /// Whether the signal skips the device.
    pub bypassed: bool,
    /// What the device is, with its settings.
    pub kind: DeviceKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// Where a device comes from.
pub enum DeviceKind {
    /// A device built into the app.
    Stock(StockDevice),
    /// A third-party plugin.
    External(ExternalDevice),
    /// Several chains of devices side by side.
    Container(Container),
}

impl DeviceKind {
    /// Whether the device makes sound or changes it.
    #[must_use]
    pub fn category(&self) -> DeviceCategory {
        match self {
            DeviceKind::Stock(stock) => stock.category(),
            DeviceKind::External(external) => external.category,
            DeviceKind::Container(container) => container.category,
        }
    }

    /// The name a new device gets unless the caller names it.
    #[must_use]
    pub fn default_name(&self) -> &str {
        match self {
            DeviceKind::Stock(stock) => stock.default_name(),
            DeviceKind::External(external) => &external.plugin_name,
            DeviceKind::Container(container) => match container.category {
                DeviceCategory::Generator => "Instrument container",
                DeviceCategory::Effect => "Effect container",
            },
        }
    }
}

impl DeviceInstance {
    /// Whether the device makes sound or changes it.
    #[must_use]
    pub fn category(&self) -> DeviceCategory {
        self.kind.category()
    }
}

/// How many containers may sit inside one another, the outermost included.
pub const MAX_CONTAINER_DEPTH: usize = 8;

/// A device that holds chains, which all get its input and are summed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Container {
    /// Whether it is an instrument or an effect. Every chain follows it.
    pub category: DeviceCategory,
    /// Its chains in display order. There is at least one.
    pub chains: Vec<ChainId>,
}

/// One chain of a container, with its own mixer settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    /// The name shown to the user.
    pub name: String,
    /// Fader level in dB.
    pub gain_db: f32,
    /// Pan from -1.0 (left) to 1.0 (right).
    pub pan: f32,
    /// Whether the chain is silenced.
    pub mute: bool,
    /// Whether only soloed chains of the container are heard, this one among them.
    pub solo: bool,
    /// The part of the track's clips it plays. Set only in a track's own instrument container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<PartNumber>,
    /// Its devices, in processing order.
    pub devices: Vec<DeviceId>,
}

impl Chain {
    /// An empty chain at unity gain, panned to the centre, with no part.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            part: None,
            devices: Vec::new(),
        }
    }

    /// Whether the fader, pan and mute are where a new chain has them, so that taking the
    /// chain away changes nothing about how its devices sound. Solo is left out: it only
    /// matters beside other chains.
    #[must_use]
    pub fn has_default_mixer(&self) -> bool {
        self.gain_db == 0.0 && self.pan == 0.0 && !self.mute
    }
}

/// What an instrument can do with the notes it is sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSupport {
    /// It takes no notes.
    #[default]
    None,
    /// Plain MIDI, which cannot say which of two notes on a key a note-off ends.
    Midi,
    /// Notes with IDs, without saying it can sound two on one key.
    Ids,
    /// Notes with IDs, two on one key included.
    Overlapping,
}

/// How notes that overlap on one key reach an instrument.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NoteMode {
    /// Each note has its own ID and ends on its own.
    Layered,
    /// One ID per key, which is released when its last holder ends.
    #[default]
    Held,
}

impl NoteSupport {
    /// The mode for an instrument with this support and the user's `setting`
    /// ([`ExternalDevice::overlapping_notes`]).
    #[must_use]
    pub fn mode(self, setting: Option<bool>) -> NoteMode {
        let layered = match self {
            NoteSupport::Overlapping => setting != Some(false),
            NoteSupport::Ids => setting == Some(true),
            NoteSupport::None | NoteSupport::Midi => false,
        };
        if layered {
            NoteMode::Layered
        } else {
            NoteMode::Held
        }
    }
}

/// A third-party plugin in a chain. It holds everything needed to show and edit the device
/// while the plugin is not installed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalDevice {
    /// The plugin's format. With `plugin_id`, it says which plugin this is.
    pub format: PluginFormat,
    /// The plugin's ID in its format, such as `org.surge-synth-team.surge-xt`.
    pub plugin_id: String,
    /// Shown when the plugin is not installed.
    pub plugin_name: String,
    /// Who makes it.
    pub vendor: String,
    /// The version last used. Informational.
    pub plugin_version: String,
    /// Fixed at insertion, so chain rules hold while the plugin is missing.
    pub category: DeviceCategory,
    /// File name only. A project never names a path to load.
    pub bundle_hint: Option<String>,
    /// The state the plugin starts from.
    pub state: PluginStateRef,
    /// Every parameter that was edited or pinned, keyed by the parameter ID of the plugin's format.
    #[serde(deserialize_with = "number_keys")]
    pub params: OrdMap<u32, ExternalParam>,
    /// Parameters shown as knobs on the card, in order.
    pub pinned_params: Vec<u32>,
    /// Whether two notes may sound on one key at once. `None` does what the plugin says it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlapping_notes: Option<bool>,
}

/// The state a plugin starts from. A change to it is what makes a live plugin reload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginStateRef {
    /// Key into the project's stored states. `None` is the plugin's own default.
    pub sha256: Option<String>,
    /// Goes up with each load, so loading the same state twice still counts.
    pub load: u32,
}

/// One edited or pinned parameter of a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalParam {
    /// Its name and range, as the plugin described it.
    pub info: PluginParamInfo,
    /// The value set on top of the state. `None` means the state decides.
    pub value: Option<f64>,
}

impl ExternalDevice {
    /// A new device for an installed plugin, at the plugin's own default state. `wanted` is what
    /// it is added as; see [`PluginRole::category_for`](crate::PluginRole::category_for).
    #[must_use]
    pub fn new(plugin: &PluginInfo, wanted: DeviceCategory) -> Self {
        Self {
            format: plugin.format,
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            vendor: plugin.vendor.clone(),
            plugin_version: plugin.version.clone(),
            category: plugin.role.category_for(wanted),
            bundle_hint: plugin
                .bundle_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            state: PluginStateRef::default(),
            params: OrdMap::new(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        }
    }

    /// Sets a stored parameter to the nearest value it can have. Returns the value
    /// stored.
    ///
    /// # Errors
    ///
    /// Fails when `value` is not finite, or the parameter is not stored or is read-only.
    pub fn set_param(&mut self, id: u32, value: f64) -> Result<f64, ParamError> {
        if !value.is_finite() {
            return Err(ParamError::NotFinite);
        }
        let param = self
            .params
            .get_mut(&id)
            .ok_or(ParamError::Unknown(ParamId::Plugin(id)))?;
        if param.info.read_only {
            return Err(ParamError::ReadOnly(ParamId::Plugin(id)));
        }
        let value = param.info.nearest(value);
        param.value = Some(value);
        Ok(value)
    }
}

/// JSON object keys are strings. serde turns them back into numbers when it reads JSON directly,
/// but not through the buffer it uses for a tagged command, so they are parsed here.
fn number_keys<'de, D, K, V>(deserializer: D) -> Result<OrdMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: FromStr<Err: Display> + Ord + Clone,
    V: Deserialize<'de> + Clone,
{
    let by_text = OrdMap::<String, V>::deserialize(deserializer)?;
    by_text
        .into_iter()
        .map(|(key, value)| {
            let key: K = key.parse().map_err(D::Error::custom)?;
            Ok((key, value))
        })
        .collect()
}

/// How many velocity layers a Drum Kit pad can have.
pub const DRUM_MAX_LAYERS: usize = 8;

/// The settings of the Drum Kit: a pad per note.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrumKit {
    /// The filled pads, by the note that plays each.
    #[serde(deserialize_with = "number_keys")]
    pub pads: OrdMap<u8, Pad>,
}

/// A filled pad of a Drum Kit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pad {
    /// What the pad is called.
    pub name: String,
    /// The sounds, softest first: 1 to [`DRUM_MAX_LAYERS`], the first from velocity 1.
    pub layers: Vec<PadLayer>,
    /// Level change in dB.
    pub gain_db: f32,
    /// -1.0 is full left, 1.0 is full right.
    pub pan: f32,
    /// How far the pitch is moved. It also changes the length.
    pub tune_semitones: f32,
    /// Pads of one group stop each other. 0 is no group.
    pub choke: u8,
    /// Where in the sound a hit starts, as a fraction of its length.
    pub start: f32,
    /// How much of the sound plays from there, as a fraction of its length.
    pub length: f32,
    /// Seconds to fade to silence: from the hit, or from the note's end with `gate`. 0 is off.
    pub decay_s: f32,
    /// Whether the sound stops when its note ends.
    pub gate: bool,
}

/// One sound of a pad, played by hits from its velocity up to the next layer's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PadLayer {
    /// The sound, stored in the project.
    pub asset: AssetId,
    /// The name of the file the sound came from.
    pub file: String,
    /// The softest velocity that plays it.
    pub from: u8,
}

impl Pad {
    /// The index of the layer a hit of `velocity` plays.
    #[must_use]
    pub fn layer_at(&self, velocity: u8) -> usize {
        self.layers
            .iter()
            .rposition(|layer| layer.from <= velocity)
            .unwrap_or(0)
    }

    /// The hardest velocity that plays the layer at `index`.
    #[must_use]
    pub fn layer_top(&self, index: usize) -> u8 {
        self.layers
            .get(index + 1)
            .map_or(127, |next| next.from.saturating_sub(1))
    }
}

/// What a device does to a chain. For a stock device it follows from the device, so a project
/// does not save it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceCategory {
    /// Makes sound. An instrument track has exactly one, first in its chain.
    Generator,
    /// Changes the sound that reaches it.
    Effect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// The built in devices and their settings.
pub enum StockDevice {
    /// Gain, pan, polarity and mute.
    Gain(GainParams),
    /// The parametric equalizer.
    ParametricEq(ParametricEqParams),
    /// The Basic Synth: a polyphonic two-oscillator instrument that plays its track's MIDI.
    Synth(SynthParams),
    /// The Drum Kit: an instrument that plays one sound per note.
    DrumKit(DrumKit),
}

impl StockDevice {
    /// Whether this device makes sound or changes it.
    #[must_use]
    pub fn category(&self) -> DeviceCategory {
        match self {
            StockDevice::Gain(_) | StockDevice::ParametricEq(_) => DeviceCategory::Effect,
            StockDevice::Synth(_) | StockDevice::DrumKit(_) => DeviceCategory::Generator,
        }
    }

    /// Every generator with its default settings, in the order a picker lists them. The first
    /// is the one a new instrument track gets.
    #[must_use]
    pub fn generators() -> Vec<StockDevice> {
        vec![
            StockDevice::Synth(SynthParams::default()),
            StockDevice::DrumKit(DrumKit::default()),
        ]
    }

    /// The name a new device of this kind gets unless the caller names it.
    #[must_use]
    pub fn default_name(&self) -> &'static str {
        match self {
            StockDevice::Gain(_) => "Gain",
            StockDevice::ParametricEq(_) => "Parametric EQ",
            StockDevice::Synth(_) => "Basic Synth",
            StockDevice::DrumKit(_) => "Drum Kit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// The settings of the Gain device.
pub struct GainParams {
    /// Level change in dB.
    pub gain_db: f32,
    /// -1.0 is full left, 1.0 is full right.
    pub pan: f32,
    /// Whether the left channel's polarity is flipped.
    pub invert_left: bool,
    /// Whether the right channel's polarity is flipped.
    pub invert_right: bool,
    /// Whether the output is silent.
    pub mute: bool,
}

impl Default for GainParams {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            pan: 0.0,
            invert_left: false,
            invert_right: false,
            mute: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// The filter shape of an EQ band.
pub enum EqBandKind {
    /// Boosts or cuts around a frequency.
    Bell,
    /// Boosts or cuts the lows.
    LowShelf,
    /// Boosts or cuts the highs.
    HighShelf,
    /// Removes the highs.
    LowPass,
    /// Removes the lows.
    HighPass,
}

impl EqBandKind {
    /// In stepped-parameter order: the index is the parameter value.
    pub const ALL: [EqBandKind; 5] = [
        EqBandKind::Bell,
        EqBandKind::LowShelf,
        EqBandKind::HighShelf,
        EqBandKind::LowPass,
        EqBandKind::HighPass,
    ];

    /// The filter shape this kind of band runs, shared by the DSP and the drawn curve.
    #[must_use]
    pub fn filter_kind(self) -> FilterKind {
        match self {
            EqBandKind::Bell => FilterKind::Bell,
            EqBandKind::LowShelf => FilterKind::LowShelf,
            EqBandKind::HighShelf => FilterKind::HighShelf,
            EqBandKind::LowPass => FilterKind::LowPass,
            EqBandKind::HighPass => FilterKind::HighPass,
        }
    }

    /// The kind's value as a stepped parameter.
    ///
    /// # Panics
    ///
    /// Never in practice: [`EqBandKind::ALL`] lists every kind.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .expect("ALL lists every kind")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One band of the EQ.
pub struct EqBand {
    /// Whether the band filters.
    pub enabled: bool,
    /// Its filter shape.
    pub kind: EqBandKind,
    /// Centre or corner frequency in Hz.
    pub freq_hz: f32,
    /// Boost or cut in dB. Pass filters ignore it.
    pub gain_db: f32,
    /// Bandwidth: higher is narrower.
    pub q: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// The settings of the parametric EQ.
pub struct ParametricEqParams {
    /// The bands, in order.
    pub bands: [EqBand; EQ_BAND_COUNT],
}

/// Default centre frequency of each band, low to high.
pub const EQ_DEFAULT_FREQS_HZ: [f32; EQ_BAND_COUNT] = [
    60.0, 120.0, 250.0, 500.0, 1_000.0, 2_500.0, 6_000.0, 12_000.0,
];

impl Default for ParametricEqParams {
    fn default() -> Self {
        let bands = std::array::from_fn(|band| {
            let kind = match band {
                0 => EqBandKind::LowShelf,
                last if last == EQ_BAND_COUNT - 1 => EqBandKind::HighShelf,
                _ => EqBandKind::Bell,
            };
            EqBand {
                enabled: false,
                kind,
                freq_hz: EQ_DEFAULT_FREQS_HZ[band],
                gain_db: 0.0,
                q: 0.707,
            }
        });
        Self { bands }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// The waveform of a synth oscillator.
pub enum SynthWave {
    /// A pure tone.
    Sine,
    /// Soft, with weak odd harmonics.
    Triangle,
    /// Bright, with every harmonic.
    Saw,
    /// Hollow, with strong odd harmonics.
    Square,
}

impl SynthWave {
    /// In stepped-parameter order: the index is the parameter value.
    pub const ALL: [SynthWave; 4] = [
        SynthWave::Sine,
        SynthWave::Triangle,
        SynthWave::Saw,
        SynthWave::Square,
    ];

    /// The wave's value as a stepped parameter.
    ///
    /// # Panics
    ///
    /// Never in practice: [`SynthWave::ALL`] lists every wave.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|wave| *wave == self)
            .expect("ALL lists every wave")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One oscillator of the synth.
pub struct OscillatorParams {
    /// Its waveform.
    pub wave: SynthWave,
    /// Octaves above or below the played key.
    pub octave: i8,
    /// Fine tuning in cents.
    pub detune_cents: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// An attack, decay, sustain, release envelope.
pub struct EnvelopeParams {
    /// Seconds from silence to full level.
    pub attack_s: f32,
    /// Seconds from full level to the sustain level.
    pub decay_s: f32,
    /// The level held while the key is down, 0 to 1.
    pub sustain: f32,
    /// Seconds from full level to silence after the key is released.
    pub release_s: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// The settings of the Basic Synth.
pub struct SynthParams {
    /// The first oscillator.
    pub osc1: OscillatorParams,
    /// The second oscillator.
    pub osc2: OscillatorParams,
    /// The balance of the oscillators: 0 is only the first, 1 only the second.
    pub osc_mix: f32,
    /// The low-pass filter's cutoff in Hz.
    pub cutoff_hz: f32,
    /// The filter's resonance, 0 to 1.
    pub resonance: f32,
    /// How many octaves the filter envelope moves the cutoff at its peak.
    pub filter_env_octaves: f32,
    /// The loudness envelope.
    pub amp_envelope: EnvelopeParams,
    /// The envelope that moves the filter.
    pub filter_envelope: EnvelopeParams,
    /// Output level in dB.
    pub gain_db: f32,
}

impl Default for SynthParams {
    fn default() -> Self {
        let oscillator = |detune_cents| OscillatorParams {
            wave: SynthWave::Saw,
            octave: 0,
            detune_cents,
        };
        Self {
            osc1: oscillator(0.0),
            osc2: oscillator(7.0),
            osc_mix: 0.5,
            cutoff_hz: 8_000.0,
            resonance: 0.2,
            filter_env_octaves: 0.0,
            amp_envelope: EnvelopeParams {
                attack_s: 0.005,
                decay_s: 0.2,
                sustain: 0.7,
                release_s: 0.2,
            },
            filter_envelope: EnvelopeParams {
                attack_s: 0.005,
                decay_s: 0.3,
                sustain: 0.3,
                release_s: 0.2,
            },
            gain_db: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EditCommand;

    fn param(id: u32, stepped: bool, read_only: bool) -> ExternalParam {
        ExternalParam {
            info: PluginParamInfo {
                id,
                name: "Gain".to_owned(),
                module: String::new(),
                min: -60.0,
                max: 12.0,
                default: 0.0,
                step: stepped.then_some(1.0),
                read_only,
                hidden: false,
                automatable: true,
                modulatable: false,
            },
            value: None,
        }
    }

    fn device(params: Vec<ExternalParam>) -> ExternalDevice {
        ExternalDevice {
            format: PluginFormat::Clap,
            plugin_id: "test.plugin".to_owned(),
            plugin_name: "Test".to_owned(),
            vendor: String::new(),
            plugin_version: String::new(),
            category: DeviceCategory::Effect,
            bundle_hint: None,
            state: PluginStateRef::default(),
            params: params.into_iter().map(|p| (p.info.id, p)).collect(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        }
    }

    #[test]
    fn a_plugin_parameter_is_rounded_limited_and_checked() {
        let mut device = device(vec![
            param(0, false, false),
            param(1, true, false),
            param(2, false, true),
        ]);

        assert_eq!(device.set_param(0, 100.0), Ok(12.0));
        assert_eq!(device.set_param(1, 2.6), Ok(3.0));
        assert_eq!(device.set_param(0, f64::NAN), Err(ParamError::NotFinite));
        assert_eq!(
            device.set_param(2, 0.0),
            Err(ParamError::ReadOnly(ParamId::Plugin(2)))
        );
        assert_eq!(
            device.set_param(9, 0.0),
            Err(ParamError::Unknown(ParamId::Plugin(9)))
        );
    }

    #[test]
    fn a_backwards_range_does_not_panic() {
        let mut backwards = param(0, false, false);
        backwards.info.min = 1.0;
        backwards.info.max = -1.0;

        assert!(device(vec![backwards]).set_param(0, 0.0).is_ok());
    }

    #[test]
    fn a_scripted_insert_reads_parameters_keyed_by_number() {
        let command = EditCommand::DeviceInsert {
            target: crate::DeviceTarget::Master,
            index: None,
            name: None,
            device: DeviceKind::External(device(vec![param(7, false, false)])),
        };
        // A script is read into a `Value` first, to fill in its aliases.
        let value = serde_json::to_value(&command).unwrap();

        assert_eq!(
            serde_json::from_value::<EditCommand>(value).unwrap(),
            command
        );
    }
}
