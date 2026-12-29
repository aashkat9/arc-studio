//! Where VST3 says its plugins are installed.

use std::path::PathBuf;

#[cfg(windows)]
pub(crate) fn system_folders() -> Vec<PathBuf> {
    let user = dirs::data_local_dir().map(|dir| dir.join(r"Programs\Common\VST3"));
    let common = std::env::var_os("COMMONPROGRAMFILES").map(|dir| PathBuf::from(dir).join("VST3"));
    user.into_iter().chain(common).collect()
}

#[cfg(not(windows))]
pub(crate) fn system_folders() -> Vec<PathBuf> {
    let user = dirs::home_dir().map(|home| home.join(".vst3"));
    user.into_iter()
        .chain(
            [
                "/usr/lib64/vst3",
                "/usr/lib/vst3",
                "/usr/local/lib64/vst3",
                "/usr/local/lib/vst3",
            ]
            .map(PathBuf::from),
        )
        .collect()
}
