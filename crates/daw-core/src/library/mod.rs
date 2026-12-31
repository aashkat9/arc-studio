//! The sounds that ship with the app, as plain folders of audio files:
//! `<library>/<kit>/<category>/<sound>.flac`.

mod kit;
mod sample;
mod scan;
#[cfg(test)]
mod tests;
mod user;
pub(crate) use user::create_numbered;

pub(crate) use sample::check_length;

use crate::PeakBucket;
use daw_audio::Decoded;
pub use kit::{SoundGroup, check_kit, drum_kit_commands, sound_groups};
pub use sample::load_sample;
pub use scan::{
    library_dir, library_search_dirs, scan_library, scan_user_library, user_library_dir,
};
use serde::Serialize;
use std::path::{Path, PathBuf};
pub use user::{add_to_library, create_folder};

const EXTENSIONS: [&str; 4] = ["wav", "flac", "ogg", "mp3"];

/// Every kit found in the library folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Library {
    /// The kits, by name.
    pub kits: Vec<Kit>,
}

/// A folder of categories, such as one drum kit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Kit {
    /// The folder's name.
    pub name: String,
    /// The folder.
    pub path: PathBuf,
    /// The categories, by name.
    pub categories: Vec<Category>,
}

/// A folder of sounds, such as the kicks of a kit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Category {
    /// The folder's name.
    pub name: String,
    /// The sounds, by name.
    pub sounds: Vec<Sound>,
}

/// One audio file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sound {
    /// The file name without its extension.
    pub name: String,
    /// The file.
    pub path: PathBuf,
}

/// A folder of the user's own library, which holds sounds and folders to any depth.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Folder {
    /// The folder's name.
    pub name: String,
    /// The folder.
    pub path: PathBuf,
    /// The folders inside, by name.
    pub folders: Vec<Folder>,
    /// The sounds directly inside, by name.
    pub sounds: Vec<Sound>,
}

/// What [`add_to_library`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// How many sounds were copied.
    pub copied: usize,
    /// How many files and links were left out, not being audio.
    pub skipped: usize,
    /// What could not be copied, each as a sentence.
    pub failed: Vec<String>,
}

/// A decoded sound, ready to preview and to draw.
#[derive(Debug)]
pub struct Sample {
    audio: Decoded,
    peaks: Vec<PeakBucket>,
}

impl Sample {
    /// The length in seconds.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.audio.frames() as f64 / f64::from(self.audio.sample_rate)
    }

    /// The lowest and highest sample of equal stretches of the sound, over all channels.
    #[must_use]
    pub fn peaks(&self) -> &[PeakBucket] {
        &self.peaks
    }

    pub(crate) fn audio(&self) -> &Decoded {
        &self.audio
    }
}

pub(super) fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}
