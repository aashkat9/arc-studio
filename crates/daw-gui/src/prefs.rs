//! Preferences kept between runs. The Audio output dialog writes them; start-up reads them.

use std::path::{Path, PathBuf};

use daw_model::AudioOutputSettings;
use daw_model::brand::APP_NAME;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{browser, layout};

/// The app's folder inside the user's config and data folders, such as `arc`.
fn app_folder() -> String {
    APP_NAME.to_lowercase()
}

fn prefs_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join(app_folder()).join("audio.json"))
}

/// How the window was last arranged.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
// A file from before a field existed keeps the others.
#[serde(default)]
pub struct ViewPrefs {
    pub dock_height: f32,
    pub browser_open: bool,
    pub preview_on: bool,
    pub preview_volume_db: f32,
    pub browser_width: f32,
    pub instrument_list_narrow: bool,
}

impl Default for ViewPrefs {
    fn default() -> Self {
        Self {
            dock_height: layout::DEFAULT_DOCK_HEIGHT,
            browser_open: true,
            preview_on: true,
            preview_volume_db: browser::DEFAULT_VOLUME_DB,
            browser_width: layout::DEFAULT_BROWSER_WIDTH,
            instrument_list_narrow: false,
        }
    }
}

#[must_use]
pub fn view_prefs_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join(app_folder()).join("view.json"))
}

/// A missing or broken file, or a height that is no number, gives the default.
#[must_use]
pub fn load_view_prefs_from(file: &Path) -> ViewPrefs {
    let prefs: ViewPrefs = load_from(file);
    let numbers = [
        prefs.dock_height,
        prefs.preview_volume_db,
        prefs.browser_width,
    ];
    if numbers.iter().all(|number| number.is_finite()) {
        prefs
    } else {
        ViewPrefs::default()
    }
}

/// Where new projects live until their first save: `<app>/untitled` in the user's local
/// data folder.
#[must_use]
pub fn untitled_projects_folder() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join(app_folder()).join("untitled"))
}

/// Where the log files go: `<app>/logs` in the user's local data folder.
#[must_use]
pub fn log_folder() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join(app_folder()).join("logs"))
}

/// The Documents folder, which Windows may have moved (for example into OneDrive). Without a
/// configured one, `~/Documents`.
#[must_use]
pub fn documents_folder() -> Option<PathBuf> {
    dirs::document_dir().or_else(|| Some(dirs::home_dir()?.join("Documents")))
}

/// The Music folder, falling back to `~/Music` the same way.
#[must_use]
pub fn music_folder() -> Option<PathBuf> {
    dirs::audio_dir().or_else(|| Some(dirs::home_dir()?.join("Music")))
}

/// The last-used output, or the default when there is no readable preferences file.
#[must_use]
pub fn load_audio_settings() -> AudioOutputSettings {
    prefs_file()
        .map(|file| load_from(&file))
        .unwrap_or_default()
}

/// Remembers the output the user chose, for the next start.
///
/// # Errors
///
/// Returns a sentence for the dialog when the preferences folder or file cannot be written.
pub fn save_audio_settings(settings: &AudioOutputSettings) -> Result<(), String> {
    let file = prefs_file().ok_or("The home folder is not known.")?;
    save_to(&file, settings)
}

/// Writes to a temporary file and renames it, so a crash leaves the old choice, not half a file.
///
/// # Errors
///
/// Returns a sentence when the folder or the file cannot be written.
pub fn save_to<T: Serialize>(file: &Path, settings: &T) -> Result<(), String> {
    let folder = file.parent().ok_or("The preferences path has no folder.")?;
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("Could not create {}: {error}", folder.display()))?;
    let bytes = serde_json::to_vec_pretty(settings).map_err(|error| error.to_string())?;
    let temporary = file.with_extension("json.tmp");
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("Could not write {}: {error}", temporary.display()))?;
    std::fs::rename(&temporary, file)
        .map_err(|error| format!("Could not write {}: {error}", file.display()))
}

fn load_from<T: DeserializeOwned + Default>(file: &Path) -> T {
    let Ok(bytes) = std::fs::read(file) else {
        return T::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_malformed_file_gives_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("audio.json");
        assert_eq!(
            load_from::<AudioOutputSettings>(&missing),
            AudioOutputSettings::default()
        );

        std::fs::write(&missing, "{ not json").unwrap();
        assert_eq!(
            load_from::<AudioOutputSettings>(&missing),
            AudioOutputSettings::default()
        );
    }

    #[test]
    fn saving_creates_the_folder_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app").join("audio.json");
        let settings = AudioOutputSettings {
            host: Some("PipeWire".to_owned()),
            device: Some("USB Audio".to_owned()),
            input_device: Some("USB Mic".to_owned()),
            buffer_frames: 512,
        };
        save_to(&file, &settings).unwrap();
        assert_eq!(load_from::<AudioOutputSettings>(&file), settings);
        assert!(!file.with_extension("json.tmp").exists());
    }

    #[test]
    fn the_dock_height_round_trips_and_a_broken_file_gives_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("view.json");
        assert_eq!(
            load_view_prefs_from(&file).dock_height,
            layout::DEFAULT_DOCK_HEIGHT
        );

        let chosen = ViewPrefs {
            dock_height: 512.0,
            browser_open: false,
            preview_on: false,
            preview_volume_db: -12.0,
            browser_width: 300.0,
            instrument_list_narrow: true,
        };
        save_to(&file, &chosen).unwrap();
        assert_eq!(load_view_prefs_from(&file), chosen);

        std::fs::write(&file, r#"{"dock_height":400.0}"#).unwrap();
        let old = ViewPrefs {
            dock_height: 400.0,
            ..ViewPrefs::default()
        };
        assert_eq!(load_view_prefs_from(&file), old);

        for broken in ["{ not json", r#"{"dock_height":1e39}"#, "{}"] {
            std::fs::write(&file, broken).unwrap();
            assert_eq!(
                load_view_prefs_from(&file).dock_height,
                layout::DEFAULT_DOCK_HEIGHT,
                "{broken}"
            );
        }
    }

    #[test]
    fn a_saved_choice_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("audio.json");
        std::fs::write(
            &file,
            r#"{"host":"alsa","device":"hw:0","buffer_frames":256}"#,
        )
        .unwrap();
        let settings = load_from::<AudioOutputSettings>(&file);
        assert_eq!(settings.host.as_deref(), Some("alsa"));
        assert_eq!(settings.buffer_frames, 256);
    }
}
