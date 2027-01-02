use daw_core::LostConnection;
use daw_model::ProjectState;
use iced::widget::{Column, Space, button, column, container, row, scrollable};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::removal::Removal;
use crate::{layout, theme};

use super::DialogMessage;

/// What a removal would disconnect, asked before it happens.
pub fn view<'a>(
    removal: &Removal,
    lost: &[LostConnection],
    state: &ProjectState,
) -> Element<'a, Message> {
    let list = lost.iter().fold(Column::new().spacing(8), |list, lost| {
        let line = row![
            theme::body("•").color(theme::TEXT_MUTED),
            theme::body(lost.to_string()).width(Length::Fill),
        ]
        .spacing(8);
        list.push(line)
    });
    let actions = row![
        Space::new().width(Length::Fill),
        button(theme::centered(theme::body("Cancel")))
            .height(32)
            .padding([0, 12])
            .style(theme::flat_button(false))
            .on_press(Message::Dialog(DialogMessage::CloseCard)),
        button(theme::centered(theme::body(removal.button())))
            .height(32)
            .padding([0, 12])
            .style(theme::primary_button)
            .on_press(Message::Dialog(DialogMessage::RemoveAnyway)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        theme::title(removal.question(state)),
        Space::new().height(8),
        theme::body("Other parts of the project use it:").color(theme::TEXT_MUTED),
        Space::new().height(8),
        container(scrollable(list)).max_height(layout::LOST_LIST_HEIGHT),
        Space::new().height(24),
        actions,
    ]
    .into()
}
