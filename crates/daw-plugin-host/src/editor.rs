//! One plugin's own editor: in a window of ours, or in a floating one the plugin makes itself.

use crate::format::{Backend, EditorKind};
use crate::platform::{Size, WindowId, Windows};
use crate::requests::Requested;

struct Embedded {
    window: WindowId,
    /// The size the window was last seen or asked to have.
    window_size: Size,
    /// The size the plugin draws at.
    plugin_size: Size,
}

/// An open editor. [`Editor::close`] has to be called before the plugin is destroyed.
pub(crate) struct Editor {
    /// `None` for a floating editor.
    embedded: Option<Embedded>,
}

impl Editor {
    /// Opens the editor of the plugin and shows it. A failure leaves nothing open.
    pub(crate) fn open(
        plugin: &mut Backend,
        windows: &Windows,
        title: &str,
    ) -> Result<Self, String> {
        let embedded = match plugin.create_editor(title)? {
            EditorKind::Floating => None,
            EditorKind::Embedded => match open_embedded(plugin, windows, title) {
                Ok(embedded) => Some(embedded),
                Err(error) => {
                    plugin.discard_editor();
                    return Err(error);
                }
            },
        };
        Ok(Self { embedded })
    }

    /// Closes the editor, then its window. A plugin may not survive the other order.
    pub(crate) fn close(self, plugin: &mut Backend, windows: Option<&Windows>) {
        plugin.destroy_editor();
        if let (Some(embedded), Some(windows)) = (self.embedded, windows) {
            windows.destroy(embedded.window);
        }
    }

    pub(crate) fn is_in(&self, window: WindowId) -> bool {
        self.embedded
            .as_ref()
            .is_some_and(|embedded| embedded.window == window)
    }

    /// The window has another size than before. Sizes the plugin asked for itself are not sent
    /// back to it.
    pub(crate) fn window_resized(&mut self, plugin: &mut Backend, size: Size) {
        let Some(embedded) = self.embedded.as_mut() else {
            return;
        };
        if embedded.window_size == size || !plugin.can_resize_editor() {
            return;
        }
        embedded.window_size = size;
        // The window keeps its size when the plugin prefers another: correcting it would fight
        // a tiling window manager.
        let wanted = size_inside(size, |size| plugin.adjust_editor_size(size));
        if wanted != embedded.plugin_size && plugin.set_editor_size(wanted) {
            embedded.plugin_size = wanted;
        }
    }

    /// Gives the window the size of the editor, once the user is done resizing it.
    #[cfg(windows)]
    pub(crate) fn fit_window(&mut self, plugin: &mut Backend, windows: &Windows) {
        let Some(embedded) = self.embedded.as_mut() else {
            return;
        };
        if embedded.window_size == embedded.plugin_size {
            return;
        }
        embedded.window_size = embedded.plugin_size;
        let hints = plugin.resize_hints();
        if let Err(error) = windows.resize(embedded.window, embedded.window_size, hints) {
            tracing::warn!(%error, "could not resize a plugin window");
        }
    }

    /// The window moved to a display with another scale. The plugin may want another size there.
    #[cfg(windows)]
    pub(crate) fn scale_changed(&mut self, plugin: &mut Backend, windows: &Windows) {
        let Some(embedded) = self.embedded.as_mut() else {
            return;
        };
        plugin.set_editor_scale(windows.scale(embedded.window));
        let size = plugin.editor_size().unwrap_or(embedded.plugin_size);
        embedded.window_size = size;
        embedded.plugin_size = size;
        // Also for the same size, because the frame around it is another one now.
        if let Err(error) = windows.resize(embedded.window, size, plugin.resize_hints()) {
            tracing::warn!(%error, "could not resize a plugin window");
        }
    }

    pub(crate) fn follow(&mut self, plugin: &mut Backend, windows: &Windows, requested: Requested) {
        let Some(embedded) = self.embedded.as_mut() else {
            return;
        };
        // Some plugins ask for the size they already have. A tiling window manager may have given
        // the window another one meanwhile, which has to stay.
        let new_size = requested.size.filter(|&size| size != embedded.plugin_size);
        if let Some(size) = new_size {
            embedded.window_size = size;
            embedded.plugin_size = size;
        }
        if new_size.is_none() && !requested.hints_changed {
            return;
        }
        let hints = plugin.resize_hints();
        if let Err(error) = windows.resize(embedded.window, embedded.window_size, hints) {
            tracing::warn!(%error, "could not resize a plugin window");
        }
    }
}

/// The size nearest to `window` that the plugin can have, inside the window if there is one. A
/// plugin that keeps its proportions may follow one side and be too long for the other.
fn size_inside(window: Size, mut adjust: impl FnMut(Size) -> Option<Size>) -> Size {
    let fits = |size: Size| size.width <= window.width && size.height <= window.height;
    let wanted = adjust(window).unwrap_or(window);
    if fits(wanted) {
        return wanted;
    }
    let shrink = (f64::from(window.width) / f64::from(wanted.width))
        .min(f64::from(window.height) / f64::from(wanted.height));
    let shrunk = |side: u32| (f64::from(side) * shrink) as u32;
    let smaller = Size {
        width: shrunk(wanted.width),
        height: shrunk(wanted.height),
    };
    // It does not fit either when the window is smaller than the plugin can be.
    adjust(smaller).filter(|&size| fits(size)).unwrap_or(wanted)
}

fn open_embedded(plugin: &mut Backend, windows: &Windows, title: &str) -> Result<Embedded, String> {
    let window = windows.create(title).map_err(|error| error.to_string())?;
    let shown = show_in(plugin, windows, window);
    if shown.is_err() {
        // Nothing was drawn in it yet: embedding is the last step but one, and a plugin that
        // refuses to show is destroyed right after.
        windows.destroy(window);
    }
    shown
}

fn show_in(plugin: &mut Backend, windows: &Windows, window: WindowId) -> Result<Embedded, String> {
    plugin.set_editor_scale(windows.scale(window));
    let size = plugin
        .editor_size()
        .ok_or("the plugin does not say how large its window is")?;
    windows
        .resize(window, size, plugin.resize_hints())
        .map_err(|error| error.to_string())?;
    // vstbridge finishes embedding when it sees the window appear, so it has to be in there
    // first. Otherwise the window stays white.
    let show_after_attaching = plugin.is_bridged();
    if !show_after_attaching {
        windows.show(window).map_err(|error| error.to_string())?;
    }
    let mut size = size;
    // A view may only know its size once it is attached.
    if let Some(known) = plugin.attach_editor(window)?
        && known != size
    {
        size = known;
        // The editor is attached, so a failure here must not destroy its window.
        if let Err(error) = windows.resize(window, size, plugin.resize_hints()) {
            tracing::warn!(%error, "could not resize a plugin window");
        }
    }
    if show_after_attaching && let Err(error) = windows.show(window) {
        tracing::warn!(%error, "could not show a plugin window");
    }
    Ok(Embedded {
        window,
        window_size: size,
        plugin_size: size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: u32, height: u32) -> Size {
        Size { width, height }
    }

    /// Twice as wide as high, following the width, and at least 200 wide.
    fn wide(size: Size) -> Option<Size> {
        let width = size.width.max(200);
        Some(Size {
            width,
            height: width / 2,
        })
    }

    #[test]
    fn an_editor_that_keeps_its_proportions_stays_inside_its_window() {
        assert_eq!(size_inside(size(900, 1000), wide), size(900, 450));
        assert_eq!(size_inside(size(1800, 500), wide), size(1000, 500));
    }

    #[test]
    fn a_window_smaller_than_the_editor_can_be_shows_a_part_of_it() {
        assert_eq!(size_inside(size(1000, 50), wide), size(1000, 500));
        assert_eq!(size_inside(size(100, 50), wide), size(200, 100));
    }

    #[test]
    fn an_editor_without_a_wish_fills_its_window() {
        assert_eq!(size_inside(size(700, 300), |_| None), size(700, 300));
    }
}
