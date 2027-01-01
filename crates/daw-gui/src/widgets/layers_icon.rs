//! Four diamonds stacked, fading towards the top: instruments layered on one track. The icon
//! font has no such glyph.

use iced::widget::canvas::{self, Canvas, Geometry, Path};
use iced::{Color, Element, Point, Rectangle, Renderer, Theme, mouse};

const SIZE: f32 = 18.0;
/// From the top diamond down.
const ALPHAS: [f32; 4] = [0.25, 0.44, 0.69, 1.0];

struct LayersIcon(Color);

impl<Message> canvas::Program<Message> for LayersIcon {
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
        for (place, alpha) in ALPHAS.into_iter().enumerate() {
            let top = place as f32 * 3.0;
            let diamond = Path::new(|path| {
                path.move_to(Point::new(9.0, top));
                path.line_to(Point::new(SIZE, top + 4.5));
                path.line_to(Point::new(9.0, top + 9.0));
                path.line_to(Point::new(0.0, top + 4.5));
                path.close();
            });
            frame.fill(&diamond, Color { a: alpha, ..self.0 });
        }
        vec![frame.into_geometry()]
    }
}

pub fn layers_icon<'a, Message: 'a>(color: Color) -> Element<'a, Message> {
    Canvas::new(LayersIcon(color))
        .width(SIZE)
        .height(SIZE)
        .into()
}
