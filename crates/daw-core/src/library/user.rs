//! Adding the user's own folders and sounds to their library.

use super::Added;
use super::is_audio;
use crate::error::{CoreError, io_error};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Makes the folder `name` inside `parent`, making `parent` first if it is missing.
///
/// # Errors
///
/// Fails when `name` is not one plain folder name, is taken, or the folder cannot be made.
pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, CoreError> {
    let name = name.trim();
    let mut parts = Path::new(name).components();
    let plain = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == name
    );
    if !plain || name.starts_with('.') {
        return Err(CoreError::BadFolderName(name.to_owned()));
    }
    fs::create_dir_all(parent).map_err(io_error(parent))?;
    let path = parent.join(name);
    fs::create_dir(&path).map_err(io_error(&path))?;
    Ok(path)
}

/// Copies `sources`, audio files and folders of them, into the folder `into`. Nothing is moved
/// or overwritten: a taken name gets a number after it.
#[must_use]
pub fn add_to_library(sources: &[PathBuf], into: &Path) -> Added {
    let mut added = Added::default();
    if let Err(error) = fs::create_dir_all(into) {
        added.failed.push(io_error(into)(error).to_string());
        return added;
    }
    for source in sources {
        // A folder holding the destination would be copied into itself without end.
        let holds_destination = match (source.canonicalize(), into.canonicalize()) {
            (Ok(source), Ok(into)) => into.starts_with(source),
            _ => false,
        };
        if holds_destination {
            added.failed.push(format!(
                "{} holds the library, so it cannot be copied into it.",
                source.display()
            ));
        } else if source.is_dir() {
            copy_folder(source, into, &mut added);
        } else if is_audio(source) {
            copy_sound(source, into, &mut added);
        } else {
            added.skipped += 1;
        }
    }
    added
}

fn copy_folder(source: &Path, into: &Path, added: &mut Added) {
    let made = create_numbered(source, into, |path| fs::create_dir(path));
    let (target, ()) = match made {
        Ok(made) => made,
        Err(error) => return added.failed.push(error.to_string()),
    };
    let entries = match fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) => return added.failed.push(io_error(source)(error).to_string()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                added.failed.push(io_error(source)(error).to_string());
                continue;
            }
        };
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => copy_folder(&path, &target, added),
            Ok(kind) if kind.is_file() && is_audio(&path) => copy_sound(&path, &target, added),
            Ok(_) => added.skipped += 1,
            Err(error) => added.failed.push(io_error(&path)(error).to_string()),
        }
    }
}

fn copy_sound(source: &Path, into: &Path, added: &mut Added) {
    let mut from = match fs::File::open(source) {
        Ok(from) => from,
        Err(error) => return added.failed.push(io_error(source)(error).to_string()),
    };
    let made = create_numbered(source, into, |path| fs::File::create_new(path));
    let (target, mut to) = match made {
        Ok(made) => made,
        Err(error) => return added.failed.push(error.to_string()),
    };
    match std::io::copy(&mut from, &mut to) {
        Ok(_) => added.copied += 1,
        Err(error) => {
            // Half a sound is worse than none.
            let _ = fs::remove_file(&target);
            added.failed.push(io_error(&target)(error).to_string());
        }
    }
}

/// Makes a new file or folder in `into` named like `source`, or with " 2", " 3" and so on
/// after the name while it is taken.
pub(crate) fn create_numbered<T>(
    source: &Path,
    into: &Path,
    create: impl Fn(&Path) -> std::io::Result<T>,
) -> Result<(PathBuf, T), CoreError> {
    let is_folder = source.is_dir();
    // A folder's name is whole: "Kit 1.5" has no extension.
    let stem = if is_folder {
        source.file_name()
    } else {
        source.file_stem()
    };
    let stem = stem.unwrap_or_default().to_string_lossy();
    let extension = source.extension().filter(|_| !is_folder);
    for number in 1.. {
        let mut name = if number == 1 {
            stem.clone().into_owned()
        } else {
            format!("{stem} {number}")
        };
        if let Some(extension) = extension {
            name = format!("{name}.{}", extension.to_string_lossy());
        }
        let path = into.join(name);
        match create(&path) {
            Ok(made) => return Ok((path, made)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(&path)(error)),
        }
    }
    unreachable!("there are more numbers than names in a folder")
}
