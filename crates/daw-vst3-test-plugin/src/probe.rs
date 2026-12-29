//! The test's view into the loaded library. The host and the test are in one process, so
//! opening the same file again gives the same statics.
#![allow(unsafe_code)]

use std::any::Any;
use std::ffi::c_void;
use std::io;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use libloading::Library;

use crate::build::inner_library;
use crate::handler::{self, HandlerCall, MAPPED_CONTROLLER};
use crate::{CALLS, LIVE};

/// Writes the recorded calls, one per line, and forgets them. Returns their length in bytes;
/// if that is over `capacity`, nothing is written or forgotten.
///
/// # Safety
///
/// `buffer` must be valid for `capacity` bytes.
#[unsafe(no_mangle)]
unsafe extern "C" fn ArcTestTakeCalls(buffer: *mut u8, capacity: usize) -> usize {
    let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    let text = calls.join("\n");
    if text.len() <= capacity {
        // SAFETY: the caller gave `capacity` bytes, and the text fits.
        unsafe { buffer.copy_from_nonoverlapping(text.as_ptr(), text.len()) };
        calls.clear();
    }
    text.len()
}

#[unsafe(no_mangle)]
extern "C" fn ArcTestLiveObjects() -> usize {
    LIVE.load(Ordering::SeqCst)
}

#[unsafe(no_mangle)]
extern "C" fn ArcTestHandler(call: u32, id: u32, value: f64) -> i32 {
    handler::call(call, id, value)
}

#[unsafe(no_mangle)]
extern "C" fn ArcTestMapController(number: u32) {
    MAPPED_CONTROLLER.store(number, Ordering::SeqCst);
}

/// The same loaded library, seen by the test.
pub struct Probe {
    library: Library,
}

impl Probe {
    /// # Errors
    ///
    /// Returns the loader's error.
    pub fn open(bundle: &Path) -> io::Result<Self> {
        // SAFETY: the file is our own test library, whose initialisers do nothing.
        let library = unsafe { Library::new(inner_library(bundle)) }.map_err(io::Error::other)?;
        Ok(Self { library })
    }

    /// Components and controllers not yet freed.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    #[must_use]
    pub fn live_objects(&self) -> usize {
        // SAFETY: the symbol has this signature.
        unsafe {
            let count = self
                .library
                .get::<extern "C" fn() -> usize>(b"ArcTestLiveObjects")
                .expect("the test plugin exports its counter");
            count()
        }
    }

    /// Calls the handler of the newest controller from this thread, and returns the host's
    /// `tresult`.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    pub fn handler(&self, call: HandlerCall, id: u32, value: f64) -> i32 {
        // SAFETY: the symbol has this signature.
        unsafe {
            let handler = self
                .library
                .get::<extern "C" fn(u32, u32, f64) -> i32>(b"ArcTestHandler")
                .expect("the test plugin exports its handler calls");
            handler(call as u32, id, value)
        }
    }

    /// Runs `work` on a thread that Rust did not start, and waits for it.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin or no thread starts, and passes on a panic
    /// of `work`.
    pub fn on_foreign_thread(&self, work: impl FnOnce() + Send) {
        type Run = unsafe extern "C" fn(*mut c_void);
        struct Job<F> {
            work: Option<F>,
            panic: Option<Box<dyn Any + Send>>,
        }
        unsafe extern "C" fn run<F: FnOnce()>(data: *mut c_void) {
            // SAFETY: `data` is the `Job<F>` below, which nothing else touches meanwhile.
            let job = unsafe { &mut *data.cast::<Job<F>>() };
            if let Some(work) = job.work.take() {
                job.panic = std::panic::catch_unwind(AssertUnwindSafe(work)).err();
            }
        }
        fn start<F: FnOnce() + Send>(library: &Library, job: &mut Job<F>) -> bool {
            // SAFETY: the symbol has this signature. `work` may run on another thread, and the
            // job outlives the call, which waits for the thread.
            unsafe {
                let start = library
                    .get::<unsafe extern "C" fn(Run, *mut c_void) -> bool>(
                        b"ArcTestOnForeignThread",
                    )
                    .expect("the test plugin starts threads");
                start(run::<F>, std::ptr::from_mut(job).cast())
            }
        }

        let mut job = Job {
            work: Some(work),
            panic: None,
        };
        assert!(start(&self.library, &mut job), "no thread started");
        if let Some(panic) = job.panic {
            std::panic::resume_unwind(panic);
        }
    }

    /// Asks the frame of the newest view for a new size from this thread, and returns the host's
    /// `tresult`.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    pub fn resize_view(&self, width: i32, height: i32) -> i32 {
        // SAFETY: the symbol has this signature.
        unsafe {
            let resize = self
                .library
                .get::<extern "C" fn(i32, i32) -> i32>(b"ArcTestResizeView")
                .expect("the test plugin exports its view calls");
            resize(width, height)
        }
    }

    /// Has the newest twin gain with a window do something, as `daw-clap-test-plugin` does from
    /// its window, on the plugin thread. One command to a line: `begin ID`, `value ID VALUE`
    /// and `end ID` call the handler, `preset VALUE` changes the gain and the hidden value,
    /// `silent VALUE` changes the gain and tells nobody, `rescan` only says so, and `resize
    /// WIDTH HEIGHT` asks for another size.
    ///
    /// # Errors
    ///
    /// Returns an error when the plugin does not take the commands.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    pub fn perform(&self, commands: &str) -> io::Result<()> {
        // SAFETY: the symbols have these signatures, and the text has the length given.
        let done = unsafe {
            let perform = self
                .library
                .get::<unsafe extern "C" fn(*const u8, usize) -> bool>(b"ArcTestPerform")
                .expect("the test plugin exports its commands");
            if !perform(commands.as_ptr(), commands.len()) {
                return Err(io::Error::other("the host offers the plugin no timer"));
            }
            self.library
                .get::<extern "C" fn() -> bool>(b"ArcTestPerformed")
                .expect("the test plugin exports its commands")
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            if Instant::now() > deadline {
                return Err(io::Error::other("the plugin did not take the commands"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    /// Registers a timer through the factory's host object, which records `module.timer`, and
    /// returns the host's `tresult`.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    #[cfg(target_os = "linux")]
    pub fn module_timer(&self) -> i32 {
        // SAFETY: the symbol has this signature.
        unsafe {
            let start = self
                .library
                .get::<extern "C" fn() -> i32>(b"ArcTestModuleTimer")
                .expect("the test plugin exports its module timer");
            start()
        }
    }

    /// Changes which controller number the synth maps. The host is not told.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    pub fn map_controller(&self, number: u32) {
        // SAFETY: the symbol has this signature.
        unsafe {
            let map = self
                .library
                .get::<extern "C" fn(u32)>(b"ArcTestMapController")
                .expect("the test plugin exports its MIDI map");
            map(number);
        }
    }

    /// The calls since the last time, such as `component.initialize`.
    ///
    /// # Panics
    ///
    /// Panics if the library is not the test plugin.
    #[must_use]
    pub fn take_calls(&self) -> Vec<String> {
        let mut buffer = vec![0_u8; 4096];
        loop {
            // SAFETY: the symbol has this signature, and the buffer has the length given.
            let length = unsafe {
                let take = self
                    .library
                    .get::<unsafe extern "C" fn(*mut u8, usize) -> usize>(b"ArcTestTakeCalls")
                    .expect("the test plugin exports its calls");
                take(buffer.as_mut_ptr(), buffer.len())
            };
            if length <= buffer.len() {
                return String::from_utf8_lossy(&buffer[..length])
                    .lines()
                    .map(str::to_owned)
                    .collect();
            }
            buffer.resize(length, 0);
        }
    }
}
