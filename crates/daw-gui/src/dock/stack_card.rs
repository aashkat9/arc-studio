//! A folded container: its own card in front of one offset card for each chain, whose edge
//! says what is in it.

use daw_model::{ChainId, Container, DeviceCategory, ProjectState};
use iced::widget::{Space, button, container, mouse_area, stack};
use iced::{Background, Border, Color, Element, Length, Padding};

use crate::app::Message;
use crate::layout;
use crate::theme;

use super::DockMessage;
use super::external_card::clipped;

/// How far each card peeks out from the one in front, up and to the right.
const STEP: f32 = 16.0;
/// Cards behind the front one. With more chains, the last says how many it stands for.
const MAX_EDGES: usize = 3;

/// One peeking card.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct StackEntry {
    pub label: String,
    /// Where a click unfolds to, and where a dropped card goes.
    pub chain: ChainId,
}

/// A card for each chain, up to `MAX_EDGES`. One instrument alone is not a stack.
fn edges(found: &Container) -> usize {
    if found.category == DeviceCategory::Generator && found.chains.len() < 2 {
        return 0;
    }
    found.chains.len().min(MAX_EDGES)
}

/// The room the peeking cards take, to the right of the front card and above it.
pub(super) fn depth(found: &Container) -> f32 {
    edges(found) as f32 * STEP
}

pub(super) fn entries(state: &ProjectState, found: &Container) -> Vec<StackEntry> {
    let chains = found
        .chains
        .iter()
        .filter_map(|id| Some((*id, state.chains.get(id)?)));
    let mut entries: Vec<StackEntry> = chains
        .enumerate()
        .take(edges(found))
        .map(|(place, (id, chain))| {
            let mut names = chain
                .devices
                .iter()
                .filter_map(|id| state.devices.get(id))
                .map(|device| device.name.as_str());
            let number = place + 1;
            let label = match found.category {
                // A layer goes by its instrument.
                DeviceCategory::Generator => {
                    format!("{number} {}", names.next().unwrap_or(&chain.name))
                }
                DeviceCategory::Effect => {
                    let devices: Vec<&str> = names.collect();
                    if devices.is_empty() {
                        format!("{number} {}", chain.name)
                    } else {
                        format!("{number} {} \u{b7} {}", chain.name, devices.join(", "))
                    }
                }
            };
            StackEntry { label, chain: id }
        })
        .collect();
    let hidden = found.chains.len().saturating_sub(MAX_EDGES);
    if hidden > 0
        && let Some(last) = entries.last_mut()
    {
        last.label = format!("+{} more", hidden + 1);
    }
    entries
}

/// `front`, `width` by `height`, with a card for each entry behind it.
pub(super) fn view<'a>(
    entries: Vec<StackEntry>,
    front: Element<'a, Message>,
    width: f32,
    height: f32,
    color: Color,
) -> Element<'a, Message> {
    let count = entries.len();
    let mut layers = stack![];
    // The furthest is drawn first.
    for (place, entry) in entries.into_iter().enumerate().rev() {
        let label = clipped(theme::small(entry.label).color(theme::TEXT));
        let edge = button(container(label).width(Length::Fill))
            .width(width)
            .height(height)
            .padding([2, 8])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered | button::Status::Pressed => theme::RAISED,
                    _ => theme::PANEL,
                })),
                border: Border {
                    color,
                    width: 1.0,
                    radius: layout::CARD_RADIUS.into(),
                },
                ..button::Style::default()
            })
            .on_press(Message::Dock(DockMessage::OpenChain(entry.chain)));
        let edge = mouse_area(edge)
            .on_enter(Message::Dock(DockMessage::ChainRowEnter(entry.chain)))
            .on_exit(Message::Dock(DockMessage::ChainRowExit(entry.chain)));
        layers = layers.push(container(edge).padding(Padding {
            left: (place + 1) as f32 * STEP,
            top: (count - place - 1) as f32 * STEP,
            ..Padding::ZERO
        }));
    }
    if count == 0 {
        return front;
    }
    let front = container(front).padding(iced::padding::top(count as f32 * STEP));
    // The stack takes its size from its first layer, so that one is the whole card.
    let size = Space::new()
        .width(width + count as f32 * STEP)
        .height(height + count as f32 * STEP);
    stack![size, layers, front].into()
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceId, DeviceKind, DeviceTarget, EditCommand};
    use tempfile::TempDir;

    use super::*;
    use crate::app::App;
    use crate::app::tests::{add_chain, app_with_project, edit};

    fn folded(app: &mut App) -> DeviceId {
        app.view.dock_target = Some(DeviceTarget::Master);
        let add = EditCommand::ContainerAdd {
            target: DeviceTarget::Master,
            index: None,
            name: None,
        };
        let container = DeviceId::new(edit(app, add).unwrap());
        app.view.folded_containers.insert(container);
        container
    }

    fn width_of(app: &App, container: DeviceId) -> f32 {
        app.device_row().unwrap().card(container).unwrap().width
    }

    #[test]
    fn a_folded_container_widens_with_its_cards_up_to_three() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let container = folded(&mut app);
        let one = layout::CONTAINER_CARD_WIDTH + STEP;
        assert_eq!(width_of(&app, container), one);

        for name in ["B", "C"] {
            add_chain(&mut app, container, name, None, None);
        }
        assert_eq!(width_of(&app, container), one + 2.0 * STEP);
        for name in ["D", "E"] {
            add_chain(&mut app, container, name, None, None);
        }
        assert_eq!(width_of(&app, container), one + 2.0 * STEP);
        drop(app.view());

        let state = app.session.as_ref().unwrap().state();
        let DeviceKind::Container(found) = &state.devices[&container].kind else {
            panic!("a container");
        };
        let labels: Vec<String> = entries(state, found).into_iter().map(|e| e.label).collect();
        assert_eq!(labels.len(), MAX_EDGES);
        assert_eq!(labels[1], "2 B");
        assert_eq!(labels[2], "+3 more");
    }

    #[test]
    fn a_rack_of_one_instrument_is_not_a_stack() {
        let mut rack = Container {
            category: DeviceCategory::Generator,
            chains: vec![ChainId::new(1)],
        };
        assert_eq!(depth(&rack), 0.0);

        rack.chains.push(ChainId::new(2));
        assert_eq!(depth(&rack), 2.0 * STEP);
    }

    #[test]
    fn a_click_on_an_edge_unfolds_to_its_chain() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let container = folded(&mut app);
        let second = add_chain(&mut app, container, "B", None, None);
        app.view.folded_containers.insert(container);

        let _ = app.update(Message::Dock(DockMessage::OpenChain(second)));

        assert!(!app.view.folded_containers.contains(&container));
        assert_eq!(app.open_chain(container), Some(second));
    }
}
