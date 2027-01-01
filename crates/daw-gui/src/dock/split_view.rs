//! An effect container as a signal split: In, a box for each chain with its devices, and Out,
//! joined by wires.

use daw_model::{
    ChainId, Container, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget,
    EditCommand, ProjectState,
};
use iced::alignment::Vertical;
use iced::widget::canvas::{self, Canvas, Geometry, Path, Stroke, Text};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, tooltip};
use iced::{
    Alignment, Border, Element, Length, Point, Rectangle, Renderer, Theme, alignment, mouse,
};

use crate::app::{App, Message};
use crate::layout;
use crate::theme::{self, Icon};
use crate::tracks::mute_solo_button;

use super::DockMessage;
use super::container_card::{ChainRow, chain_rows};
use super::external_card::clipped;

const WIRE_WIDTH: f32 = 60.0;
const BOX_HEIGHT: f32 = 66.0;
const BOX_GAP: f32 = 8.0;
const CHIP_WIDTH: f32 = 104.0;
const CHIP_GAP: f32 = 6.0;
/// Around the chips: the box's padding and the + after them.
const BOX_ROOM: f32 = 48.0;
const MIN_BOX_WIDTH: f32 = 280.0;
/// Past this the chips scroll.
const MAX_BOX_WIDTH: f32 = 560.0;
const NODE_RADIUS: f32 = 13.0;

impl App {
    /// Whether `device` is shown as a signal split. A folded one is a stack either way.
    pub(crate) fn is_split(&self, device: &DeviceInstance) -> bool {
        matches!(device.kind, DeviceKind::Container(_))
            && device.category() == DeviceCategory::Effect
            && self.view.split_containers.contains(&device.id)
            && !self.view.folded_containers.contains(&device.id)
    }

    /// A chip in the split view: shows its chain in the rack view with the device selected.
    pub(crate) fn open_chip(&mut self, chain: ChainId, device: DeviceId) {
        let container = self
            .session
            .as_ref()
            .and_then(|session| session.state().container_of(chain));
        if let Some(container) = container {
            self.view.split_containers.remove(&container);
        }
        self.show_chain(chain);
        self.view.selected_device = Some(device);
    }
}

/// The width of the card that shows a container as a split.
pub(super) fn split_card_width(state: &ProjectState, found: &Container) -> f32 {
    let chips = found
        .chains
        .iter()
        .filter_map(|id| state.chains.get(id))
        .map(|chain| chain.devices.len())
        .max()
        .unwrap_or(0);
    let boxes = chips as f32 * (CHIP_WIDTH + CHIP_GAP) + BOX_ROOM;
    let boxes = boxes.clamp(MIN_BOX_WIDTH, MAX_BOX_WIDTH);
    boxes + 2.0 * (WIRE_WIDTH + layout::CARD_PADDING)
}

pub(super) fn body<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let rows = chain_rows(app, state, id, found);
    let count = rows.len();
    let boxes = column(rows.into_iter().map(|row| chain_box(app, state, row)))
        .spacing(BOX_GAP)
        .width(Length::Fill);
    let height = (count as f32 * (BOX_HEIGHT + BOX_GAP) - BOX_GAP).max(2.0 * NODE_RADIUS);
    let wires = |out| {
        Canvas::new(Wires { count, out })
            .width(WIRE_WIDTH)
            .height(height)
    };
    let add = button(theme::label("+ Chain").color(theme::EFFECT))
        .padding([3, 8])
        .style(theme::flat_button(false))
        .on_press(Message::Dock(DockMessage::AddChain(id)));
    column![
        row![wires(false), boxes, wires(true)],
        container(add).padding(iced::padding::left(WIRE_WIDTH)),
    ]
    .spacing(4)
    .into()
}

fn chain_box<'a>(app: &'a App, state: &'a ProjectState, found: ChainRow) -> Element<'a, Message> {
    let id = found.chain;
    let Some(chain) = state.chains.get(&id) else {
        return Space::new().into();
    };
    let mixer = |mute, solo| {
        Message::Edit(EditCommand::ChainSetMixer {
            chain: id,
            gain_db: None,
            pan: None,
            mute,
            solo,
        })
    };
    let trouble = found.trouble.map(|reason| {
        tooltip(
            theme::icon(Icon::TriangleAlert).color(theme::MUTE),
            container(theme::small(reason))
                .padding(6)
                .style(theme::card(theme::RAISED, 6.0)),
            tooltip::Position::Top,
        )
    });
    let title = row![theme::label(chain.name.as_str()).color(theme::TEXT)]
        .extend(trouble.map(Element::from))
        .push(mute_solo_button(
            "M",
            chain.mute,
            theme::MUTE,
            theme::RAISED,
            mixer(Some(!chain.mute), None),
        ))
        .push(mute_solo_button(
            "S",
            chain.solo,
            theme::CYCLE,
            theme::RAISED,
            mixer(None, Some(!chain.solo)),
        ))
        .push(theme::small(format!("{:.0} dB", chain.gain_db)))
        .spacing(layout::TOGGLE_GAP)
        .align_y(Alignment::Center);
    let chips = chain.devices.iter().filter_map(|device| {
        let device = state.devices.get(device)?;
        let selected = app.view.selected_device == Some(device.id);
        let fill = if selected {
            theme::EFFECT_HEADER
        } else {
            theme::CANVAS
        };
        let chip = button(clipped(
            theme::label(device.name.as_str()).color(theme::TEXT),
        ))
        .width(CHIP_WIDTH)
        .padding([3, 8])
        .style(theme::outlined_button(fill))
        .on_press(Message::Dock(DockMessage::OpenChip(id, device.id)));
        Some(Element::from(chip))
    });
    let add = button(theme::body("+").color(theme::EFFECT))
        .padding([0, 6])
        .style(theme::flat_button(false))
        .on_press(Message::Dock(DockMessage::SlotMenu(
            DeviceTarget::Chain(id).into(),
        )));
    let chips = row(chips)
        .push(add)
        .spacing(CHIP_GAP)
        .align_y(alignment::Vertical::Center);
    let thin = Scrollbar::new().width(3).scroller_width(3).margin(0);
    let chips = scrollable(chips)
        .direction(Direction::Horizontal(thin))
        .width(Length::Fill);

    // Lit while a dragged card would drop on it, and outlined while it is the open one.
    let dropping = app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(id);
    let fill = if dropping {
        theme::RAISED
    } else {
        theme::CANVAS
    };
    let line = if found.open {
        theme::EFFECT_LINE
    } else {
        theme::LINE
    };
    let entry = container(column![title, chips].spacing(6))
        .padding([6, 8])
        .width(Length::Fill)
        .height(BOX_HEIGHT)
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: Border {
                color: line,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..container::Style::default()
        });
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

/// The wires from In to each box, or from each box to Out.
struct Wires {
    count: usize,
    out: bool,
}

impl<Message> canvas::Program<Message> for Wires {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let middle = bounds.height / 2.0;
        let node_x = if self.out {
            bounds.width - NODE_RADIUS - 1.0
        } else {
            NODE_RADIUS + 1.0
        };
        let (start, end) = if self.out {
            (node_x - NODE_RADIUS, 0.0)
        } else {
            (node_x + NODE_RADIUS, bounds.width)
        };
        let stroke = Stroke::default()
            .with_width(1.0)
            .with_color(theme::EFFECT_LINE);
        let bend = (start + end) / 2.0;
        for place in 0..self.count {
            let y = place as f32 * (BOX_HEIGHT + BOX_GAP) + BOX_HEIGHT / 2.0;
            let wire = Path::new(|path| {
                path.move_to(Point::new(start, middle));
                path.bezier_curve_to(
                    Point::new(bend, middle),
                    Point::new(bend, y),
                    Point::new(end, y),
                );
            });
            frame.stroke(&wire, stroke);
        }
        let node = Point::new(node_x, middle);
        frame.stroke(&Path::circle(node, NODE_RADIUS), stroke);
        frame.fill_text(Text {
            content: if self.out { "Out" } else { "In" }.to_owned(),
            position: node,
            color: theme::TEXT,
            size: theme::SMALL_SIZE.into(),
            font: theme::BODY_FONT,
            align_x: alignment::Horizontal::Center.into(),
            align_y: Vertical::Center,
            ..Text::default()
        });
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{app_with_project, edit};
    use crate::context_menu::MenuSubject;
    use crate::menus::{self, Entry};

    /// A container on the master with a gain in its one chain.
    fn split(app: &mut App) -> (DeviceId, ChainId, DeviceId) {
        app.view.dock_target = Some(DeviceTarget::Master);
        let add = EditCommand::ContainerAdd {
            target: DeviceTarget::Master,
            index: None,
            name: None,
        };
        let container = DeviceId::new(edit(app, add).unwrap());
        let chain = app.open_chain(container).unwrap();
        let gain = EditCommand::DeviceInsert {
            target: DeviceTarget::Chain(chain),
            index: None,
            name: None,
            device: DeviceKind::Stock(daw_model::StockDevice::Gain(Default::default())),
        };
        let gain = DeviceId::new(edit(app, gain).unwrap());
        send(app, DockMessage::SetSplitView(container, true));
        (container, chain, gain)
    }

    fn send(app: &mut App, message: DockMessage) {
        let _ = app.update(Message::Dock(message));
    }

    fn checked(app: &App, container: DeviceId) -> Vec<(String, bool)> {
        menus::context_entries(app, MenuSubject::Device(container))
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => Some((item.label, item.checked)),
                _ => None,
            })
            .filter(|(label, _)| label == "Nested rack" || label == "Signal split")
            .collect()
    }

    #[test]
    fn the_card_menu_marks_the_view_it_is_in() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, ..) = split(&mut app);
        let marked = |rack, split| {
            [
                ("Nested rack".to_owned(), rack),
                ("Signal split".to_owned(), split),
            ]
        };

        assert_eq!(checked(&app, container), marked(false, true));
        send(&mut app, DockMessage::SetSplitView(container, false));
        assert_eq!(checked(&app, container), marked(true, false));
    }

    #[test]
    fn a_split_container_has_no_frame() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, ..) = split(&mut app);
        drop(app.view());

        let row = app.device_row().unwrap();

        assert!(row.frames.is_empty());
        assert_eq!(row.cards().count(), 1);
        assert!(row.card(container).unwrap().width >= MIN_BOX_WIDTH + 2.0 * WIRE_WIDTH);
    }

    #[test]
    fn a_chip_opens_its_chain_in_the_rack_with_the_device_selected() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain, gain) = split(&mut app);

        send(&mut app, DockMessage::OpenChip(chain, gain));

        assert!(!app.view.split_containers.contains(&container));
        assert_eq!(app.open_chain(container), Some(chain));
        assert_eq!(app.view.selected_device, Some(gain));
        assert_eq!(app.device_row().unwrap().frames.len(), 1);
    }

    #[test]
    fn a_card_dropped_on_a_chain_box_moves_into_that_chain() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain, _) = split(&mut app);
        let add = EditCommand::DeviceInsert {
            target: DeviceTarget::Master,
            index: None,
            name: None,
            device: DeviceKind::Stock(daw_model::StockDevice::Gain(Default::default())),
        };
        let outside = DeviceId::new(edit(&mut app, add).unwrap());
        let left = app.device_row().unwrap().card(container).unwrap().left;

        send(&mut app, DockMessage::ReorderStart(outside));
        send(&mut app, DockMessage::ReorderMove(left + 100.0));
        send(&mut app, DockMessage::ReorderMove(left + 120.0));
        send(&mut app, DockMessage::ChainRowEnter(chain));
        send(&mut app, DockMessage::ReorderEnd);

        let state = app.session.as_ref().unwrap().state();
        assert_eq!(state.chains[&chain].devices.last(), Some(&outside));
    }
}
