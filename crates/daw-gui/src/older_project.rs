//! A project from an older version of the app: the notice that says where its original went.

use std::path::Path;
use std::process::Command;

use daw_model::brand::APP_NAME;
use iced::widget::{Space, button, container, opaque, row};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::{layout, theme};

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

/// Sits over the bottom of the timeline and blocks nothing but itself. Empty without a
/// notice, so the window's layers keep their shape.
pub(crate) fn layer(app: &App) -> Element<'_, Message> {
    let Some(kept) = app.kept_original.as_deref() else {
        return Space::new().into();
    };
    let name = kept.file_name().unwrap_or_default().to_string_lossy();
    let text = iced::widget::column![
        theme::body(format!("Updated from an older version of {APP_NAME}")),
        theme::label(format!("The original is kept as “{name}”.")).color(theme::TEXT_MUTED),
    ]
    .spacing(2);
    let show = button(theme::centered(theme::body("Show in folder")))
        .height(32)
        .padding([0, 12])
        .style(theme::flat_button(true))
        .on_press(Message::ShowKeptOriginal);
    let ok = button(theme::centered(theme::body("OK")))
        .height(32)
        .padding([0, 12])
        .style(theme::primary_button)
        .on_press(Message::DismissKeptOriginal);
    let card = container(
        row![theme::icon(theme::Icon::Check), text, show, ok]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .padding([8, 12])
    .style(theme::card(theme::RAISED, 8.0));
    let dock = if app.view.dock_collapsed {
        0.0
    } else {
        app.dock_height()
    };
    container(opaque(card))
        .padding(iced::Padding {
            bottom: dock + layout::DOCK_BAR_HEIGHT + 12.0,
            ..iced::Padding::ZERO
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Bottom)
        .into()
}
