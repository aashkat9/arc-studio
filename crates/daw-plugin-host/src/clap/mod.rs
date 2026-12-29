//! Everything that speaks CLAP. Nothing outside this folder names a clack type.

pub(crate) mod events;
pub(crate) mod gui;
pub(crate) mod handlers;
pub(crate) mod instance;
pub(crate) mod loader;
pub(crate) mod paths;
pub(crate) mod ports;
pub(crate) mod processor;
pub(crate) mod scan;

pub use scan::read_entry;
