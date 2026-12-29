//! The pointer gesture the fader and the knob share: drag up or down, shift for fine
//! control, double click to reset.

use iced::advanced::mouse::{Click, click::Kind};
use iced::widget::canvas::{self, Action};
use iced::{Point, Rectangle, keyboard, mouse};

#[derive(Default)]
pub struct Gesture {
    /// Where the drag started, and the value then.
    drag: Option<(f32, f32)>,
    fine: bool,
    last_click: Option<Click>,
}

/// Where a drag started, where the pointer is now, and whether fine control is held.
pub(super) struct Drag {
    pub start_value: f32,
    pub start_y: f32,
    pub y: f32,
    pub fine: bool,
}

pub(super) struct Messages<'a, Message> {
    pub on_change: &'a dyn Fn(f32) -> Message,
    pub on_release: &'a Message,
    pub on_reset: &'a Message,
}

impl Gesture {
    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// `press` gives the value a drag starts from at a point inside the widget, and whether
    /// the press alone already changes the value. `dragged` gives the value for a drag.
    pub(super) fn update<Message: Clone>(
        &mut self,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        press: impl FnOnce(Point) -> (f32, bool),
        dragged: impl FnOnce(Drag) -> f32,
        messages: &Messages<'_, Message>,
    ) -> Option<Action<Message>> {
        match event {
            canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.fine = modifiers.shift();
                None
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                let click = Click::new(position, mouse::Button::Left, self.last_click);
                self.last_click = Some(click);
                if click.kind() == Kind::Double {
                    self.drag = None;
                    return Some(Action::publish(messages.on_reset.clone()).and_capture());
                }
                let (value, changes) = press(position);
                self.drag = Some((cursor.position()?.y, value));
                if !changes {
                    return Some(Action::capture());
                }
                Some(Action::publish((messages.on_change)(value)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (start_y, start_value) = self.drag?;
                let value = dragged(Drag {
                    start_value,
                    start_y,
                    y: cursor.position()?.y,
                    fine: self.fine,
                });
                Some(Action::publish((messages.on_change)(value)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                self.drag.take()?;
                Some(Action::publish(messages.on_release.clone()).and_capture())
            }
            _ => None,
        }
    }
}
