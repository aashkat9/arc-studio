use std::path::PathBuf;

use crate::ClassId;

#[derive(Debug, thiserror::Error)]
pub enum Vst3Error {
    #[error("no library in {}: {reason}", bundle.display())]
    NoLibrary { bundle: PathBuf, reason: String },
    #[error("could not open {}: {reason}", path.display())]
    Open { path: PathBuf, reason: String },
    #[error("the library has no plugin with class id {0}")]
    UnknownClass(ClassId),
    #[error("could not create the plugin: {0}")]
    Create(String),
    #[error("could not activate the plugin: {0}")]
    Activate(String),
    #[error("could not use the plugin's state: {0}")]
    State(String),
    #[error("could not open the plugin's window: {0}")]
    Editor(String),
    #[error("the plugin's processor is still in use")]
    InUse,
}
