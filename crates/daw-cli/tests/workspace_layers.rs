//! Keeps the crate layering from the design doc: a crate may only depend on the workspace
//! crates in its row below. Cargo already forbids cycles, but not skipping layers.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Crate -> the workspace crates it may depend on (normal or build dependencies).
fn allowed_dependencies() -> BTreeMap<&'static str, &'static [&'static str]> {
    BTreeMap::from([
        ("daw-gui", &["daw-core", "daw-model", "daw-math"][..]),
        ("daw-cli", &["daw-core", "daw-model"][..]),
        ("daw-core", &["daw-audio", "daw-model"][..]),
        (
            "daw-audio",
            &["daw-dsp", "daw-model", "daw-math", "daw-plugin-host"][..],
        ),
        ("daw-plugin-host", &["daw-dsp", "daw-model", "daw-vst3"][..]),
        ("daw-clap-test-plugin", &[][..]),
        ("daw-dsp", &["daw-model", "daw-math"][..]),
        ("daw-math", &[][..]),
        ("daw-vst3", &[][..]),
        ("daw-vst3-test-plugin", &[][..]),
        (
            "daw-test-plugins",
            &["daw-clap-test-plugin", "daw-model", "daw-vst3-test-plugin"][..],
        ),
        ("daw-model", &["daw-math"][..]),
    ])
}

fn violations(metadata: &Value) -> Vec<String> {
    let allowed = allowed_dependencies();
    let mut problems = Vec::new();

    for package in metadata["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        if !name.starts_with("daw-") {
            continue;
        }
        let Some(permitted) = allowed.get(name) else {
            problems.push(format!("{name} is not in the layer table"));
            continue;
        };
        for dependency in package["dependencies"].as_array().unwrap() {
            let target = dependency["name"].as_str().unwrap();
            let is_dev = dependency["kind"].as_str() == Some("dev");
            if target.starts_with("daw-") && !is_dev && !permitted.contains(&target) {
                problems.push(format!("{name} must not depend on {target}"));
            }
        }
    }
    problems
}

#[test]
fn workspace_crates_only_depend_on_the_layers_below_them() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success(), "cargo metadata failed");
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(violations(&metadata), Vec::<String>::new());
}

#[test]
fn the_check_catches_a_layer_skip_and_an_unknown_crate() {
    let metadata = serde_json::json!({ "packages": [
        { "name": "daw-gui", "dependencies": [
            { "name": "daw-audio", "kind": null },
            { "name": "daw-core", "kind": null },
            { "name": "daw-cli", "kind": "dev" },
        ]},
        { "name": "daw-extra", "dependencies": [] },
        { "name": "serde", "dependencies": [] },
    ]});

    assert_eq!(
        violations(&metadata),
        vec![
            "daw-gui must not depend on daw-audio".to_owned(),
            "daw-extra is not in the layer table".to_owned(),
        ]
    );
}

/// Names that belong to the audio engine. The front ends reach it only through `Session`
/// commands and `daw-model` data, and a re-export from `daw-core` would pass the dependency
/// check above, so their source is scanned for these words too.
const ENGINE_NAMES: [&str; 14] = [
    "daw_audio",
    "daw_vst3",
    "daw_plugin_host",
    "PluginHost",
    "PluginRack",
    "PluginAudioNode",
    "EngineHandle",
    "EngineController",
    "SpectrumView",
    "AudioStatusEvent",
    "EngineHealth",
    "MeterReading",
    "TransportState",
    "LiveOptions",
];

/// The words of a source file. Line comments are skipped, so a comment may explain why something
/// is not done.
fn words_in(source: &str) -> Vec<String> {
    let code: String = source
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map(str::to_owned)
        .collect()
}

fn engine_names_in(source: &str) -> Vec<&'static str> {
    let words = words_in(source);
    ENGINE_NAMES
        .into_iter()
        .filter(|name| words.iter().any(|word| word == name))
        .collect()
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn front_ends_never_name_an_engine_type() {
    let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for front_end in ["daw-gui", "daw-cli"] {
        rust_files(&crates_dir.join(front_end).join("src"), &mut files);
    }
    assert!(!files.is_empty());

    let mut problems = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        for name in engine_names_in(&source) {
            problems.push(format!("{} names {name}", file.display()));
        }
    }

    assert_eq!(problems, Vec::<String>::new());
}

#[test]
fn the_scan_matches_whole_words_only() {
    let source =
        "use daw_audio::x; let h: EngineHandle; // MyEngineHandle2 is fine\nLiveOptionsExtra";

    assert_eq!(engine_names_in(source), ["daw_audio", "EngineHandle"]);
    assert!(engine_names_in("session.telemetry()").is_empty());
}

#[test]
fn the_scan_skips_line_comments() {
    assert!(
        engine_names_in("// the engine type EngineHandle stays in daw-core\nlet x = 1;").is_empty()
    );
    assert_eq!(
        engine_names_in("let x = 1; // fine\nEngineHandle"),
        ["EngineHandle"]
    );
}

/// In `daw-plugin-host`, what speaks one plugin format stays in that format's folder.
const FORMAT_NAMES: [(&str, &str); 4] = [
    ("clack_host", "clap"),
    ("clack_extensions", "clap"),
    ("clack_plugin", "clap"),
    ("daw_vst3", "vst3"),
];

#[test]
fn plugin_formats_stay_in_their_folders() {
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("daw-plugin-host/src");
    let mut files = Vec::new();
    rust_files(&source_dir, &mut files);
    assert!(!files.is_empty());

    let mut problems = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        let words = words_in(&source);
        for (name, folder) in FORMAT_NAMES {
            if words.iter().any(|word| word == name) && !file.starts_with(source_dir.join(folder)) {
                problems.push(format!("{} names {name}", file.display()));
            }
        }
    }

    assert_eq!(problems, Vec::<String>::new());
}
