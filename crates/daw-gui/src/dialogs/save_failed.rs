//! An older project whose original could not be copied, so nothing was written.

use daw_model::brand::APP_NAME;
use iced::widget::{Space, button, column, row};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

use super::DialogMessage;

pub fn view<'a>(reason: &'a str) -> Element<'a, Message> {
    let action = |label, message| {
        button(theme::centered(theme::body(label)))
            .height(32)
            .padding([0, 12])
            .on_press(Message::Dialog(message))
    };
    let actions = row![
        Space::new().width(Length::Fill),
        action("Cancel", DialogMessage::CloseCard).style(theme::flat_button(false)),
        action("Try again", DialogMessage::RetrySave).style(theme::flat_button(true)),
        action("Save As…", DialogMessage::ChooseSaveAs).style(theme::primary_button),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        theme::title("This project could not be saved"),
        Space::new().height(8),
        theme::body(format!(
            "{APP_NAME} keeps a copy of a project from an older version before it first changes \
             the file. The copy could not be made:"
        ))
        .color(theme::TEXT_MUTED),
        theme::body(reason),
        theme::body("Nothing was written. Your changes are still open here.")
            .color(theme::TEXT_MUTED),
        Space::new().height(24),
        actions,
    ]
    .spacing(2)
    .into()
}
