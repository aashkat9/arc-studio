//! The card at the end of a chain: the buttons that add an effect, and apart from them the
//! one that adds a container.

use daw_model::{DeviceTarget, GainParams, ParametricEqParams, StockDevice};
use iced::widget::{Space, Text, button, center, column, container, row};
use iced::{Alignment, Color, Element, Length};

use crate::app::Message;
use crate::layout;
use crate::theme::{self, Icon};

use super::DockMessage;

const GAP: f32 = 6.0;
const HEADING_HEIGHT: f32 = 14.0;
const TILE_HEIGHT: f32 = 54.0;
const PLUGINS_HEIGHT: f32 = 28.0;
const STRUCTURE_HEIGHT: f32 = 52.0;
/// Added between the two groups, which space sets apart.
const GROUP_SPACE: f32 = 4.0;
/// `target` is the chain the new device goes to; without one the buttons are disabled.
pub fn view<'a>(target: Option<DeviceTarget>, height: f32) -> Element<'a, Message> {
    let enabled = target.is_some();
    let accent = if enabled {
        theme::EFFECT
    } else {
        theme::ADD_DISABLED
    };
    let add = |icon, label, device| {
        let message = target.map(|target| {
            let at = target.into();
            Message::Dock(DockMessage::AddDevice { at, device })
        });
        tile(icon, accent, label, message)
    };
    let browse = target.map(|target| Message::Dock(DockMessage::OpenPluginBrowser(target.into())));
    let plugins_words = row![
        theme::icon(Icon::Plug).color(accent),
        button_label("Plugins\u{2026}")
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let plugins = button(center(plugins_words))
        .width(Length::Fill)
        .height(PLUGINS_HEIGHT)
        .padding(0)
        .style(theme::add_button(true))
        .on_press_maybe(browse);
    let content = column![
        heading("EFFECTS", theme::EFFECT),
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
        Space::new().height(GROUP_SPACE),
        heading("STRUCTURE", theme::TEXT_SOFT),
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
        .font(theme::SEMIBOLD_FONT)
        .color(color)
        .height(HEADING_HEIGHT)
        .into()
}

/// Takes its colour from the button, so that it dims with it.
fn button_label<'a>(label: &'static str) -> Text<'a> {
    theme::body(label).font(theme::SEMIBOLD_FONT)
}

fn tile<'a>(
    icon: Icon,
    accent: Color,
    label: &'static str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let content = column![theme::icon(icon).color(accent), button_label(label)]
        .spacing(4)
        .align_x(Alignment::Center);
    button(center(content))
        .width(Length::Fill)
        .height(TILE_HEIGHT)
        .padding(0)
        .style(theme::add_button(true))
        .on_press_maybe(on_press)
        .into()
}

fn container_button<'a>(on_press: Option<Message>) -> Element<'a, Message> {
    let hint_color = if on_press.is_some() {
        theme::TEXT_SOFT
    } else {
        theme::ADD_DISABLED
    };
    let words = column![
        button_label("Container"),
        theme::small("Chains side by side").color(hint_color),
    ];
    let content = row![theme::icon(Icon::Boxes), words]
        .spacing(8)
        .align_y(Alignment::Center);
    button(center(content))
        .width(Length::Fill)
        .height(STRUCTURE_HEIGHT)
        .padding(0)
        .style(theme::add_button(false))
        .on_press_maybe(on_press)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two headings, the tiles, the plugin button, the group space and the container button, with
    /// the gaps between them and the padding around them.
    const CONTENT_HEIGHT: f32 = 2.0 * layout::CARD_PADDING
        + 2.0 * HEADING_HEIGHT
        + TILE_HEIGHT
        + PLUGINS_HEIGHT
        + GROUP_SPACE
        + STRUCTURE_HEIGHT
        + 5.0 * GAP;

    #[test]
    fn the_add_card_fits_at_the_smallest_dock() {
        assert!(CONTENT_HEIGHT <= layout::card_height(layout::MIN_DOCK_HEIGHT));
    }
}
