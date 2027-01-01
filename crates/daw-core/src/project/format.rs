//! The project as JSON, and what may be in it: the schema version and the asset paths.

use std::path::{Component, Path};

use daw_model::{ProjectState, SCHEMA_VERSION};

use crate::edit::settle_instrument_names;
use crate::error::CoreError;
use crate::integrity;
use crate::project::convert::{OLDEST_SCHEMA, convert};

pub(crate) fn serialize(state: &ProjectState) -> String {
    serde_json::to_string(state).expect("project state always serializes")
}

/// Parses and checks project JSON. `source` is the project file, named in errors.
pub(crate) fn parse_project(source: &Path, bytes: &[u8]) -> Result<ProjectState, CoreError> {
    let project_error = |error| CoreError::ProjectFile {
        path: source.to_path_buf(),
        source: error,
    };
    let mut value: serde_json::Value = serde_json::from_slice(bytes).map_err(project_error)?;
    let found = check_schema(&value)?;
    if found < SCHEMA_VERSION {
        convert(&mut value, found);
    }
    let mut state: ProjectState = serde_json::from_value(value).map_err(project_error)?;

    integrity::check(&state)?;
    settle_instrument_names(&mut state);
    for asset in state.assets.values() {
        validate_asset_path(&asset.path)?;
    }
    Ok(state)
}

/// Refuses a project of a format this build cannot read. It runs before the typed parse, so
/// such a file gives this message and not a complaint about its JSON.
fn check_schema(value: &serde_json::Value) -> Result<u32, CoreError> {
    let found = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    match u32::try_from(found) {
        Ok(version) if (OLDEST_SCHEMA..=SCHEMA_VERSION).contains(&version) => Ok(version),
        _ => Err(CoreError::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION,
        }),
    }
}

/// Whether a file name works on every OS. Windows refuses `<>:"|?*` and control characters,
/// silently drops a trailing dot or space, and treats `CON`, `NUL`, `COM1` and the like as
/// devices whatever the extension. A project made on Linux must still open there.
fn is_portable_name(name: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().to_lowercase();
    !RESERVED.contains(&stem.as_str())
}

/// Rejects asset paths that are not plain, portable relative names: empty, absolute, with `..`
/// segments, or with a name Windows refuses. Backslashes count as separators. An asset path is
/// a key into the project file, not a place on disk, but it keeps the shape of a relative path
/// so a project written on one OS still reads on every other.
///
/// # Errors
///
/// Returns [`CoreError::InvalidAssetPath`] when the path is not allowed.
pub fn validate_asset_path(raw: &str) -> Result<(), CoreError> {
    let reject = |reason| CoreError::InvalidAssetPath {
        path: raw.to_owned(),
        reason,
    };

    let normalized = raw.replace('\\', "/");
    if normalized.is_empty() {
        return Err(reject("the path is empty"));
    }
    // A drive prefix like `C:` is only a prefix component on Windows, so check it by hand.
    if normalized.as_bytes().get(1) == Some(&b':') {
        return Err(reject("the path is absolute"));
    }
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(name) => {
                if !is_portable_name(&name.to_string_lossy()) {
                    return Err(reject("the name is not valid on Windows"));
                }
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(reject("the path contains `..`")),
            Component::RootDir | Component::Prefix(_) => {
                return Err(reject("the path is absolute"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use daw_model::{EditCommand, OutputTarget, TrackId, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::{ProcessKind, Session};

    #[test]
    fn an_old_project_with_two_names_settles_on_one() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("names.arc");
        let mut session = Session::create(&path, 48_000, 120.0, ProcessKind::Cli).unwrap();
        let add = EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        };
        let track = TrackId::new(session.apply(add).unwrap().created.unwrap());
        let synth = session.state().tracks[&track].device_chain[0];
        let wrap = EditCommand::DeviceWrap {
            devices: vec![synth],
            name: None,
        };
        session.apply(wrap).unwrap();
        let default_name = session.state().devices[&synth].name.clone();

        // What earlier releases could save: the rack and the card renamed on their own.
        let settled = |chain_name: &str, device_name: &str| {
            let mut state = session.state().clone();
            let id = *state.chains.keys().next().unwrap();
            let chain = state.chains.get_mut(&id).unwrap();
            chain.name = chain_name.to_owned();
            state.devices.get_mut(&synth).unwrap().name = device_name.to_owned();
            let bytes = serde_json::to_vec(&state).unwrap();
            let read = parse_project(&path, &bytes).unwrap();
            let chain = read.chains.values().next().unwrap();
            (chain.name.clone(), read.devices[&synth].name.clone())
        };

        let both = |name: &str| (name.to_owned(), name.to_owned());
        assert_eq!(settled("Air", &default_name), both("Air"));
        assert_eq!(settled(&default_name, "Helo"), both("Helo"));
        assert_eq!(settled("Air", "Helo"), both("Helo"));
    }
}
