//! The cable between two cards, at the height of their headers: the way the signal goes.

use iced::widget::canvas::{self, Canvas, Geometry, Path, gradient};
use iced::{Color, Element, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::Message;
use crate::layout;
use crate::theme;

const LINE_WIDTH: f32 = 2.5;
const PLUG_RADIUS: f32 = 3.0;

struct Cable {
    from: Color,
    to: Color,
    left_plug: bool,
    right_plug: bool,
    line: bool,
    /// A dragged card would land here.
    marked: bool,
}

impl canvas::Program<Message> for Cable {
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
        let y = layout::CARD_HEADER_HEIGHT / 2.0;
        let fill = gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width, 0.0))
            .add_stop(0.0, self.from)
            .add_stop(1.0, self.to);
        if self.line {
            frame.fill(
                &Path::rectangle(
                    Point::new(0.0, y - LINE_WIDTH / 2.0),
                    Size::new(bounds.width, LINE_WIDTH),
                ),
                fill,
            );
        }
        if self.left_plug {
            frame.fill(
                &Path::circle(Point::new(PLUG_RADIUS, y), PLUG_RADIUS),
                self.from,
            );
        }
        if self.right_plug {
            frame.fill(
                &Path::circle(Point::new(bounds.width - PLUG_RADIUS, y), PLUG_RADIUS),
                self.to,
            );
        }
        if self.marked {
            frame.fill(
                &Path::rectangle(
                    Point::new((bounds.width - LINE_WIDTH) / 2.0, 0.0),
                    Size::new(LINE_WIDTH, bounds.height),
                ),
                theme::EFFECT,
            );
        }
        vec![frame.into_geometry()]
    }
}

fn view<'a>(width: f32, height: f32, cable: Cable) -> Element<'a, Message> {
    Canvas::new(cable).width(width).height(height).into()
}

/// The cable from one card to the next, fading from the first's color to the second's.
pub fn between<'a>(from: Color, to: Color, height: f32, marked: bool) -> Element<'a, Message> {
    view(
        layout::CARD_GAP,
        height,
        Cable {
            from,
            to,
            left_plug: true,
            right_plug: true,
            line: true,
            marked,
        },
    )
}

/// A space with no cable: before the first card of an audio chain and after the last card.
pub fn gap<'a>(width: f32, height: f32, marked: bool) -> Element<'a, Message> {
    view(
        width,
        height,
        Cable {
            from: Color::TRANSPARENT,
            to: Color::TRANSPARENT,
            left_plug: false,
            right_plug: false,
            line: false,
            marked,
        },
    )
}
