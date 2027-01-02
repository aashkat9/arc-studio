//! The card at the end of a chain: the buttons that add an effect, and apart from them the
//! one that adds a container.

use daw_model::{DeviceTarget, GainParams, ParametricEqParams, StockDevice};
use iced::widget::{Space, button, center, column, container, row};
use iced::{Alignment, Color, Element, Length};

use crate::app::Message;
use crate::layout;
use crate::theme::{self, Icon};

use super::DockMessage;

const GAP: f32 = 6.0;
const HEADING_HEIGHT: f32 = 14.0;
const TILE_HEIGHT: f32 = 54.0;
const STRUCTURE_HEIGHT: f32 = 56.0;
const DIVIDER_HEIGHT: f32 = 1.0;
/// `target` is the chain the new device goes to; without one the buttons are disabled.
pub fn view<'a>(target: Option<DeviceTarget>, height: f32) -> Element<'a, Message> {
    let add = |icon, label, device| {
        let message = target.map(|target| {
            let at = target.into();
            Message::Dock(DockMessage::AddDevice { at, device })
        });
        tile(icon, label, message)
    };
    let browse = target.map(|target| Message::Dock(DockMessage::OpenPluginBrowser(target.into())));
    let plugins = button(center(theme::body("Plugins\u{2026}")))
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::filled_button(theme::EFFECT_BUTTON))
        .on_press_maybe(browse);
    let divider = container(Space::new())
        .width(Length::Fill)
        .height(DIVIDER_HEIGHT)
        .style(theme::rounded(theme::LINE, 0.0));
    let content = column![
        heading("EFFECT", theme::EFFECT),
        row![
            add(
                Icon::SlidersVertical,
                "Gain",
                StockDevice::Gain(GainParams::default())
            ),
            add(
                Icon::AudioWaveform,
                "EQ",
                StockDevice::ParametricEq(ParametricEqParams::default())
            ),
        ]
        .spacing(GAP),
        plugins,
        divider,
        heading("STRUCTURE", theme::TEXT_MUTED),
        container_button(
            target.map(|target| Message::Dock(DockMessage::AddContainer(target.into())))
        ),
    ]
    .spacing(GAP);
    container(content)
        .padding(layout::CARD_PADDING)
        .width(layout::ADD_CARD_WIDTH)
        .height(height)
        .style(theme::rounded(theme::PANEL, layout::CARD_RADIUS))
        .into()
}

fn heading<'a>(label: &'static str, color: Color) -> Element<'a, Message> {
    theme::small(label)
        .color(color)
        .height(HEADING_HEIGHT)
        .into()
}

fn tile<'a>(icon: Icon, label: &'static str, on_press: Option<Message>) -> Element<'a, Message> {
    let content = column![theme::icon(icon).color(theme::EFFECT), theme::body(label)]
        .spacing(4)
        .align_x(Alignment::Center);
    button(center(content))
        .width(Length::Fill)
        .height(TILE_HEIGHT)
        .padding(0)
        .style(theme::filled_button(theme::EFFECT_BUTTON))
        .on_press_maybe(on_press)
        .into()
}

fn container_button<'a>(on_press: Option<Message>) -> Element<'a, Message> {
    let words = column![
        theme::body("Container"),
        theme::small("Chains side by side").color(theme::TEXT_MUTED),
    ];
    let content = row![theme::icon(Icon::Boxes), words]
        .spacing(8)
        .align_y(Alignment::Center);
    button(center(content))
        .width(Length::Fill)
        .height(STRUCTURE_HEIGHT)
        .padding(0)
        .style(theme::outlined_button(theme::WINDOW))
        .on_press_maybe(on_press)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two headings, the tiles, the plugin button, the divider and the container button, with the
    /// gaps between them and the padding around them.
    const CONTENT_HEIGHT: f32 = 2.0 * layout::CARD_PADDING
        + 2.0 * HEADING_HEIGHT
        + TILE_HEIGHT
        + layout::CARD_BUTTON_HEIGHT
        + DIVIDER_HEIGHT
        + STRUCTURE_HEIGHT
        + 5.0 * GAP;

    #[test]
    fn the_add_card_fits_at_the_smallest_dock() {
        assert!(CONTENT_HEIGHT <= layout::card_height(layout::MIN_DOCK_HEIGHT));
    }
}
