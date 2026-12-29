//! Sleeping in a message loop, woken through an event, and the top-level windows that plugins
//! put their editors in.
//!
//! The window procedure never calls a plugin and never touches an instance, because Windows may
//! call it in the middle of a call to a plugin. It only writes down what happened.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use daw_model::brand::APP_NAME;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WAIT_FAILED, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::OleInitialize;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
    SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE,
    IDC_ARROW, IsWindowVisible, KillTimer, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW,
    SIZE_MINIMIZED, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetTimer, SetWindowLongW, SetWindowPos, ShowWindow, TranslateMessage, WM_CLOSE,
    WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_SIZE, WM_TIMER, WNDCLASSEXW,
    WS_CLIPCHILDREN, WS_MAXIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_THICKFRAME, WS_VISIBLE,
};

use super::{FdEvent, ResizeHints, Size, WatchedFd, WindowEvent};

/// The dots per inch that count as a scale of 1.
const BASE_DPI: u32 = 96;
/// The largest side a window message can carry.
const MAX_SIDE: u32 = i16::MAX as u32;
const STYLE: u32 = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
/// What lets the user resize a window.
const RESIZABLE: u32 = WS_THICKFRAME | WS_MAXIMIZEBOX;
/// Messages handled before the thread looks at its other work again.
const MAX_MESSAGES: usize = 256;
/// The timer that keeps the thread working while the user drags a window.
const DRAG_TIMER: usize = 1;
const DRAG_TIMER_MS: u32 = 10;

/// The window's handle as a number.
pub(crate) type WindowId = isize;

thread_local! {
    /// What the window procedure saw since [`Windows::take_events`].
    static EVENTS: RefCell<Vec<WindowEvent>> = const { RefCell::new(Vec::new()) };
}

/// Ends the current or the next [`Waiter::wait`]. The default one wakes nobody.
#[derive(Debug, Clone, Default)]
pub(crate) struct Waker(Option<Arc<OwnedHandle>>);

impl Waker {
    /// One system call that never blocks or allocates, so it is fine from the audio thread.
    pub(crate) fn wake(&self) {
        if let Some(event) = &self.0 {
            // SAFETY: the handle is an event and stays open as long as `event`.
            unsafe { SetEvent(event.as_raw_handle()) };
        }
    }
}

pub(crate) struct Waiter {
    event: Arc<OwnedHandle>,
}

impl Waiter {
    /// Has to be called by the thread that will wait. Sets that thread up for windows.
    pub(crate) fn new() -> io::Result<(Self, Waker)> {
        // SAFETY: neither call takes memory from here. `OleInitialize` is never undone, because
        // the thread runs as long as the program.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            // For the file dialogs and the drag and drop of plugins.
            let result = OleInitialize(null());
            if result < 0 {
                tracing::warn!(result, "plugins cannot use OLE");
            }
        }
        // SAFETY: null is allowed for the attributes and the name. The event resets itself when a
        // wait ends because of it.
        let event = unsafe { CreateEventW(null(), 0, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle was just made, and nothing else owns it.
        let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        let waker = Waker(Some(Arc::clone(&event)));
        Ok((Self { event }, waker))
    }

    /// Sleeps until it is woken, `timeout` passes or a window gets a message. Handles the
    /// messages of all windows, the plugins' too. It may also return early for no reason.
    pub(crate) fn wait(
        &mut self,
        timeout: Option<Duration>,
        _fds: &[WatchedFd],
    ) -> Vec<(usize, FdEvent)> {
        let handle = self.event.as_raw_handle();
        // SAFETY: `handle` points to one open handle for the whole call.
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(
                1,
                &raw const handle,
                milliseconds(timeout),
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if result == WAIT_FAILED {
            let error = io::Error::last_os_error();
            tracing::error!(%error, "the plugin thread could not wait");
            std::thread::sleep(Duration::from_millis(10));
        }
        handle_messages();
        Vec::new()
    }
}

/// Rounded up, so that a timer is due when the wait ends.
fn milliseconds(timeout: Option<Duration>) -> u32 {
    let Some(timeout) = timeout else {
        return INFINITE;
    };
    u32::try_from(timeout.as_nanos().div_ceil(1_000_000)).map_or(INFINITE - 1, |ms| {
        // The largest number means forever.
        ms.min(INFINITE - 1)
    })
}

/// Stops after [`MAX_MESSAGES`]: a window that never finishes painting sends them without end.
fn handle_messages() {
    let mut message = MSG::default();
    for _ in 0..MAX_MESSAGES {
        // SAFETY: `message` can be written to for the whole call. A null window means every
        // window of this thread.
        let found = unsafe { PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) };
        if found == 0 {
            return;
        }
        // SAFETY: `message` was filled in by `PeekMessageW`. Nothing of ours is borrowed here, so
        // the window procedures may do what they like.
        unsafe {
            TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

/// Lets the thread that called [`Windows::connect`] make windows.
pub(crate) struct Windows {
    class: *const u16,
}

impl Windows {
    /// # Errors
    ///
    /// Fails when the system refuses the window class.
    pub(crate) fn connect() -> io::Result<Self> {
        static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
        let name = CLASS
            .get_or_init(|| wide(&format!("{APP_NAME} plugin window")))
            .as_ptr();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            // SAFETY: null means the program itself.
            hInstance: unsafe { GetModuleHandleW(null()) },
            // SAFETY: null and a system cursor's number are what the call takes.
            hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
            // SAFETY: the number of a stock object, which needs no freeing.
            hbrBackground: unsafe { GetStockObject(BLACK_BRUSH) },
            lpszClassName: name,
            ..WNDCLASSEXW::default()
        };
        // SAFETY: `class` is filled in, its name lives as long as the program and ends in a NUL,
        // and the procedure has the signature the system calls it with.
        if unsafe { RegisterClassExW(&raw const class) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { class: name })
    }

    /// Nothing: [`Waiter::wait`] looks at the windows itself.
    pub(crate) fn watched_fd(&self) -> Option<WatchedFd> {
        None
    }

    /// Windows needs no calls on time.
    pub(crate) fn next_timer(&self) -> Option<Instant> {
        None
    }

    /// The scale of the display the window is on.
    pub(crate) fn scale(&self, window: WindowId) -> f64 {
        f64::from(dpi(window)) / f64::from(BASE_DPI)
    }

    /// Makes a window that is not shown yet.
    pub(crate) fn create(&self, title: &str) -> io::Result<WindowId> {
        let title = wide(title);
        // SAFETY: both texts end in a NUL and live through the call, and the class is registered.
        let window = unsafe {
            CreateWindowExW(
                0,
                self.class,
                title.as_ptr(),
                STYLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(window as WindowId)
    }

    /// Sizes a window's inside. The user can resize it only with `hints`.
    pub(crate) fn resize(
        &self,
        window: WindowId,
        size: Size,
        hints: Option<ResizeHints>,
    ) -> io::Result<()> {
        let mut style = if hints.is_some() {
            STYLE
        } else {
            STYLE & !RESIZABLE
        };
        // SAFETY: any number is fine: a window that is gone is an error, not a fault.
        if unsafe { IsWindowVisible(window as HWND) } != 0 {
            style |= WS_VISIBLE;
        }
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: side(size.width),
            bottom: side(size.height),
        };
        // SAFETY: `outer` can be written to for the whole call.
        if unsafe { AdjustWindowRectExForDpi(&raw mut outer, style, 0, 0, dpi(window)) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above, a window that is gone is an error.
        let done = unsafe {
            SetWindowLongW(window as HWND, GWL_STYLE, style.cast_signed());
            SetWindowPos(
                window as HWND,
                null_mut(),
                0,
                0,
                outer.right - outer.left,
                outer.bottom - outer.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn show(&self, window: WindowId) -> io::Result<()> {
        // SAFETY: a window that is gone is not a fault. The result only says whether it was
        // visible before.
        unsafe { ShowWindow(window as HWND, SW_SHOW) };
        Ok(())
    }

    pub(crate) fn destroy(&self, window: WindowId) {
        // SAFETY: this thread made the window, and a window that is gone is not a fault.
        unsafe { DestroyWindow(window as HWND) };
        // What it still had to say belongs to nobody.
        EVENTS.with_borrow_mut(|events| events.retain(|event| event.window() != window));
    }

    /// What happened to the windows since the last call: of each window only the last size.
    pub(crate) fn take_events(&mut self) -> Vec<WindowEvent> {
        EVENTS.take()
    }
}

fn dpi(window: WindowId) -> u32 {
    // SAFETY: a window that is gone gives 0.
    match unsafe { GetDpiForWindow(window as HWND) } {
        0 => BASE_DPI,
        dpi => dpi,
    }
}

fn side(pixels: u32) -> i32 {
    pixels.clamp(1, MAX_SIDE).cast_signed()
}

/// UTF-16 with a NUL at the end, and none before it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .filter(|&unit| unit != 0)
        .chain([0])
        .collect()
}

fn note(event: WindowEvent) {
    EVENTS.with_borrow_mut(|events| {
        if let WindowEvent::Resized { window, .. } = event {
            events.retain(|earlier| {
                !matches!(earlier, WindowEvent::Resized { window: earlier, .. } if *earlier == window)
            });
        }
        events.push(event);
    });
}

/// Windows runs its own loop while the user drags a window. The timer it still serves keeps the
/// plugins' timers, callbacks and closed nodes from waiting for the end of that.
///
/// # Safety
///
/// Only for the system to call, with a window of the class this is registered for.
unsafe extern "system" fn window_procedure(
    handle: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let window = handle as WindowId;
    match message {
        // `Editor` destroys the window, after the editor in it.
        WM_CLOSE => {
            note(WindowEvent::CloseRequested { window });
            return 0;
        }
        // A minimized window has no size worth telling.
        WM_SIZE if wparam != SIZE_MINIMIZED as usize => {
            let size = Size {
                width: lparam as u32 & 0xFFFF,
                height: lparam as u32 >> 16,
            };
            note(WindowEvent::Resized { window, size });
        }
        WM_DPICHANGED => {
            // SAFETY: with this message `lparam` points to the place the window should take,
            // for as long as the call lasts.
            let place = unsafe { *(lparam as *const RECT) };
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: the window exists, because it is getting a message.
            unsafe { SetWindowPos(handle, null_mut(), place.left, place.top, 0, 0, flags) };
            note(WindowEvent::ScaleChanged { window });
            return 0;
        }
        WM_ENTERSIZEMOVE => {
            // SAFETY: the window exists, and without a function the timer sends `WM_TIMER`.
            unsafe { SetTimer(handle, DRAG_TIMER, DRAG_TIMER_MS, None) };
        }
        WM_EXITSIZEMOVE => {
            // SAFETY: the window exists, and a missing timer is not a fault.
            unsafe { KillTimer(handle, DRAG_TIMER) };
            note(WindowEvent::DragEnded { window });
        }
        WM_TIMER if wparam == DRAG_TIMER => {
            crate::host::work_while_dragging();
            return 0;
        }
        _ => {}
    }
    // SAFETY: these are the arguments the system passed in.
    unsafe { DefWindowProcW(handle, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_wake_ends_the_next_wait() {
        let (mut waiter, waker) = Waiter::new().unwrap();
        let started = Instant::now();
        waker.wake();
        waiter.wait(Some(Duration::from_secs(30)), &[]);
        std::thread::spawn(move || waker.wake()).join().unwrap();
        waiter.wait(Some(Duration::from_secs(30)), &[]);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_wait_ends_after_its_time_and_not_before() {
        assert_eq!(milliseconds(Some(Duration::from_micros(10_100))), 11);
        assert_eq!(milliseconds(Some(Duration::MAX)), INFINITE - 1);
        assert_eq!(milliseconds(None), INFINITE);
    }
}
