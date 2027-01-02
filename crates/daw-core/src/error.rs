use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use daw_audio::{DecodeError, EngineError, ScanError};
use daw_model::{MixerChannel, ModelError, ParamError};

use crate::project::file::AutosaveId;
use crate::project::lock::LockInfo;

/// The kind of project entity an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    /// An audio file in the project.
    Asset,
    /// A clip.
    Clip,
    /// A clip placed on a track.
    Placement,
    /// A device.
    Device,
    /// A track.
    Track,
    /// A note in a MIDI clip.
    Note,
    /// A chain of a container.
    Chain,
    /// An extra row of clips on a track.
    SubTrack,
    /// A group of tracks.
    Group,
    /// The source of a plugin's side input, named by the input's number.
    Sidechain,
}

impl fmt::Display for EntityKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            EntityKind::Asset => "asset",
            EntityKind::Clip => "clip",
            EntityKind::Placement => "placement",
            EntityKind::Device => "device",
            EntityKind::Track => "track",
            EntityKind::Group => "group",
            EntityKind::Note => "note",
            EntityKind::Chain => "chain",
            EntityKind::SubTrack => "sub-track",
            EntityKind::Sidechain => "sidechain",
        };
        f.write_str(name)
    }
}

#[derive(Debug, thiserror::Error)]
/// Why a project operation failed. The messages are shown to users as they are.
pub enum CoreError {
    #[error("i/o error on {path}: {source}")]
    /// A file operation failed.
    Io {
        /// What was being accessed.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    #[error("{path} is not a valid project file: {source}")]
    /// The project JSON inside a file could not be read.
    ProjectFile {
        /// The project file.
        path: PathBuf,
        /// What went wrong.
        source: serde_json::Error,
    },
    #[error("{0} is not an {app} project file", app = daw_model::brand::APP_NAME)]
    /// The file is not a project.
    NotAProject(PathBuf),
    #[error("{path} uses project file layout {found}, this build reads layout {supported}")]
    /// The file was made by a newer version of the app.
    UnsupportedContainer {
        /// The project file.
        path: PathBuf,
        /// The container version in the file.
        found: i32,
        /// The newest version this build reads.
        supported: i32,
    },
    #[error("{0} does not exist in this project file")]
    /// The autosave was removed.
    AutosaveNotFound(AutosaveId),
    #[error("a project already exists at {0}")]
    /// A new project would overwrite this file.
    ProjectExists(PathBuf),
    #[error("database error in {path}: {source}")]
    /// The project database failed.
    Database {
        /// The project file.
        path: PathBuf,
        /// What went wrong.
        source: rusqlite::Error,
    },
    #[error("{}", unsupported_schema(*.found, *.supported))]
    /// The project data has a layout this build cannot read.
    UnsupportedSchema {
        /// The version in the file.
        found: u64,
        /// The newest version this build reads.
        supported: u32,
    },
    #[error("the original project could not be copied first, so nothing was written: {0}")]
    /// A project from an older version is copied before its first write, and that failed.
    KeepOriginal(#[source] Box<CoreError>),
    #[error("the project is locked by {}", describe_holder(.0))]
    /// Another process has the project open.
    Locked(Option<LockInfo>),

    #[error("{kind} {id} does not exist")]
    /// No item of this kind has this ID.
    NotFound {
        /// What was looked for.
        kind: EntityKind,
        /// The ID asked for.
        id: u64,
    },
    #[error("cannot use {path} as a MIDI file: {reason}")]
    /// A `.mid` file could not be read, or a clip does not fit in one.
    MidiFile {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        reason: String,
    },
    #[error("clip {clip} is not {expected}")]
    /// The command does not apply to this kind of clip.
    WrongClipKind {
        /// The clip's ID.
        clip: u64,
        /// What the command needs, such as "an audio clip".
        expected: &'static str,
    },
    /// The part an edit named holds neither a note nor a controller point.
    #[error("clip {clip} has nothing in part {part}")]
    EmptyPart {
        /// The clip.
        clip: u64,
        /// The part.
        part: daw_model::PartNumber,
    },
    #[error("clip {clip} is not on track {track}")]
    /// The command needs a track that the clip is placed on.
    ClipNotOnTrack {
        /// The clip's ID.
        clip: u64,
        /// The track's ID.
        track: u64,
    },
    #[error(
        "clip {clip} has no point for controller {controller} on channel {channel} at tick {tick}"
    )]
    /// There is no such controller point.
    ControllerNotFound {
        /// The clip's ID.
        clip: u64,
        /// The tick asked for.
        tick: u64,
        /// The channel asked for.
        channel: u8,
        /// The controller asked for.
        controller: u8,
    },
    #[error("there is no send from {from} to track {to}")]
    /// There is no send between these.
    SendNotFound {
        /// The sender.
        from: MixerChannel,
        /// The bus's ID.
        to: u64,
    },
    #[error("there is already a send from {from} to track {to}")]
    /// The send already exists.
    DuplicateSend {
        /// The sender.
        from: MixerChannel,
        /// The bus's ID.
        to: u64,
    },
    #[error("{group} {verb} {track}, so {track} cannot be in {group}")]
    /// A track the group already feeds cannot join it.
    GroupLoop {
        /// The group's name.
        group: String,
        /// How the group reaches the track.
        verb: &'static str,
        /// The track's name.
        track: String,
    },
    #[error(
        "{source_name} already feeds the sidechain of {device} on {place}, so this would make a loop"
    )]
    /// A change would close a circle through a sidechain.
    SidechainLoop {
        /// The source's name.
        source_name: String,
        /// The receiving device's name.
        device: String,
        /// Where the device is.
        place: String,
    },
    #[error(
        "{source_name} cannot feed the sidechain of {device} on {place}, because it gets its sound from there"
    )]
    /// A source that the receiver already feeds.
    SidechainSourceLoop {
        /// The source's name.
        source_name: String,
        /// The receiving device's name.
        device: String,
        /// Where the device is.
        place: String,
    },
    #[error("sub-track {sub_track} is not on track {track}")]
    /// A row was named together with a track that does not have it.
    SubTrackNotOnTrack {
        /// The sub-track.
        sub_track: u64,
        /// The track.
        track: u64,
    },
    #[error("index {index} is out of range, the list has {len} entries")]
    /// A list position is past the end.
    IndexOutOfRange {
        /// The position asked for.
        index: usize,
        /// The length of the list.
        len: usize,
    },
    #[error("{field} must be a finite number")]
    /// A value was NaN or infinite.
    NotFinite {
        /// The name of the value.
        field: &'static str,
    },
    #[error("a name cannot be empty")]
    /// A name was blank.
    EmptyName,
    #[error("a range must end after it starts")]
    /// A range ends at or before its start.
    EmptyRange,
    #[error("no placement crosses that position, so there is nothing to split")]
    /// A cut crossed no placement.
    NothingToSplit,
    #[error("that trim would leave placement {placement} with no audio")]
    /// The trim would leave a placement with nothing to play.
    TrimEmptiesPlacement {
        /// The placement's ID.
        placement: u64,
    },
    #[error("{path} is longer than {seconds} seconds, the longest a preview plays")]
    /// The file is too long to hold in memory as a preview.
    SampleTooLong {
        /// The audio file.
        path: PathBuf,
        /// The longest length allowed.
        seconds: u64,
    },
    #[error("the render was cancelled")]
    /// The work was cancelled.
    Cancelled,
    /// The mixdown would not fit in a WAV file.
    #[error("the project is too long to render: a WAV file holds at most {minutes} minutes")]
    RenderTooLong {
        /// The longest render at the project's sample rate.
        minutes: u64,
    },
    #[error("the position does not fit in the tick range")]
    /// A position is too large to represent.
    TickOverflow,
    #[error("trim {start}+{length} does not fit inside the asset's {frames} frames")]
    /// The trim reaches outside the audio file.
    InvalidTrim {
        /// The first frame asked for.
        start: u64,
        /// The number of frames asked for.
        length: u64,
        /// The number of frames the file has.
        frames: u64,
    },
    #[error("clip {clip} cannot be removed because placement {placement} uses it")]
    /// The clip still has placements.
    ClipInUse {
        /// The clip's ID.
        clip: u64,
        /// One placement that uses it.
        placement: u64,
    },
    #[error("that routing would make the signal flow in a circle")]
    /// The change would make the signal flow in a circle.
    RoutingCycle,
    #[error("track {track}: {reason}")]
    /// An edit would put something on a track whose kind does not take it.
    WrongTrackKind {
        /// The track.
        track: u64,
        /// What the track's kind does not take.
        reason: &'static str,
    },
    #[error("{0}")]
    /// An edit would leave a device chain its track cannot have.
    InvalidChain(&'static str),
    #[error("project state is inconsistent: {0}")]
    /// The project data contradicts itself.
    Inconsistent(String),

    #[error("asset path {path:?} is not allowed: {reason}")]
    /// A stored asset path is not safe to use.
    InvalidAssetPath {
        /// The path.
        path: String,
        /// Why it was refused.
        reason: &'static str,
    },
    #[error("{0} contains no audio frames")]
    /// The audio file has no frames.
    EmptyAudio(PathBuf),
    #[error("audio with {0} channels is not supported")]
    /// The audio file has more channels than the app supports.
    TooManyChannels(usize),

    #[error("a transaction is already open")]
    /// The operation cannot run while a transaction is open.
    TransactionActive,
    #[error("no transaction is open")]
    /// No transaction is open.
    NoTransaction,
    #[error("{0} needs the audio engine, which is not running")]
    /// The action needs a running engine; the text is the action.
    EngineUnavailable(&'static str),
    #[error("the project was opened read-only, so it cannot be changed")]
    /// The project was opened read-only.
    ReadOnly,
    #[error("track {0} has no input, so it cannot be armed")]
    /// The track needs an input before it can be armed.
    TrackHasNoInput(u64),
    #[error(
        "the recording could not be added to the project ({source}); the audio is kept in {dir}"
    )]
    /// A take could not be added to the project; its files are kept.
    RecordingKept {
        /// The folder holding the take files.
        dir: PathBuf,
        /// Why it could not be added.
        source: Box<CoreError>,
    },

    #[error(transparent)]
    /// The model rejected a value.
    Model(#[from] ModelError),
    #[error(transparent)]
    /// A device parameter was rejected.
    Param(#[from] ParamError),
    #[error(transparent)]
    /// An audio file could not be decoded.
    Decode(#[from] DecodeError),
    #[error(transparent)]
    /// The audio engine failed.
    Engine(#[from] EngineError),
    #[error(transparent)]
    /// Plugins could not be scanned.
    PluginScan(#[from] ScanError),
    #[error("the pad on note {0} has only one layer")]
    /// A pad always has a sound.
    LastLayer(u8),
    #[error("the pad on note {note} has no layer {layer}")]
    /// Layers are counted from 0, the softest.
    NoSuchLayer {
        /// The note of the pad.
        note: u8,
        /// The layer asked for.
        layer: usize,
    },
    #[error("the pad on note {0} has no room for a layer there")]
    /// The pad is full of layers, or the new one would not be the hardest.
    NoRoomForLayer(u8),
    #[error("device {0} is not a Drum Kit")]
    /// The command only works on a Drum Kit.
    NotADrumKit(u64),
    /// A new library folder was given a name that is not one folder name.
    #[error("\"{0}\" cannot be a folder name.")]
    BadFolderName(String),
    #[error("{path} is not a usable kit: {problem}")]
    /// A kit's `kit.json` is wrong.
    BadKit {
        /// The kit's folder.
        path: PathBuf,
        /// What is wrong with it.
        problem: String,
    },
    #[error("device {0} is not a third-party plugin")]
    /// The command only works on a plugin.
    NotAPlugin(u64),
    #[error("a device shows at most {0} pinned parameters")]
    /// The card has no room for another knob.
    TooManyPinned(usize),
    #[error("the project holds no plugin state {0}")]
    /// The state is missing, or its bytes do not match its hash.
    StateNotFound(String),
    #[error("device {0} has no saved state: the plugin starts from its own default")]
    /// Nothing was ever loaded into the plugin.
    NoState(u64),
    #[error("a plugin state may be {limit} bytes at most, this one is {size}")]
    /// The state is too large to keep in a project.
    StateTooLarge {
        /// Its size.
        size: u64,
        /// The most allowed.
        limit: u64,
    },
    #[error("no installed plugin has the ID {0}; run a scan, or check the spelling")]
    /// The catalog has no plugin with this ID.
    PluginNotFound(String),
    #[error("the plugin {plugin} is not responding")]
    /// A plugin hung the plugin thread.
    PluginNotResponding {
        /// The plugin's name.
        plugin: String,
    },
}

/// Says what to do about a format outside the range this build reads.
fn unsupported_schema(found: u64, supported: u32) -> String {
    let app = daw_model::brand::APP_NAME;
    if found > u64::from(supported) {
        format!(
            "this project was saved by a newer version of {app} (format {found}); update {app} to open it"
        )
    } else {
        format!(
            "this project is in format {found}, from before the first release; open and save it with the build that made it, or start a new project"
        )
    }
}

fn describe_holder(holder: &Option<LockInfo>) -> String {
    match holder {
        Some(info) => info.to_string(),
        None => "another process".to_owned(),
    }
}

impl CoreError {
    pub(crate) fn not_found(kind: EntityKind, id: u64) -> Self {
        CoreError::NotFound { kind, id }
    }
}

/// Builds a `rusqlite::Error` mapper that remembers which project file failed.
pub(crate) fn db_error(path: &Path) -> impl FnOnce(rusqlite::Error) -> CoreError + '_ {
    move |source| CoreError::Database {
        path: path.to_path_buf(),
        source,
    }
}

/// Builds an `io::Error` mapper that remembers which path failed.
pub(crate) fn io_error(path: &Path) -> impl FnOnce(io::Error) -> CoreError + '_ {
    move |source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}
