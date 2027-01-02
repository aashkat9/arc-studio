//! The hint over a pan dial: "Pan" while the pointer rests on it, and where the sound sits
//! while the dial is held. iced's tooltip closes once a drag leaves the dial, so this one
//! remembers the press.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::widget::container;
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};

use crate::app::Message;
use crate::inspector::pan_text;
use crate::theme;

/// The space between the dial and its hint.
const GAP: f32 = 4.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct State {
    hovered: bool,
    held: bool,
}

impl State {
    /// The state after `event`, with the pointer `over` the dial or not.
    fn after(self, event: &Event, over: bool) -> Self {
        let held = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => over,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => false,
            _ => self.held,
        };
        Self {
            hovered: over,
            held,
        }
    }
}

struct PanHint<'a> {
    dial: Element<'a, Message>,
    /// Shown while the pointer rests on the dial.
    name: Element<'a, Message>,
    /// Shown while the dial is held.
    value: Element<'a, Message>,
}

pub fn pan_hint<'a>(dial: impl Into<Element<'a, Message>>, pan: f32) -> Element<'a, Message> {
    let card = |content: String| {
        container(theme::small(content))
            .padding(6)
            .style(theme::card(theme::RAISED, 6.0))
            .into()
    };
    Element::new(PanHint {
        dial: dial.into(),
        name: card("Pan".to_owned()),
        value: card(pan_text(pan)),
    })
}

impl Widget<Message, Theme, Renderer> for PanHint<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        [&self.dial, &self.name, &self.value].map(Tree::new).into()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.dial, &self.name, &self.value]);
    }

    fn size(&self) -> Size<Length> {
        self.dial.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.dial
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Mouse(_) = event {
            let state = tree.state.downcast_mut::<State>();
            let next = state.after(event, cursor.is_over(layout.bounds()));
            if next != *state {
                *state = next;
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        self.dial.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.dial.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.dial.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = *tree.state.downcast_ref::<State>();
        let (card, card_tree) = if state.held {
            (&mut self.value, &mut tree.children[2])
        } else if state.hovered {
            (&mut self.name, &mut tree.children[1])
        } else {
            return None;
        };
        Some(overlay::Element::new(Box::new(Hint {
            card,
            tree: card_tree,
            dial: layout.bounds() + translation,
        })))
    }
}

struct Hint<'a, 'b> {
    card: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    /// Where the dial is in the window.
    dial: Rectangle,
}

/// Centred above the dial, or below it where there is no room, and inside the window.
fn hint_position(dial: Rectangle, card: Size, window: Size) -> Point {
    let x = (dial.center_x() - card.width / 2.0).clamp(0.0, (window.width - card.width).max(0.0));
    let above = dial.y - GAP - card.height;
    let y = if above < 0.0 {
        dial.y + dial.height + GAP
    } else {
        above
    };
    Point::new(x, y)
}

impl overlay::Overlay<Message, Theme, Renderer> for Hint<'_, '_> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, bounds);
        let node = self
            .card
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let position = hint_position(self.dial, node.size(), bounds);
        node.move_to(position)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.card.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &Rectangle::with_size(Size::INFINITE),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_keeps_the_value_shown_until_the_button_is_let_go() {
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let moved = Event::Mouse(mouse::Event::CursorMoved {
            position: Point::ORIGIN,
        });

        let held = State::default().after(&press, true);
        assert!(held.held);
        // Dragged off the dial.
        let away = held.after(&moved, false);
        assert!(away.held && !away.hovered);
        assert_eq!(away.after(&release, false), State::default());
        // A press elsewhere holds nothing, also as the pointer then crosses the dial.
        assert!(
            !State::default()
                .after(&press, false)
                .after(&moved, true)
                .held
        );
    }

    #[test]
    fn the_hint_stays_inside_the_window() {
        let window = Size::new(400.0, 300.0);
        let card = Size::new(40.0, 24.0);
        let dial = |x, y| Rectangle::new(Point::new(x, y), Size::new(20.0, 20.0));

        assert_eq!(
            hint_position(dial(100.0, 100.0), card, window),
            Point::new(90.0, 72.0)
        );
        assert_eq!(
            hint_position(dial(0.0, 10.0), card, window),
            Point::new(0.0, 34.0)
        );
        assert_eq!(hint_position(dial(390.0, 100.0), card, window).x, 360.0);
    }
}
