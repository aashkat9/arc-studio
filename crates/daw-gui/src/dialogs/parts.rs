//! The small pieces every dialog card is built from, sized as in the FigCraft frames.

use iced::widget::{Space, button, container, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length};

use crate::app::Message;
use crate::theme;

pub const FIELD_HEIGHT: f32 = 36.0;
const NOTICE_HEIGHT: f32 = 40.0;
const BUTTON_HEIGHT: f32 = 32.0;

/// The caption above a field.
pub fn field_label<'a>(content: impl Into<String>) -> Element<'a, Message> {
    theme::label(content.into()).into()
}

/// A 36 px box on the darkest grey that holds a value, a dropdown or a text input.
/// `right_inset` leaves room for what the content draws flush right, such as a chevron.
pub fn field<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding([0.0, 12.0])
        .width(Length::Fill)
        .height(FIELD_HEIGHT)
        .align_y(Alignment::Center)
        .style(theme::rounded(theme::CANVAS, 6.0))
        .into()
}

/// A coloured dot and a sentence on the window grey: an error, a warning or a banner. With
/// `outline`, the row is drawn with a 1 px border of that colour.
pub fn notice_row<'a>(
    color: Color,
    message: impl Into<String>,
    outline: bool,
) -> Element<'a, Message> {
    let dot = container(Space::new())
        .width(8)
        .height(8)
        .style(theme::rounded(color, 4.0));
    let content = row![
        dot,
        text(message.into())
            .size(theme::LABEL_SIZE)
            .font(theme::BODY_FONT)
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let border = Border {
        color: if outline { color } else { Color::TRANSPARENT },
        width: if outline { 1.0 } else { 0.0 },
        radius: 8.0.into(),
    };
    container(content)
        .padding([0.0, 14.0])
        .width(Length::Fill)
        .height(NOTICE_HEIGHT)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(theme::WINDOW)),
            text_color: Some(theme::TEXT),
            border,
            ..container::Style::default()
        })
        .into()
}

/// A read-only line: the name on the left in grey, the value on the right.
pub fn property_line<'a>(name: &'static str, value: impl Into<String>) -> Element<'a, Message> {
    row![
        theme::body(name).color(theme::TEXT_MUTED),
        Space::new().width(Length::Fill),
        theme::body(value.into()),
    ]
    .align_y(Alignment::Center)
    .into()
}

/// A quiet button, as Cancel and Open project are drawn.
pub fn quiet_button<'a>(label: &'static str, on_press: Option<Message>) -> Element<'a, Message> {
    button(theme::centered(theme::body(label)))
        .height(BUTTON_HEIGHT)
        .padding([0, 12])
        .style(theme::flat_button(false))
        .on_press_maybe(on_press)
        .into()
}

/// The filled call-to-action button. Without a message it is drawn dimmed.
pub fn primary_button<'a>(
    label: impl Into<String>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    button(theme::centered(theme::body(label.into())))
        .height(BUTTON_HEIGHT)
        .padding([0, 12])
        .style(theme::primary_button)
        .on_press_maybe(on_press)
        .into()
}

/// A call-to-action button filled with `color`. Without a message it is drawn dimmed.
pub fn accent_button<'a>(
    label: &'static str,
    color: Color,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    button(theme::centered(theme::body(label)))
        .height(BUTTON_HEIGHT)
        .padding([0, 12])
        .style(theme::accent_button(color))
        .on_press_maybe(on_press)
        .into()
}
