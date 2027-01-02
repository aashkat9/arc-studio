//! CLAP plugins for Arc's tests: a gain with a delay, and a sine synth.
//!
//! The file name of the bundle picks a fault, so a test gets one by copying the library:
//! `crash.clap` aborts while loading, `hang.clap` never finishes, `noisy.clap` prints to
//! stdout, `badparams.clap` reports unusable numbers and text, `nan.clap` outputs NaN,
//! `flood.clap` sends thousands of events in every block, `midionly.clap` takes notes as
//! MIDI only, `restartloop.clap` asks for a restart in every block, `slow.clap` takes a second
//! to activate, `crashactivate.clap` aborts while activating, `timer.clap` turns its gain
//! down to -6 dB from a timer, `selfedit.clap` flips a value no parameter shows once its gain
//! is set to -12 dB, `hangsave.clap` never finishes saving its state, and `fd.clap` turns its
//! gain down to -6 dB once a file descriptor it asked to have watched can be read.
//! In `both.clap` the gain says it is an instrument as well as an effect. The synth of
//! `overlap.clap` tells notes on one key apart by their IDs and says so, until controller 119
//! is set below 64.
//!
//! `crashprocess.clap` aborts in the first block it is given. `burn.clap` keeps the CPU busy
//! for half a second in every block.
//!
//! For the scanner: `crashcreate.clap` aborts while creating the gain, `hangcreate.clap` never
//! finishes creating the synth, `slowcreate.clap` takes 1.5 s to create each plugin, and
//! `spawner.clap` leaves a `sleep` process running, its process ID in `spawner.pid`.
//!
//! `editor.clap`, `fixededitor.clap` (its window cannot be resized) and `floating.clap` (it
//! opens its own window) have an editor; see [`perform`].

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::gui::PluginGui;
use clack_extensions::latency::{PluginLatency, PluginLatencyImpl};
use clack_extensions::note_ports::{
    NoteDialect, NoteDialects, NotePortInfo, NotePortInfoWriter, PluginNotePorts,
    PluginNotePortsImpl,
};
use clack_extensions::params::{
    ParamDisplayWriter, ParamInfo, ParamInfoFlags, ParamInfoWriter, PluginMainThreadParams,
    PluginParams,
};
use clack_extensions::state::{HostState, PluginState, PluginStateImpl};
use clack_extensions::tail::PluginTail;
use clack_extensions::timer::{HostTimer, PluginTimer, PluginTimerImpl, TimerId};
use clack_extensions::voice_info::{
    HostVoiceInfo, PluginVoiceInfo, PluginVoiceInfoImpl, VoiceInfo, VoiceInfoFlags,
};
use clack_plugin::entry::prelude::*;
use clack_plugin::events::io::{InputEvents, OutputEvents};
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::plugin::features::{AUDIO_EFFECT, INSTRUMENT, STEREO};
use clack_plugin::prelude::*;
use clack_plugin::stream::{InputStream, OutputStream};

#[cfg(target_os = "linux")]
pub mod display;
mod editor;
#[cfg(target_os = "linux")]
mod fd;
mod gain;
mod side;
mod synth;

use editor::{EditorMain, EditorShared};
use gain::GainProcessor;
use side::{Side, SideFixed};
use synth::SynthProcessor;

pub use editor::{EDITOR_SIZE, calls, perform};
pub use gain::FLOOD_EVENTS;

pub const GAIN_ID: &str = "arc.test.gain-delay";
pub const SYNTH_ID: &str = "arc.test.sine-synth";
/// "Side Input": an effect with a side input that the host can switch. It is only in bundles
/// whose name begins with `side`, `monoside` or `quadside`.
pub const SIDE_ID: &str = "arc.test.side-input";
/// "Side Input" without the extension that switches its inputs.
pub const SIDE_FIXED_ID: &str = "arc.test.side-input-fixed";

const STATE_MAGIC: &[u8; 4] = b"ATST";
const STATE_BYTES: usize = 17;

/// The built plugin library. Cargo is asked for its path, because the layout of the build folder
/// differs between Cargo versions. The first call in a process may build it.
///
/// # Errors
///
/// Returns an error when Cargo cannot be run, the build fails, or it reports no library.
pub fn library() -> io::Result<PathBuf> {
    static LIBRARY: Mutex<Option<PathBuf>> = Mutex::new(None);

    let mut library = LIBRARY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(path) = library.as_ref() {
        return Ok(path.clone());
    }
    let path = build_library()?;
    *library = Some(path.clone());
    Ok(path)
}

fn build_library() -> io::Result<PathBuf> {
    let output = Command::new(env!("CARGO"))
        .args(["build", "--locked", "--lib", "--message-format=json"])
        .arg("--manifest-path")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!(
            "building the test plugins failed: {message}"
        )));
    }

    let file_name = format!("{DLL_PREFIX}daw_clap_test_plugin{DLL_SUFFIX}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|message| message["filenames"].as_array().cloned())
        .flatten()
        .filter_map(|file| file.as_str().map(PathBuf::from))
        .find(|file| {
            file.file_name()
                .is_some_and(|name| name == file_name.as_str())
        })
        .ok_or_else(|| io::Error::other(format!("Cargo did not report {file_name}")))
}

/// Copies the built plugin library to `dir/{stem}.clap`.
///
/// # Errors
///
/// Returns the error of finding or copying the library.
pub fn install(dir: &Path, stem: &str) -> io::Result<PathBuf> {
    let bundle = dir.join(format!("{stem}.clap"));
    std::fs::copy(library()?, &bundle)?;
    Ok(bundle)
}

/// The bytes the gain plugin saves. `inverted` is a value no parameter shows.
#[must_use]
pub fn state_bytes(gain_db: f64, latency: u32, inverted: bool) -> Vec<u8> {
    let mut bytes = STATE_MAGIC.to_vec();
    bytes.extend(gain_db.to_le_bytes());
    bytes.extend(latency.to_le_bytes());
    bytes.push(u8::from(inverted));
    bytes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    BadParams,
    Nan,
    Flood,
    MidiOnly,
    RestartLoop,
    Slow,
    CrashActivate,
    Timer,
    SelfEdit,
    HangSave,
    Fd,
    Editor,
    FixedEditor,
    Floating,
    Both,
    CrashCreate,
    HangCreate,
    SlowCreate,
    CrashProcess,
    Burn,
    Overlap,
}

impl Fault {
    fn has_editor(self) -> bool {
        matches!(self, Self::Editor | Self::FixedEditor | Self::Floating)
    }
}

pub struct TestEntry {
    factory: PluginFactoryWrapper<TestFactory>,
}

impl Entry for TestEntry {
    fn new(bundle_path: Option<&CStr>) -> Result<Self, EntryLoadError> {
        let bundle = bundle_path
            .and_then(|path| path.to_str().ok())
            .map(Path::new);
        let stem = bundle.and_then(|path| path.file_stem()?.to_str());
        let mut fault = Fault::None;
        match stem {
            Some("crash") => std::process::abort(),
            Some("hang") => loop {
                std::thread::sleep(Duration::from_secs(1));
            },
            Some("noisy") => println!("a plugin that writes to stdout {{not json"),
            Some("badparams") => fault = Fault::BadParams,
            Some("nan") => fault = Fault::Nan,
            Some("flood") => fault = Fault::Flood,
            Some("midionly") => fault = Fault::MidiOnly,
            Some("restartloop") => fault = Fault::RestartLoop,
            Some("slow") => fault = Fault::Slow,
            Some("crashactivate") => fault = Fault::CrashActivate,
            Some("timer") => fault = Fault::Timer,
            Some("selfedit") => fault = Fault::SelfEdit,
            Some("hangsave") => fault = Fault::HangSave,
            Some("fd") => fault = Fault::Fd,
            Some("editor") => fault = Fault::Editor,
            Some("fixededitor") => fault = Fault::FixedEditor,
            Some("floating") => fault = Fault::Floating,
            Some("both") => fault = Fault::Both,
            Some("crashcreate") => fault = Fault::CrashCreate,
            Some("hangcreate") => fault = Fault::HangCreate,
            Some("slowcreate") => fault = Fault::SlowCreate,
            Some("crashprocess") => fault = Fault::CrashProcess,
            Some("burn") => fault = Fault::Burn,
            Some("overlap") => fault = Fault::Overlap,
            #[cfg(unix)]
            Some("spawner") => leave_a_process(bundle)?,
            _ => {}
        }
        Ok(Self {
            factory: PluginFactoryWrapper::new(TestFactory::new(
                fault,
                stem.and_then(side_channels),
                bundle.map(Path::to_path_buf),
            )),
        })
    }

    fn declare_factories<'a>(&'a self, builder: &mut EntryFactories<'a>) {
        builder.register_factory(&self.factory);
    }
}

clack_export_entry!(TestEntry);

/// The channels of the side input of the bundle's "Side Input" plugins, if it has them.
fn side_channels(stem: &str) -> Option<u32> {
    [("side", 2), ("monoside", 1), ("quadside", 4)]
        .into_iter()
        .find_map(|(name, channels)| (stem == name).then_some(channels))
}

#[cfg(unix)]
fn leave_a_process(bundle: Option<&Path>) -> Result<(), EntryLoadError> {
    let bundle = bundle.ok_or(EntryLoadError)?;
    let child = Command::new("sleep")
        .arg("600")
        .spawn()
        .map_err(|_| EntryLoadError)?;
    std::fs::write(bundle.with_extension("pid"), child.id().to_string()).map_err(|_| EntryLoadError)
}

struct TestFactory {
    gain: PluginDescriptor,
    synth: PluginDescriptor,
    sides: [PluginDescriptor; 2],
    /// The channels of their side input. `None` for a bundle without them.
    side_channels: Option<u32>,
    fault: Fault,
    bundle: Option<PathBuf>,
}

impl TestFactory {
    fn new(fault: Fault, side_channels: Option<u32>, bundle: Option<PathBuf>) -> Self {
        let side = |id, name| {
            PluginDescriptor::new(id, name)
                .with_vendor("Arc")
                .with_version("1.0.0")
                .with_features([AUDIO_EFFECT, STEREO])
        };
        let mut gain = PluginDescriptor::new(GAIN_ID, "Test Gain")
            .with_vendor("Arc")
            .with_version("1.0.0")
            .with_features([AUDIO_EFFECT, STEREO]);
        if fault == Fault::Both {
            gain = gain.with_features([INSTRUMENT, AUDIO_EFFECT]);
        }
        if fault == Fault::BadParams {
            // Longer than any field Arc keeps, with control characters in it.
            let text =
                CString::new(format!("bad\u{1}\n{}", "x".repeat(10_000))).unwrap_or_default();
            gain = gain.with_description(text.to_str().unwrap_or_default());
        }
        Self {
            gain,
            synth: PluginDescriptor::new(SYNTH_ID, "Test Synth")
                .with_vendor("Arc")
                .with_version("1.0.0")
                .with_features([INSTRUMENT, STEREO]),
            sides: [
                side(SIDE_ID, "Side Input"),
                side(SIDE_FIXED_ID, "Side Input Fixed"),
            ],
            side_channels,
            fault,
            bundle,
        }
    }
}

impl PluginFactoryImpl for TestFactory {
    fn plugin_count(&self) -> u32 {
        if self.side_channels.is_some() { 4 } else { 2 }
    }

    fn plugin_descriptor(&self, index: u32) -> Option<&PluginDescriptor> {
        match index {
            0 => Some(&self.gain),
            1 => Some(&self.synth),
            2 | 3 if self.side_channels.is_some() => self.sides.get(index as usize - 2),
            _ => None,
        }
    }

    fn create_plugin<'a>(
        &'a self,
        host_info: HostInfo<'a>,
        plugin_id: &CStr,
    ) -> Option<PluginInstance<'a>> {
        let fault = self.fault;
        match fault {
            Fault::CrashCreate if Some(plugin_id) == self.gain.id() => std::process::abort(),
            Fault::HangCreate if Some(plugin_id) == self.synth.id() => loop {
                std::thread::sleep(Duration::from_secs(1));
            },
            Fault::SlowCreate => std::thread::sleep(Duration::from_millis(1500)),
            _ => {}
        }
        let bundle = fault.has_editor().then(|| self.bundle.clone()).flatten();
        if Some(plugin_id) == self.gain.id() {
            Some(PluginInstance::new::<Gain>(
                host_info,
                &self.gain,
                move |_host| Ok(Shared::new(fault, bundle)),
                |host, shared| {
                    let has_timer = matches!(shared.fault, Fault::Timer | Fault::SelfEdit);
                    if (has_timer || shared.fault.has_editor())
                        && let Some(timers) = host.shared().get_extension::<HostTimer>()
                    {
                        timers.register_timer(&host, 10)?;
                    }
                    #[cfg(target_os = "linux")]
                    let pipe = fd::watch_pipe(&host, shared.fault)?;
                    Ok(MainThread {
                        host,
                        shared,
                        instrument: false,
                        side: None,
                        editor: EditorMain::default(),
                        #[cfg(target_os = "linux")]
                        pipe,
                    })
                },
            ))
        } else if let Some(channels) = self.side_channels
            && let Some(index) = self
                .sides
                .iter()
                .position(|side| side.id() == Some(plugin_id))
        {
            let bundle = self.bundle.clone();
            let shared = move |_host| Ok(Shared::new(fault, bundle));
            let main = move |host, shared| {
                Ok(MainThread {
                    host,
                    shared,
                    instrument: false,
                    side: Some(channels),
                    editor: EditorMain::default(),
                    #[cfg(target_os = "linux")]
                    pipe: None,
                })
            };
            let descriptor = &self.sides[index];
            Some(if index == 0 {
                PluginInstance::new::<Side>(host_info, descriptor, shared, main)
            } else {
                PluginInstance::new::<SideFixed>(host_info, descriptor, shared, main)
            })
        } else if Some(plugin_id) == self.synth.id() {
            Some(PluginInstance::new::<Synth>(
                host_info,
                &self.synth,
                move |_host| Ok(Shared::new(fault, None)),
                |host, shared| {
                    Ok(MainThread {
                        host,
                        shared,
                        instrument: true,
                        side: None,
                        editor: EditorMain::default(),
                        #[cfg(target_os = "linux")]
                        pipe: None,
                    })
                },
            ))
        } else {
            None
        }
    }
}

/// What the main thread and the audio processor share.
pub struct Shared {
    fault: Fault,
    gain_bits: AtomicU64,
    latency: AtomicU32,
    active_latency: AtomicU32,
    inverted: AtomicBool,
    /// What the synth of `overlap.clap` answers, and whether the host has to hear of it.
    overlapping: AtomicBool,
    overlapping_changed: AtomicBool,
    /// Whether the side input is on. It starts on, as CLAP says.
    side_on: AtomicBool,
    editor: EditorShared,
}

impl Shared {
    fn new(fault: Fault, bundle: Option<PathBuf>) -> Self {
        Self {
            fault,
            editor: EditorShared::new(bundle),
            gain_bits: AtomicU64::new(0.0_f64.to_bits()),
            latency: AtomicU32::new(64),
            active_latency: AtomicU32::new(64),
            inverted: AtomicBool::new(false),
            overlapping: AtomicBool::new(fault == Fault::Overlap),
            overlapping_changed: AtomicBool::new(false),
            side_on: AtomicBool::new(true),
        }
    }

    fn gain_db(&self) -> f64 {
        f64::from_bits(self.gain_bits.load(Ordering::Relaxed))
    }

    fn set_param(&self, param: u32, value: f64) {
        match param {
            0 => self.gain_bits.store(value.to_bits(), Ordering::Relaxed),
            // The range of the parameter keeps the cast in bounds.
            1 => self
                .latency
                .store(value.clamp(0.0, 4096.0) as u32, Ordering::Relaxed),
            _ => {}
        }
    }

    fn apply_events(&self, events: &InputEvents) {
        for event in events {
            let Some(CoreEventSpace::ParamValue(change)) = event.as_core_event() else {
                continue;
            };
            if let Some(param) = change.param_id() {
                self.editor
                    .log(&format!("param {param} {}", change.value()));
                self.set_param(param.get(), change.value());
            }
        }
    }
}

impl PluginShared<'_> for Shared {}

pub struct MainThread<'a> {
    host: HostMainThreadHandle<'a>,
    shared: &'a Shared,
    instrument: bool,
    /// The channels of the "Side Input" plugin's second input.
    side: Option<u32>,
    editor: EditorMain,
    #[cfg(target_os = "linux")]
    pipe: Option<fd::Pipe>,
}

impl Drop for MainThread<'_> {
    fn drop(&mut self) {
        self.shared.editor.log("plugin destroyed");
    }
}

impl<'a> PluginMainThread<'a, Shared> for MainThread<'a> {
    fn on_main_thread(&self) {
        if self
            .shared
            .overlapping_changed
            .swap(false, Ordering::Relaxed)
            && let Some(voice_info) = self.host.shared().get_extension::<HostVoiceInfo>()
        {
            voice_info.changed(&self.host);
        }
    }
}

impl PluginVoiceInfoImpl for MainThread<'_> {
    fn get(&self) -> Option<VoiceInfo> {
        let flags = if self.shared.overlapping.load(Ordering::Relaxed) {
            VoiceInfoFlags::SUPPORTS_OVERLAPPING_NOTES
        } else {
            VoiceInfoFlags::empty()
        };
        Some(VoiceInfo {
            voice_count: 128,
            voice_capacity: 128,
            flags,
        })
    }
}

struct Gain;

impl Plugin for Gain {
    type AudioProcessor<'a> = GainProcessor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, shared: Option<&Shared>) {
        if shared.is_some_and(|shared| shared.fault.has_editor()) {
            builder.register::<PluginGui>();
        }
        #[cfg(target_os = "linux")]
        builder.register::<clack_extensions::posix_fd::PluginPosixFd>();
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginParams>()
            .register::<PluginState>()
            .register::<PluginLatency>()
            .register::<PluginTail>()
            .register::<PluginTimer>();
    }
}

struct Synth;

impl Plugin for Synth {
    type AudioProcessor<'a> = SynthProcessor<'a>;
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, shared: Option<&Shared>) {
        if shared.is_some_and(|shared| shared.fault == Fault::Overlap) {
            builder.register::<PluginVoiceInfo>();
        }
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginNotePorts>()
            .register::<PluginTail>();
    }
}

impl PluginTimerImpl for MainThread<'_> {
    fn on_timer(&self, _timer_id: TimerId) {
        if self.shared.fault.has_editor() {
            self.perform_commands();
            return;
        }
        if self.shared.fault != Fault::SelfEdit {
            self.shared.set_param(0, -6.0);
            return;
        }
        if self.shared.gain_db() != -12.0 || self.shared.inverted.swap(true, Ordering::Relaxed) {
            return;
        }
        if let Some(state) = self.host.shared().get_extension::<HostState>() {
            state.mark_dirty(&self.host);
        }
    }
}

impl PluginLatencyImpl for MainThread<'_> {
    /// What the delay was at the last activation: a change needs a restart.
    fn get(&self) -> u32 {
        self.shared.active_latency.load(Ordering::Relaxed)
    }
}

impl PluginStateImpl for MainThread<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        if self.shared.fault == Fault::HangSave {
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let bytes = state_bytes(
            self.shared.gain_db(),
            self.shared.latency.load(Ordering::Relaxed),
            self.shared.inverted.load(Ordering::Relaxed),
        );
        output.write_all(&bytes)?;
        Ok(())
    }

    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes)?;
        let wrong = || PluginError::Message("not a test plugin state");
        if bytes.len() != STATE_BYTES || !bytes.starts_with(STATE_MAGIC) {
            return Err(wrong());
        }
        let gain = f64::from_le_bytes(bytes[4..12].try_into().map_err(|_| wrong())?);
        let latency = u32::from_le_bytes(bytes[12..16].try_into().map_err(|_| wrong())?);
        self.shared.set_param(0, gain);
        self.shared.set_param(1, f64::from(latency));
        self.shared
            .inverted
            .store(bytes[16] != 0, Ordering::Relaxed);
        Ok(())
    }
}

/// Both plugins have a stereo output; only the gain has an input.
impl PluginAudioPortsImpl for MainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        if is_input && self.side.is_some() {
            return 2;
        }
        u32::from(!(is_input && self.instrument))
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index == 1
            && is_input
            && let Some(channel_count) = self.side
        {
            writer.set(&AudioPortInfo {
                id: ClapId::new(2),
                name: b"Sidechain",
                channel_count,
                flags: AudioPortFlags::empty(),
                port_type: None,
                in_place_pair: None,
            });
        }
        if index != 0 {
            return;
        }
        writer.set(&AudioPortInfo {
            id: ClapId::new(u32::from(is_input)),
            name: b"Main",
            channel_count: 2,
            flags: AudioPortFlags::IS_MAIN,
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: None,
        });
    }
}

impl PluginNotePortsImpl for MainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        u32::from(is_input && self.instrument)
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut NotePortInfoWriter) {
        if index != 0 || !is_input {
            return;
        }
        let (supported_dialects, preferred) = if self.shared.fault == Fault::MidiOnly {
            (NoteDialects::MIDI, NoteDialect::Midi)
        } else {
            (NoteDialects::CLAP | NoteDialects::MIDI, NoteDialect::Clap)
        };
        writer.set(&NotePortInfo {
            id: ClapId::new(0),
            name: b"Notes",
            supported_dialects,
            preferred_dialect: Some(preferred),
        });
    }
}

impl PluginMainThreadParams for MainThread<'_> {
    fn count(&self) -> u32 {
        if self.shared.fault == Fault::BadParams {
            3
        } else {
            2
        }
    }

    fn get_info(&self, param_index: u32, writer: &mut ParamInfoWriter) {
        let (name, min, max, default) = match param_index {
            0 => (b"gain".as_slice(), -60.0, 12.0, 0.0),
            1 => (b"latency".as_slice(), 0.0, 4096.0, 64.0),
            2 => (b"broken".as_slice(), f64::NAN, f64::NAN, f64::NAN),
            _ => return,
        };
        writer.set(&ParamInfo {
            id: ClapId::new(param_index),
            flags: ParamInfoFlags::IS_AUTOMATABLE,
            cookie: Default::default(),
            name,
            module: b"",
            min_value: min,
            max_value: max,
            default_value: default,
        });
    }

    fn get_value(&self, param_id: ClapId) -> Option<f64> {
        match param_id.get() {
            0 => Some(self.shared.gain_db()),
            1 => Some(f64::from(self.shared.latency.load(Ordering::Relaxed))),
            _ => None,
        }
    }

    fn value_to_text(
        &self,
        param_id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> std::fmt::Result {
        use std::fmt::Write;
        // The gain's text has a unit, so a test can tell it from the bare number.
        if param_id.get() == 0 {
            return write!(writer, "{value:.1} dB");
        }
        write!(writer, "{value}")
    }

    fn text_to_value(&self, _param_id: ClapId, text: &CStr) -> Option<f64> {
        text.to_str().ok()?.parse().ok()
    }

    fn flush(&self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.apply_events(input);
        self.shared.editor.send_edits(output);
    }
}
