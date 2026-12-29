//! What the mouse wheel means on a canvas of time, so the timeline and the piano roll agree.

use iced::{keyboard, mouse};

const LINE_PX: f32 = 40.0;
const ZOOM_PER_PX: f64 = 1.0015;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Wheel {
    /// Ctrl: zoom time around the pointer.
    Zoom { factor: f64 },
    /// Shift scrolls along time only.
    Scroll { dx_px: f32, dy_px: f32 },
}

pub(crate) fn read(delta: mouse::ScrollDelta, modifiers: keyboard::Modifiers) -> Wheel {
    let (dx, dy) = match delta {
        mouse::ScrollDelta::Lines { x, y } => (x * LINE_PX, y * LINE_PX),
        mouse::ScrollDelta::Pixels { x, y } => (x, y),
    };
    if modifiers.control() {
        Wheel::Zoom {
            factor: ZOOM_PER_PX.powf(f64::from(dy)),
        }
    } else if modifiers.shift() {
        Wheel::Scroll {
            dx_px: -(dx + dy),
            dy_px: 0.0,
        }
    } else {
        Wheel::Scroll {
            dx_px: -dx,
            dy_px: -dy,
        }
    }
}
