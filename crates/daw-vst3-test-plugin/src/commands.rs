//! What a test asks a twin gain to do, as if a user had clicked in its window. It does it on
//! the plugin thread: from a timer of the factory's run loop on Linux, and from a Win32 timer
//! on Windows.
#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vst3::Steinberg::Vst::RestartFlags_;
use vst3::Steinberg::kResultOk;

use crate::handler::{self, HandlerCall};
use crate::{record, view};

/// The values of the newest twin gain's processor.
struct Target {
    gain: Arc<AtomicU64>,
    inverted: Arc<AtomicBool>,
}

static TARGET: Mutex<Option<Target>> = Mutex::new(None);
/// The commands, until they are all done.
static PENDING: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn remember(gain: &Arc<AtomicU64>, inverted: &Arc<AtomicBool>) {
    *TARGET.lock().unwrap_or_else(PoisonError::into_inner) = Some(Target {
        gain: gain.clone(),
        inverted: inverted.clone(),
    });
}

fn pending() -> Option<String> {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Does what the test asked for, if anything. Called on the plugin thread.
pub(crate) fn run() {
    // Not held meanwhile, as the commands call into the host.
    let Some(commands) = pending() else {
        return;
    };
    for command in commands.lines() {
        if perform(command).is_none() {
            record(format!("not a command: {command}"));
        }
    }
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

fn perform(command: &str) -> Option<()> {
    let mut words = command.split_whitespace();
    let name = words.next()?;
    let numbers: Vec<f64> = words.map(str::parse).collect::<Result<_, _>>().ok()?;
    let first = || numbers.first().copied();
    let second = || numbers.get(1).copied();
    let id = || first().map(|id| id as u32);
    let call = |call: HandlerCall, id: u32, value: f64| {
        (handler::call(call as u32, id, value) == kResultOk).then_some(())
    };
    let rescan = || {
        let flags = RestartFlags_::kParamValuesChanged as u32;
        call(HandlerCall::Restart, flags, 0.0)
    };
    match name {
        "begin" => call(HandlerCall::Begin, id()?, 0.0),
        "value" => call(HandlerCall::Perform, id()?, second()?),
        "end" => call(HandlerCall::End, id()?, 0.0),
        "preset" => {
            set_gain(first()?, true)?;
            rescan()
        }
        "silent" => set_gain(first()?, false),
        "rescan" => rescan(),
        "resize" => {
            let (width, height) = (first()? as i32, second()? as i32);
            (view::resize_newest(width, height) == kResultOk).then_some(())
        }
        _ => None,
    }
}

/// Changes the gain in both halves without a word to the host. A preset also flips the value no
/// parameter shows.
fn set_gain(value: f64, preset: bool) -> Option<()> {
    let target = TARGET.lock().unwrap_or_else(PoisonError::into_inner);
    let target = target.as_ref()?;
    target.gain.store(value.to_bits(), Ordering::SeqCst);
    if preset {
        target.inverted.store(true, Ordering::SeqCst);
    }
    handler::set_shown(0, value);
    Some(())
}

/// # Safety
///
/// `text` must be valid for `length` bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn ArcTestPerform(text: *const u8, length: usize) -> bool {
    // SAFETY: the caller's promise.
    let bytes = unsafe { std::slice::from_raw_parts(text, length) };
    let commands = String::from_utf8_lossy(bytes).into_owned();
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some(commands);
    // Windows has a timer of its own running while a twin with a window lives.
    #[cfg(target_os = "linux")]
    {
        crate::run_loop::run_on_plugin_thread(run)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[unsafe(no_mangle)]
extern "C" fn ArcTestPerformed() -> bool {
    pending().is_none()
}

/// A Win32 timer of the calling thread that performs the commands.
#[cfg(windows)]
pub(crate) struct CommandTimer(usize);

#[cfg(windows)]
impl CommandTimer {
    pub(crate) fn start() -> Self {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::SetTimer;

        unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
            run();
        }
        // SAFETY: a timer of the thread's queue, without a window.
        Self(unsafe { SetTimer(std::ptr::null_mut(), 0, 10, Some(tick)) })
    }
}

#[cfg(windows)]
impl Drop for CommandTimer {
    fn drop(&mut self) {
        // SAFETY: the timer was started without a window.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(std::ptr::null_mut(), self.0)
        };
    }
}
