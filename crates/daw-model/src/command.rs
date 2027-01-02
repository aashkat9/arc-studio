//! The two command families. [`EditCommand`]s change the project and are undoable.
//! [`RuntimeAction`]s drive the engine and never touch the project or the undo history.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    AudioOutputSettings, AuditionNote, ChainId, ClipId, DeviceId, DeviceKind, DeviceTarget,
    GroupId, MixerChannel, MonitorMode, NoteId, OutputTarget, ParamId, PartNumber, PlacementId,
    SidechainSource, SubTrackId, Tick, TickRange, TrackId, TrackInput, TrackKind,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
/// One change to a project. Scripts write it as JSON with the name in `cmd`.
pub enum EditCommand {
    /// Puts a tempo change at a tick.
    SetTempo {
        /// Where the tempo takes effect.
        tick: Tick,
        /// Beats per minute.
        bpm: f64,
    },
    /// Puts a time signature change at a tick.
    SetTimeSignature {
        /// Where it takes effect.
        tick: Tick,
        /// Beats per bar.
        numerator: u8,
        /// The note value of one beat.
        denominator: u8,
    },

    /// Adds a track at the bottom.
    TrackAdd {
        /// The new track's name.
        name: String,
        #[serde(default)]
        /// Where its signal goes.
        output: OutputTarget,
        #[serde(default)]
        /// Audio or instrument. No command changes it later.
        kind: TrackKind,
    },
    /// Removes a track with its placements, devices and sends.
    TrackRemove {
        /// The track to remove.
        track: TrackId,
    },
    /// Renames a track.
    TrackRename {
        /// The track.
        track: TrackId,
        /// Its new name.
        name: String,
    },
    /// Moves a track to another row.
    TrackMove {
        /// The track.
        track: TrackId,
        /// Where it ends up, from 0: among the top-level items without `group`, else among
        /// that group's tracks.
        index: usize,
        #[serde(default)]
        /// The group it ends up in; the top level when left out.
        group: Option<GroupId>,
    },
    /// Changes a track's fader, pan, mute or solo. Values left out stay as they are.
    TrackSetMixer {
        /// The track.
        track: TrackId,
        #[serde(default)]
        /// Fader level in dB.
        gain_db: Option<f32>,
        #[serde(default)]
        /// Pan from -1.0 (left) to 1.0 (right).
        pan: Option<f32>,
        #[serde(default)]
        /// Whether the track is silenced.
        mute: Option<bool>,
        #[serde(default)]
        /// Whether only soloed tracks are heard, this one among them.
        solo: Option<bool>,
    },
    /// Sends a track's signal to its group, the master or a bus.
    TrackSetOutput {
        /// The track.
        track: TrackId,
        /// Where the signal goes.
        output: OutputTarget,
    },
    /// Chooses the input channels that feed the track. `None` removes the input.
    TrackSetInput {
        /// The track.
        track: TrackId,
        #[serde(default)]
        /// The input to record, or `None` for none.
        input: Option<TrackInput>,
    },
    /// Sets when a track's input is heard.
    TrackSetMonitor {
        /// The track.
        track: TrackId,
        /// The monitor mode.
        mode: MonitorMode,
    },
    /// Adds a sub-track at the bottom of a track's rows.
    SubTrackAdd {
        /// The track.
        track: TrackId,
        #[serde(default)]
        /// Its name. When left out, "Sub-track N" with the lowest N that no row of the
        /// track has.
        name: Option<String>,
    },
    /// Removes a sub-track with its placements. The clips stay in the project.
    SubTrackRemove {
        /// The sub-track.
        sub_track: SubTrackId,
    },
    /// Reorders a sub-track within its track.
    SubTrackMove {
        /// The sub-track.
        sub_track: SubTrackId,
        /// Its new position among the track's sub-tracks, from 0.
        index: usize,
    },
    /// Renames a sub-track.
    SubTrackRename {
        /// The sub-track.
        sub_track: SubTrackId,
        /// Its new name.
        name: String,
    },
    /// Changes a sub-track's volume, mute or solo. Values left out stay as they are.
    SubTrackSetMixer {
        /// The sub-track.
        sub_track: SubTrackId,
        #[serde(default)]
        /// The row's volume in dB. Only a row of an audio track has one.
        gain_db: Option<f32>,
        #[serde(default)]
        /// Whether the row is silenced.
        mute: Option<bool>,
        #[serde(default)]
        /// Whether only soloed rows of the track are heard, this one among them.
        solo: Option<bool>,
    },
    /// Adds a group and moves the tracks into it, keeping project order.
    GroupAdd {
        #[serde(default)]
        /// Its name. When left out, "Group N" with the lowest N that no group has.
        name: Option<String>,
        #[serde(default)]
        /// The tracks it takes in.
        tracks: Vec<TrackId>,
    },
    /// Ungroups: the tracks take the group's place. Its devices and sends go.
    GroupRemove {
        /// The group.
        group: GroupId,
    },
    /// Moves a group with its tracks.
    GroupMove {
        /// The group.
        group: GroupId,
        /// Its new position among the top-level items, from 0.
        index: usize,
    },
    /// Renames a group.
    GroupRename {
        /// The group.
        group: GroupId,
        /// Its new name.
        name: String,
    },
    /// Changes a group's fader, pan, mute or solo. Values left out stay as they are.
    GroupSetMixer {
        /// The group.
        group: GroupId,
        #[serde(default)]
        /// Fader level in dB.
        gain_db: Option<f32>,
        #[serde(default)]
        /// Pan from -1.0 (left) to 1.0 (right).
        pan: Option<f32>,
        #[serde(default)]
        /// Whether the group's channel is silenced.
        mute: Option<bool>,
        #[serde(default)]
        /// Whether the group is soloed.
        solo: Option<bool>,
    },
    /// Sends a group's signal to the master or a bus.
    GroupSetOutput {
        /// The group.
        group: GroupId,
        /// Where the signal goes.
        output: OutputTarget,
    },

    /// Changes the master fader or mute. Values left out stay as they are.
    MasterSetMixer {
        #[serde(default)]
        /// Fader level in dB.
        gain_db: Option<f32>,
        #[serde(default)]
        /// Whether the output is silenced.
        mute: Option<bool>,
    },

    /// Copies the file into the project file and puts it on a Drum Kit pad, as its only
    /// layer. A filled pad keeps its gain, pan, tune and choke.
    DrumPadSet {
        /// The Drum Kit.
        device: DeviceId,
        /// The note that plays the pad.
        note: u8,
        /// The audio file to copy into the project.
        path: PathBuf,
        #[serde(default)]
        /// What the pad is called. The file name without its extension when not given.
        name: Option<String>,
    },
    /// Copies the file into the project file and adds it as the hardest layer of a filled
    /// Drum Kit pad.
    DrumLayerAdd {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of the pad.
        note: u8,
        /// The audio file to copy into the project.
        path: PathBuf,
        #[serde(default)]
        /// The softest velocity that plays it. When not given, the upper half of the
        /// hardest layer's range.
        from: Option<u8>,
    },
    /// Removes one layer of a pad that has more than one. Layer 0 is the softest.
    DrumLayerRemove {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of the pad.
        note: u8,
        /// The layer to remove.
        layer: usize,
    },
    /// Exchanges the sounds of two layers of a pad. The velocity ranges stay.
    DrumLayerMove {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of the pad.
        note: u8,
        /// The layer to move.
        layer: usize,
        /// The layer it changes places with.
        to: usize,
    },
    /// Moves the velocity where a layer above the softest starts.
    DrumLayerSplit {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of the pad.
        note: u8,
        /// The layer whose start moves.
        layer: usize,
        /// Its new softest velocity, kept between its neighbours.
        from: u8,
    },
    /// Exchanges two Drum Kit pads, settings included. Onto an empty pad it moves.
    DrumPadSwap {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of a filled pad.
        from: u8,
        /// The note of the other pad.
        to: u8,
    },
    /// Empties a Drum Kit pad.
    DrumPadClear {
        /// The Drum Kit.
        device: DeviceId,
        /// The note of the pad.
        note: u8,
    },

    /// Copies the file into the project file and creates a clip covering all of it.
    ClipImport {
        /// The audio file to copy into the project.
        path: PathBuf,
    },
    /// Changes which part of its audio a clip plays.
    ClipSetTrim {
        /// The clip.
        clip: ClipId,
        /// The first frame of the audio that plays.
        source_start: u64,
        /// How many frames play.
        source_length: u64,
    },
    /// Sets a clip's gain.
    ClipSetGain {
        /// The clip.
        clip: ClipId,
        /// Gain in dB.
        gain_db: f32,
    },
    /// Removes a clip that has no placements.
    ClipRemove {
        /// The clip.
        clip: ClipId,
    },

    /// Creates an empty MIDI clip. `PlacementAdd` puts it on a track.
    MidiClipAdd {
        /// How long it is, in ticks.
        length: Tick,
    },
    /// Creates a MIDI clip from a `.mid` file.
    MidiImport {
        /// The file to read.
        path: PathBuf,
        /// The part of the new clip the file fills.
        #[serde(default)]
        part: PartNumber,
    },
    /// Changes how long a MIDI clip is. Notes past the end are kept but do not play, and
    /// placements of the clip are not moved.
    MidiClipSetLength {
        /// The clip.
        clip: ClipId,
        /// The new length in ticks.
        length: Tick,
    },
    /// [`EditCommand::MidiClipSetLength`] for a length that follows the notes: the length set
    /// by hand is remembered in [`crate::MidiClip::grown_from`] while this one exceeds it.
    MidiClipFit {
        /// The clip.
        clip: ClipId,
        /// The new length in ticks.
        length: Tick,
    },
    /// Adds a note to a MIDI clip.
    MidiNoteAdd {
        /// The clip.
        clip: ClipId,
        /// The part it goes in.
        #[serde(default)]
        part: PartNumber,
        /// Ticks after the clip's start.
        start: Tick,
        /// How long it sounds, in ticks.
        length: Tick,
        /// The MIDI key, 0 to 127.
        pitch: u8,
        /// 1 to 127.
        velocity: u8,
        #[serde(default)]
        /// The MIDI channel, 0 to 15.
        channel: u8,
    },
    /// Changes a note. Values left out stay as they are.
    MidiNoteSet {
        /// The clip.
        clip: ClipId,
        /// The note.
        note: NoteId,
        #[serde(default)]
        /// A part to move it to.
        part: Option<PartNumber>,
        #[serde(default)]
        /// A new start.
        start: Option<Tick>,
        #[serde(default)]
        /// A new length.
        length: Option<Tick>,
        #[serde(default)]
        /// A new key.
        pitch: Option<u8>,
        #[serde(default)]
        /// A new velocity.
        velocity: Option<u8>,
        #[serde(default)]
        /// A new channel.
        channel: Option<u8>,
    },
    /// Removes a note.
    MidiNoteRemove {
        /// The clip.
        clip: ClipId,
        /// The note.
        note: NoteId,
    },
    /// Sets a controller's value from a tick on, replacing a point already there.
    MidiControllerSet {
        /// The clip.
        clip: ClipId,
        /// The part it goes in.
        #[serde(default)]
        part: PartNumber,
        /// Ticks after the clip's start.
        tick: Tick,
        #[serde(default)]
        /// The MIDI channel, 0 to 15.
        channel: u8,
        /// The controller number, 0 to 127.
        controller: u8,
        /// The value, 0 to 127.
        value: u8,
    },
    /// Removes a controller point.
    MidiControllerRemove {
        /// The clip.
        clip: ClipId,
        /// The part it is in.
        #[serde(default)]
        part: PartNumber,
        /// Where the point is.
        tick: Tick,
        #[serde(default)]
        /// Its channel.
        channel: u8,
        /// Its controller number.
        controller: u8,
    },
    /// Moves the notes and controllers of one part into another. Both sets of notes are kept.
    /// Where both parts set the same controller at the same tick, the moved value wins.
    MidiPartMove {
        /// The clip.
        clip: ClipId,
        /// The part to empty.
        from: PartNumber,
        /// The part that takes what it held.
        to: PartNumber,
        /// Change only this track's placements: a clip that is also on another track is copied
        /// for this one first.
        track: Option<TrackId>,
    },
    /// Removes a part with its notes and controllers.
    MidiPartClear {
        /// The clip.
        clip: ClipId,
        /// The part.
        part: PartNumber,
        /// Change only this track's placements, as for [`EditCommand::MidiPartMove`].
        track: Option<TrackId>,
    },

    /// `end` defaults to the clip's own length.
    PlacementAdd {
        /// The clip to place.
        clip: ClipId,
        /// The track it goes on.
        track: TrackId,
        /// Where it starts.
        start: Tick,
        #[serde(default)]
        /// Where it ends; the clip's own length when left out.
        end: Option<Tick>,
        #[serde(default)]
        /// A sub-track of the track; the main row when left out.
        sub_track: Option<SubTrackId>,
    },
    /// Keeps the placement's length. `track` defaults to the current track. With neither
    /// `track` nor `sub_track` the row stays. Otherwise the row is `sub_track`, which must be
    /// on the track, or the main row without one.
    PlacementMove {
        /// The placement to move.
        placement: PlacementId,
        /// Its new start.
        start: Tick,
        #[serde(default)]
        /// A new track, or `None` to stay.
        track: Option<TrackId>,
        #[serde(default)]
        /// A sub-track of the track it ends up on.
        sub_track: Option<SubTrackId>,
    },
    /// Removes a placement.
    PlacementRemove {
        /// The placement.
        placement: PlacementId,
    },
    /// Moves one or both edges of a placement. For audio and empty clips the edges are clamped
    /// to what the clip holds, so a placement can shrink and grow back but never shows more.
    /// A MIDI clip loops instead: either edge goes as far as [`crate::MAX_LOOP_PASSES`]
    /// repeats.
    PlacementResize {
        /// The placement to resize.
        placement: PlacementId,
        /// Its new start.
        start: Tick,
        /// Its new end.
        end: Tick,
    },
    /// Cuts every listed placement that spans `at` into two. Placements `at` does not fall
    /// inside are left alone.
    PlacementSplit {
        /// The placements to cut in two.
        placements: Vec<PlacementId>,
        /// Where to cut.
        at: Tick,
    },
    /// Places another use of the same clip, showing the same part of it.
    PlacementDuplicate {
        /// The placement to copy.
        placement: PlacementId,
        /// The track of the copy.
        track: TrackId,
        /// Where the copy starts.
        start: Tick,
        #[serde(default)]
        /// A sub-track of that track; the main row when left out.
        sub_track: Option<SubTrackId>,
    },
    /// Creates an empty placeholder clip and places it.
    PlacementAddEmpty {
        /// The track of the new empty placement.
        track: TrackId,
        /// Where it starts.
        start: Tick,
        /// Where it ends.
        end: Tick,
        #[serde(default)]
        /// A sub-track of the track; the main row when left out.
        sub_track: Option<SubTrackId>,
    },

    /// `index` defaults to the end of the chain.
    DeviceInsert {
        /// The chain the device goes into.
        target: DeviceTarget,
        #[serde(default)]
        /// Its position in the chain; the end when left out.
        index: Option<usize>,
        #[serde(default)]
        /// Its name; the device kind's name when left out.
        name: Option<String>,
        /// The device and its settings.
        device: DeviceKind,
    },
    /// Swaps the instrument of a track, or of a chain in an instrument container, for a new
    /// one. The effects, notes, part, sends and mixer stay.
    GeneratorReplace {
        /// The instrument track or the chain.
        target: DeviceTarget,
        /// The new generator and its settings.
        device: DeviceKind,
    },
    /// Removes a device.
    DeviceRemove {
        /// The device.
        device: DeviceId,
    },
    /// Moves a device within its chain, or to another one. An instrument stays in its chain.
    DeviceMove {
        /// The device to move.
        device: DeviceId,
        /// Its new position in the chain it ends up in.
        index: usize,
        #[serde(default)]
        /// The chain it goes to; its own when left out.
        target: Option<DeviceTarget>,
    },
    /// Turns a device off or back on.
    DeviceSetBypass {
        /// The device.
        device: DeviceId,
        /// Whether the signal skips it.
        bypassed: bool,
    },
    /// Whether a plugin is given two notes on one key at once.
    DeviceSetOverlappingNotes {
        /// The device, which holds a plugin.
        device: DeviceId,
        /// `None` to go by what the plugin says.
        allowed: Option<bool>,
    },
    /// Renames a device.
    DeviceRename {
        /// The device.
        device: DeviceId,
        /// Its new name.
        name: String,
    },
    /// Sets one device parameter.
    SetDeviceParam {
        /// The device.
        device: DeviceId,
        /// The parameter.
        param: ParamId,
        /// Its new value.
        value: f64,
    },
    /// Starts a plugin from a stored state, and drops the values set on top of the old one.
    DeviceLoadState {
        /// The third-party device.
        device: DeviceId,
        /// The state, which the project must already hold.
        sha256: String,
    },
    /// Shows a plugin parameter as a knob on the device's card.
    DevicePinParam {
        /// The third-party device.
        device: DeviceId,
        /// A `plugin.<id>` parameter.
        param: ParamId,
    },
    /// Takes a plugin parameter off the device's card.
    DeviceUnpinParam {
        /// The third-party device.
        device: DeviceId,
        /// A `plugin.<id>` parameter.
        param: ParamId,
    },

    /// Adds an effect container with one empty chain. Instrument containers come from
    /// [`EditCommand::DeviceWrap`].
    ContainerAdd {
        /// The chain it goes into.
        target: DeviceTarget,
        #[serde(default)]
        /// Its position in the chain; the end when left out.
        index: Option<usize>,
        #[serde(default)]
        /// Its name; "Effect container" when left out.
        name: Option<String>,
    },
    /// Puts neighbouring devices of one chain in a new container, as its first chain. It is an
    /// instrument container when the instrument is among them.
    DeviceWrap {
        /// The devices.
        devices: Vec<DeviceId>,
        #[serde(default)]
        /// The container's name.
        name: Option<String>,
    },
    /// Puts the devices of a container's only chain where the container was. The chain's mixer
    /// settings go away. On a track, the part of an instrument's chain becomes part 1 in the
    /// track's clips, and what part 1 held takes its number.
    ContainerUnwrap {
        /// The container, with one chain left.
        container: DeviceId,
    },
    /// Adds a chain at the end of a container. An instrument container gets the Basic Synth
    /// when no device is given.
    ChainAdd {
        /// The container.
        container: DeviceId,
        #[serde(default)]
        /// Its name; the device's name, or "Chain N", when left out.
        name: Option<String>,
        #[serde(default)]
        /// The part it plays, only in a track's own instrument container. One that nothing
        /// uses when left out.
        part: Option<PartNumber>,
        #[serde(default)]
        /// Its first device.
        device: Option<DeviceKind>,
    },
    /// Removes a chain with everything in it. Clips keep their notes.
    ChainRemove {
        /// The chain.
        chain: ChainId,
    },
    /// Reorders a chain within its container.
    ChainMove {
        /// The chain.
        chain: ChainId,
        /// Its new position, from 0.
        index: usize,
    },
    /// Renames a chain.
    ChainRename {
        /// The chain.
        chain: ChainId,
        /// Its new name.
        name: String,
    },
    /// Changes a chain's fader, pan, mute or solo. Values left out stay as they are.
    ChainSetMixer {
        /// The chain.
        chain: ChainId,
        #[serde(default)]
        /// Fader level in dB.
        gain_db: Option<f32>,
        #[serde(default)]
        /// Pan from -1.0 (left) to 1.0 (right).
        pan: Option<f32>,
        #[serde(default)]
        /// Whether the chain is silenced.
        mute: Option<bool>,
        #[serde(default)]
        /// Whether only soloed chains are heard, this one among them.
        solo: Option<bool>,
    },
    /// Changes which part a chain of a track's own instrument container plays.
    ChainSetPart {
        /// The chain.
        chain: ChainId,
        #[serde(default)]
        /// The part. One that nothing uses when left out.
        part: Option<PartNumber>,
    },

    /// Sends a copy of a track's or group's signal to a bus.
    RoutingAddSend {
        /// The sending track or group.
        from: MixerChannel,
        /// The receiving bus.
        to_bus: TrackId,
        #[serde(default)]
        /// The send's level in dB.
        gain_db: f32,
        #[serde(default)]
        /// Whether the copy is taken before the fader.
        pre_fader: bool,
    },
    /// Removes a send.
    RoutingRemoveSend {
        /// The sending track or group.
        from: MixerChannel,
        /// The receiving bus.
        to_bus: TrackId,
    },
    /// Changes an existing send in place. A field left out keeps its value.
    RoutingSetSend {
        /// The sending track or group.
        from: MixerChannel,
        /// The receiving bus.
        to_bus: TrackId,
        #[serde(default)]
        /// A new level in dB.
        gain_db: Option<f32>,
        #[serde(default)]
        /// A new tap point.
        pre_fader: Option<bool>,
    },
    /// Connects a plugin's side input, or replaces what it has.
    RoutingSetSidechain {
        /// The plugin that receives.
        to_device: DeviceId,
        /// Which of its inputs, counting the main one.
        port: u32,
        /// What feeds it.
        from: SidechainSource,
        #[serde(default = "before_the_fader")]
        /// Whether the signal is taken before the source's fader. True when left out.
        pre_fader: bool,
    },
    /// Disconnects a plugin's side input.
    RoutingRemoveSidechain {
        /// The plugin.
        to_device: DeviceId,
        /// Which of its inputs.
        port: u32,
    },
}

fn before_the_fader() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
/// One thing to do with a project that does not change its data by itself.
pub enum RuntimeAction {
    /// Starts playing.
    TransportPlay,
    /// Stops where it is.
    TransportPause,
    /// Stops and goes back to the start.
    TransportStop,
    /// Moves the transport.
    TransportSeek {
        /// Where to.
        tick: Tick,
    },
    /// Sets or clears the loop.
    SetLoop {
        /// The loop, or `None` to stop looping.
        range: Option<TickRange>,
    },
    /// Renders the whole project to a WAV file.
    RenderMixdown {
        /// The file to write.
        out: PathBuf,
    },
    /// Returns the project.
    InspectState,
    /// Loads a third-party device's plugin again after it failed or was disabled.
    PluginRetry {
        /// The device.
        device: DeviceId,
    },
    /// Opens the window that a third-party device's plugin brings itself. The plugin has to be
    /// loaded, and telemetry says when the window is open.
    PluginOpenGui {
        /// The device.
        device: DeviceId,
    },
    /// Closes a plugin's own window.
    PluginCloseGui {
        /// The device.
        device: DeviceId,
    },
    /// Opens the sound card and starts the engine, replacing a running one.
    StartAudio(AudioOutputSettings),
    /// Stops the engine and closes the sound card.
    StopAudio,
    /// Arms or disarms a track for recording. An armed track with a monitor mode of `auto`
    /// plays its input while the transport is stopped. Arming is not saved with the project.
    TrackArm {
        /// The track.
        track: TrackId,
        /// Arm when true, disarm when false.
        armed: bool,
    },
    /// Records every armed track from the current position and plays.
    RecordStart,
    /// Stops recording and adds the takes to the project as one undo step. The transport keeps
    /// playing.
    RecordStop,
    /// Sounds one note on a track's instrument, replacing the last. `None` releases it.
    AuditionNote {
        /// The note, or `None` to release.
        note: Option<AuditionNote>,
    },
    /// Sounds several notes on a track's instrument at once, as the typing keyboard does. It
    /// takes the place of [`RuntimeAction::AuditionNote`], and no pitches releases them.
    HoldKeys {
        /// The instrument track that plays them.
        track: TrackId,
        #[serde(default)]
        /// The part they stand for: the instruments that play it sound them. Part 1 when left
        /// out.
        part: PartNumber,
        /// The MIDI keys held down, 0 to 127.
        pitches: Vec<u8>,
        /// How hard they are struck, 1 to 127.
        velocity: u8,
    },
}

impl RuntimeAction {
    /// The action's name as written in scripts, for error messages.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            RuntimeAction::TransportPlay => "transport_play",
            RuntimeAction::TransportPause => "transport_pause",
            RuntimeAction::TransportStop => "transport_stop",
            RuntimeAction::TransportSeek { .. } => "transport_seek",
            RuntimeAction::SetLoop { .. } => "set_loop",
            RuntimeAction::RenderMixdown { .. } => "render_mixdown",
            RuntimeAction::InspectState => "inspect_state",
            RuntimeAction::PluginRetry { .. } => "plugin_retry",
            RuntimeAction::PluginOpenGui { .. } => "plugin_open_gui",
            RuntimeAction::PluginCloseGui { .. } => "plugin_close_gui",
            RuntimeAction::StartAudio(_) => "start_audio",
            RuntimeAction::StopAudio => "stop_audio",
            RuntimeAction::TrackArm { .. } => "track_arm",
            RuntimeAction::RecordStart => "record_start",
            RuntimeAction::RecordStop => "record_stop",
            RuntimeAction::AuditionNote { .. } => "audition_note",
            RuntimeAction::HoldKeys { .. } => "hold_keys",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_runtime_action_is_named_after_its_script_tag() {
        let actions = [
            RuntimeAction::TransportPlay,
            RuntimeAction::TransportPause,
            RuntimeAction::TransportStop,
            RuntimeAction::TransportSeek { tick: Tick(0) },
            RuntimeAction::PluginRetry {
                device: DeviceId::new(1),
            },
            RuntimeAction::PluginOpenGui {
                device: DeviceId::new(1),
            },
            RuntimeAction::PluginCloseGui {
                device: DeviceId::new(1),
            },
            RuntimeAction::SetLoop { range: None },
            RuntimeAction::RenderMixdown {
                out: PathBuf::from("a.wav"),
            },
            RuntimeAction::InspectState,
            RuntimeAction::StartAudio(AudioOutputSettings::default()),
            RuntimeAction::StopAudio,
            RuntimeAction::TrackArm {
                track: TrackId::new(1),
                armed: true,
            },
            RuntimeAction::RecordStart,
            RuntimeAction::RecordStop,
            RuntimeAction::AuditionNote { note: None },
            RuntimeAction::HoldKeys {
                track: TrackId::new(1),
                part: PartNumber::FIRST,
                pitches: vec![60, 64],
                velocity: 100,
            },
        ];
        for action in actions {
            let json = serde_json::to_value(&action).unwrap();
            assert_eq!(json["cmd"], action.name());
        }
    }

    #[test]
    fn a_note_command_without_a_part_means_part_one() {
        let command: EditCommand = serde_json::from_str(
            r#"{"cmd":"midi_note_add","clip":1,"start":0,"length":1,"pitch":60,"velocity":1}"#,
        )
        .unwrap();

        assert!(matches!(
            command,
            EditCommand::MidiNoteAdd {
                part: PartNumber::FIRST,
                ..
            }
        ));
    }

    #[test]
    fn edit_command_reads_flat_json_with_defaults() {
        let command: EditCommand =
            serde_json::from_str(r#"{"cmd":"track_set_mixer","track":3,"gain_db":-6.0}"#).unwrap();

        assert_eq!(
            command,
            EditCommand::TrackSetMixer {
                track: TrackId::new(3),
                gain_db: Some(-6.0),
                pan: None,
                mute: None,
                solo: None,
            }
        );
    }

    #[test]
    fn edit_command_rejects_unknown_fields_and_commands() {
        for json in [
            r#"{"cmd":"track_remove","track":1,"extra":true}"#,
            r#"{"cmd":"explode"}"#,
        ] {
            assert!(serde_json::from_str::<EditCommand>(json).is_err(), "{json}");
        }
    }

    #[test]
    fn audio_actions_read_flat_json_and_fill_defaults() {
        let start: RuntimeAction =
            serde_json::from_str(r#"{"cmd":"start_audio","host":"alsa"}"#).unwrap();
        let stop: RuntimeAction = serde_json::from_str(r#"{"cmd":"stop_audio"}"#).unwrap();

        assert_eq!(
            start,
            RuntimeAction::StartAudio(AudioOutputSettings {
                host: Some("alsa".to_owned()),
                device: None,
                input_device: None,
                buffer_frames: 128,
            })
        );
        assert_eq!(stop, RuntimeAction::StopAudio);
        assert!(
            serde_json::from_str::<RuntimeAction>(r#"{"cmd":"start_audio","volume":1}"#).is_err()
        );
    }

    #[test]
    fn device_param_command_uses_the_text_param_id() {
        let command: EditCommand = serde_json::from_str(
            r#"{"cmd":"set_device_param","device":9,"param":"eq.2.freq_hz","value":1200}"#,
        )
        .unwrap();

        assert!(matches!(command, EditCommand::SetDeviceParam { value, .. } if value == 1200.0));
    }
}
