//! The gain's editor. It draws nothing: it writes every call to `{stem}.log` next to the bundle,
//! and does what a test writes to `{stem}.do`, as if a user had clicked it.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use clack_extensions::gui::{AspectRatioStrategy, PluginGuiImpl};
use clack_extensions::gui::{GuiConfiguration, GuiResizeHints, GuiSize, HostGui, Window};
use clack_extensions::params::{HostParams, ParamRescanFlags};
use clack_plugin::events::event_types::{
    ParamGestureBeginEvent, ParamGestureEndEvent, ParamValueEvent,
};
use clack_plugin::events::io::OutputEvents;
use clack_plugin::events::{EventFlags, Pckn};
use clack_plugin::prelude::*;

use crate::{Fault, MainThread};

/// The size the editor opens with.
pub const EDITOR_SIZE: (u32, u32) = (400, 300);
/// The editor's width and height are multiples of this.
const STEP: u32 = 10;

fn log_file(bundle: &Path) -> PathBuf {
    bundle.with_extension("log")
}

fn command_file(bundle: &Path) -> PathBuf {
    bundle.with_extension("do")
}

/// Every call the editor and the parameters of the plugin in `bundle` got, one to a line.
#[must_use]
pub fn calls(bundle: &Path) -> Vec<String> {
    fs::read_to_string(log_file(bundle))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Has the plugin in `bundle` do something from its editor. One command to a line: `begin ID`,
/// `value ID VALUE`, `quiet ID VALUE` (not to be recorded) and `end ID` send events, `preset
/// GAIN` changes the gain and the hidden value, `silent GAIN` changes the gain and tells nobody,
/// `rescan` only says so, `resize WIDTH HEIGHT`
/// asks for another size and `closed` says the window is gone.
///
/// # Errors
///
/// Returns an error when the file cannot be written or the plugin does not take the commands.
pub fn perform(bundle: &Path, commands: &str) -> io::Result<()> {
    let file = command_file(bundle);
    let draft = bundle.with_extension("draft");
    fs::write(&draft, commands)?;
    fs::rename(&draft, &file)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while file.exists() {
        if Instant::now() > deadline {
            return Err(io::Error::other("the plugin did not take the commands"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum Edit {
    Begin(ClapId),
    Value(ClapId, f64, EventFlags),
    End(ClapId),
}

/// The part of the editor the audio processor needs too.
#[derive(Debug, Default)]
pub(crate) struct EditorShared {
    bundle: Option<PathBuf>,
    edits: Mutex<VecDeque<Edit>>,
}

impl EditorShared {
    pub(crate) fn new(bundle: Option<PathBuf>) -> Self {
        Self {
            bundle,
            edits: Mutex::default(),
        }
    }

    pub(crate) fn log(&self, line: &str) {
        let Some(bundle) = &self.bundle else {
            return;
        };
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_file(bundle));
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
    }

    /// Sends what the user did in the editor.
    pub(crate) fn send_edits(&self, output: &mut OutputEvents) {
        let mut edits = self.edits.lock().unwrap_or_else(PoisonError::into_inner);
        for edit in edits.drain(..) {
            // A host may refuse events it has no room for.
            let _ = match edit {
                Edit::Begin(id) => output.try_push(ParamGestureBeginEvent::new(0, id)),
                Edit::Value(id, value, flags) => output.try_push(
                    ParamValueEvent::new(0, id, Pckn::match_all(), value).with_flags(flags),
                ),
                Edit::End(id) => output.try_push(ParamGestureEndEvent::new(0, id)),
            };
        }
    }
}

#[derive(Debug)]
pub(crate) struct EditorMain {
    size: Cell<GuiSize>,
}

impl Default for EditorMain {
    fn default() -> Self {
        let (width, height) = EDITOR_SIZE;
        Self {
            size: Cell::new(GuiSize { width, height }),
        }
    }
}

impl MainThread<'_> {
    /// Does what the test asked for, if anything. Called from a timer.
    pub(crate) fn perform_commands(&self) {
        let Some(bundle) = &self.shared.editor.bundle else {
            return;
        };
        let file = command_file(bundle);
        let Ok(commands) = fs::read_to_string(&file) else {
            return;
        };
        for command in commands.lines() {
            if self.perform(command).is_none() {
                self.shared.editor.log(&format!("not a command: {command}"));
            }
        }
        // Removed last, so that the test knows the commands are done.
        let _ = fs::remove_file(&file);
    }

    fn perform(&self, command: &str) -> Option<()> {
        let mut words = command.split_whitespace();
        let name = words.next()?;
        let numbers: Vec<f64> = words.map(str::parse).collect::<Result<_, _>>().ok()?;
        let id = || ClapId::from_raw(*numbers.first()? as u32);
        let edit = match name {
            "begin" => Edit::Begin(id()?),
            "end" => Edit::End(id()?),
            "value" => Edit::Value(id()?, *numbers.get(1)?, EventFlags::empty()),
            "quiet" => Edit::Value(id()?, *numbers.get(1)?, EventFlags::DONT_RECORD),
            "preset" => {
                self.shared.set_param(0, *numbers.first()?);
                self.shared.inverted.store(true, Ordering::Relaxed);
                return self.rescan();
            }
            "silent" => {
                self.shared.set_param(0, *numbers.first()?);
                return Some(());
            }
            "rescan" => return self.rescan(),
            "resize" => {
                let size = GuiSize {
                    width: *numbers.first()? as u32,
                    height: *numbers.get(1)? as u32,
                };
                self.editor.size.set(size);
                let host = self.host.shared();
                let gui = host.get_extension::<HostGui>()?;
                return gui.request_resize(&host, size.width, size.height).ok();
            }
            "closed" => {
                let host = self.host.shared();
                host.get_extension::<HostGui>()?.closed(&host, true);
                return Some(());
            }
            _ => return None,
        };
        if let Edit::Value(id, value, _) = edit {
            self.shared.set_param(id.get(), value);
        }
        self.shared
            .editor
            .edits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(edit);
        Some(())
    }

    fn rescan(&self) -> Option<()> {
        let params = self.host.shared().get_extension::<HostParams>()?;
        params.rescan(&self.host, ParamRescanFlags::VALUES);
        Some(())
    }
}

impl PluginGuiImpl for MainThread<'_> {
    fn is_api_supported(&self, configuration: GuiConfiguration) -> bool {
        configuration.is_floating == (self.shared.fault == Fault::Floating)
    }

    fn get_preferred_api(&self) -> Option<GuiConfiguration<'_>> {
        None
    }

    fn create(&self, configuration: GuiConfiguration) -> Result<(), PluginError> {
        self.shared.editor.log(if configuration.is_floating {
            "create floating"
        } else {
            "create embedded"
        });
        Ok(())
    }

    fn destroy(&self) {
        self.shared.editor.log("destroy");
    }

    fn set_scale(&self, scale: f64) -> Result<(), PluginError> {
        self.shared.editor.log(&format!("set_scale {scale}"));
        Ok(())
    }

    fn get_size(&self) -> Option<GuiSize> {
        self.shared.editor.log("get_size");
        Some(self.editor.size.get())
    }

    fn can_resize(&self) -> bool {
        self.shared.fault != Fault::FixedEditor
    }

    fn get_resize_hints(&self) -> Option<GuiResizeHints> {
        Some(GuiResizeHints {
            can_resize_horizontally: true,
            can_resize_vertically: true,
            strategy: AspectRatioStrategy::Disregard,
        })
    }

    fn adjust_size(&self, size: GuiSize) -> Option<GuiSize> {
        Some(GuiSize {
            width: size.width / STEP * STEP,
            height: size.height / STEP * STEP,
        })
    }

    fn set_size(&self, size: GuiSize) -> Result<(), PluginError> {
        self.shared
            .editor
            .log(&format!("set_size {} {}", size.width, size.height));
        self.editor.size.set(size);
        Ok(())
    }

    fn set_parent(&self, _window: Window) -> Result<(), PluginError> {
        self.shared.editor.log("set_parent");
        Ok(())
    }

    fn set_transient(&self, _window: Window) -> Result<(), PluginError> {
        self.shared.editor.log("set_transient");
        Ok(())
    }

    fn suggest_title(&self, title: &str) {
        self.shared.editor.log(&format!("suggest_title {title}"));
    }

    fn show(&self) -> Result<(), PluginError> {
        self.shared.editor.log("show");
        Ok(())
    }

    fn hide(&self) -> Result<(), PluginError> {
        self.shared.editor.log("hide");
        Ok(())
    }
}
