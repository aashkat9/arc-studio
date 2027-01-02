//! A rotary control for values from -1 to 1. Dragging up or down turns it, Shift makes the
//! drag ten times finer, and a double-click resets it. It comes as a 24 px disc for rows and a
//! 40 px dial with a value arc for device cards.

use iced::widget::canvas::path::Arc;
use iced::widget::canvas::{self, Action, Canvas, Geometry, Path, Stroke};
use iced::{Color, Element, Point, Radians, Rectangle, Renderer, Theme, mouse};

use crate::layout;
use crate::theme;
use crate::widgets::gesture::{Drag, Gesture, Messages};

const PIXELS_PER_FULL_TURN: f32 = 150.0;
const FINE_FACTOR: f32 = 10.0;
/// How far the pointer line swings from straight up at either end, in radians.
const SWEEP: f32 = 2.356;

/// The dial's ring sits 1.5 px inside the edge, so its 3 px stroke fills the outer 3 px.
const DIAL_RING_STROKE: f32 = 3.0;
/// The disc inside the ring: 10.5 px radius leaves 2.5 px of card between disc and ring.
const DIAL_DISC_RADIUS: f32 = 10.5;
const DIAL_POINTER_DISTANCE: f32 = 7.5;
const DIAL_POINTER_RADIUS: f32 = 1.75;
const DISABLED_ALPHA: f32 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Disc,
    Dial,
}

pub struct Knob<'a, Message> {
    value: f32,
    look: Look,
    /// A disabled knob is drawn faded and ignores the pointer.
    enabled: bool,
    /// The colour of the disc, chosen to sit on the row behind it.
    fill: Color,
    /// The colour of a dial's value arc.
    accent: Color,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
    on_release: Message,
    on_reset: Message,
}

pub fn knob<'a, Message: Clone + 'a>(
    value: f32,
    fill: Color,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
    on_reset: Message,
) -> Element<'a, Message> {
    sized_knob(
        layout::KNOB_SIZE,
        value,
        fill,
        on_change,
        on_release,
        on_reset,
    )
}

/// A [`knob`] of `size` px, for a row too low for the usual one.
pub fn sized_knob<'a, Message: Clone + 'a>(
    size: f32,
    value: f32,
    fill: Color,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
    on_reset: Message,
) -> Element<'a, Message> {
    Canvas::new(Knob {
        value,
        look: Look::Disc,
        enabled: true,
        fill,
        accent: theme::TEXT,
        on_change: Box::new(on_change),
        on_release,
        on_reset,
    })
    .width(size)
    .height(size)
    .into()
}

/// The dial of a device card, `size` px across, on a card whose disc colour is `fill`.
#[expect(
    clippy::too_many_arguments,
    reason = "one dial's look and messages, each set by its caller"
)]
pub fn dial<'a, Message: Clone + 'a>(
    size: f32,
    value: f32,
    enabled: bool,
    fill: Color,
    accent: Color,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
    on_reset: Message,
) -> Element<'a, Message> {
    Canvas::new(Knob {
        value,
        look: Look::Dial,
        enabled,
        fill,
        accent,
        on_change: Box::new(on_change),
        on_release,
        on_reset,
    })
    .width(size)
    .height(size)
    .into()
}

impl<Message> Knob<'_, Message> {
    fn faded(&self, color: Color) -> Color {
        if self.enabled {
            return color;
        }
        Color {
            a: color.a * DISABLED_ALPHA,
            ..color
        }
    }

    fn draw_disc(&self, frame: &mut canvas::Frame, center: Point, radius: f32) {
        frame.fill(&Path::circle(center, radius), self.faded(self.fill));
        let angle = self.value.clamp(-1.0, 1.0) * SWEEP;
        // The pointer runs from 2 px inside the rim to 2 px from the centre, as in the wireframe.
        let point_at = |distance: f32| {
            Point::new(
                center.x + distance * angle.sin(),
                center.y - distance * angle.cos(),
            )
        };
        frame.stroke(
            &Path::line(point_at(radius - 2.0), point_at(2.0)),
            Stroke::default()
                .with_width(2.0)
                .with_color(theme::TEXT)
                .with_line_cap(canvas::LineCap::Round),
        );
    }

    fn draw_dial(&self, frame: &mut canvas::Frame, center: Point, radius: f32) {
        let ring_radius = radius - DIAL_RING_STROKE / 2.0;
        // Angles in the canvas run clockwise from the positive x axis; the knob's run
        // clockwise from straight up.
        let from_up = |angle: f32| Radians(angle - std::f32::consts::FRAC_PI_2);
        let ring = |from: f32, to: f32, color: Color| {
            let path = Path::new(|builder| {
                builder.arc(Arc {
                    center,
                    radius: ring_radius,
                    start_angle: from_up(from),
                    end_angle: from_up(to),
                });
            });
            let stroke = Stroke::default()
                .with_width(DIAL_RING_STROKE)
                .with_color(self.faded(color))
                .with_line_cap(canvas::LineCap::Round);
            (path, stroke)
        };
        let value_angle = self.value.clamp(-1.0, 1.0) * SWEEP;
        let (track, track_stroke) = ring(-SWEEP, SWEEP, theme::RAISED);
        frame.stroke(&track, track_stroke);
        if value_angle > -SWEEP {
            let (filled, filled_stroke) = ring(-SWEEP, value_angle, self.accent);
            frame.stroke(&filled, filled_stroke);
        }
        // A smaller dial keeps the ring's width and shrinks what is inside it.
        let scale = radius * 2.0 / layout::DIAL_SIZE;
        frame.fill(
            &Path::circle(center, DIAL_DISC_RADIUS * scale),
            self.faded(self.fill),
        );
        let distance = DIAL_POINTER_DISTANCE * scale;
        let pointer = Point::new(
            center.x + distance * value_angle.sin(),
            center.y - distance * value_angle.cos(),
        );
        frame.fill(
            &Path::circle(pointer, DIAL_POINTER_RADIUS),
            self.faded(theme::TEXT),
        );
    }
}

/// The value after the pointer moved from `start_y` to `y`: up turns it up.
fn dragged_value(start_value: f32, start_y: f32, y: f32, fine: bool) -> f32 {
    let pixels = if fine {
        PIXELS_PER_FULL_TURN * FINE_FACTOR
    } else {
        PIXELS_PER_FULL_TURN
    };
    (start_value + (start_y - y) * 2.0 / pixels).clamp(-1.0, 1.0)
}

impl<Message: Clone> canvas::Program<Message> for Knob<'_, Message> {
    type State = Gesture;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if !self.enabled {
            return None;
        }
        let press = |_| (self.value, false);
        let dragged = |drag: Drag| dragged_value(drag.start_value, drag.start_y, drag.y, drag.fine);
        let messages = Messages {
            on_change: &self.on_change,
            on_release: &self.on_release,
            on_reset: &self.on_reset,
        };
        state.update(event, bounds, cursor, press, dragged, &messages)
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let radius = bounds.width.min(bounds.height) / 2.0;
        match self.look {
            Look::Disc => self.draw_disc(&mut frame, center, radius),
            Look::Dial => self.draw_dial(&mut frame, center, radius),
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !self.enabled {
            return mouse::Interaction::default();
        }
        if state.is_dragging() || cursor.is_over(bounds) {
            mouse::Interaction::ResizingVertically
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_up_turns_the_value_up_and_clamps() {
        assert_eq!(dragged_value(0.0, 300.0, 225.0, false), 1.0);
        assert!((dragged_value(0.0, 300.0, 262.5, false) - 0.5).abs() < 1e-6);
        assert!(dragged_value(0.0, 300.0, 337.5, false) < 0.0);
        assert_eq!(dragged_value(0.9, 300.0, 0.0, false), 1.0);
        assert_eq!(dragged_value(-0.9, 300.0, 900.0, false), -1.0);
    }

    #[test]
    fn shift_makes_the_drag_ten_times_finer() {
        let coarse = dragged_value(0.0, 300.0, 285.0, false);
        let fine = dragged_value(0.0, 300.0, 285.0, true);
        assert!((coarse / fine - 10.0).abs() < 1e-4);
    }
}
