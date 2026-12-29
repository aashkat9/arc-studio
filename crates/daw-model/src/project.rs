//! The normalized project state: flat ID-keyed registries that reference each other only by
//! typed ID.

use std::fmt;
use std::str::FromStr;

use imbl::OrdMap;
use serde::{Deserialize, Serialize};

use crate::{
    AssetId, ClipId, DeviceId, DeviceInstance, MidiClip, ModelError, PlacementId, TempoMap,
    TickRange, TimeSignature, TimeSignatureMap, TrackId,
};

/// Version written to `project.json`. `daw-core` opens only this version, so bump it whenever
/// an older file would no longer be valid.
pub const SCHEMA_VERSION: u32 = 12;

/// The sample rate of a new project, in Hz.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// The sample rates a project may have, in Hz. A far higher one asks a render for more memory
/// than there is.
pub const SAMPLE_RATE_RANGE: std::ops::RangeInclusive<u32> = 8_000..=384_000;
/// The tempo of a new project.
pub const DEFAULT_BPM: f64 = 120.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A whole project. This is what a project file stores.
pub struct ProjectState {
    /// The layout version of this data.
    pub schema_version: u32,
    /// The next unused ID. One counter serves every registry, so an ID is unique project-wide.
    pub next_id: u64,
    /// The rate the project renders at, in Hz.
    pub project_sample_rate: u32,
    /// Tempo changes over time.
    pub tempo_map: TempoMap,
    /// Time signature changes over time.
    pub time_signatures: TimeSignatureMap,
    // The registries are persistent maps: cloning the project, which every undo step does,
    // shares them instead of copying, and comparing a clone after one edit skips what is
    // still shared. A std map cannot do either. Skipping shared parts means a NaN inside one
    // would compare equal to itself, so no registry value may be non-finite. The project
    // check in `daw-core` refuses every such value.
    /// The imported audio files.
    pub assets: OrdMap<AssetId, Asset>,
    /// Stretches of the assets.
    pub clips: OrdMap<ClipId, Clip>,
    /// Clips placed on tracks.
    pub placements: OrdMap<PlacementId, Placement>,
    /// The devices in every chain.
    pub devices: OrdMap<DeviceId, DeviceInstance>,
    /// The tracks by ID.
    pub tracks: OrdMap<TrackId, Track>,
    /// Display order of `tracks`.
    pub track_order: Vec<TrackId>,
    /// The output everything ends up in.
    pub master: MasterTrack,
    /// Sends between tracks.
    pub routing: RoutingGraph,
}

impl ProjectState {
    /// An empty project with a constant tempo and 4/4.
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::InvalidSampleRate`] for a rate outside [`SAMPLE_RATE_RANGE`] and
    /// [`ModelError::InvalidBpm`] unless `bpm` is finite and above zero.
    pub fn new(project_sample_rate: u32, bpm: f64) -> Result<Self, ModelError> {
        if !SAMPLE_RATE_RANGE.contains(&project_sample_rate) {
            return Err(ModelError::InvalidSampleRate(project_sample_rate));
        }
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            next_id: 1,
            project_sample_rate,
            tempo_map: TempoMap::constant(bpm)?,
            time_signatures: TimeSignatureMap::constant(TimeSignature::new(4, 4)?),
            assets: OrdMap::new(),
            clips: OrdMap::new(),
            placements: OrdMap::new(),
            devices: OrdMap::new(),
            tracks: OrdMap::new(),
            track_order: Vec::new(),
            master: MasterTrack::default(),
            routing: RoutingGraph::default(),
        })
    }

    /// Hands out the next unused ID.
    ///
    /// # Panics
    ///
    /// When all 64 bits of IDs are used up.
    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .expect("the 64-bit id space is never exhausted");
        id
    }
}

/// An imported audio file. Immutable once registered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    /// The key of the audio file in the project file: `/`-separated, like a relative path.
    pub path: String,
    /// Frames per second.
    pub sample_rate: u32,
    /// Samples per frame.
    pub channels: u16,
    /// The length in frames.
    pub frames: u64,
    /// Lowercase hex SHA-256 of the file's bytes.
    pub sha256: String,
}

/// What a placement plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clip {
    /// A stretch of an imported audio file.
    Audio(AudioClip),
    /// Notes and controller changes.
    Midi(MidiClip),
    /// A placeholder that makes no sound.
    Empty(EmptyClip),
}

impl Clip {
    /// The audio clip, if this is one.
    #[must_use]
    pub fn as_audio(&self) -> Option<&AudioClip> {
        match self {
            Clip::Audio(clip) => Some(clip),
            Clip::Midi(_) | Clip::Empty(_) => None,
        }
    }

    /// The MIDI clip, if this is one.
    #[must_use]
    pub fn as_midi(&self) -> Option<&MidiClip> {
        match self {
            Clip::Midi(clip) => Some(clip),
            Clip::Audio(_) | Clip::Empty(_) => None,
        }
    }
}

/// A slice of an asset. Offsets are in source frames (samples per channel), not ticks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioClip {
    /// The audio it plays.
    pub asset: AssetId,
    /// The first frame of the audio that plays.
    pub source_start: u64,
    /// How many frames play.
    pub source_length: u64,
    /// Gain in dB.
    pub gain_db: f32,
}

/// The contents of a placeholder clip: only how long it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyClip {
    /// The length in project-rate samples, since there is no file whose rate it could use.
    pub length_samples: u64,
}

/// One use of a clip on a track. Several placements may share a clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    /// The clip that plays.
    pub clip: ClipId,
    /// The track it is on.
    pub track: TrackId,
    /// Where it starts and ends.
    pub range: TickRange,
    /// Where this placement starts inside its clip, in project-rate samples after the clip's
    /// own start. The engine plays assets already resampled to the project rate, so counting
    /// in that unit keeps a cut's two halves joined to the sample. Trimming a placement's
    /// left edge or cutting it moves this, so each placement can show a different part of a
    /// shared clip.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub source_offset_samples: u64,
    /// Where this placement starts inside a MIDI clip, in ticks after the clip's own start.
    /// Notes are placed in ticks, so a sample offset would drift when the tempo changes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub source_offset_ticks: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// Where a track's signal goes.
pub enum OutputTarget {
    #[default]
    /// The master output.
    Master,
    /// A bus track.
    Bus(TrackId),
}

impl fmt::Display for OutputTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputTarget::Master => f.write_str("master"),
            OutputTarget::Bus(track) => track.fmt(f),
        }
    }
}

impl FromStr for OutputTarget {
    type Err = std::num::ParseIntError;

    /// `master`, or a track ID for a bus.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "master" {
            return Ok(OutputTarget::Master);
        }
        text.parse().map(OutputTarget::Bus)
    }
}

/// Fader range shared by tracks, the master, clips and sends, in dB, as `(min, max)`.
pub const GAIN_DB_RANGE: (f32, f32) = (-100.0, 24.0);
/// Pan range, from hard left to hard right, as `(min, max)`.
pub const PAN_RANGE: (f32, f32) = (-1.0, 1.0);

/// What a track is for, fixed when it is added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// Plays audio clips and takes a sound card input. Buses are audio tracks.
    #[default]
    Audio,
    /// Plays MIDI clips through a synth.
    Instrument,
}

impl TrackKind {
    /// Whether a track of this kind may hold `clip`. A placeholder goes on either.
    #[must_use]
    pub fn accepts(self, clip: &Clip) -> bool {
        match clip {
            Clip::Audio(_) => self == TrackKind::Audio,
            Clip::Midi(_) => self == TrackKind::Instrument,
            Clip::Empty(_) => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A track: its mixer settings, devices and routing.
pub struct Track {
    /// The name shown to the user.
    pub name: String,
    /// Audio or instrument.
    pub kind: TrackKind,
    /// Fader level in dB.
    pub gain_db: f32,
    /// Pan from -1.0 (left) to 1.0 (right).
    pub pan: f32,
    /// Whether the track is silenced.
    pub mute: bool,
    /// Whether the track is soloed.
    pub solo: bool,
    /// Ordered insert chain. This is the only place device order is stored.
    pub device_chain: Vec<DeviceId>,
    /// Where its signal goes.
    pub output: OutputTarget,
    /// The sound card input channels that feed this track, for monitoring and recording.
    /// `None` means the track has no input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<TrackInput>,
    #[serde(default, skip_serializing_if = "MonitorMode::is_auto")]
    /// When its input is heard.
    pub monitor: MonitorMode,
}

/// Which input channels of the sound card feed a track. Channels count from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackInput {
    /// The first input channel, from 0.
    pub first_channel: u16,
    /// Two channels (`first_channel` and the next one) as left and right. Otherwise one channel
    /// feeds both sides.
    #[serde(default)]
    pub stereo: bool,
}

impl TrackInput {
    /// How many device channels the input uses: one or two.
    #[must_use]
    pub fn channel_count(&self) -> usize {
        if self.stereo { 2 } else { 1 }
    }
}

/// When a track plays its live input through its own chain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorMode {
    /// Never: the input is only recorded.
    Off,
    /// While the track is armed and the transport is stopped or recording. While the project
    /// plays without recording, the track's clips are heard instead.
    #[default]
    Auto,
    /// Always, whether the track is armed or not. The track's clips are not heard.
    On,
}

impl MonitorMode {
    pub(crate) fn is_auto(&self) -> bool {
        *self == MonitorMode::Auto
    }
}

impl Track {
    /// An audio track at unity gain, panned to the centre, with no devices or input.
    #[must_use]
    pub fn new(name: String, output: OutputTarget) -> Self {
        Self {
            name,
            kind: TrackKind::Audio,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            device_chain: Vec::new(),
            output,
            input: None,
            monitor: MonitorMode::Auto,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// The master output's settings.
pub struct MasterTrack {
    /// Fader level in dB.
    pub gain_db: f32,
    /// Whether the output is silenced.
    pub mute: bool,
    /// Its devices, in processing order.
    pub device_chain: Vec<DeviceId>,
}

/// Where a device lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTarget {
    /// A track's chain.
    Track(TrackId),
    /// The master's chain.
    Master,
}

impl FromStr for DeviceTarget {
    type Err = std::num::ParseIntError;

    /// `master`, or a track ID.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "master" {
            return Ok(DeviceTarget::Master);
        }
        text.parse().map(DeviceTarget::Track)
    }
}

/// Auxiliary routing only. Serial device order and the main track output are stored on the
/// tracks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingGraph {
    /// The sends.
    pub sends: Vec<SendEdge>,
    /// The sidechain feeds.
    pub sidechains: Vec<SidechainEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A copy of one track's signal going to a bus.
pub struct SendEdge {
    /// The sending track.
    pub from_track: TrackId,
    /// The receiving bus.
    pub to_bus: TrackId,
    /// The level of the copy in dB.
    pub gain_db: f32,
    /// Whether the copy is taken before the fader.
    pub pre_fader: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A track's signal fed to a device's side input.
pub struct SidechainEdge {
    /// The track that feeds.
    pub from_track: TrackId,
    /// The device fed.
    pub to_device: DeviceId,
    /// Which of its side inputs.
    pub port: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_project_takes_only_a_sample_rate_in_range() {
        for rate in [*SAMPLE_RATE_RANGE.start(), *SAMPLE_RATE_RANGE.end()] {
            assert!(ProjectState::new(rate, DEFAULT_BPM).is_ok());
        }
        for rate in [
            0,
            *SAMPLE_RATE_RANGE.start() - 1,
            *SAMPLE_RATE_RANGE.end() + 1,
        ] {
            assert_eq!(
                ProjectState::new(rate, DEFAULT_BPM).unwrap_err(),
                ModelError::InvalidSampleRate(rate)
            );
        }
    }
    use crate::{DeviceKind, GainParams, StockDevice, Tick};

    #[test]
    fn each_kind_accepts_its_own_clips() {
        let audio = Clip::Audio(AudioClip {
            asset: AssetId::new(1),
            source_start: 0,
            source_length: 1,
            gain_db: 0.0,
        });
        let midi = Clip::Midi(MidiClip {
            grown_from: None,
            length: Tick(960),
            notes: Default::default(),
            controllers: Vec::new(),
        });
        let empty = Clip::Empty(EmptyClip { length_samples: 1 });

        assert!(TrackKind::Audio.accepts(&audio) && !TrackKind::Instrument.accepts(&audio));
        assert!(TrackKind::Instrument.accepts(&midi) && !TrackKind::Audio.accepts(&midi));
        assert!(TrackKind::Audio.accepts(&empty) && TrackKind::Instrument.accepts(&empty));
    }

    fn populated() -> ProjectState {
        let mut state = ProjectState::new(DEFAULT_SAMPLE_RATE, DEFAULT_BPM).unwrap();
        state.tempo_map.set(Tick(3_840), 90.0).unwrap();
        let track = TrackId::new(state.allocate_id());
        let device = DeviceId::new(state.allocate_id());
        let mut track_data = Track::new("Drums".into(), OutputTarget::Master);
        track_data.device_chain.push(device);
        state.tracks.insert(track, track_data);
        state.track_order.push(track);
        state.devices.insert(
            device,
            DeviceInstance {
                id: device,
                name: "Gain".into(),
                bypassed: false,
                kind: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
            },
        );
        state
    }

    #[test]
    fn project_state_survives_a_json_round_trip() {
        let state = populated();

        let json = serde_json::to_string(&state).unwrap();
        let back: ProjectState = serde_json::from_str(&json).unwrap();

        assert_eq!(back, state);
    }

    #[test]
    fn serializing_twice_gives_identical_bytes() {
        let state = populated();

        let first = serde_json::to_vec_pretty(&state).unwrap();
        let second = serde_json::to_vec_pretty(&state).unwrap();

        assert_eq!(first, second);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let mut value = serde_json::to_value(populated()).unwrap();
        value["surprise"] = serde_json::json!(1);

        assert!(serde_json::from_value::<ProjectState>(value).is_err());
    }

    #[test]
    fn allocated_ids_are_unique_and_never_zero() {
        let mut state = populated();

        let a = state.allocate_id();
        let b = state.allocate_id();

        assert!(a > 0 && b > a);
    }

    #[test]
    fn new_rejects_a_zero_sample_rate() {
        assert!(ProjectState::new(0, 120.0).is_err());
    }
}
