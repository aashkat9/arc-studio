//! A see-through layer over the row of device cards that pans it with the middle button,
//! wherever the drag starts, and turns the wheel sideways between the cards. It knows where
//! each card is, so it also takes the presses that are about a whole card: right-click for
//! its menu, and Shift+click on its header to select a range.

use daw_model::DeviceId;
use iced::widget::canvas::{self, Action, Geometry};
use iced::{Point, Rectangle, Renderer, Theme, keyboard, mouse};

use crate::app::Message;
use crate::layout;

use super::DockMessage;

/// What iced's own scrollable moves per line of the wheel.
const LINE_PX: f32 = 60.0;
/// The pointer may shake this much and the wheel stays on the row.
const WHEEL_SLOP_PX: f32 = 2.0;

#[derive(Default)]
pub struct PanState {
    /// `None` at rest. While panning, the pointer's x at its last move, if it has moved.
    pan: Option<Option<f32>>,
    /// Where the pointer was when the wheel took hold of the row. Until it moves from there,
    /// the wheel stays on the row, whatever card scrolls under it.
    wheel_at: Option<Point>,
    shift: bool,
}

/// Where one card, or the header of a frame, is in the row, before scrolling.
#[derive(Debug, Clone, Copy)]
pub struct CardSpan {
    pub device: DeviceId,
    pub left: f32,
    pub right: f32,
    /// Where it starts and ends, from the top of the dock's row.
    pub top: f32,
    pub bottom: f32,
    /// Whether the card's controls use the right button themselves.
    pub body_takes_right_click: bool,
}

pub struct PanLayer {
    /// The width of everything in the row; there is nothing to pan when it fits.
    pub content_width: f32,
    pub card_spans: Vec<CardSpan>,
    pub scroll: f32,
}

impl PanLayer {
    /// The card under `position`, and whether that is on its header.
    fn card_at(&self, bounds: Rectangle, position: Point) -> Option<(CardSpan, bool)> {
        let x = position.x - bounds.x + self.scroll;
        let y = position.y - bounds.y;
        let card = self
            .card_spans
            .iter()
            .find(|card| x >= card.left && x < card.right && y >= card.top && y <= card.bottom)?;
        Some((*card, y < card.top + layout::CARD_HEADER_HEIGHT))
    }

    fn press_card(
        &self,
        state: &PanState,
        button: mouse::Button,
        bounds: Rectangle,
        position: Point,
    ) -> Option<Action<Message>> {
        let (card, on_header) = self.card_at(bounds, position)?;
        let device = card.device;
        let message = match button {
            mouse::Button::Left if state.shift && on_header => DockMessage::ExtendRange(device),
            mouse::Button::Right if on_header || !card.body_takes_right_click => {
                DockMessage::CardMenu {
                    device,
                    at: Some(position),
                }
            }
            _ => return None,
        };
        Some(Action::publish(Message::Dock(message)).and_capture())
    }
}

impl canvas::Program<Message> for PanLayer {
    type State = PanState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if let canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
            state.shift = modifiers.shift();
        }
        let canvas::Event::Mouse(event) = event else {
            return None;
        };
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Middle) => {
                if self.content_width <= bounds.width || !cursor.is_over(bounds) {
                    return None;
                }
                // The pointer's position here may already be that of a later move, so the
                // first move is the anchor.
                state.pan = Some(None);
                Some(Action::capture())
            }
            mouse::Event::ButtonPressed(button) => {
                self.press_card(state, *button, bounds, cursor.position_over(bounds)?)
            }
            // A pan carries on outside the row.
            mouse::Event::CursorMoved { position } => {
                if let Some(at) = state.wheel_at
                    && at.distance(*position) > WHEEL_SLOP_PX
                {
                    state.wheel_at = None;
                }
                let previous = state.pan.as_mut()?.replace(position.x);
                let Some(previous) = previous else {
                    return Some(Action::capture());
                };
                let by = previous - position.x;
                Some(Action::publish(Message::Dock(DockMessage::PanBy(by))).and_capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Middle) => {
                state.pan.take()?;
                Some(Action::publish(Message::Dock(DockMessage::PanEnded)).and_capture())
            }
            mouse::Event::WheelScrolled { delta } => {
                let position = cursor.position_over(bounds)?;
                if self.content_width <= bounds.width {
                    return None;
                }
                if state.wheel_at.is_none() {
                    if self.card_at(bounds, position).is_some() {
                        return None;
                    }
                    state.wheel_at = Some(position);
                }
                // Down and right both go towards the end of the row.
                let by = match delta {
                    mouse::ScrollDelta::Lines { x, y } => -(x + y) * LINE_PX,
                    mouse::ScrollDelta::Pixels { x, y } => -(x + y),
                };
                Some(Action::publish(Message::Dock(DockMessage::ScrollRow(by))).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        _renderer: &Renderer,
        _theme: &Theme,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        Vec::new()
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.pan.is_some() {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use iced::widget::canvas::Program;

    use super::*;

    const BOUNDS: Rectangle = Rectangle {
        x: 0.0,
        y: 500.0,
        width: 800.0,
        height: 300.0,
    };
    fn card(right: f32) -> CardSpan {
        CardSpan {
            device: DeviceId::new(1),
            left: 12.0,
            right,
            top: layout::DOCK_PADDING,
            bottom: 278.0,
            body_takes_right_click: false,
        }
    }

    fn layer(content_width: f32) -> PanLayer {
        PanLayer {
            content_width,
            card_spans: vec![card(612.0)],
            scroll: 0.0,
        }
    }

    const INSIDE: Point = Point::new(400.0, 600.0);

    fn moved(layer: &PanLayer, state: &mut PanState, to: Point) -> Option<Option<Message>> {
        let event = mouse::Event::CursorMoved { position: to };
        send(layer, state, event, to)
    }

    fn send(
        layer: &PanLayer,
        last_x: &mut PanState,
        event: mouse::Event,
        at: Point,
    ) -> Option<Option<Message>> {
        let cursor = mouse::Cursor::Available(at);
        let event = canvas::Event::Mouse(event);
        layer
            .update(last_x, &event, BOUNDS, cursor)
            .map(|action| action.into_inner().0)
    }

    #[test]
    fn a_middle_press_over_a_row_that_fits_does_nothing() {
        let layer = layer(800.0);
        let press = mouse::Event::ButtonPressed(mouse::Button::Middle);
        assert!(send(&layer, &mut PanState::default(), press, INSIDE).is_none());
    }

    #[test]
    fn a_pan_carries_on_outside_the_row_and_ends_on_release() {
        let layer = layer(1_600.0);
        let mut state = PanState::default();
        let press = mouse::Event::ButtonPressed(mouse::Button::Middle);
        // iced gives a press the latest pointer position of its batch, which may be far
        // from where the button went down.
        send(&layer, &mut state, press, Point::new(100.0, 600.0)).expect("captured");

        let published = moved(&layer, &mut state, INSIDE).expect("captured");
        assert!(published.is_none(), "the first move only sets the anchor");
        let outside = Point::new(300.0, 20.0);
        assert!(matches!(
            moved(&layer, &mut state, outside),
            Some(Some(Message::Dock(DockMessage::PanBy(by)))) if by == 100.0
        ));

        let release = mouse::Event::ButtonReleased(mouse::Button::Middle);
        assert!(matches!(
            send(&layer, &mut state, release, outside),
            Some(Some(Message::Dock(DockMessage::PanEnded)))
        ));
        assert_eq!(state.pan, None);
    }

    #[test]
    fn left_presses_pass_through() {
        let layer = layer(1_600.0);
        let press = mouse::Event::ButtonPressed(mouse::Button::Left);
        assert!(send(&layer, &mut PanState::default(), press, INSIDE).is_none());
    }

    #[test]
    fn a_card_reports_right_clicks_and_shift_clicks_on_its_header() {
        let mut layer = layer(800.0);
        let mut state = PanState::default();
        let header = Point::new(100.0, 515.0);
        let right = mouse::Event::ButtonPressed(mouse::Button::Right);
        let left = mouse::Event::ButtonPressed(mouse::Button::Left);
        let menu = |sent: Option<Option<Message>>| {
            matches!(
                sent,
                Some(Some(Message::Dock(DockMessage::CardMenu { .. })))
            )
        };

        assert!(menu(send(&layer, &mut state, right, INSIDE)));
        layer.card_spans[0].body_takes_right_click = true;
        assert!(send(&layer, &mut state, right, INSIDE).is_none());
        assert!(menu(send(&layer, &mut state, right, header)));

        assert!(send(&layer, &mut state, left, header).is_none());
        state.shift = true;
        assert!(send(&layer, &mut state, left, INSIDE).is_none());
        assert!(matches!(
            send(&layer, &mut state, left, header),
            Some(Some(Message::Dock(DockMessage::ExtendRange(_))))
        ));
    }

    #[test]
    fn the_wheel_stays_on_the_row_until_the_pointer_moves() {
        let mut layer = layer(1_600.0);
        let mut state = PanState::default();
        let wheel = mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        };
        let over_card = Point::new(600.0, 600.0);
        let in_gap = Point::new(624.0, 600.0);

        assert!(send(&layer, &mut state, wheel, over_card).is_none());
        assert!(matches!(
            send(&layer, &mut state, wheel, in_gap),
            Some(Some(Message::Dock(DockMessage::ScrollRow(by)))) if by == LINE_PX
        ));
        // The row has scrolled a card under the still pointer.
        layer.scroll = 100.0;
        layer.card_spans = vec![card(900.0)];
        assert!(send(&layer, &mut state, wheel, in_gap).is_some());

        moved(&layer, &mut state, Point::new(620.0, 600.0));
        assert!(send(&layer, &mut state, wheel, Point::new(620.0, 600.0)).is_none());
    }
}
