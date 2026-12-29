//! Where the app keeps what does not belong inside a project file: the locks that stop two
//! processes editing one project, takes being recorded, and the waveform peaks cache.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

static OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Puts the locks and the peaks cache under `dir` instead of the user's folders, so tests leave
/// nothing behind. Only the first call counts.
#[doc(hidden)]
pub fn set_state_dir(dir: PathBuf) {
    let _ = OVERRIDE.set(dir);
}

/// How long a test run's state folder stays before a later run removes it.
const TEST_STATE_KEPT: Duration = Duration::from_secs(60 * 60);

/// Sets and returns a state folder for this test process. A test binary has no exit hook to
/// remove its folder with, so each one removes what earlier runs left. The folders are in the
/// source tree's `target`, because the temporary folder is often held in memory.
#[doc(hidden)]
pub fn use_test_state_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let tree = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2);
        let root = tree
            .map_or_else(std::env::temp_dir, |tree| tree.join("target"))
            .join("test-state");
        remove_older_than(&root, TEST_STATE_KEPT);
        root.join(std::process::id().to_string())
    });
    // Tests that need the folder say so when they cannot write to it.
    let _ = std::fs::create_dir_all(dir);
    set_state_dir(dir.clone());
    dir.clone()
}

/// Removes the folders in `root` that have not changed for `age`. Another test process may be
/// doing the same, so what cannot be read or removed is left.
fn remove_older_than(root: &Path, age: Duration) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let changed = entry.metadata().and_then(|metadata| metadata.modified());
        let is_old = changed.is_ok_and(|at| at.elapsed().is_ok_and(|since| since >= age));
        if is_old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// One folder per project file, named by a hash of its path, holds that project's lock.
pub(crate) fn locks_dir() -> PathBuf {
    if let Some(dir) = OVERRIDE.get() {
        return dir.join("locks");
    }
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    base.join(app_folder()).join("locks")
}

/// Where takes are written while recording, before they are added to the project. It is not a
/// cache: a crash leaves the audio there, so nothing may clean it up.
pub(crate) fn recordings_dir() -> PathBuf {
    if let Some(dir) = OVERRIDE.get() {
        return dir.join("recordings");
    }
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    base.join(app_folder()).join("recordings")
}

/// `None` when the system has no cache folder: long assets then stay in RAM.
pub(crate) fn decoded_dir() -> Option<PathBuf> {
    if let Some(dir) = OVERRIDE.get() {
        return Some(dir.join("decoded"));
    }
    Some(dirs::cache_dir()?.join(app_folder()).join("decoded"))
}

/// `None` when the system has no cache folder: peaks are then rebuilt every time.
pub(crate) fn peaks_dir() -> Option<PathBuf> {
    if let Some(dir) = OVERRIDE.get() {
        return Some(dir.join("peaks"));
    }
    Some(dirs::cache_dir()?.join(app_folder()).join("peaks"))
}

/// The catalog of installed plugins that the scanner writes.
pub(crate) fn plugin_catalog_file() -> PathBuf {
    if let Some(dir) = OVERRIDE.get() {
        return dir.join("plugin_cache.json");
    }
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    base.join(app_folder()).join("plugin_cache.json")
}

/// The user's extra plugin folders, next to the other preferences. `None` when the system has
/// no config folder.
pub(crate) fn plugin_folders_file() -> Option<PathBuf> {
    if let Some(dir) = OVERRIDE.get() {
        return Some(dir.join("plugins.json"));
    }
    Some(dirs::config_dir()?.join(app_folder()).join("plugins.json"))
}

/// The app's folder inside the user's data and cache folders, such as `arc`.
fn app_folder() -> String {
    daw_model::brand::APP_NAME.to_lowercase()
}

#[cfg(test)]
mod test_state_tests {
    use super::*;

    #[test]
    fn only_state_folders_older_than_the_age_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("123");
        std::fs::create_dir_all(folder.join("locks")).unwrap();

        remove_older_than(root.path(), Duration::from_secs(60));
        assert!(folder.exists());

        remove_older_than(root.path(), Duration::ZERO);
        assert!(!folder.exists());
    }
}
