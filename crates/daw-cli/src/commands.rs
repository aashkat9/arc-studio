//! The clap definitions. Every project edit is one leaf subcommand that maps onto one
//! `EditCommand`; the model crate itself knows nothing about clap.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use daw_core::catalog_plugin;
use daw_model::{
    ChainId, ClipId, DEFAULT_BPM, DEFAULT_SAMPLE_RATE, DeviceCategory, DeviceId, DeviceKind,
    DeviceTarget, DrumKit, EditCommand, ExternalDevice, GainParams, GroupId, MixerChannel,
    MonitorMode, NoteId, OutputTarget, ParamId, ParametricEqParams, PartNumber, PlacementId,
    PluginFormat, SidechainSource, StockDevice, SubTrackId, SynthParams, Tick, TrackId, TrackInput,
    TrackKind,
};

/// The environment variable that names the project file. A test checks it matches
/// `brand::CLI_NAME`, because clap needs it as a literal.
pub const PROJECT_ENV: &str = "ARC_PROJECT";

#[derive(Debug, Parser)]
#[command(
    name = daw_model::brand::CLI_NAME,
    version,
    about = "Edit a project without the GUI"
)]
pub struct Cli {
    /// The project file
    #[arg(short, long, env = PROJECT_ENV, global = true)]
    pub project: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a new, empty project file
    New {
        #[arg(long, default_value_t = DEFAULT_SAMPLE_RATE)]
        sample_rate: u32,
        #[arg(long, default_value_t = DEFAULT_BPM)]
        bpm: f64,
    },
    /// Print the project. Read-only, so it works while the GUI has the project open
    Inspect {
        /// Print the full project.json instead of a summary
        #[arg(long)]
        json: bool,
    },
    /// Run a JSON script of commands, all or nothing
    ///
    /// The script is an array of command objects such as
    /// {"cmd":"track_add","name":"Drums","bind":"$drums"}. A "bind" names the ID the command
    /// creates, and any later string value equal to that name is replaced by the ID. Every
    /// other string starting with "$" is read as an alias; write "$$" for a literal "$" (so
    /// "$$cash" stores "$cash"). {"cmd":"undo"} and {"cmd":"redo"} step
    /// through this script's own history. If any entry fails, nothing is saved.
    Batch {
        script: PathBuf,
        /// Go ahead even when the script leaves something that others use disconnected
        #[arg(long)]
        force: bool,
    },
    /// Render the whole project to a 32-bit float stereo WAV. Read-only, so it works while the
    /// GUI has the project open
    Render {
        /// The WAV file to write
        #[arg(long)]
        out: PathBuf,
        /// Load no third-party plugins: the file is rendered without them
        #[arg(long)]
        no_plugins: bool,
    },
    /// Write a MIDI clip to a .mid file. Read-only, like `render`. A clip with several parts gets
    /// one track for each, named after its instrument
    ExportMidi {
        clip: ClipId,
        /// The .mid file to write
        out: PathBuf,
        /// The track whose instruments name the parts. The first one the clip is on when left out
        #[arg(long)]
        track: Option<TrackId>,
    },
    /// Play the project through the sound card. Read-only, so it works while the GUI has the
    /// project open. Press Ctrl+C to stop
    Play {
        /// Start at this tick
        #[arg(long, default_value_t = 0)]
        from: u64,
        /// Repeat a range of ticks, written START..END
        #[arg(long = "loop", value_name = "START..END")]
        loop_range: Option<String>,
        /// The audio host, such as `alsa`, `pipewire` or `wasapi`
        #[arg(long)]
        host: Option<String>,
        /// The output device's name, from `devices`
        #[arg(long)]
        device: Option<String>,
        /// Frames per sound card buffer
        #[arg(long, default_value_t = 128)]
        buffer: u32,
        /// Load no third-party plugins: they are left out of playback
        #[arg(long)]
        no_plugins: bool,
    },
    /// Record the armed tracks from the sound card input, adding the takes to the project.
    /// Press Enter to stop, or pass --seconds. Each track needs an input: see `track input`
    Record {
        /// A track to record. Repeat the flag for more tracks
        #[arg(long = "track", required = true)]
        tracks: Vec<TrackId>,
        /// Start at this tick
        #[arg(long, default_value_t = 0)]
        from: u64,
        /// Stop after this many seconds instead of waiting for Enter
        #[arg(long)]
        seconds: Option<f64>,
        /// The audio host, such as `alsa`, `pipewire` or `wasapi`
        #[arg(long)]
        host: Option<String>,
        /// The output device's name, from `devices`
        #[arg(long)]
        device: Option<String>,
        /// The input device's name, from `devices --input`. Defaults to the host's default
        #[arg(long)]
        input_device: Option<String>,
        /// Frames per sound card buffer
        #[arg(long, default_value_t = 128)]
        buffer: u32,
    },
    /// List the output devices, or the input devices with --input. Needs no project
    Devices {
        /// The audio host, such as `alsa`, `pipewire` or `wasapi`
        #[arg(long)]
        host: Option<String>,
        /// List the input devices instead
        #[arg(long)]
        input: bool,
    },
    /// Find and describe the installed plugins. Needs no project
    #[command(subcommand)]
    Plugin(PluginCommands),
    /// Look at the sounds that ship with the app. Needs no project
    #[command(subcommand)]
    Library(LibraryCommands),
    /// Restore the autosave that is newer than the last save, then save it
    Recover {
        /// Set the pending autosaves aside instead, so the project can be edited again without
        /// restoring them
        #[arg(long)]
        discard: bool,
    },
    #[command(flatten)]
    Edit(EditCommands),
}

#[derive(Debug, Subcommand)]
pub enum EditCommands {
    /// Set the tempo from a tick on
    Tempo {
        bpm: f64,
        #[arg(long, default_value_t = Tick(0))]
        at: Tick,
    },
    /// Set the time signature from a tick on
    TimeSignature {
        numerator: u8,
        denominator: u8,
        #[arg(long, default_value_t = Tick(0))]
        at: Tick,
    },
    /// Add, remove, reorder and mix tracks
    #[command(subcommand)]
    Track(TrackCommands),
    /// Mix and process several tracks as one. `device insert group:<ID>` gives a group effects
    #[command(subcommand)]
    Group(GroupCommands),
    /// Add and mix the extra rows of clips under a track. They play through the track's devices
    #[command(subcommand)]
    SubTrack(SubTrackCommands),
    /// Mix the master track
    #[command(subcommand)]
    Master(MasterCommands),
    /// Import and edit clips
    #[command(subcommand)]
    Clip(ClipCommands),
    /// Edit the notes of a MIDI clip
    #[command(subcommand)]
    Note(NoteCommands),
    /// Edit the controller points of a MIDI clip
    #[command(subcommand)]
    Cc(CcCommands),
    /// Move or delete everything one part of a MIDI clip holds
    #[command(subcommand)]
    Part(PartCommands),
    /// Put clips on the timeline
    #[command(subcommand)]
    Place(PlaceCommands),
    /// Add, reorder and set up devices
    #[command(subcommand)]
    Device(DeviceCommands),
    /// Put devices in containers, which hold chains side by side. A container is a device, so
    /// `device bypass`, `rename`, `move` and `remove` work on it too
    #[command(subcommand)]
    Container(ContainerCommands),
    /// Add, remove, reorder and mix the chains of a container
    #[command(subcommand)]
    Chain(ChainCommands),
    /// Route a track or a group to a bus with a send
    #[command(subcommand)]
    Send(SendCommands),
    /// Feed a plugin's side input from a track, group or chain
    #[command(subcommand)]
    Sidechain(SidechainCommands),
}

#[derive(Debug, Subcommand)]
pub enum TrackCommands {
    Add {
        #[arg(long)]
        name: String,
        /// `parent` (the track's group, else the master), or the ID of a track to use as a bus
        #[arg(long, default_value_t = OutputTarget::Parent)]
        output: OutputTarget,
        /// What the track is for
        #[arg(long, value_enum, default_value_t = TrackKindArg::Audio)]
        kind: TrackKindArg,
    },
    Remove {
        track: TrackId,
        /// Go ahead even when other parts of the project use it
        #[arg(long)]
        force: bool,
    },
    Rename {
        track: TrackId,
        name: String,
    },
    /// Move a track to a position, counting from 0. Without `--group` it goes to the top level,
    /// where a group counts as one place; this takes a grouped track out of its group
    Move {
        track: TrackId,
        index: usize,
        /// The group to put the track in, at this position among its tracks
        #[arg(long)]
        group: Option<GroupId>,
    },
    Mixer {
        track: TrackId,
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        pan: Option<f32>,
        #[arg(long)]
        mute: Option<bool>,
        #[arg(long)]
        solo: Option<bool>,
    },
    /// Route a track to `parent` (its group, else the master) or to another track
    Output {
        track: TrackId,
        output: OutputTarget,
    },
    /// Choose the sound card input channels that feed a track, counting from 0
    Input {
        track: TrackId,
        /// The first channel
        #[arg(long, required_unless_present = "none")]
        channel: Option<u16>,
        /// Use this channel and the next one as left and right
        #[arg(long, conflicts_with = "none")]
        stereo: bool,
        /// Remove the track's input
        #[arg(long)]
        none: bool,
    },
    /// Choose when a track plays its input: `off`, `auto` (while armed and not playing) or `on`
    Monitor {
        track: TrackId,
        #[arg(value_enum)]
        mode: MonitorChoice,
    },
}

#[derive(Debug, Subcommand)]
pub enum GroupCommands {
    /// Make a group of these tracks, or an empty one. Prints the group ID
    Add {
        tracks: Vec<TrackId>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Ungroup. The tracks stay where the group was. To delete them too, run `track remove` for
    /// each and `group remove` in one `batch`
    Remove {
        group: GroupId,
        /// Go ahead even when other parts of the project use it
        #[arg(long)]
        force: bool,
    },
    /// Move a group to a position in the top level, counting from 0
    Move {
        group: GroupId,
        index: usize,
    },
    Rename {
        group: GroupId,
        name: String,
    },
    /// Set a group's fader. A setting left out keeps its value
    Mixer {
        group: GroupId,
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        pan: Option<f32>,
        #[arg(long)]
        mute: Option<bool>,
        #[arg(long)]
        solo: Option<bool>,
    },
    /// Route a group to `parent` (the master) or to a bus track
    Output {
        group: GroupId,
        output: OutputTarget,
    },
}

#[derive(Debug, Subcommand)]
pub enum SubTrackCommands {
    /// Add a sub-track under a track. Prints the sub-track ID
    Add {
        track: TrackId,
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove a sub-track. Its clips leave the timeline
    Remove {
        sub_track: SubTrackId,
    },
    /// Move a sub-track to a position under its track, counting from 0
    Move {
        sub_track: SubTrackId,
        index: usize,
    },
    Rename {
        sub_track: SubTrackId,
        name: String,
    },
    /// Set a sub-track's volume, mute and solo. A setting left out keeps its value
    Mixer {
        sub_track: SubTrackId,
        /// Volume in dB, for a sub-track of an audio track
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long)]
        mute: Option<bool>,
        #[arg(long)]
        solo: Option<bool>,
    },
    /// Move overlapping clips to sub-tracks, adding as few as it takes. The track sounds the
    /// same afterwards. Prints the ID of each new sub-track
    Spread {
        track: TrackId,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum MonitorChoice {
    Off,
    Auto,
    On,
}

impl From<MonitorChoice> for MonitorMode {
    fn from(choice: MonitorChoice) -> Self {
        match choice {
            MonitorChoice::Off => MonitorMode::Off,
            MonitorChoice::Auto => MonitorMode::Auto,
            MonitorChoice::On => MonitorMode::On,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum MasterCommands {
    Mixer {
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long)]
        mute: Option<bool>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ClipCommands {
    /// Copy an audio file into the project file and make a clip of it. Prints the clip ID
    Import {
        file: PathBuf,
    },
    /// Make a MIDI clip from a .mid file. Prints the clip ID
    ImportMidi {
        file: PathBuf,
        /// The part of the new clip the file fills. Parts count from 1. A plain instrument
        /// plays part 1, and a chain the part it names
        #[arg(long, default_value_t)]
        part: PartNumber,
    },
    /// Make an empty MIDI clip. Prints the clip ID
    AddMidi {
        /// How long it is, in ticks (960 per quarter note)
        length: Tick,
    },
    /// Change how long a MIDI clip is. Notes past the end are kept but do not play
    SetLength {
        clip: ClipId,
        /// The new length in ticks
        length: Tick,
    },
    /// Limit a clip to a range of its source, in source frames
    Trim {
        clip: ClipId,
        start: u64,
        length: u64,
    },
    Gain {
        clip: ClipId,
        #[arg(allow_negative_numbers = true)]
        gain_db: f32,
    },
    Remove {
        clip: ClipId,
    },
}

#[derive(Debug, Subcommand)]
pub enum NoteCommands {
    /// Add a note. Prints the note ID
    Add {
        clip: ClipId,
        /// Ticks after the clip's start (960 per quarter note)
        start: Tick,
        /// How long it sounds, in ticks
        length: Tick,
        /// The MIDI key, 0 to 127. Middle C is 60
        pitch: u8,
        /// How hard the key is struck, 1 to 127
        #[arg(long, default_value_t = 100)]
        velocity: u8,
        /// The MIDI channel, 0 to 15
        #[arg(long, default_value_t = 0)]
        channel: u8,
        /// The part the note goes in. Parts count from 1. A plain instrument plays part 1, and
        /// a chain the part it names
        #[arg(long, default_value_t)]
        part: PartNumber,
    },
    /// Change a note. A setting left out keeps its value. `inspect --json` shows the note IDs
    Set {
        clip: ClipId,
        note: NoteId,
        /// Ticks after the clip's start
        #[arg(long)]
        start: Option<Tick>,
        /// How long it sounds, in ticks
        #[arg(long)]
        length: Option<Tick>,
        /// The MIDI key, 0 to 127
        #[arg(long)]
        pitch: Option<u8>,
        /// 1 to 127
        #[arg(long)]
        velocity: Option<u8>,
        /// The MIDI channel, 0 to 15
        #[arg(long)]
        channel: Option<u8>,
        /// Move it to this part, keeping its ID. Parts count from 1. A plain instrument plays
        /// part 1, and a chain the part it names
        #[arg(long)]
        part: Option<PartNumber>,
    },
    Remove {
        clip: ClipId,
        note: NoteId,
    },
}

#[derive(Debug, Subcommand)]
pub enum PartCommands {
    /// Move a part's notes and controllers into another part. Both sets of notes are kept;
    /// where both set a controller at the same tick, the moved value wins
    Move {
        clip: ClipId,
        /// The part to empty
        from: PartNumber,
        /// The part that takes what it held
        to: PartNumber,
        /// Change the clip only on this track. A clip that is also on another track is copied
        /// for this one, and the copy's clip ID is printed
        #[arg(long)]
        track: Option<TrackId>,
    },
    /// Delete a part's notes and controllers
    Clear {
        clip: ClipId,
        part: PartNumber,
        /// Change the clip only on this track. A clip that is also on another track is copied
        /// for this one, and the copy's clip ID is printed
        #[arg(long)]
        track: Option<TrackId>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CcCommands {
    /// Set a controller's value from a tick on, replacing a point already there
    Set {
        clip: ClipId,
        /// Ticks after the clip's start (960 per quarter note)
        tick: Tick,
        /// The controller number, 0 to 127. The sustain pedal is 64
        controller: u8,
        /// The value, 0 to 127
        value: u8,
        /// The MIDI channel, 0 to 15
        #[arg(long, default_value_t = 0)]
        channel: u8,
        /// The part the point is in. Parts count from 1. A plain instrument plays part 1, and
        /// a chain the part it names
        #[arg(long, default_value_t)]
        part: PartNumber,
    },
    /// Remove a controller point
    Remove {
        clip: ClipId,
        /// Ticks after the clip's start
        tick: Tick,
        controller: u8,
        /// The MIDI channel, 0 to 15
        #[arg(long, default_value_t = 0)]
        channel: u8,
        /// The part the point is in. Parts count from 1. A plain instrument plays part 1, and
        /// a chain the part it names
        #[arg(long, default_value_t)]
        part: PartNumber,
    },
}

#[derive(Debug, Subcommand)]
pub enum PlaceCommands {
    /// Put a clip on a track. Prints the placement ID
    Add {
        clip: ClipId,
        track: TrackId,
        /// Start position in ticks (960 per quarter note)
        start: Tick,
        /// End position in ticks. Defaults to the end of the whole clip
        #[arg(long)]
        end: Option<Tick>,
        /// Put it on this sub-track of the track instead of the main row
        #[arg(long)]
        sub_track: Option<SubTrackId>,
    },
    /// Move a placement in time, or to another row
    Move {
        placement: PlacementId,
        start: Tick,
        /// The track's main row, also when the clip is already on this track
        #[arg(long)]
        track: Option<TrackId>,
        /// A sub-track of `--track`, or of the clip's own track when that is left out
        #[arg(long)]
        sub_track: Option<SubTrackId>,
    },
    Remove {
        placement: PlacementId,
    },
    /// Move a placement's edges. Edges stop at the clip's own audio; a MIDI clip loops instead
    Resize {
        placement: PlacementId,
        start: Tick,
        end: Tick,
    },
    /// Cut placements in two at a tick. Prints the ID of the last new half
    Split {
        /// The tick to cut at
        at: Tick,
        #[arg(required = true)]
        placements: Vec<PlacementId>,
    },
    /// Place another use of a placement's clip. Prints the new placement ID
    Duplicate {
        placement: PlacementId,
        track: TrackId,
        start: Tick,
        /// Put it on this sub-track of the track instead of the main row
        #[arg(long)]
        sub_track: Option<SubTrackId>,
    },
    /// Place a new empty clip that makes no sound. Prints the placement ID
    AddEmpty {
        track: TrackId,
        start: Tick,
        end: Tick,
        /// Put it on this sub-track of the track instead of the main row
        #[arg(long)]
        sub_track: Option<SubTrackId>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum TrackKindArg {
    Audio,
    Instrument,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum EffectKind {
    Gain,
    Eq,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum GeneratorKind {
    Synth,
    DrumKit,
}

#[derive(Debug, Subcommand)]
pub enum LibraryCommands {
    /// List every sound, by kit and category
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PluginCommands {
    /// Look for plugins and read the new and changed ones
    Scan {
        /// Read every plugin file again, the blocked ones included
        #[arg(long)]
        force: bool,
    },
    /// List the plugins the last scan found
    List {
        #[arg(long)]
        kind: Option<PluginKind>,
        #[arg(long)]
        format: Option<FormatChoice>,
        /// Print everything about each plugin as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print one plugin's ports and parameters
    Inspect {
        /// The plugin's ID, from `plugin list`
        plugin_id: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PluginKind {
    Effect,
    Generator,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum FormatChoice {
    Clap,
    Vst3,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OverlapChoice {
    On,
    Off,
    Auto,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommands {
    /// Add an effect to the chain of a track, `group:<id>`, `chain:<id>` or `master`. Prints the
    /// device ID
    #[command(
        override_usage = "arc device insert <TARGET> <KIND|--clap <PLUGIN_ID>|--vst3 <CLASS_ID>>"
    )]
    Insert {
        /// `master`, a track ID, `group:<id>` or `chain:<id>`
        target: DeviceTarget,
        #[command(flatten)]
        effect: EffectChoice,
        /// Position in the chain, counting from 0. Defaults to the end
        #[arg(long)]
        index: Option<usize>,
        #[arg(long)]
        name: Option<String>,
    },
    Remove {
        device: DeviceId,
        /// Go ahead even when other parts of the project use it
        #[arg(long)]
        force: bool,
    },
    /// Swap the instrument of a track, or of `chain:<id>`, for a new one. Prints the device ID
    #[command(
        override_usage = "arc device change <TARGET> <KIND|--clap <PLUGIN_ID>|--vst3 <CLASS_ID>>"
    )]
    Change {
        /// An instrument track's ID, or `chain:<id>` in an instrument container
        target: DeviceTarget,
        #[command(flatten)]
        generator: GeneratorChoice,
    },
    /// Move a device to a position in its own chain, or in another one with --to
    Move {
        device: DeviceId,
        /// Position in the chain, counting from 0
        index: usize,
        /// `master`, a track ID, `group:<id>` or `chain:<id>`
        #[arg(long)]
        to: Option<DeviceTarget>,
    },
    /// Switch a device or container off with `true`, or on again with `false`
    Bypass {
        device: DeviceId,
        #[arg(action = clap::ArgAction::Set)]
        bypassed: bool,
    },
    /// Whether a plugin is given two notes on one key at once. `auto` goes by what it says
    Overlap {
        device: DeviceId,
        allow: OverlapChoice,
    },
    Rename {
        device: DeviceId,
        name: String,
    },
    /// Set one parameter, e.g. `device set 7 eq.2.freq_hz 1200` or `device set 5 gain.gain_db -6`
    Set {
        device: DeviceId,
        param: ParamId,
        #[arg(allow_negative_numbers = true)]
        value: f64,
    },
    /// List a device's parameters with their values and ranges
    Params {
        device: DeviceId,
    },
    /// Show a plugin parameter, e.g. `plugin.3`, as a knob on the device's card
    Pin {
        device: DeviceId,
        param: ParamId,
    },
    /// Take a plugin parameter off the device's card
    Unpin {
        device: DeviceId,
        param: ParamId,
    },
    /// Read or replace the state a plugin starts from
    #[command(subcommand)]
    State(StateCommands),
    /// Fill or empty one pad of a Drum Kit
    #[command(subcommand)]
    Pad(PadCommands),
    /// Put a whole kit on a Drum Kit's pads
    #[command(subcommand)]
    Kit(KitCommands),
}

#[derive(Debug, Subcommand)]
pub enum ContainerCommands {
    /// Add an effect container with one empty chain, which passes the sound through. Prints the
    /// container's device ID
    Add {
        /// `master`, a track ID, `group:<id>` or `chain:<id>`
        target: DeviceTarget,
        /// Position in the chain, counting from 0. Defaults to the end
        #[arg(long)]
        index: Option<usize>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Put devices that are next to each other in a new container. With a track's instrument
    /// among them, the track can then hold more instruments: see `chain add`. Prints the
    /// container's device ID
    Wrap {
        #[arg(required = true)]
        devices: Vec<DeviceId>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Put the devices of a container's only chain back where the container is. The chain's
    /// mixer settings go away
    Unwrap {
        container: DeviceId,
        /// Go ahead even when other parts of the project use it
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ChainCommands {
    /// Add a chain to a container. Prints the chain ID
    ///
    /// In an instrument container it holds the instrument named here, or a synth. In an effect
    /// container it is empty: fill it with `device insert chain:<id>`.
    #[command(
        override_usage = "arc chain add [OPTIONS] <CONTAINER> [KIND|--clap <PLUGIN_ID>|--vst3 <CLASS_ID>]",
        mut_group("GeneratorChoice", |group| group.required(false))
    )]
    Add {
        /// The container's device ID
        container: DeviceId,
        #[command(flatten)]
        generator: Option<GeneratorChoice>,
        /// The part it plays, in a track's own instrument container. The part of another chain
        /// layers the two. Defaults to one that nothing uses
        #[arg(long)]
        part: Option<PartNumber>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove a chain with its devices. Clips keep their notes
    Remove {
        chain: ChainId,
        /// Go ahead even when other parts of the project use it
        #[arg(long)]
        force: bool,
    },
    /// Move a chain to a position in its container, counting from 0
    Move {
        chain: ChainId,
        index: usize,
    },
    Rename {
        chain: ChainId,
        name: String,
    },
    /// Set a chain's fader, pan, mute and solo. A setting left out keeps its value
    Mixer {
        chain: ChainId,
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long, allow_negative_numbers = true)]
        pan: Option<f32>,
        #[arg(long)]
        mute: Option<bool>,
        #[arg(long)]
        solo: Option<bool>,
    },
    /// Choose the part a chain plays, in a track's own instrument container
    Part {
        chain: ChainId,
        /// Defaults to one that nothing uses
        part: Option<PartNumber>,
    },
}

#[derive(Debug, Subcommand)]
pub enum LayerCommands {
    /// Copy a sound into the project and add it as the hardest layer
    Add {
        device: DeviceId,
        note: u8,
        file: PathBuf,
        /// The softest velocity that plays it; by default the upper half of the hardest layer
        #[arg(long)]
        from: Option<u8>,
    },
    /// Remove one layer
    Remove {
        device: DeviceId,
        note: u8,
        layer: usize,
    },
    /// Exchange the sounds of two layers, keeping the velocity ranges
    Move {
        device: DeviceId,
        note: u8,
        layer: usize,
        to: usize,
    },
    /// Set the softest velocity that plays a layer above the softest
    Split {
        device: DeviceId,
        note: u8,
        layer: usize,
        velocity: u8,
    },
}

#[derive(Debug, Subcommand)]
pub enum PadCommands {
    /// Exchange two pads; onto an empty pad it moves
    Swap {
        device: DeviceId,
        from: u8,
        to: u8,
    },
    /// Edit the velocity layers of a filled pad. Layer 0 is the softest
    #[command(subcommand)]
    Layer(LayerCommands),
    /// Copy a sound into the project and put it on the pad that `note` plays
    Set {
        device: DeviceId,
        note: u8,
        file: PathBuf,
    },
    Clear {
        device: DeviceId,
        note: u8,
    },
}

#[derive(Debug, Subcommand)]
pub enum KitCommands {
    /// Replace the pads with the kit in a folder, as its `kit.json` lays it out
    Load { device: DeviceId, folder: PathBuf },
}

/// A built-in effect or an installed plugin.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct EffectChoice {
    kind: Option<EffectKind>,
    /// An installed plugin's ID, from `plugin list`
    #[arg(long, value_name = "PLUGIN_ID")]
    clap: Option<String>,
    /// An installed VST3 plugin's class ID, from `plugin list`
    #[arg(long, value_name = "CLASS_ID")]
    vst3: Option<String>,
}

/// A built-in generator or an installed plugin.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct GeneratorChoice {
    kind: Option<GeneratorKind>,
    /// An installed plugin's ID, from `plugin list`
    #[arg(long, value_name = "PLUGIN_ID")]
    clap: Option<String>,
    /// An installed VST3 plugin's class ID, from `plugin list`
    #[arg(long, value_name = "CLASS_ID")]
    vst3: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum StateCommands {
    /// Write the device's saved state to a file
    Export { device: DeviceId, file: PathBuf },
    /// Load a state file into the device
    Import { device: DeviceId, file: PathBuf },
}

#[derive(Debug, Subcommand)]
pub enum SendCommands {
    Add {
        /// A track ID, or `group:<ID>`
        from: MixerChannel,
        to: TrackId,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        gain_db: f32,
        #[arg(long)]
        pre_fader: bool,
    },
    Remove {
        /// A track ID, or `group:<ID>`
        from: MixerChannel,
        to: TrackId,
    },
    /// Change a send that already exists. A setting left out keeps its value.
    Set {
        /// A track ID, or `group:<ID>`
        from: MixerChannel,
        to: TrackId,
        #[arg(long, allow_negative_numbers = true)]
        gain_db: Option<f32>,
        #[arg(long)]
        pre_fader: Option<bool>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SidechainCommands {
    /// Connect a plugin's side input, or give it another source
    Set {
        device: DeviceId,
        /// A track ID, `group:<ID>` or `chain:<ID>`
        source: SidechainSource,
        /// Which input, counting the main one as 0. `plugin inspect` lists them
        #[arg(long, default_value_t = 1)]
        port: u32,
        /// Take the source after its fader and pan instead of before them
        #[arg(long)]
        post_fader: bool,
    },
    Remove {
        device: DeviceId,
        #[arg(long, default_value_t = 1)]
        port: u32,
    },
}

impl SidechainCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            SidechainCommands::Set {
                device,
                source,
                port,
                post_fader,
            } => EditCommand::RoutingSetSidechain {
                to_device: device,
                port,
                from: source,
                pre_fader: !post_fader,
            },
            SidechainCommands::Remove { device, port } => EditCommand::RoutingRemoveSidechain {
                to_device: device,
                port,
            },
        }
    }
}

impl EditCommands {
    /// Whether the user said to go ahead even when connections are lost.
    pub fn forced(&self) -> bool {
        matches!(
            self,
            EditCommands::Track(TrackCommands::Remove { force: true, .. })
                | EditCommands::Group(GroupCommands::Remove { force: true, .. })
                | EditCommands::Device(DeviceCommands::Remove { force: true, .. })
                | EditCommands::Container(ContainerCommands::Unwrap { force: true, .. })
                | EditCommands::Chain(ChainCommands::Remove { force: true, .. })
        )
    }

    /// # Errors
    ///
    /// Fails when the command names a plugin that is not in the catalog.
    pub fn into_edit_command(self) -> Result<EditCommand> {
        let command = match self {
            EditCommands::Tempo { bpm, at } => EditCommand::SetTempo { tick: at, bpm },
            EditCommands::TimeSignature {
                numerator,
                denominator,
                at,
            } => EditCommand::SetTimeSignature {
                tick: at,
                numerator,
                denominator,
            },
            EditCommands::Track(command) => command.into_edit_command(),
            EditCommands::Group(command) => command.into_edit_command(),
            EditCommands::SubTrack(command) => command.into_edit_command(),
            EditCommands::Master(MasterCommands::Mixer { gain_db, mute }) => {
                EditCommand::MasterSetMixer { gain_db, mute }
            }
            EditCommands::Clip(command) => command.into_edit_command(),
            EditCommands::Note(command) => command.into_edit_command(),
            EditCommands::Cc(command) => command.into_edit_command(),
            EditCommands::Part(command) => command.into_edit_command(),
            EditCommands::Place(command) => command.into_edit_command(),
            EditCommands::Device(command) => return command.into_edit_command(),
            EditCommands::Container(command) => command.into_edit_command(),
            EditCommands::Chain(command) => return command.into_edit_command(),
            EditCommands::Send(command) => command.into_edit_command(),
            EditCommands::Sidechain(command) => command.into_edit_command(),
        };
        Ok(command)
    }
}

impl TrackCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            TrackCommands::Add { name, output, kind } => EditCommand::TrackAdd {
                name,
                output,
                kind: match kind {
                    TrackKindArg::Audio => TrackKind::Audio,
                    TrackKindArg::Instrument => TrackKind::Instrument,
                },
            },
            TrackCommands::Remove { track, .. } => EditCommand::TrackRemove { track },
            TrackCommands::Rename { track, name } => EditCommand::TrackRename { track, name },
            TrackCommands::Move {
                track,
                index,
                group,
            } => EditCommand::TrackMove {
                track,
                index,
                group,
            },
            TrackCommands::Mixer {
                track,
                gain_db,
                pan,
                mute,
                solo,
            } => EditCommand::TrackSetMixer {
                track,
                gain_db,
                pan,
                mute,
                solo,
            },
            TrackCommands::Output { track, output } => {
                EditCommand::TrackSetOutput { track, output }
            }
            TrackCommands::Input {
                track,
                channel,
                stereo,
                none,
            } => {
                let input = match (none, channel) {
                    (false, Some(first_channel)) => Some(TrackInput {
                        first_channel,
                        stereo,
                    }),
                    _ => None,
                };
                EditCommand::TrackSetInput { track, input }
            }
            TrackCommands::Monitor { track, mode } => EditCommand::TrackSetMonitor {
                track,
                mode: mode.into(),
            },
        }
    }
}

impl GroupCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            GroupCommands::Add { tracks, name } => EditCommand::GroupAdd { name, tracks },
            GroupCommands::Remove { group, .. } => EditCommand::GroupRemove { group },
            GroupCommands::Move { group, index } => EditCommand::GroupMove { group, index },
            GroupCommands::Rename { group, name } => EditCommand::GroupRename { group, name },
            GroupCommands::Mixer {
                group,
                gain_db,
                pan,
                mute,
                solo,
            } => EditCommand::GroupSetMixer {
                group,
                gain_db,
                pan,
                mute,
                solo,
            },
            GroupCommands::Output { group, output } => {
                EditCommand::GroupSetOutput { group, output }
            }
        }
    }
}

impl SubTrackCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            SubTrackCommands::Add { track, name } => EditCommand::SubTrackAdd { track, name },
            SubTrackCommands::Remove { sub_track } => EditCommand::SubTrackRemove { sub_track },
            SubTrackCommands::Move { sub_track, index } => {
                EditCommand::SubTrackMove { sub_track, index }
            }
            SubTrackCommands::Rename { sub_track, name } => {
                EditCommand::SubTrackRename { sub_track, name }
            }
            SubTrackCommands::Mixer {
                sub_track,
                gain_db,
                mute,
                solo,
            } => EditCommand::SubTrackSetMixer {
                sub_track,
                gain_db,
                mute,
                solo,
            },
            SubTrackCommands::Spread { .. } => {
                unreachable!("several edits, so it is handled before this")
            }
        }
    }
}

impl ClipCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            ClipCommands::Import { file } => EditCommand::ClipImport { path: file },
            ClipCommands::ImportMidi { file, part } => EditCommand::MidiImport { path: file, part },
            ClipCommands::AddMidi { length } => EditCommand::MidiClipAdd { length },
            ClipCommands::SetLength { clip, length } => {
                EditCommand::MidiClipSetLength { clip, length }
            }
            ClipCommands::Trim {
                clip,
                start,
                length,
            } => EditCommand::ClipSetTrim {
                clip,
                source_start: start,
                source_length: length,
            },
            ClipCommands::Gain { clip, gain_db } => EditCommand::ClipSetGain { clip, gain_db },
            ClipCommands::Remove { clip } => EditCommand::ClipRemove { clip },
        }
    }
}

impl NoteCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            NoteCommands::Add {
                clip,
                start,
                length,
                pitch,
                velocity,
                channel,
                part,
            } => EditCommand::MidiNoteAdd {
                clip,
                part,
                start,
                length,
                pitch,
                velocity,
                channel,
            },
            NoteCommands::Set {
                clip,
                note,
                start,
                length,
                pitch,
                velocity,
                channel,
                part,
            } => EditCommand::MidiNoteSet {
                clip,
                note,
                part,
                start,
                length,
                pitch,
                velocity,
                channel,
            },
            NoteCommands::Remove { clip, note } => EditCommand::MidiNoteRemove { clip, note },
        }
    }
}

impl CcCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            CcCommands::Set {
                clip,
                tick,
                controller,
                value,
                channel,
                part,
            } => EditCommand::MidiControllerSet {
                clip,
                part,
                tick,
                channel,
                controller,
                value,
            },
            CcCommands::Remove {
                clip,
                tick,
                controller,
                channel,
                part,
            } => EditCommand::MidiControllerRemove {
                clip,
                part,
                tick,
                channel,
                controller,
            },
        }
    }
}

impl PlaceCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            PlaceCommands::Add {
                clip,
                track,
                start,
                end,
                sub_track,
            } => EditCommand::PlacementAdd {
                clip,
                track,
                start,
                end,
                sub_track,
            },
            PlaceCommands::Move {
                placement,
                start,
                track,
                sub_track,
            } => EditCommand::PlacementMove {
                placement,
                start,
                track,
                sub_track,
            },
            PlaceCommands::Remove { placement } => EditCommand::PlacementRemove { placement },
            PlaceCommands::Resize {
                placement,
                start,
                end,
            } => EditCommand::PlacementResize {
                placement,
                start,
                end,
            },
            PlaceCommands::Split { at, placements } => {
                EditCommand::PlacementSplit { placements, at }
            }
            PlaceCommands::Duplicate {
                placement,
                track,
                start,
                sub_track,
            } => EditCommand::PlacementDuplicate {
                placement,
                track,
                start,
                sub_track,
            },
            PlaceCommands::AddEmpty {
                track,
                start,
                end,
                sub_track,
            } => EditCommand::PlacementAddEmpty {
                track,
                start,
                end,
                sub_track,
            },
        }
    }
}

impl DeviceCommands {
    fn into_edit_command(self) -> Result<EditCommand> {
        let command = match self {
            DeviceCommands::Insert {
                target,
                effect,
                index,
                name,
            } => EditCommand::DeviceInsert {
                target,
                index,
                name,
                device: effect.new_device()?,
            },
            DeviceCommands::Remove { device, .. } => EditCommand::DeviceRemove { device },
            DeviceCommands::Change { target, generator } => EditCommand::GeneratorReplace {
                target,
                device: generator.new_device()?,
            },
            DeviceCommands::Move { device, index, to } => EditCommand::DeviceMove {
                device,
                index,
                target: to,
            },
            DeviceCommands::Bypass { device, bypassed } => {
                EditCommand::DeviceSetBypass { device, bypassed }
            }
            DeviceCommands::Overlap { device, allow } => EditCommand::DeviceSetOverlappingNotes {
                device,
                allowed: match allow {
                    OverlapChoice::On => Some(true),
                    OverlapChoice::Off => Some(false),
                    OverlapChoice::Auto => None,
                },
            },
            DeviceCommands::Rename { device, name } => EditCommand::DeviceRename { device, name },
            DeviceCommands::Set {
                device,
                param,
                value,
            } => EditCommand::SetDeviceParam {
                device,
                param,
                value,
            },
            DeviceCommands::Pin { device, param } => EditCommand::DevicePinParam { device, param },
            DeviceCommands::Unpin { device, param } => {
                EditCommand::DeviceUnpinParam { device, param }
            }
            DeviceCommands::Pad(PadCommands::Set { device, note, file }) => {
                EditCommand::DrumPadSet {
                    device,
                    note,
                    path: file,
                    name: None,
                }
            }
            DeviceCommands::Pad(PadCommands::Layer(layers)) => match layers {
                LayerCommands::Add {
                    device,
                    note,
                    file,
                    from,
                } => EditCommand::DrumLayerAdd {
                    device,
                    note,
                    path: file,
                    from,
                },
                LayerCommands::Remove {
                    device,
                    note,
                    layer,
                } => EditCommand::DrumLayerRemove {
                    device,
                    note,
                    layer,
                },
                LayerCommands::Move {
                    device,
                    note,
                    layer,
                    to,
                } => EditCommand::DrumLayerMove {
                    device,
                    note,
                    layer,
                    to,
                },
                LayerCommands::Split {
                    device,
                    note,
                    layer,
                    velocity,
                } => EditCommand::DrumLayerSplit {
                    device,
                    note,
                    layer,
                    from: velocity,
                },
            },
            DeviceCommands::Pad(PadCommands::Swap { device, from, to }) => {
                EditCommand::DrumPadSwap { device, from, to }
            }
            DeviceCommands::Pad(PadCommands::Clear { device, note }) => {
                EditCommand::DrumPadClear { device, note }
            }
            DeviceCommands::Params { .. } | DeviceCommands::State(_) | DeviceCommands::Kit(_) => {
                unreachable!("not edits, so they are handled before this")
            }
        };
        Ok(command)
    }
}

impl PartCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            PartCommands::Move {
                clip,
                from,
                to,
                track,
            } => EditCommand::MidiPartMove {
                clip,
                from,
                to,
                track,
            },
            PartCommands::Clear { clip, part, track } => {
                EditCommand::MidiPartClear { clip, part, track }
            }
        }
    }
}

impl ContainerCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            ContainerCommands::Add {
                target,
                index,
                name,
            } => EditCommand::ContainerAdd {
                target,
                index,
                name,
            },
            ContainerCommands::Wrap { devices, name } => EditCommand::DeviceWrap { devices, name },
            ContainerCommands::Unwrap { container, .. } => {
                EditCommand::ContainerUnwrap { container }
            }
        }
    }
}

impl ChainCommands {
    fn into_edit_command(self) -> Result<EditCommand> {
        let command = match self {
            ChainCommands::Add {
                container,
                generator,
                part,
                name,
            } => EditCommand::ChainAdd {
                container,
                name,
                part,
                device: generator.map(GeneratorChoice::new_device).transpose()?,
            },
            ChainCommands::Remove { chain, .. } => EditCommand::ChainRemove { chain },
            ChainCommands::Move { chain, index } => EditCommand::ChainMove { chain, index },
            ChainCommands::Rename { chain, name } => EditCommand::ChainRename { chain, name },
            ChainCommands::Mixer {
                chain,
                gain_db,
                pan,
                mute,
                solo,
            } => EditCommand::ChainSetMixer {
                chain,
                gain_db,
                pan,
                mute,
                solo,
            },
            ChainCommands::Part { chain, part } => EditCommand::ChainSetPart { chain, part },
        };
        Ok(command)
    }
}

impl EffectChoice {
    fn new_device(self) -> Result<DeviceKind> {
        if let Some(id) = self.clap {
            return installed_plugin(PluginFormat::Clap, &id, DeviceCategory::Effect);
        }
        if let Some(id) = self.vst3 {
            return installed_plugin(PluginFormat::Vst3, &id, DeviceCategory::Effect);
        }
        let device = match self.kind.expect("clap requires a kind, --clap or --vst3") {
            EffectKind::Gain => StockDevice::Gain(GainParams::default()),
            EffectKind::Eq => StockDevice::ParametricEq(ParametricEqParams::default()),
        };
        Ok(DeviceKind::Stock(device))
    }
}

impl GeneratorChoice {
    fn new_device(self) -> Result<DeviceKind> {
        if let Some(id) = self.clap {
            return installed_plugin(PluginFormat::Clap, &id, DeviceCategory::Generator);
        }
        if let Some(id) = self.vst3 {
            return installed_plugin(PluginFormat::Vst3, &id, DeviceCategory::Generator);
        }
        let device = match self.kind.expect("clap requires a kind, --clap or --vst3") {
            GeneratorKind::Synth => StockDevice::Synth(SynthParams::default()),
            GeneratorKind::DrumKit => StockDevice::DrumKit(DrumKit::default()),
        };
        Ok(DeviceKind::Stock(device))
    }
}

fn installed_plugin(format: PluginFormat, id: &str, wanted: DeviceCategory) -> Result<DeviceKind> {
    let plugin = catalog_plugin(format, id)?;
    Ok(DeviceKind::External(ExternalDevice::new(&plugin, wanted)))
}

impl SendCommands {
    fn into_edit_command(self) -> EditCommand {
        match self {
            SendCommands::Add {
                from,
                to,
                gain_db,
                pre_fader,
            } => EditCommand::RoutingAddSend {
                from,
                to_bus: to,
                gain_db,
                pre_fader,
            },
            SendCommands::Remove { from, to } => {
                EditCommand::RoutingRemoveSend { from, to_bus: to }
            }
            SendCommands::Set {
                from,
                to,
                gain_db,
                pre_fader,
            } => EditCommand::RoutingSetSend {
                from,
                to_bus: to,
                gain_db,
                pre_fader,
            },
        }
    }
}
