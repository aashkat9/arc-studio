//! A see-through layer over the row of device cards that pans it with the middle button,
//! wherever the drag starts, and turns the wheel sideways between the cards.

use iced::widget::canvas::{self, Action, Geometry};
use iced::{Point, Rectangle, Renderer, Theme, mouse};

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
}

pub struct PanLayer {
    /// The width of everything in the row; there is nothing to pan when it fits.
    pub content_width: f32,
    /// The left and right of each device card, before scrolling.
    pub card_spans: Vec<(f32, f32)>,
    pub scroll: f32,
}

impl PanLayer {
    fn over_card(&self, bounds: Rectangle, position: Point) -> bool {
        let x = position.x - bounds.x + self.scroll;
        let y = position.y - bounds.y;
        let in_row = y >= layout::DOCK_PADDING && y <= bounds.height - layout::DOCK_PADDING;
        in_row
            && self
                .card_spans
                .iter()
                .any(|(left, right)| x >= *left && x < *right)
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
                    if self.over_card(bounds, position) {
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
    fn layer(content_width: f32) -> PanLayer {
        PanLayer {
            content_width,
            card_spans: vec![(12.0, 612.0)],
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
        layer.card_spans = vec![(12.0, 900.0)];
        assert!(send(&layer, &mut state, wheel, in_gap).is_some());

        moved(&layer, &mut state, Point::new(620.0, 600.0));
        assert!(send(&layer, &mut state, wheel, Point::new(620.0, 600.0)).is_none());
    }
}
