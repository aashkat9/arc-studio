//! The dashed card at the end of a chain with the buttons that add an effect.

use daw_model::{DeviceTarget, GainParams, ParametricEqParams, StockDevice};
use iced::widget::canvas::{self, Canvas, Geometry, LineDash, Path, Stroke};
use iced::widget::{button, column, container, row, stack};
use iced::{Alignment, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::Message;
use crate::layout;
use crate::theme::{self, Icon};

use super::DockMessage;

const DASH: f32 = 6.0;
const DASH_GAP: f32 = 4.0;
const CONTENT_GAP: f32 = 6.0;
const LABEL_HEIGHT: f32 = 14.0;

/// A rounded dark box with a dashed outline, which a container cannot draw.
struct DashedBox;

impl canvas::Program<Message> for DashedBox {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        // The outline is 1 px wide and centred on the path, so the path is inset by half of it.
        let outline = Path::rounded_rectangle(
            Point::new(0.5, 0.5),
            Size::new(bounds.width - 1.0, bounds.height - 1.0),
            (layout::CARD_RADIUS - 0.5).into(),
        );
        frame.fill(&outline, theme::WINDOW);
        frame.stroke(
            &outline,
            Stroke {
                line_dash: LineDash {
                    segments: &[DASH, DASH_GAP],
                    offset: 0,
                },
                ..Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::EFFECT_LINE)
            },
        );
        vec![frame.into_geometry()]
    }
}

/// `target` is the chain the new effect goes to; without one the buttons are disabled.
pub fn view<'a>(target: Option<DeviceTarget>, height: f32) -> Element<'a, Message> {
    let add = |label, device| add_button(label, target, device);
    let browse = target.map(|target| Message::Dock(DockMessage::OpenPluginBrowser(target)));
    let content = column![
        theme::label("Add effect")
            .color(theme::EFFECT)
            .height(LABEL_HEIGHT),
        add("Gain", StockDevice::Gain(GainParams::default())),
        add(
            "EQ",
            StockDevice::ParametricEq(ParametricEqParams::default())
        ),
        card_button("Plugins\u{2026}", browse),
        card_button(
            "Container",
            target.map(|target| Message::Dock(DockMessage::AddContainer(target))),
        ),
    ]
    .spacing(CONTENT_GAP)
    .align_x(Alignment::Center);
    stack![
        Canvas::new(DashedBox)
            .width(layout::ADD_CARD_WIDTH)
            .height(height),
        container(content)
            .padding(layout::CARD_PADDING)
            .center(Length::Fill),
    ]
    .width(layout::ADD_CARD_WIDTH)
    .height(height)
    .into()
}

fn add_button<'a>(
    label: &'static str,
    target: Option<DeviceTarget>,
    device: StockDevice,
) -> Element<'a, Message> {
    let message = target.map(|target| Message::Dock(DockMessage::AddDevice { target, device }));
    card_button(label, message)
}

fn card_button<'a>(label: &'static str, on_press: Option<Message>) -> Element<'a, Message> {
    let content = row![
        theme::icon(Icon::Plus).size(theme::SMALL_GLYPH_SIZE),
        theme::body(label)
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    button(container(content).center(Length::Fill))
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding(0)
        .style(theme::filled_button(theme::EFFECT_BUTTON))
        .on_press_maybe(on_press)
        .into()
}
