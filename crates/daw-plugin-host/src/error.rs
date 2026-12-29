use std::io;
use std::path::PathBuf;

/// Why plugins could not be scanned or read.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("cannot load {}: {reason}", path.display())]
    /// The bundle is not a usable CLAP library.
    Load { path: PathBuf, reason: String },
    #[error("cannot start the plugin scanner {}: {source}", scanner.display())]
    /// The scanner process could not be run at all.
    Scanner { scanner: PathBuf, source: io::Error },
    #[error("cannot write the plugin catalog {}: {source}", path.display())]
    /// The catalog file could not be written.
    Catalog { path: PathBuf, source: io::Error },
}

/// Why a plugin could not be run.
#[derive(Debug, thiserror::Error)]
pub enum PluginHostError {
    #[error(transparent)]
    /// The bundle could not be loaded.
    Load(ScanError),
    #[error("the bundle no longer offers it")]
    /// The bundle holds no plugin with that ID.
    NotFound,
    #[error("it could not be created: {0}")]
    /// The plugin refused to be created.
    Create(String),
    #[error("{0}")]
    /// The plugin's layout cannot be hosted.
    Unsupported(String),
    #[error("its saved state could not be restored: {0}")]
    /// The state was not loaded.
    State(String),
    #[error("it could not be activated: {0}")]
    /// The plugin refused the audio settings.
    Activate(String),
    #[error("{name} is not responding")]
    /// The plugin thread missed a deadline.
    NotResponding { name: String },
}
