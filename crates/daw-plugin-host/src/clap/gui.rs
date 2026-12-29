//! CLAP's editor calls, and its types to and from ours.
#![allow(unsafe_code)]

use std::ffi::CString;

use clack_extensions::gui::{
    AspectRatioStrategy, GuiApiType, GuiConfiguration, GuiResizeHints, GuiSize, PluginGui,
};
#[cfg(target_os = "linux")]
use clack_extensions::posix_fd::FdFlags;
use clack_host::prelude::PluginMainThreadHandle;

use crate::format::EditorKind;

#[cfg(target_os = "linux")]
use crate::platform::Ready;
use crate::platform::{ResizeHints, Size, WindowId};

#[cfg(windows)]
pub(crate) const API: GuiApiType<'static> = GuiApiType::WIN32;
#[cfg(target_os = "linux")]
pub(crate) const API: GuiApiType<'static> = GuiApiType::X11;
#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) const API: GuiApiType<'static> = GuiApiType::COCOA;

const EMBEDDED: GuiConfiguration<'static> = GuiConfiguration {
    api_type: API,
    is_floating: false,
};
const FLOATING: GuiConfiguration<'static> = GuiConfiguration {
    api_type: API,
    is_floating: true,
};

/// Whether the plugin has an editor this system can show.
pub(crate) fn is_supported(gui: PluginGui, plugin: &PluginMainThreadHandle) -> bool {
    gui.is_api_supported(plugin, EMBEDDED) || gui.is_api_supported(plugin, FLOATING)
}

/// Creates the editor. A floating one is shown too. A failure leaves nothing open.
pub(crate) fn create(
    gui: PluginGui,
    plugin: &PluginMainThreadHandle,
    title: &str,
) -> Result<EditorKind, String> {
    let embeds = gui.is_api_supported(plugin, EMBEDDED);
    let configuration = if embeds { EMBEDDED } else { FLOATING };
    gui.create(plugin, configuration)
        .map_err(|error| error.to_string())?;
    if embeds {
        return Ok(EditorKind::Embedded);
    }
    // A title cannot hold a NUL character.
    let title = CString::new(title.replace('\0', "")).unwrap_or_default();
    gui.suggest_title(plugin, &title);
    if let Err(error) = gui.show(plugin) {
        gui.destroy(plugin);
        return Err(error.to_string());
    }
    Ok(EditorKind::Floating)
}

/// How the user may resize the editor, `None` for not at all.
pub(crate) fn resize_hints(gui: PluginGui, plugin: &PluginMainThreadHandle) -> Option<ResizeHints> {
    if !gui.can_resize(plugin) {
        return None;
    }
    let hints = gui.get_resize_hints(plugin).map(ResizeHints::from);
    Some(hints.unwrap_or(ResizeHints {
        horizontal: true,
        vertical: true,
        aspect: None,
    }))
}

/// Has the plugin put its editor in `window`, one of ours.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn set_parent(
    gui: PluginGui,
    plugin: &PluginMainThreadHandle,
    window: WindowId,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let parent = clack_extensions::gui::Window::from_x11_handle(window.into());
    // SAFETY: the handle is that of a window of ours.
    #[cfg(windows)]
    let parent =
        unsafe { clack_extensions::gui::Window::from_win32_hwnd(window as *mut std::ffi::c_void) };
    // SAFETY: the window has to exist until the editor is destroyed. `Editor` destroys the
    // editor before the window, and nothing else destroys one of these windows: on Windows the
    // window procedure does not let the user do it.
    unsafe { gui.set_parent(plugin, parent) }.map_err(|error| error.to_string())
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) fn set_parent(
    _gui: PluginGui,
    _plugin: &PluginMainThreadHandle,
    _window: WindowId,
) -> Result<(), String> {
    Err("plugin windows are not supported on this system yet".to_owned())
}

impl From<GuiSize> for Size {
    fn from(size: GuiSize) -> Self {
        Self {
            width: size.width,
            height: size.height,
        }
    }
}

impl From<Size> for GuiSize {
    fn from(size: Size) -> Self {
        Self {
            width: size.width,
            height: size.height,
        }
    }
}

impl From<GuiResizeHints> for ResizeHints {
    fn from(hints: GuiResizeHints) -> Self {
        let aspect = match hints.strategy {
            AspectRatioStrategy::Preserve { width, height } => Some((width, height)),
            AspectRatioStrategy::Disregard => None,
        };
        Self {
            horizontal: hints.can_resize_horizontally,
            vertical: hints.can_resize_vertically,
            aspect,
        }
    }
}

#[cfg(target_os = "linux")]
impl From<Ready> for FdFlags {
    fn from(ready: Ready) -> Self {
        let mut flags = Self::empty();
        flags.set(Self::READ, ready.read);
        flags.set(Self::WRITE, ready.write);
        flags.set(Self::ERROR, ready.error);
        flags
    }
}
