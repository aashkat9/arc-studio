use iced::widget::{Space, button, column, row};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

use super::DialogMessage;

pub fn view<'a>(project_name: &str) -> Element<'a, Message> {
    let actions = row![
        button(theme::centered(theme::body("Don't Save")))
            .height(32)
            .padding([0, 12])
            .style(theme::flat_button(false))
            .on_press(Message::Dialog(DialogMessage::DiscardAndContinue)),
        Space::new().width(Length::Fill),
        button(theme::centered(theme::body("Cancel")))
            .height(32)
            .padding([0, 12])
            .style(theme::flat_button(false))
            .on_press(Message::Dialog(DialogMessage::CancelUnsaved)),
        button(theme::centered(theme::body("Save")))
            .height(32)
            .padding([0, 12])
            .style(theme::primary_button)
            .on_press(Message::Dialog(DialogMessage::SaveAndContinue)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        theme::title(format!("Save changes to “{project_name}”?")),
        Space::new().height(8),
        theme::body("Your changes will be lost if you don't save them.").color(theme::TEXT_MUTED),
        Space::new().height(24),
        actions,
    ]
    .into()
}
