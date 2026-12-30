//! What differs between systems: how `daw-plugin-main` sleeps and is woken, and the windows that
//! plugins put their editors in.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(any(target_os = "linux", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub(crate) use linux::{Waiter, Waker};
#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) use unsupported::{Waiter, Waker, WindowId, Windows};
#[cfg(windows)]
pub(crate) use windows::{Waiter, Waker, WindowId, Windows};
#[cfg(target_os = "linux")]
pub(crate) use x11::{WindowId, Windows};

/// The inside of a window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// How the user may resize a plugin's editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResizeHints {
    pub(crate) horizontal: bool,
    pub(crate) vertical: bool,
    /// The width and height to keep in proportion.
    pub(crate) aspect: Option<(u32, u32)>,
}

/// A file descriptor a plugin wants watched. Only Linux plugins have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WatchedFd {
    pub(crate) fd: i32,
    pub(crate) read: bool,
    pub(crate) write: bool,
}

/// What a watched file descriptor is ready for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) struct Ready {
    pub(crate) read: bool,
    pub(crate) write: bool,
    pub(crate) error: bool,
}

/// What became of a watched file descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) enum FdEvent {
    /// Something to do.
    Ready(Ready),
    /// The plugin closed it without saying so.
    Closed,
}

/// What happened to one of our windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowEvent {
    Resized {
        window: WindowId,
        /// The size of the inside.
        size: Size,
    },
    /// The user wants it closed. It is still there.
    CloseRequested { window: WindowId },
    /// A key of the typing keyboard went down or up while some X11 window had the focus.
    #[cfg(not(windows))]
    Key {
        /// Its letter on a US layout, whatever the user's layout prints on it.
        key: char,
        pressed: bool,
        /// The focused window and everything around it.
        focus: Vec<WindowId>,
    },
    /// The user let go of the window's edge or title bar.
    #[cfg(windows)]
    DragEnded { window: WindowId },
    /// The window is on a display with another scale.
    #[cfg(windows)]
    ScaleChanged { window: WindowId },
    /// Every window is gone, and no more can be made with this connection.
    #[cfg(not(windows))]
    ConnectionLost,
}

#[cfg(windows)]
impl WindowEvent {
    fn window(&self) -> WindowId {
        match self {
            Self::Resized { window, .. }
            | Self::CloseRequested { window }
            | Self::DragEnded { window }
            | Self::ScaleChanged { window } => *window,
        }
    }
}
