//! The normalized project state: flat ID-keyed registries that reference each other only by
//! typed ID.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use imbl::OrdMap;
use serde::{Deserialize, Serialize};

use crate::{
    AssetId, Chain, ChainId, ClipId, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, GroupId,
    MidiClip, ModelError, PartNumber, PlacementId, SubTrackId, TempoMap, TickRange, TimeSignature,
    TimeSignatureMap, TrackId,
};

/// Version written to `project.json`. `daw-core` opens only this version, so bump it whenever
/// an older file would no longer be valid.
pub const SCHEMA_VERSION: u32 = 18;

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
    /// The chains of every container.
    pub chains: OrdMap<ChainId, Chain>,
    /// The tracks by ID.
    pub tracks: OrdMap<TrackId, Track>,
    /// The extra rows of every track.
    pub sub_tracks: OrdMap<SubTrackId, SubTrack>,
    /// The groups by ID.
    pub groups: OrdMap<GroupId, Group>,
    /// Display order: the loose tracks and the groups. Each group orders its own tracks.
    pub layout: Vec<LayoutItem>,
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
            chains: OrdMap::new(),
            tracks: OrdMap::new(),
            sub_tracks: OrdMap::new(),
            groups: OrdMap::new(),
            layout: Vec::new(),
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

    /// Every track in display order, a group's tracks in the group's place.
    #[must_use]
    pub fn tracks_in_order(&self) -> Vec<TrackId> {
        let mut tracks = Vec::with_capacity(self.tracks.len());
        for item in &self.layout {
            match item {
                LayoutItem::Track(track) => tracks.push(*track),
                LayoutItem::Group(group) => {
                    if let Some(group) = self.groups.get(group) {
                        tracks.extend_from_slice(&group.tracks);
                    }
                }
            }
        }
        tracks
    }

    /// The group that lists `track`.
    #[must_use]
    pub fn group_of(&self, track: TrackId) -> Option<GroupId> {
        self.groups
            .iter()
            .find(|(_, group)| group.tracks.contains(&track))
            .map(|(id, _)| *id)
    }

    /// Where the output of `channel` really goes, `None` being the master.
    #[must_use]
    pub fn output_of(&self, channel: MixerChannel) -> Option<MixerChannel> {
        let output = match channel {
            MixerChannel::Track(id) => self.tracks.get(&id)?.output,
            MixerChannel::Group(id) => self.groups.get(&id)?.output,
        };
        match (output, channel) {
            (OutputTarget::Bus(bus), _) => Some(MixerChannel::Track(bus)),
            (OutputTarget::Parent, MixerChannel::Track(track)) => {
                self.group_of(track).map(MixerChannel::Group)
            }
            (OutputTarget::Parent, MixerChannel::Group(_)) => None,
        }
    }

    /// The track that lists `sub_track`.
    #[must_use]
    pub fn track_of_sub_track(&self, sub_track: SubTrackId) -> Option<TrackId> {
        self.tracks
            .iter()
            .find(|(_, track)| track.sub_tracks.contains(&sub_track))
            .map(|(id, _)| *id)
    }

    /// The rows of `track` whose clips are heard, `None` being the main row. This is the only
    /// place the mute and solo rule of rows lives. With no solo, the main row and every unmuted
    /// sub-track play. With a solo, only soloed sub-tracks that are not muted play. The track's
    /// own mute and solo are a separate matter.
    #[must_use]
    pub fn rows_playing(&self, track: TrackId) -> BTreeSet<Option<SubTrackId>> {
        let Some(track) = self.tracks.get(&track) else {
            return BTreeSet::new();
        };
        let rows = || {
            track
                .sub_tracks
                .iter()
                .filter_map(|id| Some((*id, self.sub_tracks.get(id)?)))
        };
        let soloing = rows().any(|(_, row)| row.solo);
        let main = (!soloing).then_some(None);
        let heard = rows()
            .filter(|(_, row)| !row.mute && (row.solo || !soloing))
            .map(|(id, _)| Some(id));
        main.into_iter().chain(heard).collect()
    }

    /// The parts the instruments of `track` play, in the order of its chains, each once. A
    /// plain instrument plays part 1, and an audio track plays none. Mute, solo and bypass make
    /// no difference: they silence the sound, not the notes.
    #[must_use]
    pub fn parts_played(&self, track: TrackId) -> Vec<PartNumber> {
        let Some(track) = self.tracks.get(&track) else {
            return Vec::new();
        };
        if track.kind != TrackKind::Instrument {
            return Vec::new();
        }
        let first = track.device_chain.first();
        let instrument = first.and_then(|id| self.devices.get(id));
        let container = match instrument.map(|device| &device.kind) {
            Some(DeviceKind::Container(found)) if found.category == DeviceCategory::Generator => {
                found
            }
            _ => return vec![PartNumber::FIRST],
        };
        let mut parts = Vec::new();
        for chain in &container.chains {
            if let Some(part) = self.chains.get(chain).and_then(|chain| chain.part)
                && !parts.contains(&part)
            {
                parts.push(part);
            }
        }
        parts
    }

    /// The chain that lists `device`: the master's, a track's, a group's or a container's.
    #[must_use]
    pub fn chain_owner(&self, device: DeviceId) -> Option<DeviceTarget> {
        if self.master.device_chain.contains(&device) {
            return Some(DeviceTarget::Master);
        }
        let track = self
            .tracks
            .iter()
            .find(|(_, track)| track.device_chain.contains(&device))
            .map(|(id, _)| DeviceTarget::Track(*id));
        let group = || {
            self.groups
                .iter()
                .find(|(_, group)| group.device_chain.contains(&device))
                .map(|(id, _)| DeviceTarget::Group(*id))
        };
        track.or_else(group).or_else(|| {
            self.chains
                .iter()
                .find(|(_, chain)| chain.devices.contains(&device))
                .map(|(id, _)| DeviceTarget::Chain(*id))
        })
    }

    /// The container that lists `chain`.
    #[must_use]
    pub fn container_of(&self, chain: ChainId) -> Option<DeviceId> {
        self.devices
            .iter()
            .find(|(_, device)| {
                matches!(&device.kind, DeviceKind::Container(found) if found.chains.contains(&chain))
            })
            .map(|(id, _)| *id)
    }

    /// The track `device` is on, however deep in containers. `None` on the master and on a group.
    #[must_use]
    pub fn track_of_device(&self, mut device: DeviceId) -> Option<TrackId> {
        loop {
            match self.chain_owner(device)? {
                DeviceTarget::Track(track) => return Some(track),
                DeviceTarget::Master | DeviceTarget::Group(_) => return None,
                DeviceTarget::Chain(chain) => device = self.container_of(chain)?,
            }
        }
    }

    /// The part played by the chain of the track's own instrument container that `device` is
    /// in, however deep. `None` for a device outside that container.
    #[must_use]
    pub fn part_of_device(&self, mut device: DeviceId) -> Option<PartNumber> {
        let mut part = None;
        // Only the outermost container's chains have parts that count.
        while let DeviceTarget::Chain(chain) = self.chain_owner(device)? {
            part = self.chains.get(&chain)?.part;
            device = self.container_of(chain)?;
        }
        part
    }

    /// The parts of `clip` that nothing on `track` plays.
    #[must_use]
    pub fn parts_not_played(&self, track: TrackId, clip: &MidiClip) -> Vec<PartNumber> {
        let played = self.parts_played(track);
        let numbers = clip.parts.keys().copied();
        numbers.filter(|part| !played.contains(part)).collect()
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
    /// The sub-track of that track it is on, or `None` for the main row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_track: Option<SubTrackId>,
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
    /// A track's group, or the master when it has none. A group's is the master.
    Parent,
    /// A bus track.
    Bus(TrackId),
}

impl fmt::Display for OutputTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputTarget::Parent => f.write_str("parent"),
            OutputTarget::Bus(track) => track.fmt(f),
        }
    }
}

impl FromStr for OutputTarget {
    type Err = std::num::ParseIntError;

    /// `parent`, or a track ID for a bus.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "parent" {
            return Ok(OutputTarget::Parent);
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
    /// Its extra rows of clips, top to bottom. They play through the track's devices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_tracks: Vec<SubTrackId>,
}

/// An extra row of clips under a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubTrack {
    /// The name shown to the user.
    pub name: String,
    /// Whether the row is silenced.
    pub mute: bool,
    /// Whether only soloed rows of the track are heard, this one among them.
    pub solo: bool,
    /// The row's volume, on top of the track's. Only the clips of an audio track's rows are
    /// scaled by it: an instrument track's rows share one instrument.
    pub gain_db: f32,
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
            sub_tracks: Vec::new(),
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

/// Several tracks listed together, with their own fader, effects and output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    /// The name shown to the user.
    pub name: String,
    /// Fader level in dB.
    pub gain_db: f32,
    /// Pan from -1.0 (left) to 1.0 (right).
    pub pan: f32,
    /// Whether the group's channel is silenced.
    pub mute: bool,
    /// Whether the group is soloed.
    pub solo: bool,
    /// Its effects, in processing order.
    pub device_chain: Vec<DeviceId>,
    /// Where its signal goes.
    pub output: OutputTarget,
    /// Its tracks, top to bottom.
    pub tracks: Vec<TrackId>,
}

impl Group {
    /// An empty group at unity gain, panned to the centre, going to the master.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            device_chain: Vec::new(),
            output: OutputTarget::Parent,
            tracks: Vec::new(),
        }
    }
}

/// One top-level entry of the track list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutItem {
    /// A track in no group.
    Track(TrackId),
    /// A group, with the tracks it lists.
    Group(GroupId),
}

/// A track or a group as a node of the routing graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerChannel {
    /// A track.
    Track(TrackId),
    /// A group.
    Group(GroupId),
}

impl FromStr for MixerChannel {
    type Err = std::num::ParseIntError;

    /// `group:` and an ID, or a track ID.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(group) = text.strip_prefix("group:") {
            return group.parse().map(MixerChannel::Group);
        }
        text.parse().map(MixerChannel::Track)
    }
}

impl fmt::Display for MixerChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MixerChannel::Track(id) => write!(f, "track {id}"),
            MixerChannel::Group(id) => write!(f, "group {id}"),
        }
    }
}

/// Where a device lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTarget {
    /// A track's chain.
    Track(TrackId),
    /// The master's chain.
    Master,
    /// A group's chain.
    Group(GroupId),
    /// One chain of a container.
    Chain(ChainId),
}

impl FromStr for DeviceTarget {
    type Err = std::num::ParseIntError;

    /// `master`, `group:` or `chain:` and an ID, or a track ID.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "master" {
            return Ok(DeviceTarget::Master);
        }
        if let Some(chain) = text.strip_prefix("chain:") {
            return chain.parse().map(DeviceTarget::Chain);
        }
        if let Some(group) = text.strip_prefix("group:") {
            return group.parse().map(DeviceTarget::Group);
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
/// A copy of one track's or group's signal going to a bus.
pub struct SendEdge {
    /// The sender.
    pub from: MixerChannel,
    /// The receiving bus.
    pub to_bus: TrackId,
    /// The level of the copy in dB.
    pub gain_db: f32,
    /// Whether the copy is taken before the fader.
    pub pre_fader: bool,
}

/// What feeds a side input. The master cannot: everything it holds comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidechainSource {
    /// A track.
    Track(TrackId),
    /// A group.
    Group(GroupId),
    /// One chain of a container.
    Chain(ChainId),
}

impl FromStr for SidechainSource {
    type Err = std::num::ParseIntError;

    /// `group:` or `chain:` and an ID, or a track ID.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(chain) = text.strip_prefix("chain:") {
            return chain.parse().map(SidechainSource::Chain);
        }
        text.parse::<MixerChannel>().map(SidechainSource::from)
    }
}

impl From<MixerChannel> for SidechainSource {
    fn from(channel: MixerChannel) -> Self {
        match channel {
            MixerChannel::Track(id) => SidechainSource::Track(id),
            MixerChannel::Group(id) => SidechainSource::Group(id),
        }
    }
}

impl fmt::Display for SidechainSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SidechainSource::Track(id) => write!(f, "track {id}"),
            SidechainSource::Group(id) => write!(f, "group {id}"),
            SidechainSource::Chain(id) => write!(f, "chain {id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A signal fed to a plugin's side input.
pub struct SidechainEdge {
    /// What feeds it.
    pub from: SidechainSource,
    /// Whether the signal is taken before the source's fader.
    pub pre_fader: bool,
    /// The device fed.
    pub to_device: DeviceId,
    /// The input's index among the plugin's audio inputs, the main one included.
    pub port: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_tracks_are_listed_and_routed_through_their_group() {
        let mut state = ProjectState::new(DEFAULT_SAMPLE_RATE, DEFAULT_BPM).unwrap();
        let [loose, grouped, bussed, bus] = [1, 2, 3, 4].map(TrackId::new);
        let group = GroupId::new(5);
        for id in [loose, grouped, bussed, bus] {
            let track = Track::new(id.to_string(), OutputTarget::Parent);
            state.tracks.insert(id, track);
        }
        state.tracks.get_mut(&bussed).unwrap().output = OutputTarget::Bus(bus);
        let mut found = Group::new("Group 1".to_owned());
        found.tracks = vec![grouped, bussed];
        state.groups.insert(group, found);
        state.layout = vec![
            LayoutItem::Track(bus),
            LayoutItem::Group(group),
            LayoutItem::Track(loose),
        ];

        assert_eq!(state.tracks_in_order(), [bus, grouped, bussed, loose]);
        assert_eq!(state.group_of(grouped), Some(group));
        assert_eq!(state.group_of(loose), None);
        let output = |id| state.output_of(MixerChannel::Track(id));
        assert_eq!(output(grouped), Some(MixerChannel::Group(group)));
        assert_eq!(output(bussed), Some(MixerChannel::Track(bus)));
        assert_eq!(output(loose), None);
        assert_eq!(state.output_of(MixerChannel::Group(group)), None);
        assert_eq!("group:5".parse(), Ok(DeviceTarget::Group(group)));
        assert_eq!("group:5".parse(), Ok(MixerChannel::Group(group)));
        assert_eq!("2".parse(), Ok(MixerChannel::Track(grouped)));
        assert!("master".parse::<MixerChannel>().is_err());
        assert_eq!("parent".parse(), Ok(OutputTarget::Parent));
        assert!("master".parse::<OutputTarget>().is_err());
    }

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
    use crate::{GainParams, StockDevice, Tick};

    #[test]
    fn a_device_is_found_in_its_chain_however_deep() {
        use crate::device::{Chain, Container, DeviceInstance};

        let mut state = ProjectState::new(48_000, 120.0).expect("a valid project");
        let [top, on_master, in_chain, nested, deepest] = [1, 2, 3, 4, 5].map(DeviceId::new);
        let [outer, inner] = [1, 2].map(ChainId::new);
        let track = TrackId::new(1);

        state.master.device_chain.push(on_master);
        let mut found = Track::new("Keys".to_owned(), OutputTarget::Parent);
        found.kind = TrackKind::Instrument;
        found.device_chain.push(top);
        state.tracks.insert(track, found);
        let container = |id, chain| DeviceInstance {
            id,
            name: "Container".to_owned(),
            bypassed: false,
            kind: DeviceKind::Container(Container {
                category: DeviceCategory::Generator,
                chains: vec![chain],
            }),
        };
        state.devices.insert(top, container(top, outer));
        state.devices.insert(nested, container(nested, inner));
        let mut chain = Chain::new("Bass".to_owned());
        chain.part = Some(PartNumber::FIRST);
        chain.devices = vec![in_chain, nested];
        state.chains.insert(outer, chain);
        let mut chain = Chain::new("Deep".to_owned());
        chain.devices = vec![deepest];
        state.chains.insert(inner, chain);

        assert_eq!(state.chain_owner(on_master), Some(DeviceTarget::Master));
        assert_eq!(state.chain_owner(top), Some(DeviceTarget::Track(track)));
        assert_eq!(state.chain_owner(deepest), Some(DeviceTarget::Chain(inner)));
        assert_eq!(state.container_of(inner), Some(nested));
        assert_eq!(state.track_of_device(on_master), None);
        for device in [top, in_chain, deepest] {
            assert_eq!(state.track_of_device(device), Some(track));
        }
        assert_eq!(state.part_of_device(top), None);
        assert_eq!(state.part_of_device(deepest), Some(PartNumber::FIRST));
    }

    #[test]
    fn a_track_plays_the_parts_of_its_chains() {
        let mut state = ProjectState::new(DEFAULT_SAMPLE_RATE, DEFAULT_BPM).unwrap();
        let track_id = TrackId::new(state.allocate_id());
        let mut track = Track::new("Keys".to_owned(), OutputTarget::Parent);
        state.tracks.insert(track_id, track.clone());
        assert_eq!(state.parts_played(track_id), []);

        track.kind = TrackKind::Instrument;
        state.tracks.insert(track_id, track.clone());
        assert_eq!(state.parts_played(track_id), [PartNumber::FIRST]);

        let part = |number: &str| number.parse::<PartNumber>().unwrap();
        let chains = ["3", "1", "3"].map(|number| {
            let id = ChainId::new(state.allocate_id());
            let mut chain = Chain::new("chain".to_owned());
            chain.part = Some(part(number));
            chain.mute = true;
            state.chains.insert(id, chain);
            id
        });
        let container = DeviceId::new(state.allocate_id());
        let kind = DeviceKind::Container(crate::Container {
            category: DeviceCategory::Generator,
            chains: chains.to_vec(),
        });
        let instance = DeviceInstance {
            id: container,
            name: "container".to_owned(),
            bypassed: false,
            kind,
        };
        state.devices.insert(container, instance);
        track.device_chain = vec![container];
        state.tracks.insert(track_id, track);
        assert_eq!(state.parts_played(track_id), [part("3"), part("1")]);
    }

    #[test]
    fn mute_and_solo_say_which_rows_play() {
        let [first, second] = [2, 3].map(SubTrackId::new);
        let (main, a, b) = (None, Some(first), Some(second));
        // (mute, solo) of the two sub-tracks, and the rows heard.
        type Case = ([(bool, bool); 2], Vec<Option<SubTrackId>>);
        let cases: [Case; 7] = [
            ([(false, false), (false, false)], vec![main, a, b]),
            ([(true, false), (false, false)], vec![main, b]),
            ([(false, true), (false, false)], vec![a]),
            ([(true, true), (false, false)], vec![]),
            ([(false, true), (false, true)], vec![a, b]),
            ([(true, true), (false, true)], vec![b]),
            ([(true, false), (true, false)], vec![main]),
        ];
        for (rows, heard) in cases {
            let mut state = ProjectState::new(DEFAULT_SAMPLE_RATE, DEFAULT_BPM).unwrap();
            let track_id = TrackId::new(1);
            let mut track = Track::new("Keys".to_owned(), OutputTarget::Parent);
            for (id, (mute, solo)) in [first, second].into_iter().zip(rows) {
                let name = id.to_string();
                let gain_db = 0.0;
                state.sub_tracks.insert(
                    id,
                    SubTrack {
                        name,
                        mute,
                        solo,
                        gain_db,
                    },
                );
                track.sub_tracks.push(id);
            }
            state.tracks.insert(track_id, track);
            assert_eq!(
                state.rows_playing(track_id),
                heard.iter().copied().collect(),
                "{rows:?}"
            );
            assert_eq!(state.track_of_sub_track(second), Some(track_id));
        }
    }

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
            parts: Default::default(),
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
        let mut track_data = Track::new("Drums".into(), OutputTarget::Parent);
        track_data.device_chain.push(device);
        state.tracks.insert(track, track_data);
        state.layout.push(LayoutItem::Track(track));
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
