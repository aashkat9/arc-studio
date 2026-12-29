//! A vertical fader for the mixer strips. The thumb sits on a 4 px rail: grey above it, light
//! below it. Dragging moves the value relative to where the press landed, Shift makes the drag
//! ten times finer, a press on the rail jumps the thumb there, and a double-click resets.

use iced::widget::canvas::{self, Action, Canvas, Geometry, Path};
use iced::{Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::layout;
use crate::theme;
use crate::widgets::gesture::{Drag, Gesture, Messages};

pub const FADER_WIDTH: f32 = 32.0;
const RAIL_WIDTH: f32 = 4.0;
const RAIL_RADIUS: f32 = 2.0;
const THUMB_WIDTH: f32 = 20.0;
const THUMB_HEIGHT: f32 = 14.0;
const THUMB_RADIUS: f32 = 3.0;
const FINE_FACTOR: f32 = 10.0;

fn span_db() -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    max - min
}

/// How far the thumb can travel in a fader `height` tall.
fn travel(height: f32) -> f32 {
    (height - THUMB_HEIGHT).max(1.0)
}

/// The top edge of the thumb for `db`. Values outside the range pin the thumb to an end.
pub fn db_to_thumb_top(db: f32, height: f32) -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    let fraction = (max - db.clamp(min, max)) / span_db();
    fraction * travel(height)
}

/// The value for a thumb whose top edge is at `top`.
pub fn thumb_top_to_db(top: f32, height: f32) -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    let fraction = (top / travel(height)).clamp(0.0, 1.0);
    (max - fraction * span_db()).clamp(min, max)
}

/// The value after the pointer moved from `start_y` to `y`: up turns it up.
fn dragged_db(start_db: f32, start_y: f32, y: f32, height: f32, fine: bool) -> f32 {
    let (min, max) = layout::VOLUME_RANGE_DB;
    let factor = if fine { 1.0 / FINE_FACTOR } else { 1.0 };
    let moved = (start_y - y) / travel(height) * span_db() * factor;
    (start_db + moved).clamp(min, max)
}

pub struct Fader<'a, Message> {
    value_db: f32,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
    on_release: Message,
    on_reset: Message,
}

pub fn fader<'a, Message: Clone + 'a>(
    value_db: f32,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
    on_reset: Message,
) -> Element<'a, Message> {
    Canvas::new(Fader {
        value_db,
        on_change: Box::new(on_change),
        on_release,
        on_reset,
    })
    .width(FADER_WIDTH)
    .height(Length::Fill)
    .into()
}

impl<Message: Clone> canvas::Program<Message> for Fader<'_, Message> {
    type State = Gesture;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let press = |position: Point| {
            let thumb_top = db_to_thumb_top(self.value_db, bounds.height);
            if position.y >= thumb_top && position.y <= thumb_top + THUMB_HEIGHT {
                return (self.value_db, false);
            }
            let jumped = thumb_top_to_db(position.y - THUMB_HEIGHT / 2.0, bounds.height);
            (jumped, true)
        };
        let dragged = |drag: Drag| {
            dragged_db(
                drag.start_value,
                drag.start_y,
                drag.y,
                bounds.height,
                drag.fine,
            )
        };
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
        let rail_x = (bounds.width - RAIL_WIDTH) / 2.0;
        let thumb_x = (bounds.width - THUMB_WIDTH) / 2.0;
        let thumb_top = db_to_thumb_top(self.value_db, bounds.height);
        let thumb_bottom = thumb_top + THUMB_HEIGHT;

        let rail = |top: f32, bottom: f32, color| {
            let shape = Path::rounded_rectangle(
                Point::new(rail_x, top),
                Size::new(RAIL_WIDTH, (bottom - top).max(0.0)),
                RAIL_RADIUS.into(),
            );
            (shape, color)
        };
        for (shape, color) in [
            rail(0.0, thumb_top, theme::RAISED),
            rail(thumb_bottom, bounds.height, theme::TEXT_MUTED),
        ] {
            frame.fill(&shape, color);
        }
        let thumb = Path::rounded_rectangle(
            Point::new(thumb_x, thumb_top),
            Size::new(THUMB_WIDTH, THUMB_HEIGHT),
            THUMB_RADIUS.into(),
        );
        frame.fill(&thumb, theme::TEXT);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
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

    const HEIGHT: f32 = 146.0;

    #[test]
    fn the_ends_of_the_range_sit_at_the_ends_of_the_travel() {
        let (min, max) = layout::VOLUME_RANGE_DB;
        assert_eq!(db_to_thumb_top(max, HEIGHT), 0.0);
        assert_eq!(db_to_thumb_top(min, HEIGHT), HEIGHT - THUMB_HEIGHT);
        assert_eq!(thumb_top_to_db(0.0, HEIGHT), max);
        assert_eq!(thumb_top_to_db(HEIGHT - THUMB_HEIGHT, HEIGHT), min);
    }

    #[test]
    fn a_value_survives_the_round_trip() {
        for db in [-60.0, -42.5, -6.0, 0.0, 3.25, 6.0] {
            let top = db_to_thumb_top(db, HEIGHT);
            assert!((thumb_top_to_db(top, HEIGHT) - db).abs() < 1e-3, "{db}");
        }
    }

    #[test]
    fn values_and_positions_outside_the_range_clamp() {
        let (min, max) = layout::VOLUME_RANGE_DB;
        assert_eq!(db_to_thumb_top(-100.0, HEIGHT), HEIGHT - THUMB_HEIGHT);
        assert_eq!(db_to_thumb_top(24.0, HEIGHT), 0.0);
        assert_eq!(thumb_top_to_db(-50.0, HEIGHT), max);
        assert_eq!(thumb_top_to_db(1_000.0, HEIGHT), min);
    }

    #[test]
    fn dragging_up_raises_the_value_and_stops_at_the_ends() {
        let (min, max) = layout::VOLUME_RANGE_DB;
        let up = dragged_db(-20.0, 200.0, 190.0, HEIGHT, false);
        assert!(up > -20.0);
        assert_eq!(dragged_db(0.0, 200.0, -1_000.0, HEIGHT, false), max);
        assert_eq!(dragged_db(0.0, 200.0, 5_000.0, HEIGHT, false), min);
    }

    #[test]
    fn shift_makes_the_drag_ten_times_finer() {
        let coarse = dragged_db(-20.0, 200.0, 190.0, HEIGHT, false) + 20.0;
        let fine = dragged_db(-20.0, 200.0, 190.0, HEIGHT, true) + 20.0;
        assert!((coarse / fine - 10.0).abs() < 1e-3);
    }

    #[test]
    fn a_fader_shorter_than_its_thumb_does_not_divide_by_zero() {
        assert!(db_to_thumb_top(0.0, 0.0).is_finite());
        assert!(thumb_top_to_db(0.0, 0.0).is_finite());
    }
}
