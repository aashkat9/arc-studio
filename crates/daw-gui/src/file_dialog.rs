//! The system's file pickers. Every one is owned by the app window and only one is open at a
//! time, so a picker cannot be lost behind the app or opened twice.

use std::path::PathBuf;
use std::pin::Pin;

use iced::{Task, window};

use crate::app::{App, Message};
use crate::browser::BrowserMessage;

/// What a picker asks for.
#[derive(Debug, Clone)]
pub(crate) struct FileDialog {
    pub(crate) purpose: Purpose,
    pub(crate) title: &'static str,
    pub(crate) filter_name: String,
    pub(crate) extensions: &'static [&'static str],
    /// Where the picker starts. Without one, the system chooses.
    pub(crate) folder: Option<PathBuf>,
    /// The name a save picker suggests.
    pub(crate) file_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Open,
    Save,
}

impl FileDialog {
    /// Builds the native picker, owned by `parent`, and returns the wait for its answer.
    fn pick(self, parent: &dyn window::Window) -> impl Future<Output = Option<PathBuf>> + use<> {
        // Best effort: without the folder the picker just opens somewhere else. It fails on a
        // folder that is not there, such as `Music/<app name>` on first use.
        let folder = self
            .folder
            .filter(|folder| std::fs::create_dir_all(folder).is_ok());
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_parent(parent)
            .set_title(self.title)
            .add_filter(self.filter_name, self.extensions);
        if let Some(folder) = folder {
            dialog = dialog.set_directory(folder);
        }
        if let Some(name) = self.file_name {
            dialog = dialog.set_file_name(name);
        }
        let picked: PickerFuture = match self.purpose {
            Purpose::Open => Box::pin(dialog.pick_file()),
            Purpose::Save => Box::pin(dialog.save_file()),
        };
        async move { picked.await.map(|file| file.path().to_path_buf()) }
    }
}

type PickerFuture = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;
type PickersFuture = Pin<Box<dyn Future<Output = Option<Vec<rfd::FileHandle>>> + Send>>;

impl App {
    /// Asks for sounds, or folders of them, to copy into the user's library. Does nothing while
    /// another picker is open.
    pub(crate) fn choose_sources(&mut self, folders: bool) -> Task<Message> {
        if self.file_dialog_open {
            return Task::none();
        }
        self.file_dialog_open = true;
        window::latest()
            .and_then(move |id| {
                window::run(id, move |parent| {
                    let dialog = rfd::AsyncFileDialog::new().set_parent(parent);
                    let picked: PickersFuture = if folders {
                        Box::pin(dialog.set_title("Add folders to My Library").pick_folders())
                    } else {
                        let dialog = dialog
                            .set_title("Add sounds to My Library")
                            .add_filter("Audio", &["wav", "flac", "ogg", "mp3"]);
                        Box::pin(dialog.pick_files())
                    };
                    picked
                })
            })
            .then(Task::future)
            .map(|picked| {
                let paths = picked
                    .unwrap_or_default()
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .collect();
                let answer = Message::Browser(BrowserMessage::Add(paths));
                Message::FileDialogClosed(Box::new(answer))
            })
    }

    /// Shows `dialog` and sends what the user picked, or `None`, as the message `answer` makes
    /// of it. Does nothing while another picker is open.
    pub(crate) fn show_file_dialog(
        &mut self,
        dialog: FileDialog,
        answer: fn(Option<PathBuf>) -> Message,
    ) -> Task<Message> {
        if self.file_dialog_open {
            return Task::none();
        }
        self.file_dialog_open = true;
        window::latest()
            .and_then(move |id| {
                let dialog = dialog.clone();
                window::run(id, move |parent| dialog.pick(parent))
            })
            // The picker is made on the window's thread, then waited for off it.
            .then(Task::future)
            .map(move |picked| Message::FileDialogClosed(Box::new(answer(picked))))
    }
}
