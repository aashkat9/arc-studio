//! What a front end sends to start the sound card and what it reads back while the engine runs.
//! Plain data only: the engine's own types never leave `daw-core`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ChainId, DeviceId, GroupId, NoteSupport, Tick, TrackId};

/// Frames per sound card buffer when nothing else is asked for.
pub const DEFAULT_BUFFER_FRAMES: u32 = 128;

fn default_buffer_frames() -> u32 {
    DEFAULT_BUFFER_FRAMES
}

/// Which sound card to play through, and which one to record from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioOutputSettings {
    /// The audio host, such as `alsa`, `pipewire` or `wasapi`. `None` lets the system choose.
    #[serde(default)]
    pub host: Option<String>,
    /// The output device's name. `None` uses the host's default.
    #[serde(default)]
    pub device: Option<String>,
    /// The input device's name, on the same host. `None` opens no input, so nothing can be
    /// monitored or recorded.
    #[serde(default)]
    pub input_device: Option<String>,
    #[serde(default = "default_buffer_frames")]
    /// The frames per buffer to ask for.
    pub buffer_frames: u32,
}

impl Default for AudioOutputSettings {
    fn default() -> Self {
        Self {
            host: None,
            device: None,
            input_device: None,
            buffer_frames: DEFAULT_BUFFER_FRAMES,
        }
    }
}

/// A level as linear gain.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterLevel {
    /// The largest left sample since the previous reading.
    pub left: f32,
    /// The largest right sample since the previous reading.
    pub right: f32,
    /// Over both channels.
    pub rms: f32,
}

impl MeterLevel {
    /// The larger of the two channel peaks.
    #[must_use]
    pub fn peak(&self) -> f32 {
        self.left.max(self.right)
    }
}

/// The latest spectrum of one parametric EQ.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrum {
    /// Levels in dB from 0 Hz up to half the sample rate.
    pub bins_db: Vec<f32>,
    /// Width of one bin in Hz.
    pub bin_width_hz: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Where the transport is.
pub struct TransportTelemetry {
    /// Whether the transport is running.
    pub playing: bool,
    /// Whether a loop range is set.
    pub looping: bool,
    /// What is being heard now.
    pub position_tick: Tick,
    /// What is being heard now, in project samples.
    pub position_samples: u64,
    /// The end of the last placed clip, in project samples.
    pub length_samples: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
/// How the engine is coping.
pub struct HealthTelemetry {
    /// Callbacks that took longer than their buffer lasts, since the engine started.
    pub xrun_count: u64,
    /// Callback time as a percentage of the time one buffer lasts.
    pub cpu_load_pct: f32,
    /// The rate the sound card runs at, which can differ from the project rate.
    pub output_rate_hz: u32,
    /// The frames per sound card buffer. `None` when the device chose its own size, or the
    /// engine has no sound card.
    pub buffer_frames: Option<u32>,
}

/// A take being recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingProgress {
    /// Where the take starts, in project samples, after the sound card's delay is taken off.
    pub start_samples: u64,
    /// Frames captured so far.
    pub frames: u64,
}

/// The sound card input, when one is open.
#[derive(Debug, Clone, PartialEq)]
pub struct InputTelemetry {
    /// The level of every input channel, before any track device.
    pub channels: Vec<MeterLevel>,
    /// How far a recording trails what was heard, in frames. A take is moved earlier by this
    /// much.
    pub round_trip_frames: u32,
    /// The take in progress, when recording.
    pub recording: Option<RecordingProgress>,
}

/// The editor window that a plugin brings itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorState {
    /// The plugin has none.
    Absent,
    /// The plugin has one, but there is no display it can be shown on.
    Unavailable,
    /// It can be opened.
    Closed,
    /// It is open.
    Open,
}

/// What a third-party device's plugin is doing in the running engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalDeviceStatus {
    /// Being set up. Until then an effect passes audio through and a generator is silent.
    Loading,
    /// Playing.
    Loaded {
        /// Frames by which its output trails its input.
        latency_samples: u32,
        /// How it takes notes that overlap on one key.
        note_support: NoteSupport,
        /// Its own editor.
        editor: EditorState,
    },
    /// Not installed, or not found by the last scan.
    Missing,
    /// Deliberately not loaded.
    Disabled {
        /// Why, for the user.
        reason: String,
        /// Its plugin crashed the program while loading; trying it again is up to the user.
        crashed: bool,
    },
    /// It could not be loaded, or stopped working.
    Failed {
        /// Why, for the user.
        reason: String,
    },
}

/// One reading of the running engine. Reading it resets the meter peaks, so read it once per
/// screen update.
#[derive(Debug, Clone, PartialEq)]
pub struct Telemetry {
    /// Where the transport is.
    pub transport: TransportTelemetry,
    /// How the engine is coping.
    pub health: HealthTelemetry,
    /// The level of each track.
    pub tracks: BTreeMap<TrackId, MeterLevel>,
    /// The level of each group.
    pub groups: BTreeMap<GroupId, MeterLevel>,
    /// The level of each chain, after its fader. A chain in a bypassed container has none.
    pub chains: BTreeMap<ChainId, MeterLevel>,
    /// The level of the master.
    pub master: MeterLevel,
    /// The level after each device. A container's is what its chains add up to.
    pub devices: BTreeMap<DeviceId, MeterLevel>,
    /// The spectrum of each parametric EQ.
    pub spectra: BTreeMap<DeviceId, Spectrum>,
    /// What each third-party device's plugin is doing.
    pub plugins: BTreeMap<DeviceId, ExternalDeviceStatus>,
    /// A pinned plugin parameter's value in the plugin's own words, by device and parameter ID.
    /// Missing until the plugin has answered, or when it has no words for it.
    pub plugin_texts: BTreeMap<(DeviceId, u32), String>,
    /// `None` when no input device is open.
    pub input: Option<InputTelemetry>,
}

/// Something worth telling the user about the audio stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioEvent {
    /// The device ran out of data.
    Glitch,
    /// The stream or a part of the engine failed; the text says how.
    StreamError(String),
    /// The output device went away. The engine has already been stopped.
    DeviceLost,
    /// Audio streamed from disk was not loaded in time and played as silence.
    DiskTooSlow,
    /// The input did not keep pace with the output, so a few frames of the monitored sound
    /// were repeated or skipped.
    InputDropout,
    /// The disk could not keep up and part of the take was lost.
    RecordingDropout,
    /// The audio callback ran far too long, which takes a plugin.
    AudioTooSlow {
        /// The plugin that took so long, when one is known.
        plugin: Option<String>,
        /// It did not return, so there is no sound until the program is restarted. Otherwise
        /// the sound card was opened again, with playback stopped.
        stuck: bool,
    },
    /// A recording ended because the device went away, and its takes were added to the
    /// project.
    RecordingSaved {
        /// How many takes were added to the project.
        takes: usize,
    },
    /// A typing-keyboard key went down or up in a plugin's own window.
    PluginKey {
        /// The plugin's device.
        device: DeviceId,
        /// The key's letter on a US layout.
        key: char,
        /// Down rather than up.
        pressed: bool,
    },
    /// A third-party plugin is missing, disabled or not working. Sent once.
    PluginFailed {
        /// The plugin's name.
        name: String,
        /// Why, for the user.
        reason: String,
    },
    /// A third-party plugin plays, but its own editor could not be opened.
    PluginEditorFailed {
        /// The plugin's name.
        name: String,
        /// Why, for the user.
        reason: String,
    },
    /// The newest state of a third-party plugin could not be kept, so the project holds an
    /// older one.
    PluginStateNotSaved {
        /// The plugin's name.
        name: String,
        /// Why, for the user.
        reason: String,
    },
}
