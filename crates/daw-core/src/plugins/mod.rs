//! The installed plugins: scanning for them and reading what the last scan found. Where the
//! catalog and the user's folders are kept is decided here.

pub(crate) mod live;
pub(crate) mod states;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use daw_audio::{ScanError, ScanRequest};
use daw_model::{
    DeviceKind, EditCommand, ParamId, PluginCatalog, PluginFormat, PluginInfo, PluginParamInfo,
    ProjectState, ScanSummary,
};
use serde::Deserialize;

use crate::CoreError;
use crate::app_dirs::{plugin_catalog_file, plugin_folders_file};

/// How long the scanner may take over one plugin. The first run of a large plugin is slow.
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);

/// `plugins.json`: `{"folders": ["/more/plugins"]}`.
#[derive(Debug, Default, Deserialize)]
struct PluginPreferences {
    folders: Vec<PathBuf>,
}

/// Does the plugin scanner's work when the command line asks for it, and returns the exit code
/// to end with. Every program that calls [`scan_plugins`] calls this first thing in `main`,
/// because the scanner is that program run again.
pub fn run_internal_plugin_scan(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    daw_audio::run_scan_child(args)
}

/// Looks for plugins and reads the new and changed ones, each in a process of its own.
/// `force` reads all of them again, the blocked ones included.
///
/// # Errors
///
/// Returns [`CoreError::PluginScan`] when the scanner cannot be run or the catalog cannot be
/// written.
pub fn scan_plugins(force: bool) -> Result<ScanSummary, CoreError> {
    let catalog_file = plugin_catalog_file();
    let scanner = std::env::current_exe().map_err(|source| ScanError::Scanner {
        scanner: PathBuf::new(),
        source,
    })?;
    let added = plugin_folders_file().map_or_else(Vec::new, |file| extra_folders(&file));
    let folders = daw_audio::search_paths(std::env::var_os("CLAP_PATH").as_deref(), &added);
    Ok(daw_audio::scan_plugins(&ScanRequest {
        scanner: &scanner,
        catalog_file: &catalog_file,
        folders: &folders,
        force,
        timeout: SCAN_TIMEOUT,
    })?)
}

/// What the last scan found. Loads no plugin.
#[must_use]
pub fn plugin_catalog() -> PluginCatalog {
    daw_audio::load_catalog(&plugin_catalog_file())
}

/// One installed plugin, in any format: CLAP when both have the ID. Bundles that changed since
/// the last scan are read again first.
///
/// # Errors
///
/// Returns [`CoreError::PluginNotFound`] for an unknown ID, or the errors of [`scan_plugins`].
pub fn inspect_plugin(id: &str) -> Result<PluginInfo, CoreError> {
    scan_plugins(false)?;
    plugin_catalog()
        .plugins
        .into_iter()
        .filter(|plugin| plugin.id == id)
        .min_by_key(|plugin| plugin.format)
        .ok_or_else(|| CoreError::PluginNotFound(id.to_owned()))
}

/// One plugin of the last scan. Loads and scans nothing.
///
/// # Errors
///
/// Returns [`CoreError::PluginNotFound`] when the catalog does not list the ID in `format`.
pub fn catalog_plugin(format: PluginFormat, id: &str) -> Result<PluginInfo, CoreError> {
    plugin_catalog()
        .find(format, id)
        .cloned()
        .ok_or_else(|| CoreError::PluginNotFound(id.to_owned()))
}

/// What the catalog knows about a plugin parameter that `command` names and the device does
/// not store yet.
pub(crate) fn new_param(state: &ProjectState, command: &EditCommand) -> Option<PluginParamInfo> {
    let (EditCommand::SetDeviceParam {
        device,
        param: ParamId::Plugin(id),
        ..
    }
    | EditCommand::DevicePinParam {
        device,
        param: ParamId::Plugin(id),
    }) = command
    else {
        return None;
    };
    let DeviceKind::External(external) = &state.devices.get(device)?.kind else {
        return None;
    };
    if external.params.contains_key(id) {
        return None;
    }
    catalog_plugin(external.format, &external.plugin_id)
        .ok()?
        .params
        .into_iter()
        .find(|param| param.id == *id)
}

/// A missing or broken file adds no folders.
fn extra_folders(preferences_file: &Path) -> Vec<PathBuf> {
    let Ok(bytes) = fs::read(preferences_file) else {
        return Vec::new();
    };
    match serde_json::from_slice::<PluginPreferences>(&bytes) {
        Ok(preferences) => preferences.folders,
        Err(error) => {
            tracing::warn!(
                file = %preferences_file.display(),
                %error,
                "ignored the plugin preferences"
            );
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_folders_come_from_a_readable_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plugins.json");
        assert_eq!(extra_folders(&file), Vec::<PathBuf>::new());

        fs::write(&file, "not json").unwrap();
        assert_eq!(extra_folders(&file), Vec::<PathBuf>::new());

        fs::write(&file, r#"{"folders":["/more"]}"#).unwrap();
        assert_eq!(extra_folders(&file), [PathBuf::from("/more")]);
    }
}
