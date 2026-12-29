//! Where the two plugin formats meet. Each type here is one or the other, and `clap/` and
//! `vst3/` do the work.

mod instance;
mod module;
mod processor;
mod setup;

pub(crate) use instance::Backend;
pub(crate) use module::Module;
pub(crate) use processor::{Notes, ProcessFault, Processor, Tail};
pub use setup::NodeRequest;
pub(crate) use setup::{Activation, EditorKind};
