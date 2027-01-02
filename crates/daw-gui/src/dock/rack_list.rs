//! A collapsed instrument rack: its instruments by name, each with its effects as chips.

use std::borrow::Cow;

use daw_model::{Container, DeviceCategory, DeviceId, DeviceInstance, ProjectState};
use iced::widget::{Space, button, column, container, mouse_area, row, stack};
use iced::{Alignment, Background, Border, Color, Element, Length, Radians, gradient};

use crate::app::{App, Message};
use crate::layout;
use crate::theme;

use super::DockMessage;
use super::container_card::{ChainRow, chain_name, chain_rows, trouble_mark};
use super::external_card::clipped;

const NUMBER_TILE: f32 = 20.0;
const CHIP_SPACING: f32 = 4.0;
/// Chips that fit in a row. With more effects, the last of them counts the rest.
const MAX_CHIPS: usize = 3;
/// Characters of a name that a chip takes.
const CHIP_CHARS: usize = 11;
const FADE_WIDTH: f32 = 18.0;

pub(super) fn rows<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let rows = chain_rows(app, state, id, found);
    column(rows.into_iter().map(|found| listed(app, state, found)))
        .spacing(4)
        .into()
}

/// One instrument. A click expands the rack on it.
fn listed<'a>(app: &'a App, state: &'a ProjectState, found: ChainRow) -> Element<'a, Message> {
    let id = found.chain;
    let Some(chain) = state.chains.get(&id) else {
        return Space::new().into();
    };
    let tile = container(theme::small(found.number.to_string()).color(found.color))
        .center(NUMBER_TILE)
        .style(theme::rounded(theme::RAISED, 4.0));
    let title = row![chain_name(app, id, chain)]
        .extend(found.trouble.map(trouble_mark))
        .spacing(4)
        .height(layout::RACK_CONTROL_SIZE)
        .align_y(Alignment::Center);

    let effects = effects_of(state, &chain.devices);
    let (named, hidden) = chips_for(effects.len());
    let chips: Element<'a, Message> = if effects.is_empty() {
        container(theme::small("No effects").color(theme::TEXT_FAINT))
            .center_y(layout::CHIP_HEIGHT)
            .into()
    } else {
        let mut chips =
            row(effects.iter().take(named).map(|device| chip(id, device))).spacing(CHIP_SPACING);
        if hidden > 0 {
            chips = chips.push(count_chip(id, hidden));
        }
        chips.into()
    };

    let lines = column![title, chips].spacing(4).width(Length::Fill);
    // Lit while a dragged card would drop on it.
    let dropping = app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(id);
    let fill = if dropping {
        theme::RAISED
    } else {
        theme::LISTED_ROW
    };
    let entry = container(row![tile, lines].spacing(8))
        .padding(layout::RACK_PADDING)
        .height(layout::LISTED_ROW_HEIGHT)
        .style(theme::rounded(fill, 6.0));
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

fn effects_of<'a>(state: &'a ProjectState, devices: &[DeviceId]) -> Vec<&'a DeviceInstance> {
    devices
        .iter()
        .filter_map(|id| state.devices.get(id))
        .filter(|device| device.category() == DeviceCategory::Effect)
        .collect()
}

/// How many of `effects` are named on chips, and how many the last chip counts.
fn chips_for(effects: usize) -> (usize, usize) {
    if effects <= MAX_CHIPS {
        return (effects, 0);
    }
    let named = MAX_CHIPS - 1;
    (named, effects - named)
}

/// `name` as a chip shows it, and whether it was cut to fit.
fn chip_label(name: &str) -> (Cow<'_, str>, bool) {
    if name.chars().count() <= CHIP_CHARS {
        return (Cow::Borrowed(name), false);
    }
    // One place goes to the ellipsis.
    let stem: String = name.chars().take(CHIP_CHARS - 1).collect();
    (Cow::Owned(stem.trim_end().to_owned()), true)
}

/// One effect. A click expands the rack on its instrument and selects it.
fn chip<'a>(chain: daw_model::ChainId, device: &DeviceInstance) -> Element<'a, Message> {
    let (label, cut) = chip_label(&device.name);
    let words = clipped(theme::small(label.into_owned()).color(theme::TEXT));
    let words: Element<'a, Message> = if cut {
        // The end of the name fades into the chip ahead of its ellipsis.
        let fade = gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
            .add_stop(0.0, theme::EFFECT_BUTTON.scale_alpha(0.0))
            .add_stop(1.0, theme::EFFECT_BUTTON);
        let fade = container(Space::new())
            .width(FADE_WIDTH)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Gradient(fade.into())),
                ..container::Style::default()
            });
        let faded = stack![words, container(fade).align_right(Length::Fill)];
        row![faded, theme::small("\u{2026}").color(theme::TEXT)].into()
    } else {
        words
    };
    chip_button(
        words,
        theme::EFFECT_BUTTON,
        Color::TRANSPARENT,
        DockMessage::OpenChip(chain, device.id),
    )
}

/// The outlined chip that stands for the effects without one.
fn count_chip<'a>(chain: daw_model::ChainId, hidden: usize) -> Element<'a, Message> {
    let words = container(theme::small(format!("+{hidden}")).color(theme::TEXT_MUTED))
        .center_x(Length::Fill);
    chip_button(
        words.into(),
        Color::TRANSPARENT,
        theme::LINE,
        DockMessage::OpenChain(chain),
    )
}

fn chip_button<'a>(
    content: Element<'a, Message>,
    fill: Color,
    outline: Color,
    message: DockMessage,
) -> Element<'a, Message> {
    button(container(content).center_y(Length::Fill))
        .width(layout::CHIP_WIDTH)
        .height(layout::CHIP_HEIGHT)
        .padding([0, 6])
        .style(move |_, _| button::Style {
            background: Some(fill.into()),
            border: Border {
                color: outline,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..button::Style::default()
        })
        .on_press(Message::Dock(message))
        .into()
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceKind, DeviceTarget, EditCommand, GainParams, StockDevice};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{app_with_project, edit, wrap};
    use crate::dock::selected_devices;

    #[test]
    fn more_than_three_effects_leave_the_last_chip_to_count() {
        assert_eq!(chips_for(0), (0, 0));
        assert_eq!(chips_for(3), (3, 0));
        assert_eq!(chips_for(5), (2, 3));
    }

    #[test]
    fn a_long_name_is_cut_by_characters() {
        assert_eq!(chip_label("Gain"), (Cow::Borrowed("Gain"), false));
        assert_eq!(chip_label("Parametric EQ"), ("Parametric".into(), true));
        // Cutting by bytes would split one of these.
        assert_eq!(
            chip_label("\u{e9}".repeat(20).as_str()).0.chars().count(),
            10
        );
    }

    #[test]
    fn a_collapsed_rack_lists_its_instruments_and_expands_on_a_click() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, chain) = wrap(&mut app);
        let insert = EditCommand::DeviceInsert {
            target: DeviceTarget::Chain(chain),
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
        };
        let effect = DeviceId::new(edit(&mut app, insert).unwrap());
        let send = |app: &mut App, message| {
            let _ = app.update(Message::Dock(message));
        };
        send(&mut app, DockMessage::ToggleFold(rack));
        let row = app.device_row().unwrap();
        // No stack of cards behind it.
        assert_eq!(row.card(rack).unwrap().width, layout::CONTAINER_CARD_WIDTH);
        assert!(!row.ends_at_rack);
        drop(app.view());

        send(&mut app, DockMessage::OpenChip(chain, effect));
        assert!(!app.view.folded_containers.contains(&rack));
        assert_eq!(selected_devices(&app), [effect]);

        send(&mut app, DockMessage::ToggleFold(rack));
        send(&mut app, DockMessage::OpenChain(chain));
        assert!(!app.view.folded_containers.contains(&rack));
    }
}
