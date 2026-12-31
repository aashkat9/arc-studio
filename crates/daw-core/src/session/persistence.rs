//! Saving, autosaving and recovering the project file.

use super::Session;
use super::leftovers::{self};
use crate::error::{CoreError, io_error};
use crate::project::file::{AutosaveId, ProjectFile, ensure_parent_dir};
use crate::project::lock::{ProcessKind, ProjectLock, loading_marker};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

impl Session {
    /// Closes the session without saving and takes out of the project file the audio its
    /// imports added, unless the saved project uses it.
    ///
    /// # Errors
    ///
    /// Returns a database error when the audio cannot be removed.
    pub fn discard_unsaved_imports(self) -> Result<(), CoreError> {
        let saved: BTreeSet<&str> = self
            .history
            .saved()
            .assets
            .values()
            .map(|asset| asset.path.as_str())
            .collect();
        for path in &self.stored_imports {
            if !saved.contains(path.as_str()) {
                self.project.delete_asset(path)?;
            }
        }
        Ok(())
    }

    /// An autosave that is newer than the last save, which [`Session::recover`] can restore.
    ///
    /// # Errors
    ///
    /// Returns a database error when the project file cannot be read.
    pub fn pending_recovery(&self) -> Result<Option<AutosaveId>, CoreError> {
        self.project.newest_unsaved_autosave()
    }

    /// Saves the project into its file, keeping the version it replaces in the file's history.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::TransactionActive`] while a transaction is open, or a database error.
    pub fn save(&mut self) -> Result<(), CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        self.capture_plugins();
        let (state, states) = self.plugins.written(&self.state, &self.plugin_states)?;
        self.project.save_project(&state, &states)?;
        self.plugins.clear_dirty();
        self.history.mark_saved(&self.state);
        Ok(())
    }

    /// Where the original of a project from an older version was kept before the first write
    /// to it. Given once, so ask after anything that can write: an import, a save, an autosave.
    pub fn take_kept_original(&mut self) -> Option<PathBuf> {
        self.project.take_kept_original()
    }

    /// Copies the project file, audio included, to `new_file`, writes the current state there
    /// and carries on editing the copy. The old file keeps the project as it was last saved and
    /// its lock is released.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::ReadOnly`] for a read-only session, [`CoreError::TransactionActive`]
    /// while a transaction is open, [`CoreError::ProjectExists`] when `new_file` exists, and
    /// [`CoreError::Locked`] or an I/O or database error when the copy cannot be made. A failed
    /// copy leaves nothing at `new_file` and the session unchanged. On success the old file's
    /// pending autosaves are set aside.
    pub fn save_as(&mut self, new_file: &Path) -> Result<(), CoreError> {
        let Some(kind) = self.lock.as_ref().map(ProjectLock::kind) else {
            return Err(CoreError::ReadOnly);
        };
        self.ensure_no_transaction()?;
        if new_file.exists() {
            return Err(CoreError::ProjectExists(new_file.to_path_buf()));
        }
        self.capture_plugins();
        let (new_project, new_lock) = self.write_copy(new_file, kind)?;
        self.plugins.clear_dirty();

        let old_project = std::mem::replace(&mut self.project, new_project);
        self.file = new_file.to_path_buf();
        // The work now lives in the copy, so the old file must not offer it as unsaved work.
        // Best effort: the save itself has already succeeded.
        // A file from an older version stays exactly as that version left it.
        let discarded = match old_project.old_format() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => old_project.discard_autosaves(),
            Err(error) => Err(error),
        };
        if let Err(error) = discarded {
            tracing::warn!(%error, "the old file still offers its autosaves");
        }
        // While the old file's lock is still held.
        self.plugins.forget_blame();
        // Replacing the lock drops the old one, which frees the old file for other editors.
        self.lock = Some(new_lock);
        self.plugins.set_marker(loading_marker(new_file));
        self.history.mark_saved(&self.state);
        if let Some(engine) = self.engine.as_mut() {
            engine.set_file(new_file);
        }
        Ok(())
    }

    fn write_copy(
        &self,
        new_file: &Path,
        kind: ProcessKind,
    ) -> Result<(ProjectFile, ProjectLock), CoreError> {
        ensure_parent_dir(new_file)?;
        let (lock, _) = ProjectLock::acquire(new_file, kind)?;
        let copy = self.project.copy_to(new_file)?;
        let saved = self
            .plugins
            .written(&self.state, &self.plugin_states)
            .and_then(|(state, states)| copy.save_project(&state, &states));
        if let Err(error) = saved {
            drop(copy);
            let _ = fs::remove_file(new_file);
            return Err(error);
        }
        Ok((copy, lock))
    }

    /// Writes the unsaved state into the file's history as an autosave, keeping the newest ten.
    /// Does nothing and returns `None` when the project is not dirty. The caller decides how
    /// often to call it.
    ///
    /// # Errors
    ///
    /// Returns a database error when the autosave cannot be written.
    pub fn autosave(&mut self) -> Result<Option<AutosaveId>, CoreError> {
        self.ensure_writable()?;
        if !self.is_dirty() {
            return Ok(None);
        }
        let (state, states) = self.plugins.written(&self.state, &self.plugin_states)?;
        let id = self.project.write_autosave(&state, &states)?;
        // Never waits: the next round writes what the plugins answer.
        self.plugins.request_captures();
        Ok(Some(id))
    }

    /// Replaces the project with the one in `autosave`. This is an edit: it can be undone and
    /// leaves the project dirty until saved.
    ///
    /// # Errors
    ///
    /// Fails when the autosave no longer exists or does not hold a valid project.
    pub fn recover(&mut self, autosave: AutosaveId) -> Result<(), CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        let recovered = self.project.read_autosave(autosave)?;
        let before = std::mem::replace(&mut self.state, recovered);
        // The autosave names the states it wants.
        self.plugins.forget_captures();
        self.load_named_states();
        self.history
            .record_replacement("recover", before, &self.state);
        self.resync_engine()
    }

    /// Sets every autosave and leftover take aside, so the project no longer offers a recovery. Nothing is
    /// deleted and the project is not changed.
    ///
    /// # Errors
    ///
    /// Returns a database error when the autosaves cannot be updated.
    pub fn discard_recovery(&self) -> Result<(), CoreError> {
        self.ensure_writable()?;
        for (dir, _) in self.leftovers() {
            leftovers::set_aside(&dir).map_err(io_error(&dir))?;
        }
        self.project.discard_autosaves()
    }
}
