//! A gap between two cards, or the slot of an empty chain, which takes a click and asks what to
//! add: a dashed box in an effect container, a rose line and its + in an instrument's chain.
//! While a card is dragged, either draws where the card would land.

use iced::alignment::{self, Vertical};
use iced::widget::canvas::{self, Action, Canvas, Geometry, LineDash, Path, Stroke, Text};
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
    /// The dashed "Add effects" box of an empty effect chain.
    pub boxed: bool,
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
        if self.boxed {
            dashed_box(&mut frame, bounds.size(), over);
            return vec![frame.into_geometry()];
        }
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

/// "+ Add effects" in a dashed box that fills the slot, brighter under the pointer.
fn dashed_box(frame: &mut canvas::Frame, size: Size, over: bool) {
    let outline = Path::rounded_rectangle(
        Point::new(0.5, 0.5),
        Size::new(size.width - 1.0, size.height - 1.0),
        RADIUS.into(),
    );
    if over {
        frame.fill(&outline, theme::EFFECT.scale_alpha(0.08));
    }
    let line = if over {
        theme::EFFECT
    } else {
        theme::EFFECT_LINE
    };
    let stroke = Stroke {
        line_dash: LineDash {
            segments: &[5.0, 4.0],
            offset: 0,
        },
        ..Stroke::default().with_width(1.0).with_color(line)
    };
    frame.stroke(&outline, stroke);
    let mut words = |content: &str, y: f32, color, size_px: f32| {
        frame.fill_text(Text {
            content: content.to_owned(),
            position: Point::new(size.width / 2.0, y),
            color,
            size: size_px.into(),
            font: theme::BODY_FONT,
            align_x: alignment::Horizontal::Center.into(),
            align_y: Vertical::Center,
            ..Text::default()
        });
    };
    let middle = size.height / 2.0;
    words(
        "+ Add effects",
        middle - 9.0,
        theme::EFFECT,
        theme::BODY_SIZE,
    );
    words(
        "Empty chain: passes the dry signal",
        middle + 10.0,
        theme::TEXT_MUTED,
        theme::SMALL_SIZE,
    );
}
