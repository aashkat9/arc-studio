//! Drum kits: a folder of sounds, and which pad each one goes on.

use super::is_audio;
use super::sample::check_length;
use super::scan::folder_name;
use crate::error::{CoreError, EntityKind, io_error};
use daw_model::{
    DRUM_CHOKE_GROUPS, DRUM_FIRST_NOTE, DRUM_MAX_LAYERS, DeviceId, DeviceKind, DrumKit, DrumParam,
    EditCommand, ParamId, ProjectState, StockDevice,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

/// The file in a kit's folder that says which sound goes on which pad.
pub(super) const KIT_FILE: &str = "kit.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KitFile {
    pads: Vec<KitPad>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KitPad {
    pub(super) note: u8,
    /// Where the pad's only sound is, from the kit's folder. A pad names this or `layers`.
    #[serde(default)]
    pub(super) file: Option<PathBuf>,
    /// The velocity layers, softest first.
    #[serde(default)]
    pub(super) layers: Vec<KitLayer>,
    pub(super) name: String,
    #[serde(default)]
    pub(super) choke: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KitLayer {
    pub(super) file: PathBuf,
    pub(super) from: u8,
}

/// The names a sound can end in to say how hard it was hit, softest first.
const HITS: [&str; 3] = [" (soft)", " (medium)", " (hard)"];

/// Sounds that are one drum: files that differ only by soft, medium or hard, or a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundGroup {
    /// The drum's name, without how hard it was hit.
    pub name: String,
    /// The files, softest first, each with the softest velocity that plays it.
    pub layers: Vec<(PathBuf, u8)>,
}

/// The sounds of one category folder as drums, in name order.
#[must_use]
pub fn sound_groups(files: &[PathBuf]) -> Vec<SoundGroup> {
    let mut drums: BTreeMap<String, Vec<(usize, &PathBuf)>> = BTreeMap::new();
    for file in files {
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        let (name, hit) = HITS
            .iter()
            .enumerate()
            .find_map(|(hit, ending)| Some((stem.strip_suffix(ending)?, hit)))
            .unwrap_or((&stem, 0));
        drums.entry(name.to_owned()).or_default().push((hit, file));
    }
    drums
        .into_iter()
        .map(|(name, mut files)| {
            files.sort();
            let starts: &[u8] = match files.len() {
                1 => &[1],
                2 => &[1, 100],
                _ => &[1, 60, 100],
            };
            let layers = files
                .into_iter()
                .zip(starts)
                .map(|((_, file), &from)| (file.clone(), from))
                .collect();
            SoundGroup { name, layers }
        })
        .collect()
}

/// The commands that replace the pads of the Drum Kit `device` with the kit in `folder`. Apply
/// all of them in one transaction, so that the kit is one undo step.
///
/// The folder's `kit.json` says which sound goes on which note. Without one, the sounds of
/// its categories fill the pads from [`DRUM_FIRST_NOTE`] up.
///
/// The device is named after the folder, unless the user gave it a name of their own.
///
/// # Errors
///
/// Fails when `device` is not a Drum Kit, `kit.json` is wrong, the folder has no sounds, or
/// one of them cannot be read or is over 30 seconds. Nothing has to be applied then.
pub fn drum_kit_commands(
    state: &ProjectState,
    device: DeviceId,
    folder: &Path,
) -> Result<Vec<EditCommand>, CoreError> {
    let Some(found) = state.devices.get(&device) else {
        return Err(CoreError::not_found(EntityKind::Device, device.get()));
    };
    let DeviceKind::Stock(StockDevice::DrumKit(kit)) = &found.kind else {
        return Err(CoreError::NotADrumKit(device.get()));
    };
    let pads = checked_kit(folder)?;
    let mut commands: Vec<EditCommand> = kit
        .pads
        .keys()
        .map(|&note| EditCommand::DrumPadClear { device, note })
        .collect();
    if let Some(name) = kit_device_name(&found.name, folder) {
        commands.push(EditCommand::DeviceRename { device, name });
    }
    for pad in pads {
        let mut layers = pad.layers.into_iter();
        // `read_kit` leaves no pad without a layer.
        let Some(softest) = layers.next() else {
            continue;
        };
        commands.push(EditCommand::DrumPadSet {
            device,
            note: pad.note,
            path: folder.join(softest.file),
            name: Some(pad.name),
        });
        commands.extend(layers.map(|layer| EditCommand::DrumLayerAdd {
            device,
            note: pad.note,
            path: folder.join(layer.file),
            from: Some(layer.from),
        }));
        if pad.choke > 0 {
            commands.push(EditCommand::SetDeviceParam {
                device,
                param: ParamId::Drum {
                    note: pad.note,
                    param: DrumParam::Choke,
                },
                value: f64::from(pad.choke),
            });
        }
    }
    Ok(commands)
}

/// Whether the kit in `folder` can be loaded, for a caller that has to make the Drum Kit first.
///
/// # Errors
///
/// As [`drum_kit_commands`], for what is wrong with the folder.
pub fn check_kit(folder: &Path) -> Result<(), CoreError> {
    checked_kit(folder).map(drop)
}

/// The pads of the kit, each sound checked before anything is applied, so a load does not stop
/// halfway.
fn checked_kit(folder: &Path) -> Result<Vec<KitPad>, CoreError> {
    let pads = read_kit(folder)?;
    for pad in &pads {
        for layer in &pad.layers {
            check_length(&folder.join(&layer.file))?;
        }
    }
    Ok(pads)
}

/// The name a Drum Kit takes from the kit loaded into it, or `None` to keep `current`, a name
/// the user chose.
pub(super) fn kit_device_name(current: &str, folder: &Path) -> Option<String> {
    let default = StockDevice::DrumKit(DrumKit::default());
    let default = default.default_name();
    let named_for_a_kit = current.starts_with(&format!("{default} · "));
    if current != default && !named_for_a_kit {
        return None;
    }
    let name = format!("{default} · {}", folder_name(folder)?);
    (name != current).then_some(name)
}

pub(super) fn read_kit(folder: &Path) -> Result<Vec<KitPad>, CoreError> {
    let bad = |problem: String| CoreError::BadKit {
        path: folder.to_path_buf(),
        problem,
    };
    let file = folder.join(KIT_FILE);
    let pads = if file.is_file() {
        let text = fs::read(&file).map_err(io_error(&file))?;
        let kit: KitFile = serde_json::from_slice(&text).map_err(|error| bad(error.to_string()))?;
        kit.pads
    } else {
        unlisted_kit(folder)
    };
    if pads.is_empty() {
        return Err(bad("it has no sounds".to_owned()));
    }
    let mut notes = BTreeSet::new();
    let mut pads = pads;
    for pad in &mut pads {
        match pad.file.take() {
            Some(file) if pad.layers.is_empty() => pad.layers.push(KitLayer { file, from: 1 }),
            None if !pad.layers.is_empty() => {}
            _ => return Err(bad(format!("note {} needs a file or layers", pad.note))),
        }
        let ascending = pad.layers.windows(2).all(|two| two[0].from < two[1].from);
        if pad.layers[0].from != 1
            || !ascending
            || pad.layers.len() > DRUM_MAX_LAYERS
            || pad.layers.iter().any(|layer| layer.from > 127)
        {
            return Err(bad(format!("the layers of note {} are wrong", pad.note)));
        }
        // A kit names only files inside its own folder.
        for layer in &pad.layers {
            let inside = layer
                .file
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
            if !inside {
                return Err(bad(format!("{} is outside it", layer.file.display())));
            }
        }
        if pad.note > 127 || !notes.insert(pad.note) {
            return Err(bad(format!(
                "note {} is out of range or used twice",
                pad.note
            )));
        }
        if pad.choke > DRUM_CHOKE_GROUPS {
            return Err(bad(format!("there is no choke group {}", pad.choke)));
        }
    }
    Ok(pads)
}

/// The pads of a kit without a `kit.json`: its drums in the order the browser lists them.
fn unlisted_kit(folder: &Path) -> Vec<KitPad> {
    let mut categories: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let sounds = WalkDir::new(folder)
        .min_depth(2)
        .max_depth(2)
        .sort_by_file_name()
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && is_audio(entry.path()));
    for entry in sounds {
        if let Ok(file) = entry.path().strip_prefix(folder) {
            let category = file.parent().unwrap_or(file).to_path_buf();
            categories
                .entry(category)
                .or_default()
                .push(file.to_path_buf());
        }
    }
    categories
        .values()
        .flat_map(|files| sound_groups(files))
        .zip(DRUM_FIRST_NOTE..=127)
        .map(|(drum, note)| KitPad {
            note,
            file: None,
            layers: drum
                .layers
                .into_iter()
                .map(|(file, from)| KitLayer { file, from })
                .collect(),
            name: drum.name,
            choke: 0,
        })
        .collect()
}
