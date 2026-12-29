//! Where the app's warnings and crashes go. A window has no console to read them from, so they
//! go to a log file as well as to stderr.

use std::panic;
use std::path::Path;

use tracing::Subscriber;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::{EnvFilter, LevelFilter};
use tracing_subscriber::fmt::writer::{BoxMakeWriter, MakeWriterExt};

/// One file a day, this many kept.
const LOG_FILES_KEPT: usize = 7;

/// Records warnings and up, unless `RUST_LOG` says otherwise, to stderr and to a daily file in
/// `folder`, and records panics too. Without a usable folder only stderr is written.
pub fn init(folder: Option<&Path>) {
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::WARN.into())
        .from_env_lossy();
    // A second subscriber cannot be installed, which only a test would try.
    let _ = tracing::subscriber::set_global_default(subscriber(folder, filter));
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        tracing::error!("{info}");
        default_hook(info);
    }));
}

fn subscriber(folder: Option<&Path>, filter: EnvFilter) -> impl Subscriber + Send + Sync {
    let file = folder.and_then(|folder| {
        // The appender looks for old files before it creates the folder, and complains.
        let _ = std::fs::create_dir_all(folder);
        RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_suffix("log")
            .max_log_files(LOG_FILES_KEPT)
            .build(folder)
            .map_err(|error| eprintln!("no log file in {}: {error}", folder.display()))
            .ok()
    });
    let writer = match file {
        Some(file) => BoxMakeWriter::new(std::io::stderr.and(file)),
        None => BoxMakeWriter::new(std::io::stderr),
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(writer)
        .finish()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_warning_is_written_to_a_file_in_the_log_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("logs");

        tracing::subscriber::with_default(
            subscriber(Some(&folder), EnvFilter::new("warn")),
            || tracing::warn!("the disk is slow"),
        );

        let file = fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        let text = fs::read_to_string(file.path()).unwrap();
        assert!(text.contains("the disk is slow"), "{text}");
    }
}
