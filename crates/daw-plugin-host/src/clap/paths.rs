//! Where the CLAP specification says its plugins are installed.

use std::path::PathBuf;

#[cfg(windows)]
pub(crate) fn system_folders() -> Vec<PathBuf> {
    let common = std::env::var_os("COMMONPROGRAMFILES").map(|dir| PathBuf::from(dir).join("CLAP"));
    let user = dirs::data_local_dir().map(|dir| dir.join(r"Programs\Common\CLAP"));
    common.into_iter().chain(user).collect()
}

#[cfg(not(windows))]
pub(crate) fn system_folders() -> Vec<PathBuf> {
    let user = dirs::home_dir().map(|home| home.join(".clap"));
    user.into_iter()
        .chain([
            PathBuf::from("/usr/lib/clap"),
            PathBuf::from("/usr/local/lib/clap"),
        ])
        .collect()
}
