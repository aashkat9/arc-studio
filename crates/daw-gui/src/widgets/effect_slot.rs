//! One device in a chain, as a row: its name, and a dot that is green while the device is on.
//! The inspector's Chain list and the mixer strips both use it.

use iced::widget::{Space, button, container, row, text};
use iced::{Alignment, Color, Element, Length};

use crate::theme;

pub const SLOT_HEIGHT: f32 = 22.0;
const EDGE_WIDTH: f32 = 3.0;

#[expect(
    clippy::too_many_arguments,
    reason = "one row's look, each set by its caller"
)]
pub fn effect_slot<'a, Message: Clone + 'a>(
    name: &str,
    bypassed: bool,
    selected: bool,
    width: f32,
    edge: Color,
    rest: Color,
    text_size: f32,
    on_press: Message,
) -> Element<'a, Message> {
    let dot_color = if bypassed { theme::LINE } else { theme::PLAY };
    let dot = container(Space::new())
        .width(6)
        .height(6)
        .style(theme::rounded(dot_color, 3.0));
    let stripe = container(Space::new())
        .width(EDGE_WIDTH)
        .height(Length::Fill)
        .style(theme::rounded(edge, EDGE_WIDTH / 2.0));
    let label = container(
        text(name.to_owned())
            .size(text_size)
            .font(theme::BODY_FONT)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);
    let content = row![stripe, label, dot]
        .spacing(8)
        .align_y(Alignment::Center);
    button(content)
        .padding([0, 4])
        .width(width)
        .height(SLOT_HEIGHT)
        .style(theme::chain_slot(selected, rest))
        .on_press(on_press)
        .into()
}
