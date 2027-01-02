//! A collapsed effect container: its chains by name, each with its effects in signal order.

use std::collections::BTreeMap;

use daw_model::{Container, DeviceId, DeviceInstance, ExternalDeviceStatus, ProjectState};
use iced::widget::canvas::{self, Canvas, Geometry, Path};
use iced::widget::{Space, column, container, mouse_area, row};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::{App, Message};
use crate::theme;

use super::DockMessage;
use super::container_card::{ChainRow, chain_name, chain_rows, trouble_mark, trouble_of};
use super::external_card::clipped;

const NUMBER_TILE: f32 = 18.0;
const EFFECT_ROW_HEIGHT: f32 = 22.0;
/// The column of the signal line, under the middle of the number tile.
const LINE_WIDTH: f32 = NUMBER_TILE;
const DOT: f32 = 7.0;

pub(super) fn rows<'a>(
    app: &'a App,
    state: &'a ProjectState,
    id: DeviceId,
    found: &'a Container,
) -> Element<'a, Message> {
    let plugins = app.telemetry.as_ref().map(|telemetry| &telemetry.plugins);
    let rows = chain_rows(app, state, id, found);
    column(
        rows.into_iter()
            .map(|found| listed(app, state, plugins, found)),
    )
    .spacing(6)
    .into()
}

/// One chain and its effects. A click expands the container on it.
fn listed<'a>(
    app: &'a App,
    state: &'a ProjectState,
    plugins: Option<&BTreeMap<DeviceId, ExternalDeviceStatus>>,
    found: ChainRow,
) -> Element<'a, Message> {
    let id = found.chain;
    let Some(chain) = state.chains.get(&id) else {
        return Space::new().into();
    };
    let tile = container(theme::small(found.number.to_string()).color(found.color))
        .center(NUMBER_TILE)
        .style(theme::rounded(theme::RAISED, 4.0));
    let tag = |letter: &'static str, color: Color| theme::small(letter).color(color);
    let name: Element<'a, Message> = if chain.mute {
        clipped(theme::label(chain.name.as_str()).color(theme::TEXT_FAINT))
    } else {
        chain_name(app, id, chain)
    };
    let title = row![tile, name]
        .extend(chain.mute.then(|| tag("M", theme::MUTE).into()))
        .extend(chain.solo.then(|| tag("S", theme::CYCLE).into()))
        .spacing(6)
        .height(NUMBER_TILE)
        .align_y(Alignment::Center);

    let devices: Vec<&DeviceInstance> = chain
        .devices
        .iter()
        .filter_map(|id| state.devices.get(id))
        .collect();
    let effects: Element<'a, Message> = if devices.is_empty() {
        container(theme::small("No effects").color(theme::TEXT_FAINT))
            .padding(iced::padding::left(LINE_WIDTH + 6.0))
            .center_y(EFFECT_ROW_HEIGHT)
            .into()
    } else {
        let count = devices.len();
        column(devices.into_iter().enumerate().map(|(place, device)| {
            let trouble = trouble_of(state, plugins, device).filter(|_| !device.bypassed);
            effect(device, place + 1 == count, trouble)
        }))
        .into()
    };

    // Lit while a dragged effect would drop on it.
    let dropping = app.view.device_drag.is_some() && app.view.hovered_chain_row == Some(id);
    let fill = if dropping {
        theme::RAISED
    } else {
        theme::LISTED_ROW
    };
    let entry = container(column![title, effects].spacing(2))
        .padding(6)
        .width(Length::Fill)
        .style(theme::rounded(fill, 6.0));
    mouse_area(entry)
        .on_press(Message::Dock(DockMessage::OpenChain(id)))
        .on_enter(Message::Dock(DockMessage::ChainRowEnter(id)))
        .on_exit(Message::Dock(DockMessage::ChainRowExit(id)))
        .into()
}

/// One effect. A click expands the container on it, and a drag moves it to another chain.
fn effect<'a>(
    device: &DeviceInstance,
    last: bool,
    trouble: Option<String>,
) -> Element<'a, Message> {
    let line = Canvas::new(SignalLine { last })
        .width(LINE_WIDTH)
        .height(EFFECT_ROW_HEIGHT);
    let (dot_fill, dot_line) = if device.bypassed {
        (Color::TRANSPARENT, theme::TEXT_MUTED)
    } else {
        (theme::EFFECT, theme::EFFECT)
    };
    let dot = container(Space::new())
        .width(DOT)
        .height(DOT)
        .style(move |_| container::Style {
            background: Some(dot_fill.into()),
            border: iced::Border {
                color: dot_line,
                width: 1.0,
                radius: (DOT / 2.0).into(),
            },
            ..container::Style::default()
        });
    let off = device
        .bypassed
        .then(|| theme::small("Off").color(theme::TEXT_FAINT).into());
    let content = row![
        line,
        dot,
        clipped(theme::small(device.name.clone()).color(theme::TEXT))
    ]
    .extend(off)
    .extend(trouble.map(trouble_mark))
    .spacing(6)
    .height(EFFECT_ROW_HEIGHT)
    .align_y(Alignment::Center);
    mouse_area(content)
        .on_press(Message::Dock(DockMessage::ReorderStart(device.id)))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

/// The line the signal runs down, with a tick to one effect. It stops at the last.
struct SignalLine {
    last: bool,
}

impl canvas::Program<Message> for SignalLine {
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
        let x = (bounds.width / 2.0).floor();
        let middle = (bounds.height / 2.0).floor();
        let bottom = if self.last { middle } else { bounds.height };
        let line = |frame: &mut canvas::Frame, at: Point, size: Size| {
            frame.fill(&Path::rectangle(at, size), theme::LINE);
        };
        line(&mut frame, Point::new(x, 0.0), Size::new(1.0, bottom));
        line(
            &mut frame,
            Point::new(x, middle),
            Size::new(bounds.width - x, 1.0),
        );
        vec![frame.into_geometry()]
    }
}
