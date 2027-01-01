//! A place in the row of cards where an effect can go: a gap between two cards, or the strip at
//! the end of an open chain. It draws the rose line and its + while the pointer is on it, and a
//! click asks what to add there. While a card is dragged it draws where the card would land.

use iced::widget::canvas::{self, Action, Canvas, Geometry, Path};
use iced::{Element, Event, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::Message;
use crate::theme;

use super::{DockMessage, InsertAt};

const LINE_WIDTH: f32 = 2.0;
const LANDING_LINE_WIDTH: f32 = 2.5;
const RADIUS: f32 = 10.0;
const PLUS: f32 = 10.0;

/// What one place in the row does.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InsertHandle {
    /// Where a click adds. `None` for a place where nothing may be added.
    pub at: Option<InsertAt>,
    /// A dragged card would land here.
    pub marked: bool,
    /// The + is drawn without the pointer, as in an empty chain.
    pub shown: bool,
}

pub(crate) fn view<'a>(handle: InsertHandle, width: f32, height: f32) -> Element<'a, Message> {
    Canvas::new(handle).width(width).height(height).into()
}

impl canvas::Program<Message> for InsertHandle {
    /// Whether the pointer was over it at the last event, to redraw when that changes.
    type State = bool;

    fn update(
        &self,
        over: &mut bool,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let at = self.at?;
        let now = cursor.is_over(bounds);
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && now
        {
            let message = Message::Dock(DockMessage::SlotMenu(at));
            return Some(Action::publish(message).and_capture());
        }
        if *over != now {
            *over = now;
            return Some(Action::request_redraw());
        }
        None
    }

    fn draw(
        &self,
        _over: &bool,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let middle = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let line = |frame: &mut canvas::Frame, width: f32| {
            let path = Path::rectangle(
                Point::new(middle.x - width / 2.0, 0.0),
                Size::new(width, bounds.height),
            );
            frame.fill(&path, theme::EFFECT);
        };
        if self.marked {
            line(&mut frame, LANDING_LINE_WIDTH);
            return vec![frame.into_geometry()];
        }
        let over = self.at.is_some() && cursor.is_over(bounds);
        if over {
            line(&mut frame, LINE_WIDTH);
        }
        if over || self.shown {
            frame.fill(&Path::circle(middle, RADIUS), theme::EFFECT);
            let bar = |frame: &mut canvas::Frame, size: Size| {
                let corner = Point::new(middle.x - size.width / 2.0, middle.y - size.height / 2.0);
                frame.fill(&Path::rectangle(corner, size), theme::TEXT_ON_COLOR);
            };
            bar(&mut frame, Size::new(PLUS, LINE_WIDTH));
            bar(&mut frame, Size::new(LINE_WIDTH, PLUS));
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _over: &bool,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.at.is_some() && cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}
