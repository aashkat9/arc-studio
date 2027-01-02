//! The test plugins of each format, so that one test can run for both.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use daw_model::PluginFormat;

/// The test plugins of one format.
pub struct TestPlugins {
    pub format: PluginFormat,
    /// The ID of the effect.
    pub gain: &'static str,
    /// The ID of the instrument.
    pub synth: &'static str,
    install: fn(&Path, &str) -> io::Result<PathBuf>,
}

pub const CLAP: TestPlugins = TestPlugins {
    format: PluginFormat::Clap,
    gain: daw_clap_test_plugin::GAIN_ID,
    synth: daw_clap_test_plugin::SYNTH_ID,
    install: daw_clap_test_plugin::install,
};

pub const VST3: TestPlugins = TestPlugins {
    format: PluginFormat::Vst3,
    gain: daw_vst3_test_plugin::TWIN_GAIN,
    synth: daw_vst3_test_plugin::TWIN_SYNTH,
    install: daw_vst3_test_plugin::install,
};

/// A test gain with a window of 400 by 300.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Editor {
    Plain,
    /// Its window cannot be resized.
    Fixed,
}

/// What can go wrong with a test gain. CLAP picks a fault by file name, VST3 by class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Nan,
    Flood,
    Slow,
    RestartLoop,
    CrashActivate,
    CrashProcess,
    SelfEdit,
    HangSave,
    Burn,
    /// Never gets through being loaded.
    HangCreate,
}

impl TestPlugins {
    /// Installs the plugins as the bundle `dir/{stem}` with this format's extension, and returns
    /// its path. `stem` may name folders under `dir`.
    ///
    /// # Errors
    ///
    /// Returns the error of making the folder, or of finding or copying the library.
    pub fn install(&self, dir: &Path, stem: &str) -> io::Result<PathBuf> {
        if let Some(folder) = dir.join(stem).parent() {
            std::fs::create_dir_all(folder)?;
        }
        (self.install)(dir, stem)
    }

    /// The ID of the gain's parameter in dB.
    #[must_use]
    pub fn gain_param(&self) -> u32 {
        0
    }

    /// The ID of the gain's delay, which is also its latency.
    #[must_use]
    pub fn latency_param(&self) -> u32 {
        1
    }

    /// The value the gain parameter takes for `db`.
    #[must_use]
    pub fn gain_value(&self, db: f64) -> f64 {
        match self.format {
            PluginFormat::Clap => db,
            PluginFormat::Vst3 => daw_vst3_test_plugin::gain_value(db),
        }
    }

    /// The value the delay parameter takes for `frames`.
    #[must_use]
    pub fn latency_value(&self, frames: u32) -> f64 {
        match self.format {
            PluginFormat::Clap => f64::from(frames),
            PluginFormat::Vst3 => daw_vst3_test_plugin::latency_value(frames),
        }
    }

    /// The saved state of the gain `plugin_id`. `inverted` is a value no parameter shows.
    #[must_use]
    pub fn state(&self, plugin_id: &str, db: f64, latency: u32, inverted: bool) -> Vec<u8> {
        match self.format {
            PluginFormat::Clap => daw_clap_test_plugin::state_bytes(db, latency, inverted),
            PluginFormat::Vst3 => daw_vst3_test_plugin::preset(plugin_id, db, latency, inverted),
        }
    }

    /// The file name to install under, and the gain to ask for, to get a window.
    #[must_use]
    pub fn editor(&self, editor: Editor) -> (&'static str, &'static str) {
        use daw_vst3_test_plugin as vst3;

        let (stem, class) = match editor {
            Editor::Plain => ("editor", vst3::TWIN_EDITOR),
            Editor::Fixed => ("fixededitor", vst3::TWIN_EDITOR_FIXED),
        };
        match self.format {
            PluginFormat::Clap => (stem, self.gain),
            PluginFormat::Vst3 => (stem, class),
        }
    }

    /// The gain that turns itself down to -6 dB from a timer. VST3 has one only on Linux.
    #[must_use]
    pub fn timer(&self) -> (&'static str, &'static str) {
        match self.format {
            PluginFormat::Clap => ("timer", self.gain),
            PluginFormat::Vst3 => ("timer", daw_vst3_test_plugin::TWIN_TIMER),
        }
    }

    /// The gain that turns itself down to -6 dB once told about a descriptor. Linux.
    #[must_use]
    pub fn descriptor(&self) -> (&'static str, &'static str) {
        match self.format {
            PluginFormat::Clap => ("fd", self.gain),
            PluginFormat::Vst3 => ("fd", daw_vst3_test_plugin::TWIN_FD),
        }
    }

    /// Has the plugin in `bundle` do something from its window, on the plugin thread. See
    /// [`daw_clap_test_plugin::perform`]. Values are the parameter's own, and VST3 has no
    /// `quiet` and `closed`.
    ///
    /// # Errors
    ///
    /// Returns an error when the plugin does not take the commands.
    pub fn perform(&self, bundle: &Path, commands: &str) -> io::Result<()> {
        match self.format {
            PluginFormat::Clap => daw_clap_test_plugin::perform(bundle, commands),
            PluginFormat::Vst3 => daw_vst3_test_plugin::Probe::open(bundle)?.perform(commands),
        }
    }

    /// Every call the window and the parameters of the plugin in `bundle` got, in the words of
    /// the CLAP gain.
    ///
    /// # Panics
    ///
    /// Panics if the bundle is not a test plugin.
    #[must_use]
    pub fn calls(&self, bundle: &Path) -> Vec<String> {
        match self.format {
            PluginFormat::Clap => daw_clap_test_plugin::calls(bundle),
            PluginFormat::Vst3 => vst3_calls(bundle),
        }
    }

    /// The file name to install under, and the ID to ask for, to get "Side Input": an effect
    /// that puts out what arrives at its side input of 1, 2 or 4 channels, after the gain's
    /// delay, and records `side on` and `side off`.
    #[must_use]
    pub fn side_input(&self, channels: u32) -> (&'static str, &'static str) {
        use daw_vst3_test_plugin as vst3;

        let (stem, class) = match channels {
            1 => ("monoside", vst3::SIDE_INPUT_MONO),
            4 => ("quadside", vst3::SIDE_INPUT_QUAD),
            _ => ("side", vst3::SIDE_INPUT),
        };
        match self.format {
            PluginFormat::Clap => (stem, daw_clap_test_plugin::SIDE_ID),
            PluginFormat::Vst3 => (stem, class),
        }
    }

    /// "Side Input" of a CLAP plugin whose inputs the host cannot switch.
    #[must_use]
    pub fn side_input_without_switch(&self) -> (&'static str, &'static str) {
        ("side", daw_clap_test_plugin::SIDE_FIXED_ID)
    }

    /// The file name to install under, and the plugin to ask for, to get `fault`.
    #[must_use]
    pub fn fault(&self, fault: Fault) -> (&'static str, &'static str) {
        use daw_vst3_test_plugin as vst3;

        let (stem, class) = match fault {
            Fault::Nan => ("nan", vst3::TWIN_NAN),
            Fault::Flood => ("flood", vst3::TWIN_FLOOD),
            Fault::Slow => ("slow", vst3::TWIN_SLOW),
            Fault::RestartLoop => ("restartloop", vst3::TWIN_RESTART_LOOP),
            Fault::CrashActivate => ("crashactivate", vst3::TWIN_CRASH_ACTIVATE),
            Fault::CrashProcess => ("crashprocess", vst3::TWIN_CRASH_PROCESS),
            Fault::SelfEdit => ("selfedit", vst3::TWIN_SELF_EDIT),
            Fault::HangSave => ("hangsave", vst3::TWIN_HANG_SAVE),
            Fault::Burn => ("burn", vst3::TWIN_BURN),
            Fault::HangCreate => ("hangcreate", vst3::TWIN_HANG_ACTIVATE),
        };
        match self.format {
            // The CLAP bundle hangs while creating the synth, not the gain.
            PluginFormat::Clap if fault == Fault::HangCreate => (stem, self.synth),
            PluginFormat::Clap => (stem, self.gain),
            PluginFormat::Vst3 => ("test", class),
        }
    }
}

/// The VST3 plugin forgets its calls when they are read, so they are kept here.
fn vst3_calls(bundle: &Path) -> Vec<String> {
    static CALLS: LazyLock<Mutex<HashMap<PathBuf, Vec<String>>>> = LazyLock::new(Mutex::default);

    let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    let calls = calls.entry(bundle.to_owned()).or_default();
    let new = daw_vst3_test_plugin::Probe::open(bundle)
        .expect("the bundle is a test plugin")
        .take_calls();
    calls.extend(new.iter().filter_map(|call| clap_words(call)));
    calls.clone()
}

/// `None` for a call that has no CLAP counterpart and no test asks about.
fn clap_words(call: &str) -> Option<String> {
    let (name, rest) = call.split_once(' ').unwrap_or((call, ""));
    let words = match name {
        "view.create" => "create embedded".to_owned(),
        "view.setContentScaleFactor" => format!("set_scale {rest}"),
        "view.getSize" => "get_size".to_owned(),
        "view.attached" => "set_parent".to_owned(),
        "view.onSize" => format!("set_size {}", rest.replace('x', " ")),
        "view.removed" => "hide".to_owned(),
        "view.released" => "destroy".to_owned(),
        "view.windowGone" => "window gone before removed".to_owned(),
        "twin.terminate" => "plugin destroyed".to_owned(),
        "param" | "controller" | "side" => call.to_owned(),
        _ => return None,
    };
    Some(words)
}

/// Makes the tests `name::clap` and `name::vst3` from each `fn name(plugins: &TestPlugins)`.
#[macro_export]
macro_rules! both_formats {
    ($($name:ident),+ $(,)?) => {
        $(
            mod $name {
                #[test]
                fn clap() {
                    super::$name(&$crate::CLAP);
                }

                #[test]
                fn vst3() {
                    super::$name(&$crate::VST3);
                }
            }
        )+
    };
}
