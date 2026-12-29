//! Top-level X11 windows that plugins put their editors in. On Wayland they go through XWayland,
//! because plugins can only be embedded in X11 windows.

use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use daw_model::brand::APP_NAME;
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::properties::{AspectRatio, WmHints, WmSizeHints};
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    WindowClass,
};
use x11rb::rust_connection::{ReplyOrIdError, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

use super::{ResizeHints, Size, WatchedFd, WindowEvent};

/// The dots per inch that count as a scale of 1.
const BASE_DPI: f64 = 96.0;
/// The largest window X11 can describe.
const MAX_SIDE: u32 = i16::MAX as u32;
/// How long a new window claims it cannot be resized. Tiling window managers let such windows
/// float, and a tile rarely suits an editor. They decide it once, when the window appears.
// shortcut: X11 does not say when that is. A desktop that takes longer tiles the window.
const SETTLE_TIME: Duration = Duration::from_secs(1);

pub(crate) type WindowId = u32;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_WM_NAME,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DIALOG,
        UTF8_STRING,
        // Not used here. Vital expects them to exist and dies of an X error when they do not,
        // as on a server that no other program has used yet.
        _NET_WM_PING,
        _NET_WM_STATE,
        _NET_WORKAREA,
        WM_CHANGE_STATE,
        WM_STATE,
        WM_TAKE_FOCUS,
    }
}

/// A new window that still claims it cannot be resized.
struct Settling {
    window: WindowId,
    /// `None` until the window is shown.
    until: Option<Instant>,
    /// How it may be resized after that.
    limits: WmSizeHints,
}

/// The connection to the X server. Its windows go away with it.
pub(crate) struct Windows {
    connection: RustConnection,
    screen: usize,
    atoms: Atoms,
    scale: f64,
    settling: RefCell<Vec<Settling>>,
}

impl Windows {
    /// # Errors
    ///
    /// Fails when there is no X server to talk to.
    pub(crate) fn connect() -> Result<Self, Box<dyn std::error::Error>> {
        let (connection, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&connection)?.reply()?;
        let dpi: Option<f64> = x11rb::resource_manager::new_from_default(&connection)?
            .get_value("Xft.dpi", "")
            .ok()
            .flatten();
        let scale = dpi
            .filter(|dpi| dpi.is_finite() && *dpi > 0.0)
            .map_or(1.0, |dpi| dpi / BASE_DPI);
        let windows = Self {
            connection,
            screen,
            atoms,
            scale,
            settling: RefCell::default(),
        };
        if let Err(error) = windows.watch_keys() {
            tracing::warn!(%error, "plugin windows cannot take the typing keyboard");
        }
        Ok(windows)
    }

    /// What to wait for. [`Windows::take_events`] then has something to read.
    pub(crate) fn watched_fd(&self) -> Option<WatchedFd> {
        Some(WatchedFd {
            fd: self.connection.stream().as_raw_fd(),
            read: true,
            write: false,
        })
    }

    /// The scale the desktop asks programs to draw at.
    pub(crate) fn scale(&self, _window: WindowId) -> f64 {
        self.scale
    }

    /// Makes a window that is not shown yet.
    pub(crate) fn create(&self, title: &str) -> Result<WindowId, ReplyOrIdError> {
        let connection = &self.connection;
        let screen = &connection.setup().roots[self.screen];
        let window = connection.generate_id()?;
        let attributes = CreateWindowAux::new()
            .background_pixel(screen.black_pixel)
            .event_mask(EventMask::STRUCTURE_NOTIFY);
        connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                screen.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &attributes,
            )?
            .check()?;
        let set = |property: u32, kind: u32, text: &str| {
            connection
                .change_property8(PropMode::REPLACE, window, property, kind, text.as_bytes())
                .map(|_| ())
        };
        set(AtomEnum::WM_NAME.into(), self.atoms.UTF8_STRING, title)?;
        set(self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING, title)?;
        let class = format!("{APP_NAME}\0{APP_NAME}\0");
        set(AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into(), &class)?;
        connection.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms.WM_PROTOCOLS,
            AtomEnum::ATOM,
            &[self.atoms.WM_DELETE_WINDOW],
        )?;
        connection.change_property32(
            PropMode::REPLACE,
            window,
            self.atoms._NET_WM_WINDOW_TYPE,
            AtomEnum::ATOM,
            &[self.atoms._NET_WM_WINDOW_TYPE_DIALOG],
        )?;
        let mut hints = WmHints::new();
        hints.input = Some(true);
        hints.set(connection, window)?;
        self.settling.borrow_mut().push(Settling {
            window,
            until: None,
            limits: WmSizeHints::new(),
        });
        Ok(window)
    }

    /// Sizes a window's inside, and tells the window manager how the user may resize it. `None`
    /// means not at all.
    pub(crate) fn resize(
        &self,
        window: WindowId,
        size: Size,
        hints: Option<ResizeHints>,
    ) -> Result<(), ReplyOrIdError> {
        let (width, height) = (side(size.width), side(size.height));
        let mut limits = size_limits((width, height), hints);
        let mut settling = self.settling.borrow_mut();
        if let Some(settling) = settling.iter_mut().find(|new| new.window == window) {
            settling.limits = limits;
            limits = size_limits((width, height), None);
        }
        limits.set_normal_hints(&self.connection, window)?;
        let changes = ConfigureWindowAux::new()
            .width(width.unsigned_abs())
            .height(height.unsigned_abs());
        self.connection.configure_window(window, &changes)?;
        Ok(())
    }

    /// Shows a window. The server knows it when this returns, so a plugin can use it through a
    /// connection of its own.
    pub(crate) fn show(&self, window: WindowId) -> Result<(), ReplyOrIdError> {
        self.connection.map_window(window)?.check()?;
        self.connection.sync()?;
        let mut settling = self.settling.borrow_mut();
        if let Some(settling) = settling.iter_mut().find(|new| new.window == window) {
            settling.until = Some(Instant::now() + SETTLE_TIME);
        }
        Ok(())
    }

    /// When [`Windows::take_events`] has to be called even if nothing happens.
    pub(crate) fn next_timer(&self) -> Option<Instant> {
        let settling = self.settling.borrow();
        settling.iter().filter_map(|new| new.until).min()
    }

    /// Lets the user resize the windows that have been shown for long enough.
    fn end_settling(&self) -> Result<(), ConnectionError> {
        let now = Instant::now();
        let mut settling = self.settling.borrow_mut();
        for new in settling.extract_if(.., |new| new.until.is_some_and(|until| until <= now)) {
            new.limits.set_normal_hints(&self.connection, new.window)?;
        }
        Ok(())
    }

    pub(crate) fn destroy(&self, window: WindowId) {
        self.settling
            .borrow_mut()
            .retain(|new| new.window != window);
        // Without a connection the window is gone already.
        let _ = self.connection.destroy_window(window);
        let _ = self.connection.sync();
    }

    /// Asks for every key press and release, also those a plugin's own window gets.
    fn watch_keys(&self) -> Result<(), ReplyOrIdError> {
        let connection = &self.connection;
        connection.xinput_xi_query_version(2, 1)?.reply()?;
        let root = connection.setup().roots[self.screen].root;
        let mask = xinput::EventMask {
            deviceid: xinput::Device::ALL_MASTER.into(),
            mask: vec![xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE],
        };
        connection.xinput_xi_select_events(root, &[mask])?.check()?;
        Ok(())
    }

    /// The window with the keyboard focus, then each window around it, up to the root.
    fn focus_chain(&self) -> Vec<WindowId> {
        let mut chain = Vec::new();
        let Ok(Ok(focus)) = self
            .connection
            .get_input_focus()
            .map(|cookie| cookie.reply())
        else {
            return chain;
        };
        let mut window = focus.focus;
        // 0 and 1 stand for no window and for whatever is under the pointer.
        while window > 1 {
            chain.push(window);
            let Ok(Ok(tree)) = self
                .connection
                .query_tree(window)
                .map(|cookie| cookie.reply())
            else {
                break;
            };
            window = tree.parent;
        }
        chain
    }

    fn key_event(&self, keycode: u32, pressed: bool) -> Option<WindowEvent> {
        Some(WindowEvent::Key {
            key: typing_key(keycode)?,
            pressed,
            focus: self.focus_chain(),
        })
    }

    /// What happened to the windows since the last call: of each window only the last size. Has
    /// to be called again before waiting, until it returns nothing, because an event may have
    /// been read already.
    pub(crate) fn take_events(&mut self) -> Vec<WindowEvent> {
        let mut events = Vec::new();
        if self.end_settling().is_err() || self.connection.flush().is_err() {
            return vec![WindowEvent::ConnectionLost];
        }
        loop {
            match self.connection.poll_for_event() {
                Ok(Some(Event::ConfigureNotify(event))) => {
                    let size = Size {
                        width: event.width.into(),
                        height: event.height.into(),
                    };
                    events.retain(|earlier| {
                        !matches!(earlier, WindowEvent::Resized { window, .. } if *window == event.window)
                    });
                    events.push(WindowEvent::Resized {
                        window: event.window,
                        size,
                    });
                }
                Ok(Some(Event::ClientMessage(event)))
                    if event.type_ == self.atoms.WM_PROTOCOLS
                        && event.data.as_data32()[0] == self.atoms.WM_DELETE_WINDOW =>
                {
                    events.push(WindowEvent::CloseRequested {
                        window: event.window,
                    });
                }
                Ok(Some(Event::XinputRawKeyPress(event))) => {
                    events.extend(self.key_event(event.detail, true));
                }
                Ok(Some(Event::XinputRawKeyRelease(event))) => {
                    events.extend(self.key_event(event.detail, false));
                }
                Ok(Some(Event::Error(error))) => {
                    tracing::warn!(?error, "the X server refused a request");
                }
                Ok(Some(_)) => {}
                Ok(None) => return events,
                Err(_) => return vec![WindowEvent::ConnectionLost],
            }
        }
    }
}

fn side(pixels: u32) -> i32 {
    pixels.clamp(1, MAX_SIDE).cast_signed()
}

fn size_limits(size: (i32, i32), hints: Option<ResizeHints>) -> WmSizeHints {
    let mut limits = WmSizeHints::new();
    let Some(hints) = hints else {
        limits.min_size = Some(size);
        limits.max_size = Some(size);
        return limits;
    };
    let largest = side(MAX_SIDE);
    let range = |resizable, fixed| {
        if resizable {
            (1, largest)
        } else {
            (fixed, fixed)
        }
    };
    let width = range(hints.horizontal, size.0);
    let height = range(hints.vertical, size.1);
    limits.min_size = Some((width.0, height.0));
    limits.max_size = Some((width.1, height.1));
    if let Some((width, height)) = hints.aspect
        && hints.horizontal
        && hints.vertical
    {
        let ratio = AspectRatio::new(side(width), side(height));
        limits.aspect = Some((ratio, ratio));
    }
    limits
}

/// The typing keyboard's letter for an X11 keycode (the evdev code plus 8).
fn typing_key(keycode: u32) -> Option<char> {
    Some(match keycode {
        25 => 'w',
        26 => 'e',
        28 => 't',
        29 => 'y',
        30 => 'u',
        32 => 'o',
        33 => 'p',
        38 => 'a',
        39 => 's',
        40 => 'd',
        41 => 'f',
        42 => 'g',
        43 => 'h',
        44 => 'j',
        45 => 'k',
        46 => 'l',
        47 => ';',
        52 => 'z',
        53 => 'x',
        _ => return None,
    })
}
