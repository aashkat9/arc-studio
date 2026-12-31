//! Saving by hand: Save, Save As, and the gate that stops unsaved changes being thrown away
//! when the window closes or another project replaces this one.

use std::path::{Path, PathBuf};

use daw_core::CoreError;
use iced::Task;

use crate::app::{App, Message};
use crate::dialogs::new_project::UNTITLED_NAME;
use crate::dialogs::{Dialog, DialogMessage, PendingAction};
use crate::file_dialog::{FileDialog, Purpose};
use crate::prefs;

use daw_model::brand::APP_NAME;
pub(crate) use daw_model::brand::PROJECT_EXTENSION;

impl App {
    /// Ctrl+S. An untitled project has no place to go yet, so it asks for one.
    pub(crate) fn save_message(&mut self) -> Task<Message> {
        if self.session.is_none() {
            return Task::none();
        }
        self.end_gesture();
        if self.untitled.is_some() {
            return self.choose_save_location();
        }
        self.save();
        Task::none()
    }

    /// Ctrl+Shift+S.
    pub(crate) fn save_as_message(&mut self) -> Task<Message> {
        if self.session.is_none() {
            return Task::none();
        }
        self.end_gesture();
        self.choose_save_location()
    }

    /// Saves into the project file when there is something to save. Returns whether the project is
    /// saved afterwards. A failure shows in the status line and leaves the project dirty.
    pub(crate) fn save(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if !session.is_dirty() {
            return true;
        }
        match session.save() {
            Ok(()) => {
                if self.save_failed {
                    self.save_failed = false;
                    self.status = None;
                }
                true
            }
            Err(CoreError::KeepOriginal(source)) => {
                self.save_failed = true;
                let then = match self.dialog.take() {
                    Some(Dialog::Unsaved(action)) => Some(action),
                    Some(Dialog::SaveFailed { then, .. }) => then,
                    _ => None,
                };
                self.dialog = Some(Dialog::SaveFailed {
                    reason: source.to_string(),
                    then,
                });
                false
            }
            Err(error) => {
                if !self.save_failed {
                    self.save_failed = true;
                    self.add_status(format!("Could not save: {error}"));
                }
                false
            }
        }
    }

    /// Every 30 s: writes unsaved work into the project file, so File > Recover Unsaved Work has
    /// something to offer after a crash. A drag in progress is skipped; the next round gets it.
    pub(crate) fn autosave(&mut self) {
        if self.gesture.is_some() {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.autosave() {
            Ok(_) => self.autosave_failed = false,
            Err(error) => {
                if !self.autosave_failed {
                    self.autosave_failed = true;
                    self.add_status(format!("Could not autosave: {error}"));
                }
            }
        }
    }

    fn choose_save_location(&mut self) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let (folder, file_name) = if self.untitled.is_some() {
            (
                default_save_folder(),
                format!("Untitled.{PROJECT_EXTENSION}"),
            )
        } else {
            let file = session.file();
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            (
                file.parent().map(Path::to_path_buf),
                format!("{stem} copy.{PROJECT_EXTENSION}"),
            )
        };
        let dialog = FileDialog {
            purpose: Purpose::Save,
            title: "Save project as",
            filter_name: format!("{APP_NAME} project"),
            extensions: &[PROJECT_EXTENSION],
            folder,
            file_name: Some(file_name),
        };
        self.show_file_dialog(dialog, |picked| {
            Message::Dialog(DialogMessage::SaveAsPicked(picked))
        })
    }

    /// The user chose where to save, or closed the picker (`None`).
    pub(crate) fn save_as_picked(&mut self, picked: Option<PathBuf>) -> Task<Message> {
        let Some(picked) = picked else {
            return Task::none();
        };
        let Some(session) = self.session.as_mut() else {
            return Task::none();
        };
        if let Err(error) = session.save_as(&with_project_extension(picked)) {
            self.show_error(format!("Could not save: {error}"));
            return Task::none();
        }
        self.save_failed = false;
        self.remove_untitled_folder();
        self.continue_after_save()
    }

    /// Closes the card that asked for the save and runs the action it was holding.
    fn continue_after_save(&mut self) -> Task<Message> {
        let action = match &self.dialog {
            Some(Dialog::Unsaved(action)) => Some(action.clone()),
            Some(Dialog::SaveFailed { then, .. }) => then.clone(),
            _ => return Task::none(),
        };
        self.dialog = None;
        match action {
            // Asked here, because leaving drops the session that knows where the copy went.
            Some(action) => {
                self.note_kept_original();
                self.run_pending(action)
            }
            None => Task::none(),
        }
    }

    /// The "Try again" button of the failed-save card.
    pub(crate) fn retry_save(&mut self) -> Task<Message> {
        if !matches!(self.dialog, Some(Dialog::SaveFailed { .. })) || !self.save() {
            return Task::none();
        }
        self.continue_after_save()
    }

    /// Runs `action` at once when nothing would be lost, and otherwise asks first.
    pub(crate) fn leave_project(&mut self, action: PendingAction) -> Task<Message> {
        self.end_gesture();
        if let Some(session) = self.session.as_mut() {
            session.read_open_editors();
        }
        let has_unsaved_changes = self.session.as_ref().is_some_and(|s| s.is_dirty());
        if has_unsaved_changes {
            self.dialog = Some(Dialog::Unsaved(action));
            return Task::none();
        }
        self.run_pending(action)
    }

    /// The Save button on the Unsaved card.
    pub(crate) fn save_and_continue(&mut self) -> Task<Message> {
        if !matches!(self.dialog, Some(Dialog::Unsaved(_))) {
            return Task::none();
        }
        if self.untitled.is_some() {
            // The card stays up behind the picker, and `save_as_picked` finishes the job.
            return self.choose_save_location();
        }
        if !self.save() {
            return Task::none();
        }
        self.continue_after_save()
    }

    /// The Don't Save button on the Unsaved card.
    pub(crate) fn discard_and_continue(&mut self) -> Task<Message> {
        let Some(Dialog::Unsaved(action)) = self.dialog.clone() else {
            return Task::none();
        };
        self.dialog = None;
        self.set_autosaves_aside();
        self.note_kept_original();
        self.run_pending(action)
    }

    /// Without this the next open would offer the work the user just chose to throw away.
    fn set_autosaves_aside(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if let Err(error) = session.discard_recovery() {
            self.add_status(format!("Could not set aside the autosaves: {error}"));
        }
    }

    /// The Cancel button on the Unsaved card.
    pub(crate) fn cancel_unsaved(&mut self) {
        if matches!(self.dialog, Some(Dialog::Unsaved(_))) {
            self.dialog = None;
        }
    }

    fn run_pending(&mut self, action: PendingAction) -> Task<Message> {
        self.close_project();
        match action {
            PendingAction::Close => return iced::exit(),
            PendingAction::NewProject { sample_rate, bpm } => self.new_project(sample_rate, bpm),
            PendingAction::Open(root) => self.open(&root),
            PendingAction::OpenWithoutPlugins(root) => self.open_without_plugins(&root),
        }
        Task::none()
    }

    /// Drops the open project, and the scratch folder of an untitled one.
    fn close_project(&mut self) {
        // Dropping the session releases the project lock before the folder can go.
        self.session = None;
        self.telemetry = None;
        self.remove_untitled_folder();
    }

    fn remove_untitled_folder(&mut self) {
        let Some(folder) = self.untitled.take() else {
            return;
        };
        // Only ever a folder this app made under its own scratch area.
        if !folder.starts_with(&self.untitled_base) {
            return;
        }
        if let Err(error) = std::fs::remove_dir_all(&folder) {
            self.add_status(format!("Could not remove {}: {error}", folder.display()));
        }
    }
}

/// Removes scratch folders of untitled projects whose app is gone, which a crash or a kill
/// leaves behind. A folder whose project lock is still held belongs to another open window,
/// so it is kept. Folders without an untitled project file are left alone.
pub(crate) fn remove_stale_untitled_folders(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        let project = folder.join(format!("{UNTITLED_NAME}.{PROJECT_EXTENSION}"));
        if !project.is_file() || daw_core::project_in_use(&project) {
            continue;
        }
        // Best effort: a folder that stays is tried again at the next start.
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// A project is a file named `<name>.<PROJECT_EXTENSION>`, so the name gets the extension when it has none.
fn with_project_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|ext| ext == PROJECT_EXTENSION) {
        return path;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{PROJECT_EXTENSION}"));
    path.with_file_name(name)
}

fn default_save_folder() -> Option<PathBuf> {
    Some(prefs::documents_folder()?.join(APP_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_scratch_projects_nobody_has_open_are_removed() {
        let base = tempfile::tempdir().unwrap();
        let open = base.path().join("1-1");
        let abandoned = base.path().join("2-1");
        let project_in = |folder: &Path| folder.join(format!("Untitled.{PROJECT_EXTENSION}"));
        let stranger = base.path().join("notes");
        let session =
            daw_core::Session::create_default(&project_in(&open), daw_core::ProcessKind::Gui)
                .expect("create an open project");
        drop(
            daw_core::Session::create_default(&project_in(&abandoned), daw_core::ProcessKind::Gui)
                .expect("create an abandoned project"),
        );
        std::fs::create_dir(&stranger).unwrap();

        remove_stale_untitled_folders(base.path());

        assert!(open.exists());
        assert!(!abandoned.exists());
        assert!(stranger.exists());
        drop(session);
    }

    #[test]
    fn a_name_without_the_project_extension_gets_it() {
        assert_eq!(
            with_project_extension(PathBuf::from("/music/Song")),
            PathBuf::from(format!("/music/Song.{PROJECT_EXTENSION}"))
        );
        assert_eq!(
            with_project_extension(PathBuf::from("/music/My.Song")),
            PathBuf::from(format!("/music/My.Song.{PROJECT_EXTENSION}"))
        );
        assert_eq!(
            with_project_extension(PathBuf::from(format!("/music/Song.{PROJECT_EXTENSION}"))),
            PathBuf::from(format!("/music/Song.{PROJECT_EXTENSION}"))
        );
    }
}
