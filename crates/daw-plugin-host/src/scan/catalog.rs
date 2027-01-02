//! The catalog file: what each bundle held when it was last scanned.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use daw_model::{BlockedBundle, PluginCatalog, PluginFormat, PluginInfo, ScanSummary};
use serde::{Deserialize, Serialize};

use crate::scan::ChildResult;
use crate::scan::child::scan_in_child;
use crate::{ScanError, find_bundles, vst3};

/// Most scanner children at once. Each one loads a whole plugin, a bridged one through Wine.
const MAX_SCANNERS: usize = 8;

/// Goes up whenever the file's shape changes, so an older file is scanned again.
const CATALOG_VERSION: u32 = 3;

#[derive(Debug, Default, Serialize, Deserialize)]
struct CatalogFile {
    version: u32,
    /// In scan order, which decides between bundles that offer the same plugin.
    bundles: Vec<Bundle>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Bundle {
    path: PathBuf,
    modified: SystemTime,
    size: u64,
    /// The plugins, or why the bundle is blocked.
    plugins: Result<Vec<PluginInfo>, String>,
}

/// One scan to run.
#[derive(Debug, Clone, Copy)]
pub struct ScanRequest<'a> {
    /// The program to run as the scanner child: one that calls [`crate::run_scan_child`].
    pub scanner: &'a Path,
    pub catalog_file: &'a Path,
    /// The folders to search, most preferred first.
    pub folders: &'a [PathBuf],
    /// Read every bundle again, the blocked ones included.
    pub force: bool,
    /// How long the scanner may spend on one plugin, or on loading a bundle.
    pub timeout: Duration,
}

/// Brings the catalog up to date. Only bundles that are new or have changed are read.
///
/// # Errors
///
/// Returns [`ScanError`] when the scanner cannot be run or the catalog cannot be written. A
/// bundle that crashes, hangs or cannot be loaded is not an error: it is listed as blocked.
pub fn scan(request: &ScanRequest) -> Result<ScanSummary, ScanError> {
    let mut known: BTreeMap<PathBuf, Bundle> = read_file(request.catalog_file)
        .bundles
        .into_iter()
        .map(|bundle| (bundle.path.clone(), bundle))
        .collect();
    let mut summary = ScanSummary::default();
    let mut bundles = Vec::new();
    // Where in `bundles` the new and changed ones are.
    let mut to_read = Vec::new();

    for path in find_bundles(request.folders) {
        // Gone since it was found.
        if !path.exists() {
            continue;
        }
        let (modified, size) = code_stamp(&path);
        let unchanged = known.remove(&path).filter(|old| {
            // A list written before side inputs were recorded has to be read again.
            let complete = old
                .plugins
                .iter()
                .flatten()
                .all(|plugin| plugin.side_inputs.is_some());
            !request.force && complete && old.modified == modified && old.size == size
        });
        match unchanged {
            Some(old) => {
                summary.cached += 1;
                bundles.push(old);
            }
            None => {
                to_read.push(bundles.len());
                bundles.push(Bundle {
                    path,
                    modified,
                    size,
                    // Replaced below, once the bundle has been read.
                    plugins: Ok(Vec::new()),
                });
            }
        }
    }

    let paths: Vec<&Path> = to_read
        .iter()
        .map(|&index| bundles[index].path.as_path())
        .collect();
    let results = read_bundles(request, &paths)?;
    for (index, plugins) in to_read.into_iter().zip(results) {
        bundles[index].plugins = plugins;
    }
    let file = CatalogFile {
        version: CATALOG_VERSION,
        bundles,
    };

    write_file(request.catalog_file, &file).map_err(|source| ScanError::Catalog {
        path: request.catalog_file.to_path_buf(),
        source,
    })?;
    let catalog = catalog_of(file);
    summary.found = catalog.plugins.len();
    summary.blocked = catalog.blocked.len();
    Ok(summary)
}

/// Reads every bundle in scanner children, several at once, and returns the results in the
/// order of `paths`.
fn read_bundles(request: &ScanRequest, paths: &[&Path]) -> Result<Vec<ChildResult>, ScanError> {
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_SCANNERS)
        .min(paths.len());
    let next = AtomicUsize::new(0);
    // Each worker takes the next unread bundle, so a slow one does not hold up the rest.
    let work = || {
        let mut read = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(path) = paths.get(index) else {
                return read;
            };
            read.push((index, scan_in_child(request.scanner, path, request.timeout)));
        }
    };
    let mut read: Vec<_> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        handles
            .into_iter()
            .flat_map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    read.sort_unstable_by_key(|(index, _)| *index);
    read.into_iter().map(|(_, result)| result).collect()
}

/// The time and size of the file that holds a bundle's code, which a VST3 update may change
/// without changing its folder. Both are zero without one, so the bundle is read again once it
/// has one.
fn code_stamp(bundle: &Path) -> (SystemTime, u64) {
    let code = match PluginFormat::of_bundle(bundle) {
        Some(PluginFormat::Vst3) => vst3::loader::code_file(bundle),
        Some(PluginFormat::Clap) | None => Some(bundle.to_path_buf()),
    };
    match code.and_then(|code| fs::metadata(code).ok()) {
        Some(metadata) => (
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            metadata.len(),
        ),
        None => (SystemTime::UNIX_EPOCH, 0),
    }
}

/// What the last scan found. Empty when there is no readable catalog.
#[must_use]
pub fn load_catalog(catalog_file: &Path) -> PluginCatalog {
    catalog_of(read_file(catalog_file))
}

fn catalog_of(file: CatalogFile) -> PluginCatalog {
    let mut catalog = PluginCatalog::default();
    let mut ids = BTreeSet::new();
    for bundle in file.bundles {
        let plugins = match bundle.plugins {
            Ok(plugins) => plugins,
            Err(reason) => {
                catalog.blocked.push(BlockedBundle {
                    path: bundle.path,
                    reason,
                });
                continue;
            }
        };
        for plugin in plugins {
            if ids.insert((plugin.format, plugin.id.clone())) {
                catalog.plugins.push(plugin);
            } else {
                tracing::info!(
                    plugin = plugin.id,
                    bundle = %bundle.path.display(),
                    "ignored a second copy of a plugin"
                );
            }
        }
    }
    catalog
        .plugins
        .sort_by_cached_key(|plugin| (plugin.name.to_lowercase(), plugin.format));
    catalog
}

fn read_file(path: &Path) -> CatalogFile {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<CatalogFile>(&bytes).ok())
        .filter(|file| file.version == CATALOG_VERSION)
        .unwrap_or_default()
}

/// Writes a temporary file and renames it, so the app and the CLI can scan at the same time
/// without either reading half a catalog.
fn write_file(path: &Path, file: &CatalogFile) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the path has no folder"))?;
    fs::create_dir_all(folder)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(&serde_json::to_vec(file)?)?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use daw_model::{PluginInfo, PluginRole};

    use super::*;

    fn bundle(format: PluginFormat, path: &str) -> Bundle {
        let plugin = PluginInfo {
            format,
            id: "a.b".to_owned(),
            name: "B".to_owned(),
            vendor: String::new(),
            version: String::new(),
            description: String::new(),
            role: PluginRole::Effect,
            features: Vec::new(),
            bundle_path: PathBuf::from(path),
            bridged: false,
            audio_inputs: Vec::new(),
            audio_outputs: Vec::new(),
            side_inputs: Some(Vec::new()),
            receives_midi: false,
            has_gui: false,
            params: Vec::new(),
        };
        Bundle {
            path: PathBuf::from(path),
            modified: SystemTime::UNIX_EPOCH,
            size: 0,
            plugins: Ok(vec![plugin]),
        }
    }

    #[test]
    fn a_plugin_is_a_copy_only_in_the_same_format() {
        let file = CatalogFile {
            version: CATALOG_VERSION,
            bundles: vec![
                bundle(PluginFormat::Clap, "/a.clap"),
                bundle(PluginFormat::Vst3, "/a.vst3"),
                bundle(PluginFormat::Clap, "/b.clap"),
            ],
        };

        let listed: Vec<PluginFormat> = catalog_of(file)
            .plugins
            .iter()
            .map(|plugin| plugin.format)
            .collect();

        assert_eq!(listed, [PluginFormat::Clap, PluginFormat::Vst3]);
    }

    #[test]
    fn one_name_in_two_formats_lists_clap_first() {
        let file = CatalogFile {
            version: CATALOG_VERSION,
            bundles: vec![
                bundle(PluginFormat::Vst3, "/a.vst3"),
                bundle(PluginFormat::Clap, "/b.clap"),
            ],
        };

        let listed: Vec<PluginFormat> = catalog_of(file)
            .plugins
            .iter()
            .map(|plugin| plugin.format)
            .collect();

        assert_eq!(listed, [PluginFormat::Clap, PluginFormat::Vst3]);
    }
}
