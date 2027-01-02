//! Helpers the integration tests share.
#![allow(dead_code)]

pub mod live;

use daw_model::PluginFormat;
use daw_test_plugins::TestPlugins;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

/// Keeps the lock files and the peaks cache out of the user's folders. Every test reaches this
/// through the helper that makes its project path, before it opens anything.
pub fn init_state_dir() {
    state_dir();
}

/// The test binary's state folder. A child test names its parent's through the environment.
pub fn state_dir() -> PathBuf {
    let Some(parents) = std::env::var_os(STATE_DIR) else {
        return daw_core::use_test_state_dir();
    };
    let dir = PathBuf::from(parents);
    std::fs::create_dir_all(&dir).unwrap();
    daw_core::set_state_dir(dir.clone());
    dir
}

/// Set for a child test process that shares its parent's state folder.
pub const STATE_DIR: &str = "ARC_TEST_STATE_DIR";

/// A path for a project file named `name` inside `dir`, after the state folder is set.
pub fn project_path(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    init_state_dir();
    dir.path().join(name)
}

/// Reads and rewrites the saved project JSON directly, to play a project file that was edited
/// by hand or written by another version.
pub fn edit_project_json(project_file: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let conn = Connection::open(project_file).unwrap();
    let json: String = conn
        .query_row("SELECT json FROM project WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let mut value = serde_json::from_str(&json).unwrap();
    edit(&mut value);
    conn.execute(
        "UPDATE project SET json = ?1 WHERE id = 1",
        [value.to_string()],
    )
    .unwrap();
}

pub fn project_json(project_file: &Path) -> serde_json::Value {
    let conn = Connection::open(project_file).unwrap();
    let json: String = conn
        .query_row("SELECT json FROM project WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

/// How many rows of one kind (`save`, `autosave` or `discarded_autosave`) the history holds.
pub fn history_rows(project_file: &Path, kind: &str) -> i64 {
    Connection::open(project_file)
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM history WHERE kind = ?1",
            [kind],
            |row| row.get(0),
        )
        .unwrap()
}

/// One format's test plugins in the catalog.
pub struct Listed<'a> {
    pub plugins: &'a TestPlugins,
    /// The ID of the gain, which picks a fault for VST3.
    pub gain: &'a str,
    pub bundle: &'a Path,
}

/// Held by the tests of a binary that rewrite the catalog, which they share.
pub fn take_turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes the catalog of the last scan.
pub fn write_catalog(listed: &[Listed]) {
    let bundles: Vec<_> = listed.iter().map(catalog_bundle).collect();
    let catalog = serde_json::json!({ "version": 3, "bundles": bundles });
    std::fs::write(
        state_dir().join("plugin_cache.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();
}

fn catalog_bundle(listed: &Listed) -> serde_json::Value {
    let &Listed {
        plugins,
        gain,
        bundle,
    } = listed;
    let param = |id: u32, name: &str, min: f64, max: f64| {
        serde_json::json!({
            "id": id,
            "name": name,
            "module": "",
            "min": min,
            "max": max,
            "default": 0.0,
            "step": null,
            "read_only": false,
            "hidden": false,
            "automatable": true,
            "modulatable": false,
        })
    };
    // VST3 values are all 0 to 1.
    let params = match plugins.format {
        PluginFormat::Clap => [
            param(0, "gain", -60.0, 12.0),
            param(1, "latency", 0.0, 4096.0),
        ],
        PluginFormat::Vst3 => [param(0, "gain", 0.0, 1.0), param(1, "latency", 0.0, 1.0)],
    };
    let plugin = |id: &str, role: &str| {
        serde_json::json!({
            "format": plugins.format,
            "id": id,
            "name": "Test Plugin",
            "vendor": "",
            "version": "1.0",
            "description": "",
            "role": role,
            "features": [],
            "bundle_path": bundle,
            "audio_inputs": [],
            "audio_outputs": [2],
            "receives_midi": false,
            // VST3 takes this from the scan, and CLAP asks the plugin.
            "has_gui": id == daw_vst3_test_plugin::TWIN_EDITOR,
            "params": params,
        })
    };
    serde_json::json!({
        "path": bundle,
        "modified": { "secs_since_epoch": 0, "nanos_since_epoch": 0 },
        "size": 0,
        "plugins": { "Ok": [
            plugin(gain, "effect"),
            plugin(plugins.synth, "generator"),
        ] },
    })
}

/// A third-party device that plays one of the test plugins.
pub fn test_plugin(plugins: &TestPlugins, plugin_id: &str) -> daw_model::DeviceKind {
    let category = if plugin_id == plugins.synth {
        daw_model::DeviceCategory::Generator
    } else {
        daw_model::DeviceCategory::Effect
    };
    daw_model::DeviceKind::External(daw_model::ExternalDevice {
        format: plugins.format,
        plugin_id: plugin_id.to_owned(),
        plugin_name: "Test Plugin".to_owned(),
        vendor: String::new(),
        plugin_version: "1.0".to_owned(),
        category,
        bundle_hint: None,
        state: Default::default(),
        params: Default::default(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    })
}

/// A third-party effect that no machine has, which a sidechain can go into.
pub fn absent_plugin(category: daw_model::DeviceCategory) -> daw_model::DeviceKind {
    daw_model::DeviceKind::External(daw_model::ExternalDevice {
        format: PluginFormat::Clap,
        plugin_id: "test.absent".to_owned(),
        plugin_name: "Absent".to_owned(),
        vendor: String::new(),
        plugin_version: "1.0".to_owned(),
        category,
        bundle_hint: None,
        state: Default::default(),
        params: Default::default(),
        pinned_params: Vec::new(),
        overlapping_notes: None,
    })
}
