//! A project from an older version of the app: the notice that says where its original went.

use std::path::Path;
use std::process::Command;

use daw_model::brand::APP_NAME;
use iced::widget::row;
use iced::{Alignment, Element};

use crate::app::{App, Message};
use crate::{arrivals, theme};

impl App {
    /// Takes the path the session kept an older project's original at, if it just did.
    pub(crate) fn note_kept_original(&mut self) {
        if let Some(path) = self
            .session
            .as_mut()
            .and_then(|session| session.take_kept_original())
        {
            self.kept_original = Some(path);
        }
    }

    pub(crate) fn show_kept_original(&mut self) {
        let Some(folder) = self.kept_original.as_deref().and_then(Path::parent) else {
            return;
        };
        if let Err(error) = open_folder(folder) {
            self.add_status(format!("Could not open {}: {error}", folder.display()));
        }
    }
}

/// Shows `folder` in the desktop's file manager.
fn open_folder(folder: &Path) -> std::io::Result<()> {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener).arg(folder).spawn()?;
    // Waited for elsewhere, so it does not stay behind as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The notice's card, while there is one to show.
pub(crate) fn card(app: &App) -> Option<Element<'_, Message>> {
    let kept = app.kept_original.as_deref()?;
    let name = kept.file_name().unwrap_or_default().to_string_lossy();
    let text = iced::widget::column![
        theme::body(format!("Updated from an older version of {APP_NAME}")),
        theme::label(format!("The original is kept as “{name}”.")).color(theme::TEXT_MUTED),
    ]
    .spacing(2);
    let content = row![
        theme::icon(theme::Icon::Check),
        text,
        arrivals::card_button("Show in folder", false, Message::ShowKeptOriginal),
        arrivals::card_button("OK", true, Message::DismissKeptOriginal),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    Some(arrivals::card(content))
}
