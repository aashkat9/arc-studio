//! The lock that keeps two processes from editing one project file.
//!
//! The project file is a single file, so the lock lives beside it in the user's data folder:
//! `project.lock` and `project.owner` in a folder named by a hash of the project's path.
//!
//! The OS lock is mandatory on Windows, so no other process can read the locked file. The
//! holder's details therefore live in a second, unlocked file, `project.owner`. It is emptied
//! on a clean close, which is how the next opener tells a crash from a normal exit.

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::app_dirs;
use crate::error::{CoreError, io_error};
use crate::project::{hex, unix_ms};

const LOCK_FILE: &str = "project.lock";
const OWNER_FILE: &str = "project.owner";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
/// Which front end holds a project open.
pub enum ProcessKind {
    /// The desktop app.
    Gui,
    /// The command line tool.
    Cli,
}

impl fmt::Display for ProcessKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProcessKind::Gui => f.write_str("gui"),
            ProcessKind::Cli => f.write_str("cli"),
        }
    }
}

/// Who holds the lock. Written into `project.owner` while the session is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockInfo {
    /// The process ID.
    pub pid: u32,
    /// Which front end it is.
    pub kind: ProcessKind,
    /// The machine it runs on.
    pub host: String,
    /// When it took the lock, in milliseconds since the Unix epoch.
    pub started_unix_ms: u64,
}

impl fmt::Display for LockInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} process {} on {}", self.kind, self.pid, self.host)
    }
}

impl LockInfo {
    fn for_this_process(kind: ProcessKind) -> Self {
        let host = host_name();
        Self {
            pid: std::process::id(),
            kind,
            host,
            started_unix_ms: unix_ms(),
        }
    }
}

#[cfg(target_os = "linux")]
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

#[cfg(windows)]
fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "unknown".to_owned())
}

// shortcut: other Unixes report "unknown", add a hostname lookup if one is ever supported.
#[cfg(not(any(target_os = "linux", windows)))]
fn host_name() -> String {
    "unknown".to_owned()
}

/// The folder that holds the lock of the project file at `project`. The path is canonicalized
/// first, so every way of naming the file reaches the same lock.
fn lock_dir_for(project: &Path) -> PathBuf {
    let key = project_key(project);
    let digest = Sha256::digest(key.as_os_str().as_encoded_bytes());
    app_dirs::locks_dir().join(&hex(&digest)[..16])
}

/// The canonical path of the project file, which may not exist yet: then its folder is
/// canonicalized and the file name added.
fn project_key(project: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(project) {
        return real;
    }
    let folder = match project.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    if let (Ok(folder), Some(name)) = (fs::canonicalize(folder), project.file_name()) {
        return folder.join(name);
    }
    std::path::absolute(project).unwrap_or_else(|_| project.to_path_buf())
}

/// Where the holder's details of the project file at `project` are written. For tests that play
/// a crashed session.
#[doc(hidden)]
#[must_use]
pub fn owner_file_for(project: &Path) -> PathBuf {
    lock_dir_for(project).join(OWNER_FILE)
}

/// The file that names the plugin being loaded for the project at `project`. It outlives the
/// process only when loading it crashed.
pub(crate) fn loading_marker(project: &Path) -> PathBuf {
    lock_dir_for(project).join("loading-plugin")
}

/// Holds the OS lock on `project.lock` until dropped.
#[derive(Debug)]
pub(crate) struct ProjectLock {
    /// Never read: the OS releases the lock when this handle closes.
    _file: File,
    owner_path: PathBuf,
    kind: ProcessKind,
}

impl ProjectLock {
    /// Takes the exclusive lock. The second value is true when the file still had content, which
    /// means the previous holder never reached a clean close.
    pub(crate) fn acquire(project: &Path, kind: ProcessKind) -> Result<(Self, bool), CoreError> {
        let dir = lock_dir_for(project);
        fs::create_dir_all(&dir).map_err(io_error(&dir))?;
        let path = dir.join(LOCK_FILE);
        let owner_path = dir.join(OWNER_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io_error(&path))?;

        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(CoreError::Locked(read_holder(&owner_path)));
            }
            Err(TryLockError::Error(source)) => return Err(io_error(&path)(source)),
        }

        let previous = std::fs::read_to_string(&owner_path).unwrap_or_default();
        let previous_session_crashed = !previous.trim().is_empty();

        let info = serde_json::to_vec(&LockInfo::for_this_process(kind))
            .expect("lock info always serializes");
        write_owner(&owner_path, &info)?;

        Ok((
            Self {
                _file: file,
                owner_path,
                kind,
            },
            previous_session_crashed,
        ))
    }
}

fn write_owner(path: &Path, info: &[u8]) -> Result<(), CoreError> {
    let mut file = File::create(path).map_err(io_error(path))?;
    file.write_all(info).map_err(io_error(path))?;
    file.sync_all().map_err(io_error(path))
}

/// Whether another process holds the lock on the project file at `project`. A project that was
/// never opened counts as not in use.
#[must_use]
pub fn project_in_use(project: &Path) -> bool {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_dir_for(project).join(LOCK_FILE))
    else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

impl ProjectLock {
    /// The kind of process that took this lock, so a copy of the project can be locked the same way.
    pub(crate) fn kind(&self) -> ProcessKind {
        self.kind
    }
}

impl Drop for ProjectLock {
    fn drop(&mut self) {
        // An emptied owner file is how the next opener knows this session closed cleanly. If
        // this fails the next opener just offers recovery.
        if let Err(error) = File::create(&self.owner_path) {
            tracing::warn!(%error, "could not mark the project as closed cleanly");
        }
    }
}

fn read_holder(path: &Path) -> Option<LockInfo> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}
