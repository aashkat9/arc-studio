//! Storing an audio file in the project file and describing it as an [`Asset`].

use std::fs;
use std::path::Path;

use daw_model::{Asset, AssetId};
use imbl::OrdMap;
use sha2::{Digest, Sha256};

use crate::error::{CoreError, io_error};
use crate::project::file::ProjectFile;
use crate::project::format::validate_asset_path;
use crate::project::hex;

/// The folder part of a stored asset's path, `audio/<hash prefix>_<name>`. The path is a key
/// into the project file, not a place on disk.
const AUDIO_DIR: &str = "audio";

pub(crate) enum ImportedAsset {
    New {
        asset: Asset,
        /// Whether importing it added the audio to the project file.
        stored: bool,
    },
    /// The same bytes are already in the project file.
    Existing(AssetId),
}

/// Stores `source` in `project` under `audio/<hash prefix>_<name>` unless the project already
/// holds the same bytes, and reads its format. A file that cannot be decoded is not stored.
pub(crate) fn import_asset(
    project: &ProjectFile,
    source: &Path,
    existing: &OrdMap<AssetId, Asset>,
) -> Result<ImportedAsset, CoreError> {
    let bytes = fs::read(source).map_err(io_error(source))?;
    let sha256 = hex(&Sha256::digest(&bytes));

    if let Some((id, _)) = existing.iter().find(|(_, asset)| asset.sha256 == sha256) {
        return Ok(ImportedAsset::Existing(*id));
    }

    let relative = format!("{AUDIO_DIR}/{}_{}", &sha256[..6], sanitized_name(source));
    validate_asset_path(&relative)?;
    let asset = describe(source, relative, sha256)?;
    let stored = !project.asset_paths()?.contains(&asset.path);
    project.insert_asset(&asset.path, &asset.sha256, &bytes)?;
    Ok(ImportedAsset::New { asset, stored })
}

fn describe(source: &Path, relative: String, sha256: String) -> Result<Asset, CoreError> {
    let info = daw_audio::probe_file(source)?;
    if info.frames == 0 {
        return Err(CoreError::EmptyAudio(source.to_path_buf()));
    }
    let channels =
        u16::try_from(info.channels).map_err(|_| CoreError::TooManyChannels(info.channels))?;
    Ok(Asset {
        path: relative,
        sample_rate: info.sample_rate,
        channels,
        frames: info.frames,
        sha256,
    })
}

/// The file name with anything outside `[A-Za-z0-9._-]` replaced, so the stored path needs no
/// quoting and cannot smuggle in separators.
pub(crate) fn sanitized_name(source: &Path) -> String {
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("audio");
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Windows drops a trailing dot, which would make the stored path name a missing file.
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        return "audio".to_owned();
    }
    trimmed.to_owned()
}
