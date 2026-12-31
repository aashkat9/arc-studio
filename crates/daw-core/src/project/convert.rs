//! Reads the JSON of projects saved by released versions of the app: one step per format,
//! run in order, so the typed parse only ever sees this build's layout.
//!
//! To add a format: bump `SCHEMA_VERSION` and add the step from the previous one to [`STEPS`].

use daw_model::SCHEMA_VERSION;
use serde_json::{Map, Value, json};

/// The oldest released format.
pub(crate) const OLDEST_SCHEMA: u32 = 12;

/// `STEPS[n]` turns format `OLDEST_SCHEMA + n` into the next one.
const STEPS: [fn(&mut Value); (SCHEMA_VERSION - OLDEST_SCHEMA) as usize] = [to_13, to_14, to_15];

/// Brings project JSON in format `found` up to this build's. The JSON is untrusted: a step
/// leaves anything it does not recognise, for the typed parse to refuse.
pub(crate) fn convert(value: &mut Value, found: u32) {
    for step in STEPS.iter().skip((found - OLDEST_SCHEMA) as usize) {
        step(value);
    }
    value["schema_version"] = json!(SCHEMA_VERSION);
}

/// A MIDI clip's notes and controllers move into part 1.
fn to_13(project: &mut Value) {
    let Some(clips) = project.get_mut("clips").and_then(Value::as_object_mut) else {
        return;
    };
    for clip in clips.values_mut() {
        let Some(midi) = clip.get_mut("midi").and_then(Value::as_object_mut) else {
            continue;
        };
        let (Some(Value::Object(notes)), Some(Value::Array(controllers))) =
            (midi.get("notes"), midi.get("controllers"))
        else {
            continue;
        };
        if midi.contains_key("parts") {
            continue;
        }
        // An empty part is never stored.
        let holds_something = !notes.is_empty() || !controllers.is_empty();
        let mut part = Map::new();
        for field in ["notes", "controllers"] {
            if let Some(value) = midi.remove(field) {
                part.insert(field.to_owned(), value);
            }
        }
        let mut parts = Map::new();
        if holds_something {
            parts.insert("1".to_owned(), Value::Object(part));
        }
        midi.insert("parts".to_owned(), Value::Object(parts));
    }
}

/// Containers arrive, so there is a registry of their chains.
fn to_14(project: &mut Value) {
    if let Some(project) = project.as_object_mut() {
        project.entry("chains").or_insert_with(|| json!({}));
    }
}

/// Sub-tracks arrive, so there is a registry of them.
fn to_15(project: &mut Value) {
    if let Some(project) = project.as_object_mut() {
        project.entry("sub_tracks").or_insert_with(|| json!({}));
    }
}
