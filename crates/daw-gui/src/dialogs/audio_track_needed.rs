//! Asked when audio is imported while an instrument track is selected.

use std::path::Path;

use daw_model::TrackKind;
use iced::widget::{Space, column, row};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme;
use crate::track_style::kind_color;

use super::{DialogMessage, parts};

pub fn view<'a>(path: &Path, track_name: &str) -> Element<'a, Message> {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let actions = row![
        Space::new().width(Length::Fill),
        parts::quiet_button("Cancel", Some(Message::Dialog(DialogMessage::CloseCard))),
        parts::accent_button(
            "Add audio track and import",
            kind_color(TrackKind::Audio),
            Some(Message::Dialog(DialogMessage::ImportIntoNewAudioTrack)),
        ),
    ]
    .spacing(8);
    column![
        theme::title("Add an audio track?"),
        theme::body(format!(
            "\"{track_name}\" is an instrument track, so \"{file}\" needs an audio track."
        ))
        .color(theme::TEXT_MUTED),
        Space::new().height(12),
        actions,
    ]
    .spacing(12)
    .into()
}
