//! Building the library and putting it into a bundle.

use std::env::consts::{ARCH, DLL_PREFIX, DLL_SUFFIX};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

/// The built plugin library. Cargo is asked for its path, because the layout of the build folder
/// differs between Cargo versions. The first call in a process may build it.
///
/// # Errors
///
/// Returns an error when Cargo cannot be run, the build fails, or it reports no library.
pub fn library() -> io::Result<PathBuf> {
    static LIBRARY: Mutex<Option<PathBuf>> = Mutex::new(None);

    let mut library = LIBRARY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(path) = library.as_ref() {
        return Ok(path.clone());
    }
    let path = build_library()?;
    *library = Some(path.clone());
    Ok(path)
}

fn build_library() -> io::Result<PathBuf> {
    let output = Command::new(env!("CARGO"))
        .args(["build", "--locked", "--lib", "--message-format=json"])
        .arg("--manifest-path")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!(
            "building the test plugin failed: {message}"
        )));
    }

    let file_name = format!("{DLL_PREFIX}daw_vst3_test_plugin{DLL_SUFFIX}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|message| message["filenames"].as_array().cloned())
        .flatten()
        .filter_map(|file| file.as_str().map(PathBuf::from))
        .find(|file| {
            file.file_name()
                .is_some_and(|name| name == file_name.as_str())
        })
        .ok_or_else(|| io::Error::other(format!("Cargo did not report {file_name}")))
}

/// The library's place inside the bundle `bundle`.
pub(crate) fn inner_library(bundle: &Path) -> PathBuf {
    let (system, extension) = if cfg!(windows) {
        ("win", "vst3")
    } else {
        ("linux", "so")
    };
    // The bundle format calls 64-bit Arm on Windows `arm64`.
    let arch = if cfg!(windows) && ARCH == "aarch64" {
        "arm64"
    } else {
        ARCH
    };
    let mut library = bundle.join("Contents").join(format!("{arch}-{system}"));
    library.push(bundle.file_stem().unwrap_or_default());
    library.set_extension(extension);
    library
}

/// Copies the built library into `dir/{name}.vst3` and returns that folder.
///
/// # Errors
///
/// Returns the error of finding or copying the library.
pub fn install(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let bundle = dir.join(format!("{name}.vst3"));
    let inner = inner_library(&bundle);
    if let Some(folder) = inner.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::copy(library()?, inner)?;
    Ok(bundle)
}
