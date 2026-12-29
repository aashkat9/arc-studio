//! Where plugins are, and the plugin files under a list of folders.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::PathBuf;

use daw_model::PluginFormat;
use walkdir::WalkDir;

use crate::{clap, vst3};

/// The folders to search for plugins of every format, most preferred first: each path in
/// `CLAP_PATH`, the folders the user added, then the folders CLAP and VST3 name for this system.
#[must_use]
pub fn search_paths(clap_path: Option<&OsStr>, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = clap_path
        .map(|list| {
            std::env::split_paths(list)
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    folders.extend_from_slice(extra);
    folders.extend(clap::paths::system_folders());
    folders.extend(vst3::paths::system_folders());
    folders
}

/// Every `.clap` file, `.vst3` file and `.vst3` folder under `folders`, as canonical paths, each
/// once. The folders keep their order, and what one folder holds is sorted by name. What cannot
/// be read is skipped.
#[must_use]
pub fn find_bundles(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut bundles = Vec::new();
    for folder in folders.iter().filter(|folder| folder.exists()) {
        let mut walk = WalkDir::new(folder)
            .follow_links(true)
            .sort_by_file_name()
            .into_iter();
        while let Some(entry) = walk.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    tracing::warn!(%error, "skipped while looking for plugins");
                    continue;
                }
            };
            let is_bundle = match PluginFormat::of_bundle(entry.path()) {
                Some(PluginFormat::Clap) => entry.file_type().is_file(),
                Some(PluginFormat::Vst3) => true,
                None => false,
            };
            if !is_bundle {
                continue;
            }
            // The library inside a VST3 folder is not a second plugin.
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            match entry.path().canonicalize() {
                Ok(path) if seen.insert(path.clone()) => bundles.push(path),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(path = %entry.path().display(), %error, "skipped a plugin file");
                }
            }
        }
    }
    bundles
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    #[test]
    fn bundles_keep_folder_order_and_appear_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        touch(&root.join("b/nested/z.clap"));
        touch(&root.join("a/second.clap"));
        touch(&root.join("a/first.clap"));
        touch(&root.join("a/readme.txt"));

        let found = find_bundles(&[
            root.join("b"),
            root.join("missing"),
            root.join("a"),
            root.join("b"),
        ]);

        assert_eq!(
            found,
            [
                root.join("b/nested/z.clap"),
                root.join("a/first.clap"),
                root.join("a/second.clap"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_does_not_stop_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        touch(&root.join("real.clap"));
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();

        assert_eq!(
            find_bundles(std::slice::from_ref(&root)),
            [root.join("real.clap")]
        );
    }

    #[test]
    fn clap_path_comes_before_added_folders_and_the_system_folders() {
        let listed = std::env::join_paths(["/from/env"]).unwrap();

        let folders = search_paths(Some(&listed), &[PathBuf::from("/added")]);

        assert_eq!(folders[..2], [PathBuf::from("/from/env"), "/added".into()]);
        assert!(folders.len() > 2);
    }

    #[test]
    fn a_vst3_folder_counts_once_with_a_vst3_file_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        touch(&root.join("Windows.vst3/Contents/x86_64-win/Windows.vst3"));
        touch(&root.join("Single.vst3"));

        assert_eq!(
            find_bundles(std::slice::from_ref(&root)),
            [root.join("Single.vst3"), root.join("Windows.vst3")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_vst3_folder_and_the_folder_are_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        touch(&root.join("real/A.vst3/Contents/x86_64-linux/A.so"));
        std::os::unix::fs::symlink(root.join("real/A.vst3"), root.join("B.vst3")).unwrap();

        assert_eq!(
            find_bundles(std::slice::from_ref(&root)),
            [root.join("real/A.vst3")]
        );
    }
}
