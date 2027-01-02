//! JSON batch scripts: many commands against one open session, saved once at the end.
//!
//! A string value starting with `$` is an alias bound by an earlier entry. To store text that
//! starts with `$`, double it: `"$$cash"` is stored as `"$cash"`.

use crate::device::{dropped_mixer_warning, missing_input_warning};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use daw_core::Session;
use daw_model::EditCommand;
use serde_json::Value;

/// Names bound with `"bind": "$name"`, and the ID each one stands for.
type Aliases = HashMap<String, u64>;

pub fn run(session: &mut Session, script: &Path) -> Result<()> {
    let text = fs::read_to_string(script)
        .with_context(|| format!("reading script {}", script.display()))?;
    let entries: Vec<Value> =
        serde_json::from_str(&text).context("a script must be a JSON array of command objects")?;

    let mut aliases = Aliases::new();
    for (index, entry) in entries.into_iter().enumerate() {
        run_entry(session, &mut aliases, entry)
            .with_context(|| format!("script entry {}", index + 1))?;
    }
    Ok(())
}

fn run_entry(session: &mut Session, aliases: &mut Aliases, mut entry: Value) -> Result<()> {
    let object = entry
        .as_object_mut()
        .context("an entry must be a JSON object")?;
    let bind = take_bind(object)?;

    let history_step = object.get("cmd").and_then(Value::as_str);
    if matches!(history_step, Some("undo" | "redo")) {
        return run_history_step(session, object, bind.is_some());
    }

    substitute_aliases(&mut entry, aliases)?;
    let command: EditCommand = serde_json::from_value(entry)?;
    let dropped = dropped_mixer_warning(session.state(), &command);
    let missing_input = missing_input_warning(session.state(), &command);
    let applied = session.apply(command)?;
    if let Some(warning) = missing_input {
        eprintln!("warning: {warning}");
    }
    if let Some(warning) = dropped {
        eprintln!("warning: {warning}");
    }

    match (bind, applied.created) {
        (Some(name), Some(id)) => {
            if aliases.insert(name.clone(), id).is_some() {
                bail!("alias {name} is already bound");
            }
            println!("{name}={id}");
        }
        (Some(name), None) => bail!("this command creates nothing, so {name} cannot be bound"),
        (None, Some(id)) => println!("{id}"),
        (None, None) => {}
    }
    Ok(())
}

fn take_bind(object: &mut serde_json::Map<String, Value>) -> Result<Option<String>> {
    match object.remove("bind") {
        None => Ok(None),
        Some(Value::String(name)) if name.len() > 1 && name.starts_with('$') => Ok(Some(name)),
        Some(_) => bail!("\"bind\" must be a string starting with $, such as \"$drums\""),
    }
}

fn run_history_step(
    session: &mut Session,
    object: &serde_json::Map<String, Value>,
    has_bind: bool,
) -> Result<()> {
    if has_bind || object.len() != 1 {
        bail!("undo and redo take no other fields");
    }
    let is_undo = object["cmd"] == "undo";
    let did_step = if is_undo {
        session.undo()?
    } else {
        session.redo()?
    };
    if !did_step {
        bail!("nothing to {}", if is_undo { "undo" } else { "redo" });
    }
    Ok(())
}

/// Replaces every string value that starts with `$` by the ID it is bound to, and unescapes
/// `$$` to a literal `$`.
fn substitute_aliases(value: &mut Value, aliases: &Aliases) -> Result<()> {
    match value {
        Value::String(text) if text.starts_with("$$") => {
            text.remove(0);
        }
        Value::String(text) if text.starts_with('$') => {
            let id = aliases
                .get(text.as_str())
                .with_context(|| format!("{text} is not bound by an earlier entry"))?;
            *value = Value::from(*id);
        }
        Value::Array(items) => {
            for item in items {
                substitute_aliases(item, aliases)?;
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                substitute_aliases(field, aliases)?;
            }
        }
        _ => {}
    }
    Ok(())
}
