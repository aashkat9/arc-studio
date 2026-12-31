//! The project file: one SQLite database holding the project, its audio files and its backups.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use daw_model::{Asset, ProjectState, SCHEMA_VERSION};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::error::{CoreError, db_error, io_error};
use crate::library::create_numbered;
use crate::plugins::states::{MAX_STATE_BYTES, PluginStateStore, named_states};
use crate::project::format::{parse_project, serialize};
use crate::project::{hex, unix_ms};

/// The tag stored in the database header, so another SQLite file is not mistaken for a
/// project.
const APPLICATION_ID: i32 = 0x4150_4C4F;
/// The layout of the tables below. `ProjectState` has its own `schema_version`.
const CONTAINER_VERSION: i32 = 2;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Rows kept per kind of history.
const HISTORY_KEPT: i64 = 10;

const KIND_SAVE: &str = "save";
const KIND_AUTOSAVE: &str = "autosave";
const KIND_DISCARDED: &str = "discarded_autosave";

const SCHEMA: &str = "
    CREATE TABLE project (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        json TEXT NOT NULL,
        saved_at_ms INTEGER NOT NULL
    );
    CREATE TABLE assets (
        path TEXT PRIMARY KEY,
        sha256 TEXT NOT NULL,
        data BLOB NOT NULL
    );
    CREATE TABLE history (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL CHECK (kind IN ('save', 'autosave', 'discarded_autosave')),
        written_at_ms INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE TABLE plugin_states (
        sha256 TEXT PRIMARY KEY,
        data BLOB NOT NULL
    );
";

fn unix_ms_i64() -> i64 {
    i64::try_from(unix_ms()).unwrap_or(i64::MAX)
}

/// Names one autosave kept in a project file. [`Session::pending_recovery`] returns one, and
/// [`Session::recover`] restores it.
///
/// [`Session::pending_recovery`]: crate::Session::pending_recovery
/// [`Session::recover`]: crate::Session::recover
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutosaveId {
    row: i64,
    written_at_ms: u64,
}

impl AutosaveId {
    /// When the autosave was written, in milliseconds since the Unix epoch.
    #[must_use]
    pub fn written_at_ms(self) -> u64 {
        self.written_at_ms
    }
}

impl fmt::Display for AutosaveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "autosave {}", self.row)
    }
}

/// An open project file. Several can be open on one file at once, in this process or others:
/// SQLite's own locks keep their reads and writes apart. Who may *edit* is decided by the
/// project lock, not here.
#[derive(Debug)]
pub(crate) struct ProjectFile {
    conn: Connection,
    path: PathBuf,
    /// Where the original of an older project was kept, until the session reports it.
    kept_original: RefCell<Option<PathBuf>>,
}

impl ProjectFile {
    /// Creates a new project file holding `state`. Fails when `path` exists, and leaves nothing
    /// behind when it fails later.
    pub(crate) fn create(path: &Path, state: &ProjectState) -> Result<Self, CoreError> {
        if path.exists() {
            return Err(CoreError::ProjectExists(path.to_path_buf()));
        }
        ensure_parent_dir(path)?;
        let created = Self::create_new(path, state);
        if created.is_err() {
            let _ = fs::remove_file(path);
        }
        created
    }

    fn create_new(path: &Path, state: &ProjectState) -> Result<Self, CoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).map_err(db_error(path))?;
        configure(&conn, path)?;
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .map_err(db_error(path))?;
        conn.pragma_update(None, "user_version", CONTAINER_VERSION)
            .map_err(db_error(path))?;
        conn.execute_batch(SCHEMA).map_err(db_error(path))?;
        let file = Self {
            conn,
            path: path.to_path_buf(),
            kept_original: RefCell::default(),
        };
        // A new project has no plugin states yet.
        file.save_project(state, &PluginStateStore::default())?;
        Ok(file)
    }

    /// Opens an existing project file for reading and writing.
    pub(crate) fn open(path: &Path) -> Result<Self, CoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Self::open_with_flags(path, flags)
    }

    /// Opens an existing project file for reading only. Works while another process edits it.
    /// When a crash left a hot rollback journal, it is rolled back through a brief read-write
    /// open and the file is then reopened read-only.
    pub(crate) fn open_read_only(path: &Path) -> Result<Self, CoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        match Self::open_with_flags(path, flags) {
            Ok(file) => Ok(file),
            Err(error) if needs_journal_rollback(&error) => {
                // Without SQLITE_OPEN_CREATE, a vanished file is never created.
                let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                match Self::open_with_flags(path, rw_flags) {
                    Ok(_) => Self::open_with_flags(path, flags),
                    Err(
                        rw_error @ (CoreError::NotAProject(_)
                        | CoreError::UnsupportedContainer { .. }),
                    ) => Err(rw_error),
                    Err(_) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn open_with_flags(path: &Path, flags: OpenFlags) -> Result<Self, CoreError> {
        if !path.is_file() {
            return Err(CoreError::NotAProject(path.to_path_buf()));
        }
        let conn = Connection::open_with_flags(path, flags).map_err(open_error(path))?;
        configure(&conn, path)?;
        check_identity(&conn, path)?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            kept_original: RefCell::default(),
        })
    }

    /// The connection every write goes through. A project from an older version is copied
    /// first and then brought up to this build's format, so the original stays as it was.
    fn writable(&self) -> Result<&Connection, CoreError> {
        if let Some(format) = self.old_format()? {
            let kept = self
                .keep_original(format)
                .map_err(|error| CoreError::KeepOriginal(Box::new(error)))?;
            self.kept_original.replace(Some(kept));
            let json = serialize(&self.read_project()?);
            self.conn
                .execute("UPDATE project SET json = ?1 WHERE id = 1", [json])
                .map_err(db_error(&self.path))?;
        }
        Ok(&self.conn)
    }

    /// The format of the saved project when it is older than this build's.
    pub(crate) fn old_format(&self) -> Result<Option<u32>, CoreError> {
        let found: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT json_extract(json, '$.schema_version') FROM project WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error(&self.path))?;
        Ok(found
            .flatten()
            .and_then(|format| u32::try_from(format).ok())
            .filter(|format| *format < SCHEMA_VERSION))
    }

    /// Copies the whole file, history and autosaves included, to "Name (format N).ext" beside
    /// it. A failure leaves no file behind.
    fn keep_original(&self, format: u32) -> Result<PathBuf, CoreError> {
        let mut temp_name = self.path.file_name().unwrap_or_default().to_owned();
        temp_name.push(".original.tmp");
        let temp = self.path.with_file_name(temp_name);
        let kept = self.copy_aside(&temp, format);
        if kept.is_err() {
            let _ = fs::remove_file(&temp);
        }
        kept
    }

    fn copy_aside(&self, temp: &Path, format: u32) -> Result<PathBuf, CoreError> {
        let folder = self
            .path
            .parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // VACUUM INTO takes an empty file. Making it first reports a folder that cannot be
        // written to in the operating system's words.
        let _ = fs::remove_file(temp);
        fs::File::create_new(temp).map_err(io_error(temp))?;
        self.vacuum_into(temp)?;
        // The copy is all that is left of the original, so it must survive a power cut.
        // Windows only syncs a file opened for writing.
        fs::OpenOptions::new()
            .write(true)
            .open(temp)
            .and_then(|file| file.sync_all())
            .map_err(io_error(temp))?;

        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let mut name = format!("{stem} (format {format})");
        if let Some(extension) = self.path.extension() {
            name = format!("{name}.{}", extension.to_string_lossy());
        }
        // Reserved under a free name, so no file is replaced.
        let (kept, _) = create_numbered(&folder.join(name), folder, |path| {
            fs::File::create_new(path)
        })?;
        if let Err(error) = fs::rename(temp, &kept) {
            let _ = fs::remove_file(&kept);
            return Err(io_error(&kept)(error));
        }
        // On Unix the new name is only durable once the folder is.
        #[cfg(unix)]
        fs::File::open(folder)
            .and_then(|folder| folder.sync_all())
            .map_err(io_error(folder))?;
        Ok(kept)
    }

    /// Where [`ProjectFile::writable`] kept the original. Given once.
    pub(crate) fn take_kept_original(&self) -> Option<PathBuf> {
        self.kept_original.take()
    }

    /// Loads and checks the saved project.
    pub(crate) fn read_project(&self) -> Result<ProjectState, CoreError> {
        let json: String = self
            .conn
            .query_row("SELECT json FROM project WHERE id = 1", [], |row| {
                row.get(0)
            })
            .map_err(db_error(&self.path))?;
        parse_project(&self.path, json.as_bytes())
    }

    /// Saves `state` as the project, first keeping the version it replaces in the history, and
    /// drops the plugin states nothing in the file names any more. All of it is one
    /// transaction, so a crash leaves the old project or the new one.
    pub(crate) fn save_project(
        &self,
        state: &ProjectState,
        states: &PluginStateStore,
    ) -> Result<(), CoreError> {
        let json = serialize(state);
        let now = unix_ms_i64();
        let tx = self
            .writable()?
            .unchecked_transaction()
            .map_err(db_error(&self.path))?;
        tx.execute(
            "INSERT INTO history (kind, written_at_ms, json)
             SELECT ?1, ?2, json FROM project",
            params![KIND_SAVE, now],
        )
        .map_err(db_error(&self.path))?;
        tx.execute(
            "INSERT OR REPLACE INTO project (id, json, saved_at_ms) VALUES (1, ?1, ?2)",
            params![json, now],
        )
        .map_err(db_error(&self.path))?;
        prune_history(&tx, KIND_SAVE).map_err(db_error(&self.path))?;
        write_states(&tx, state, states).map_err(db_error(&self.path))?;
        prune_states(&tx).map_err(db_error(&self.path))?;
        tx.commit().map_err(db_error(&self.path))
    }

    pub(crate) fn write_autosave(
        &self,
        state: &ProjectState,
        states: &PluginStateStore,
    ) -> Result<AutosaveId, CoreError> {
        let written_at_ms = unix_ms();
        let tx = self
            .writable()?
            .unchecked_transaction()
            .map_err(db_error(&self.path))?;
        tx.execute(
            "INSERT INTO history (kind, written_at_ms, json) VALUES (?1, ?2, ?3)",
            params![
                KIND_AUTOSAVE,
                i64::try_from(written_at_ms).unwrap_or(i64::MAX),
                serialize(state)
            ],
        )
        .map_err(db_error(&self.path))?;
        let id = AutosaveId {
            row: tx.last_insert_rowid(),
            written_at_ms,
        };
        prune_history(&tx, KIND_AUTOSAVE).map_err(db_error(&self.path))?;
        write_states(&tx, state, states).map_err(db_error(&self.path))?;
        tx.commit().map_err(db_error(&self.path))?;
        Ok(id)
    }

    /// The newest autosave written after the last save: unsaved work from a session that ended
    /// without saving. "After" is the order of the history rows, not the clock, so a save and an
    /// autosave in the same millisecond, or a clock that was set back, cannot confuse it.
    pub(crate) fn newest_unsaved_autosave(&self) -> Result<Option<AutosaveId>, CoreError> {
        self.conn
            .query_row(
                "SELECT id, written_at_ms FROM history
                 WHERE kind = ?1
                   AND id > COALESCE((SELECT MAX(id) FROM history WHERE kind = ?2), 0)
                 ORDER BY id DESC LIMIT 1",
                [KIND_AUTOSAVE, KIND_SAVE],
                |row| {
                    Ok(AutosaveId {
                        row: row.get(0)?,
                        written_at_ms: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
                    })
                },
            )
            .optional()
            .map_err(db_error(&self.path))
    }

    /// Loads and checks one autosave.
    pub(crate) fn read_autosave(&self, id: AutosaveId) -> Result<ProjectState, CoreError> {
        let json: Option<String> = self
            .conn
            .query_row("SELECT json FROM history WHERE id = ?1", [id.row], |row| {
                row.get(0)
            })
            .optional()
            .map_err(db_error(&self.path))?;
        let json = json.ok_or(CoreError::AutosaveNotFound(id))?;
        parse_project(&self.path, json.as_bytes())
    }

    /// Sets every autosave aside, so none is offered for recovery again. The rows are kept in
    /// case the user changes their mind.
    pub(crate) fn discard_autosaves(&self) -> Result<(), CoreError> {
        // Writing nothing must not count as a change to an older project.
        let any: bool = self
            .conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM history WHERE kind = ?1)",
                [KIND_AUTOSAVE],
                |row| row.get(0),
            )
            .map_err(db_error(&self.path))?;
        if !any {
            return Ok(());
        }
        let conn = self.writable()?;
        conn.execute(
            "UPDATE history SET kind = ?1 WHERE kind = ?2",
            [KIND_DISCARDED, KIND_AUTOSAVE],
        )
        .map_err(db_error(&self.path))?;
        prune_history(conn, KIND_DISCARDED).map_err(db_error(&self.path))
    }

    /// The stored plugin state. `None` when the file holds none under this hash, or holds
    /// bytes that do not match it or are over the size limit.
    pub(crate) fn read_state(&self, sha256: &str) -> Result<Option<Vec<u8>>, CoreError> {
        let limit = i64::try_from(MAX_STATE_BYTES).unwrap_or(i64::MAX);
        let bytes: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT data FROM plugin_states WHERE sha256 = ?1 AND length(data) <= ?2",
                params![sha256, limit],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error(&self.path))?;
        Ok(bytes.filter(|bytes| hex(&Sha256::digest(bytes)) == sha256))
    }

    pub(crate) fn insert_asset(
        &self,
        path: &str,
        sha256: &str,
        bytes: &[u8],
    ) -> Result<(), CoreError> {
        self.writable()?
            .execute(
                "INSERT OR REPLACE INTO assets (path, sha256, data) VALUES (?1, ?2, ?3)",
                params![path, sha256, bytes],
            )
            .map_err(db_error(&self.path))?;
        Ok(())
    }

    pub(crate) fn delete_asset(&self, path: &str) -> Result<(), CoreError> {
        self.writable()?
            .execute("DELETE FROM assets WHERE path = ?1", [path])
            .map_err(db_error(&self.path))?;
        Ok(())
    }

    /// The paths of every audio file the project holds.
    pub(crate) fn asset_paths(&self) -> Result<HashSet<String>, CoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT path FROM assets")
            .map_err(db_error(&self.path))?;
        let paths = statement
            .query_map([], |row| row.get(0))
            .and_then(Iterator::collect)
            .map_err(db_error(&self.path))?;
        Ok(paths)
    }

    /// The stored audio file, or `None` when the project holds nothing under `path`.
    // shortcut: the whole file is read into memory at once, which suits songs. Switch to
    // SQLite's incremental blob reads if very long recordings become a real case.
    pub(crate) fn read_asset(&self, path: &str) -> Result<Option<Vec<u8>>, CoreError> {
        self.conn
            .query_row("SELECT data FROM assets WHERE path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()
            .map_err(db_error(&self.path))
    }

    /// [`ProjectFile::read_asset`] in the shape the audio engine's loader wants.
    pub(crate) fn read_asset_bytes(&self, asset: &Asset) -> io::Result<Vec<u8>> {
        match self.read_asset(&asset.path) {
            Ok(Some(bytes)) if hex(&Sha256::digest(&bytes)) == asset.sha256 => Ok(bytes),
            Ok(Some(_)) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the stored audio {} does not match its hash", asset.path),
            )),
            Ok(None) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("the project holds no audio file {}", asset.path),
            )),
            Err(error) => Err(io::Error::other(error.to_string())),
        }
    }

    /// Copies the whole project file, audio included, to `new_path` and opens the copy. The
    /// copy starts with an empty history: backups belong to the file they were made for.
    /// A failure leaves nothing at `new_path`.
    pub(crate) fn copy_to(&self, new_path: &Path) -> Result<Self, CoreError> {
        ensure_parent_dir(new_path)?;
        let mut temp_name = new_path.file_name().unwrap_or_default().to_owned();
        temp_name.push(".tmp");
        let temp = new_path.with_file_name(temp_name);

        let copied = self
            .write_clean_copy(&temp)
            .and_then(|()| fs::rename(&temp, new_path).map_err(io_error(new_path)))
            .and_then(|()| Self::open(new_path));
        if copied.is_err() {
            let _ = fs::remove_file(&temp);
        }
        copied
    }

    /// A consistent copy of the whole database at `temp`, which is missing or empty.
    fn vacuum_into(&self, temp: &Path) -> Result<(), CoreError> {
        let target = temp.to_str().ok_or_else(|| {
            io_error(temp)(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path is not valid UTF-8",
            ))
        })?;
        self.conn
            .execute("VACUUM INTO ?1", [target])
            .map_err(db_error(temp))?;
        Ok(())
    }

    fn write_clean_copy(&self, temp: &Path) -> Result<(), CoreError> {
        // VACUUM INTO needs a target that does not exist yet.
        let _ = fs::remove_file(temp);
        self.vacuum_into(temp)?;

        // Closed again before the rename: Windows cannot rename an open file.
        let copy = Self::open(temp)?;
        copy.conn
            .execute_batch("DELETE FROM history; DELETE FROM project;")
            .map_err(db_error(temp))
    }
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<(), CoreError> {
    let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    fs::create_dir_all(parent).map_err(io_error(parent))
}

/// True when SQLite refused a read-only open because a crash left a hot journal or WAL that
/// only a writer can roll back.
fn needs_journal_rollback(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::Database {
            source: rusqlite::Error::SqliteFailure(failure, _),
            ..
        } if failure.extended_code.get() == rusqlite::ffi::SQLITE_READONLY_ROLLBACK
            || failure.extended_code.get() == rusqlite::ffi::SQLITE_READONLY_RECOVERY
    )
}

/// A file that is not a database at all is reported as "not a project", not as a SQLite error.
fn open_error(path: &Path) -> impl FnOnce(rusqlite::Error) -> CoreError + '_ {
    move |error| {
        let not_a_database = matches!(
            &error,
            rusqlite::Error::SqliteFailure(failure, _) if failure.code == ErrorCode::NotADatabase
        );
        if not_a_database {
            return CoreError::NotAProject(path.to_path_buf());
        }
        db_error(path)(error)
    }
}

/// A project file may come from anywhere, so SQLite is told not to trust its schema (no
/// functions or triggers it defines run) and to refuse anything that could corrupt a database.
fn configure(conn: &Connection, path: &Path) -> Result<(), CoreError> {
    conn.busy_timeout(BUSY_TIMEOUT).map_err(open_error(path))?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(open_error(path))?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(open_error(path))?;
    // Both are SQLite's defaults. They are set so a save keeps surviving a crash even if the
    // build's defaults change, and so no `-wal` or `-shm` files appear next to the project.
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(open_error(path))
}

fn check_identity(conn: &Connection, path: &Path) -> Result<(), CoreError> {
    let read = |name| conn.pragma_query_value(None, name, |row| row.get::<_, i32>(0));
    let application_id = read("application_id").map_err(open_error(path))?;
    if application_id != APPLICATION_ID {
        return Err(CoreError::NotAProject(path.to_path_buf()));
    }
    let version = read("user_version").map_err(db_error(path))?;
    if version != CONTAINER_VERSION {
        return Err(CoreError::UnsupportedContainer {
            path: path.to_path_buf(),
            found: version,
            supported: CONTAINER_VERSION,
        });
    }
    Ok(())
}

/// Stores the states `state` names that the file lacks or holds damaged.
fn write_states(
    conn: &Connection,
    state: &ProjectState,
    states: &PluginStateStore,
) -> rusqlite::Result<()> {
    for sha256 in named_states(state) {
        // A state the session does not hold was already missing or damaged in the file.
        let Some(data) = states.get(sha256) else {
            continue;
        };
        conn.execute(
            "INSERT INTO plugin_states (sha256, data) VALUES (?1, ?2)
             ON CONFLICT (sha256) DO UPDATE SET data = excluded.data
             WHERE data IS NOT excluded.data",
            params![sha256, data],
        )?;
    }
    Ok(())
}

/// Drops the states whose hash appears nowhere in the saved project or its history. Matching
/// the text can only keep too much, whatever the JSON looks like.
fn prune_states(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM plugin_states WHERE NOT EXISTS (
             SELECT 1 FROM (SELECT json FROM project UNION ALL SELECT json FROM history) AS kept
             WHERE instr(kept.json, plugin_states.sha256) > 0
         )",
        [],
    )?;
    Ok(())
}

fn prune_history(conn: &Connection, kind: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM history WHERE kind = ?1 AND id NOT IN
         (SELECT id FROM history WHERE kind = ?1 ORDER BY id DESC LIMIT ?2)",
        params![kind, HISTORY_KEPT],
    )?;
    Ok(())
}

/// Loads and checks the project saved in the file at `path`, without taking the lock.
///
/// # Errors
///
/// Fails when the file is missing, is not a project file, is unreadable, holds invalid
/// project JSON or an unsupported schema version, or is internally inconsistent.
pub fn read_project(path: &Path) -> Result<ProjectState, CoreError> {
    ProjectFile::open_read_only(path)?.read_project()
}

/// The paths of the audio files stored in the project file at `path`, for telling which audio a
/// project uses is missing.
///
/// # Errors
///
/// Fails when the file cannot be opened as a project file or read.
pub fn stored_asset_paths(path: &Path) -> Result<HashSet<String>, CoreError> {
    ProjectFile::open_read_only(path)?.asset_paths()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Writer = fn(&ProjectFile, &ProjectState);

    /// The five ways a project file is written to.
    const WRITERS: [(&str, Writer); 5] = [
        ("save_project", |file, state| {
            file.save_project(state, &PluginStateStore::default())
                .unwrap();
        }),
        ("write_autosave", |file, state| {
            file.write_autosave(state, &PluginStateStore::default())
                .unwrap();
        }),
        ("discard_autosaves", |file, _| {
            file.discard_autosaves().unwrap();
        }),
        ("insert_asset", |file, _| {
            file.insert_asset("audio/new.wav", "0", b"new").unwrap();
        }),
        ("delete_asset", |file, _| {
            file.delete_asset("audio/af036c_tone.wav").unwrap();
        }),
    ];

    /// The saved format, the history rows and the audio files, read without the app's code.
    fn contents(path: &Path) -> (i64, i64, i64) {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT (SELECT json_extract(json, '$.schema_version') FROM project),
                        (SELECT COUNT(*) FROM history),
                        (SELECT COUNT(*) FROM assets)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }

    #[test]
    fn every_writer_keeps_one_copy_of_an_older_project_first() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/format_12.arc");
        for (name, write) in WRITERS {
            let dir = tempfile::TempDir::new().unwrap();
            let path = dir.path().join("Song.arc");
            fs::copy(&fixture, &path).unwrap();
            let file = ProjectFile::open(&path).unwrap();
            let state = file.read_project().unwrap();

            write(&file, &state);

            let kept = dir.path().join("Song (format 12).arc");
            assert_eq!(file.take_kept_original(), Some(kept.clone()), "{name}");
            assert_eq!(contents(&kept), (12, 11, 1), "{name}");
            assert_eq!(contents(&path).0, i64::from(SCHEMA_VERSION), "{name}");
            // Neither this handle nor the next one copies the file again.
            write(&file, &state);
            drop(file);
            write(&ProjectFile::open(&path).unwrap(), &state);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2, "{name}");
        }
    }
}
