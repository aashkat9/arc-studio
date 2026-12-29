//! A safe host for VST3 plugins. It knows nothing about Arc.
// Enum constants are `u32` on Linux and `i32` on Windows, so each is cast to its field's type.
#![allow(clippy::unnecessary_cast)]

mod buffers;
mod class_id;
mod editor;
mod edits;
mod error;
mod handler;
mod host_app;
mod info;
mod instance;
mod lists;
mod loader;
mod main_thread;
mod messages;
mod midi_map;
mod module;
mod preset;
mod processor;
#[cfg(target_os = "linux")]
mod run_loop;
mod shared;
mod stream;
mod text;
mod try_cell;
mod values;

pub use class_id::{ClassId, ParseClassIdError};
pub use editor::ViewSize;
pub use edits::ParamEdit;
pub use error::Vst3Error;
pub use info::{BusDirection, BusInfo, BusKind, ParamInfo};
pub use instance::{
    ActivateConfig, Activation, RenderMode, Requests, StateSource, Tail, Vst3Instance,
};
pub use loader::library_path;
pub use module::{ClassInfo, Modules, Vst3Module};
pub use processor::{ProcessError, Transport, Vst3Processor};
#[cfg(target_os = "linux")]
pub use run_loop::RunLoop;
pub use shared::Wake;
