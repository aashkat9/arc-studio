//! Finding the library folders and reading what is in them.

use super::Category;
use super::Folder;
use super::Kit;
use super::Library;
use super::Sound;
use super::is_audio;
use daw_model::brand::{APP_NAME, CLI_NAME};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs};
use walkdir::WalkDir;

/// Where the library is looked for, in order: the folder named by `ARC_LIBRARY`, then
/// beside the program, then the system's shared data folder next to it.
#[must_use]
pub fn library_search_dirs() -> Vec<PathBuf> {
    let variable = format!("{}_LIBRARY", CLI_NAME.to_uppercase());
    let program = env::current_exe().ok();
    search_dirs(
        env::var_os(variable),
        program.as_deref().and_then(Path::parent),
    )
}

pub(super) fn search_dirs(chosen: Option<OsString>, program_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(chosen) = chosen.filter(|chosen| !chosen.is_empty()) {
        dirs.push(PathBuf::from(chosen));
    }
    if let Some(program_dir) = program_dir {
        dirs.push(program_dir.join("library"));
        let shared = Path::new("share").join(APP_NAME.to_lowercase());
        if let Some(prefix) = program_dir.parent() {
            dirs.push(prefix.join(shared).join("library"));
        }
    }
    // A build run from the source tree uses the tree's library.
    if cfg!(debug_assertions) {
        dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library"));
    }
    dirs
}

/// The first of [`library_search_dirs`] that exists.
#[must_use]
pub fn library_dir() -> Option<PathBuf> {
    library_search_dirs().into_iter().find(|dir| dir.is_dir())
}

/// Reads the folders under `dir`. Other files and symbolic links are left out, and so is
/// anything that cannot be read. A missing folder gives an empty library.
#[must_use]
pub fn scan_library(dir: &Path) -> Library {
    let files = WalkDir::new(dir)
        .min_depth(3)
        .max_depth(3)
        .sort_by_file_name()
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file());

    let mut library = Library::default();
    for file in files {
        let path = file.into_path();
        if !is_audio(&path) {
            continue;
        }
        let category_dir = path.parent();
        let kit_dir = category_dir.and_then(Path::parent);
        let (Some(name), Some(category), Some(kit), Some(kit_dir)) = (
            path.file_stem().and_then(|name| name.to_str()),
            category_dir.and_then(folder_name),
            kit_dir.and_then(folder_name),
            kit_dir,
        ) else {
            continue;
        };
        let sound = Sound {
            name: name.to_owned(),
            path: path.clone(),
        };
        add(&mut library, kit_dir, kit, category, sound);
    }
    for kit in &mut library.kits {
        for category in &mut kit.categories {
            category.sounds.sort_by(|a, b| a.name.cmp(&b.name));
        }
    }
    library
}

/// Where the user's own sounds go: `<app>/library` in the user's data folder. The library that
/// ships with the app is never written to.
#[must_use]
pub fn user_library_dir() -> Option<PathBuf> {
    Some(
        dirs::data_dir()?
            .join(APP_NAME.to_lowercase())
            .join("library"),
    )
}

/// Reads the user's library at `dir`, with its empty folders. Hidden entries, symbolic links,
/// other files and anything that cannot be read are left out. A missing folder reads as empty.
#[must_use]
pub fn scan_user_library(dir: &Path) -> Folder {
    let mut folder = Folder {
        name: folder_name(dir).unwrap_or_default().to_owned(),
        path: dir.to_path_buf(),
        ..Folder::default()
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return folder;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Does not follow links, so a link cannot make a loop.
        let (Ok(kind), Some(name)) = (entry.file_type(), entry.file_name().into_string().ok())
        else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            folder.folders.push(scan_user_library(&path));
        } else if kind.is_file()
            && is_audio(&path)
            && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        {
            folder.sounds.push(Sound {
                name: stem.to_owned(),
                path,
            });
        }
    }
    folder.folders.sort_by(|a, b| a.name.cmp(&b.name));
    folder.sounds.sort_by(|a, b| a.name.cmp(&b.name));
    folder
}

pub(super) fn folder_name(dir: &Path) -> Option<&str> {
    dir.file_name()?.to_str()
}

/// Appends `sound`, in the order the walk visits the folders.
fn add(library: &mut Library, kit_dir: &Path, kit_name: &str, category_name: &str, sound: Sound) {
    if library.kits.last().is_none_or(|kit| kit.name != kit_name) {
        library.kits.push(Kit {
            name: kit_name.to_owned(),
            path: kit_dir.to_path_buf(),
            categories: Vec::new(),
        });
    }
    let Some(kit) = library.kits.last_mut() else {
        return;
    };
    if kit
        .categories
        .last()
        .is_none_or(|category| category.name != category_name)
    {
        kit.categories.push(Category {
            name: category_name.to_owned(),
            sounds: Vec::new(),
        });
    }
    if let Some(category) = kit.categories.last_mut() {
        category.sounds.push(sound);
    }
}
