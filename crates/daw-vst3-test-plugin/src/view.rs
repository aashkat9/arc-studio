//! The window of a twin gain with an editor. It draws nothing and records the calls it gets.
#![allow(unsafe_code, non_snake_case)]

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

use crate::{Alive, record};

/// What a view does differently.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewKind {
    Plain,
    /// It cannot be resized.
    Fixed,
    /// It has no size until it is attached.
    LateSize,
    /// It refuses the frame and the scale.
    Refuses,
    AttachFails,
    /// Asks for a new size from inside `attached`, and again from inside `onSize`.
    Resizes,
    /// Starts a timer of its frame's run loop, on Linux, and never removes it.
    LeavesTimers,
}

const SIZE: (i32, i32) = (400, 300);
const SMALLEST: (i32, i32) = (200, 100);

/// The newest view and its frame, as addresses, for the calls a test makes.
static NEWEST: Mutex<Option<(usize, usize)>> = Mutex::new(None);

fn newest() -> Option<(usize, usize)> {
    *NEWEST.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_newest(value: Option<(usize, usize)>) {
    *NEWEST.lock().unwrap_or_else(PoisonError::into_inner) = value;
}

fn rect(width: i32, height: i32) -> ViewRect {
    ViewRect {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    }
}

/// Calls `resizeView` of `frame` for `view`, on this thread.
///
/// # Safety
///
/// Both must be live, or zero.
unsafe fn resize(view: usize, frame: usize, width: i32, height: i32) -> tresult {
    let mut size = rect(width, height);
    // SAFETY: the caller's promise.
    unsafe {
        match ComRef::from_raw(frame as *mut IPlugFrame) {
            Some(frame) => frame.resizeView(view as *mut IPlugView, &mut size),
            None => kResultFalse,
        }
    }
}

/// The sizes the view takes are multiples of this.
const STEP: i32 = 10;

/// Asks the newest view's frame for a new size, from the calling thread.
pub(crate) fn resize_newest(width: i32, height: i32) -> tresult {
    match newest() {
        // SAFETY: the pair is forgotten when the view loses its frame or is freed.
        Some((view, frame)) => unsafe { resize(view, frame, width, height) },
        None => kResultFalse,
    }
}

#[unsafe(no_mangle)]
extern "C" fn ArcTestResizeView(width: i32, height: i32) -> i32 {
    resize_newest(width, height)
}

/// Whether the window `parent` of the host is there.
fn window_exists(parent: usize) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        // SAFETY: any number is fine.
        unsafe { IsWindow(parent as *mut c_void) != 0 }
    }
    #[cfg(target_os = "linux")]
    {
        use x11rb::protocol::xproto::ConnectionExt;
        let Ok(window) = u32::try_from(parent) else {
            return false;
        };
        let Ok((connection, _)) = x11rb::connect(None) else {
            return false;
        };
        let cookie = connection.get_window_attributes(window);
        cookie.is_ok_and(|cookie| cookie.reply().is_ok())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = parent;
        false
    }
}

struct View {
    kind: ViewKind,
    /// The view's own address, which `resizeView` takes.
    own: AtomicUsize,
    frame: Mutex<Option<ComPtr<IPlugFrame>>>,
    attached: AtomicBool,
    /// The window of the host it is in, if that was one.
    parent: AtomicUsize,
    size: Mutex<(i32, i32)>,
    _alive: Alive,
}

/// A new view, whose one reference is the caller's.
pub(crate) fn create(kind: ViewKind) -> *mut IPlugView {
    record("view.create");
    let view = ComWrapper::new(View {
        kind,
        own: AtomicUsize::new(0),
        frame: Mutex::new(None),
        attached: AtomicBool::new(false),
        parent: AtomicUsize::new(0),
        size: Mutex::new(SIZE),
        _alive: Alive::new(),
    });
    let Some(pointer) = view.to_com_ptr::<IPlugView>() else {
        return std::ptr::null_mut();
    };
    view.own.store(pointer.as_ptr() as usize, Ordering::SeqCst);
    pointer.into_raw()
}

impl View {
    fn frame_address(&self) -> usize {
        let frame = self.frame.lock().unwrap_or_else(PoisonError::into_inner);
        frame.as_ref().map_or(0, |frame| frame.as_ptr() as usize)
    }

    #[cfg(target_os = "linux")]
    fn start_timer(&self) {
        use vst3::Steinberg::Linux::IRunLoop;

        let frame = self
            .frame
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(run_loop) = frame.and_then(|frame| frame.cast::<IRunLoop>()) {
            crate::run_loop::start_timer(run_loop.as_com_ref(), "view.timer");
        }
    }

    /// Asks the frame for a new size, and records what it answers.
    fn ask_for(&self, width: i32, height: i32) {
        let (view, frame) = (self.own.load(Ordering::SeqCst), self.frame_address());
        // SAFETY: we hold a reference to the frame, and the view is this one.
        let result = unsafe { resize(view, frame, width, height) };
        let answer = if result == kResultOk { "ok" } else { "refused" };
        record(format!("view.asked {width}x{height} {answer}"));
    }
}

impl Drop for View {
    fn drop(&mut self) {
        set_newest(None);
        record("view.released");
    }
}

impl Class for View {
    type Interfaces = (IPlugView, IPlugViewContentScaleSupport);
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
        record("view.isPlatformTypeSupported");
        let ours: &CStr = if cfg!(windows) {
            c"HWND"
        } else {
            c"X11EmbedWindowID"
        };
        // SAFETY: the host gives a C string.
        if unsafe { CStr::from_ptr(kind) } == ours {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn attached(&self, parent: *mut c_void, _: FIDString) -> tresult {
        record(format!("view.attached {}", parent as usize));
        if self.kind == ViewKind::AttachFails {
            return kResultFalse;
        }
        self.attached.store(true, Ordering::SeqCst);
        // `daw-vst3` attaches to numbers that are no windows.
        if window_exists(parent as usize) {
            self.parent.store(parent as usize, Ordering::SeqCst);
        }
        if self.kind == ViewKind::Resizes {
            self.ask_for(500, 400);
        }
        #[cfg(target_os = "linux")]
        if self.kind == ViewKind::LeavesTimers {
            self.start_timer();
        }
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        record("view.removed");
        let parent = self.parent.swap(0, Ordering::SeqCst);
        if parent != 0 && !window_exists(parent) {
            record("view.windowGone");
        }
        self.attached.store(false, Ordering::SeqCst);
        kResultOk
    }

    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        record("view.getSize");
        if self.kind == ViewKind::LateSize && !self.attached.load(Ordering::SeqCst) {
            return kResultFalse;
        }
        let (width, height) = *self.size.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the host gives room for one rectangle.
        unsafe { *size = rect(width, height) };
        kResultOk
    }

    unsafe fn onSize(&self, new_size: *mut ViewRect) -> tresult {
        // SAFETY: the host gives one rectangle.
        let new = unsafe { *new_size };
        let (width, height) = (new.right - new.left, new.bottom - new.top);
        record(format!("view.onSize {width}x{height}"));
        *self.size.lock().unwrap_or_else(PoisonError::into_inner) = (width, height);
        if self.kind == ViewKind::Resizes {
            self.ask_for(600, 500);
        }
        kResultOk
    }

    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        record(if frame.is_null() {
            "view.clearFrame"
        } else {
            "view.setFrame"
        });
        if self.kind == ViewKind::Refuses {
            return kResultFalse;
        }
        // SAFETY: the host gives its frame, or null.
        let new = unsafe { ComRef::from_raw(frame) }.map(|frame| frame.to_com_ptr());
        let address = new.as_ref().map(|frame| frame.as_ptr() as usize);
        set_newest(address.map(|frame| (self.own.load(Ordering::SeqCst), frame)));
        let old = std::mem::replace(
            &mut *self.frame.lock().unwrap_or_else(PoisonError::into_inner),
            new,
        );
        // Released outside the lock, since releasing runs host code.
        drop(old);
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        if self.kind == ViewKind::Fixed {
            kResultFalse
        } else {
            kResultTrue
        }
    }

    unsafe fn checkSizeConstraint(&self, size: *mut ViewRect) -> tresult {
        // SAFETY: the host gives one rectangle, to correct.
        let size = unsafe { &mut *size };
        let width = (size.right - size.left).max(SMALLEST.0) / STEP * STEP;
        let height = (size.bottom - size.top).max(SMALLEST.1) / STEP * STEP;
        size.right = size.left.saturating_add(width);
        size.bottom = size.top.saturating_add(height);
        kResultOk
    }
}

impl IPlugViewContentScaleSupportTrait for View {
    unsafe fn setContentScaleFactor(&self, factor: f32) -> tresult {
        record(format!("view.setContentScaleFactor {factor}"));
        if self.kind == ViewKind::Refuses {
            kResultFalse
        } else {
            kResultOk
        }
    }
}
