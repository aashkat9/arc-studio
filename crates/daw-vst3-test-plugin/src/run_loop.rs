//! The plugin's side of `IRunLoop`: timers and a watched descriptor.
#![allow(unsafe_code, non_snake_case)]

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use vst3::Steinberg::Linux::{
    FileDescriptor, IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler,
    ITimerHandlerTrait,
};
use vst3::Steinberg::{FUnknown, kResultFalse, kResultOk};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

use crate::{Alive, gain_value, record};

/// The run loop of the factory's host object, with a reference of its own, never released.
static MODULE_LOOP: AtomicUsize = AtomicUsize::new(0);

struct Timer {
    name: &'static str,
    _alive: Alive,
}

impl Drop for Timer {
    fn drop(&mut self) {
        record(format!("{}Released", self.name));
    }
}

impl Class for Timer {
    type Interfaces = (ITimerHandler,);
}

impl ITimerHandlerTrait for Timer {
    unsafe fn onTimer(&self) {
        record(self.name);
    }
}

/// Registers a timer that records `name`, and never removes it.
pub(crate) fn start_timer(run_loop: ComRef<'_, IRunLoop>, name: &'static str) -> i32 {
    let timer = ComWrapper::new(Timer {
        name,
        _alive: Alive::new(),
    });
    let Some(handler) = timer.to_com_ptr::<ITimerHandler>() else {
        return kResultFalse;
    };
    // SAFETY: the handler is live, and the host takes a reference of its own.
    unsafe { run_loop.registerTimer(handler.as_ptr(), 10) }
}

fn module_loop<'a>() -> Option<ComRef<'a, IRunLoop>> {
    let pointer = MODULE_LOOP.load(Ordering::SeqCst) as *mut IRunLoop;
    // SAFETY: the reference taken in `remember_module_loop` is kept for good.
    unsafe { ComRef::from_raw(pointer) }
}

/// A timer that does its work and removes itself.
struct Once {
    work: fn(),
    /// The timer's own address, which `unregisterTimer` takes.
    own: AtomicUsize,
}

impl Class for Once {
    type Interfaces = (ITimerHandler,);
}

impl ITimerHandlerTrait for Once {
    unsafe fn onTimer(&self) {
        (self.work)();
        let own = self.own.load(Ordering::SeqCst) as *mut ITimerHandler;
        if let Some(run_loop) = module_loop() {
            // SAFETY: the host holds the handler while it calls it.
            unsafe { run_loop.unregisterTimer(own) };
        }
    }
}

/// Has the plugin thread call `work` once.
pub(crate) fn run_on_plugin_thread(work: fn()) -> bool {
    let once = ComWrapper::new(Once {
        work,
        own: AtomicUsize::new(0),
    });
    let (Some(handler), Some(run_loop)) = (once.to_com_ptr::<ITimerHandler>(), module_loop())
    else {
        return false;
    };
    once.own.store(handler.as_ptr() as usize, Ordering::SeqCst);
    // SAFETY: the handler is live, and the host takes a reference of its own.
    unsafe { run_loop.registerTimer(handler.as_ptr(), 1) == kResultOk }
}

/// Turns the gain down to -6 dB, or to -40 dB when it already is.
fn turn_down(gain: &AtomicU64) {
    let first = gain.load(Ordering::SeqCst) != gain_value(-6.0).to_bits();
    let db = if first { -6.0 } else { -40.0 };
    gain.store(gain_value(db).to_bits(), Ordering::SeqCst);
}

struct TurnDown {
    gain: Arc<AtomicU64>,
    _alive: Alive,
}

impl Class for TurnDown {
    type Interfaces = (ITimerHandler,);
}

impl ITimerHandlerTrait for TurnDown {
    unsafe fn onTimer(&self) {
        self.gain
            .store(gain_value(-6.0).to_bits(), Ordering::SeqCst);
    }
}

/// A watched pipe with something to read in it.
struct Pipe {
    gain: Arc<AtomicU64>,
    reader: UnixStream,
    writer: UnixStream,
    /// The handler's own address, which `unregisterEventHandler` takes.
    own: AtomicUsize,
    _alive: Alive,
}

impl Class for Pipe {
    type Interfaces = (IEventHandler,);
}

impl IEventHandlerTrait for Pipe {
    /// Turns the gain down once and stops watching. A second call would set another gain.
    unsafe fn onFDIsSet(&self, _: FileDescriptor) {
        turn_down(&self.gain);
        let _ = (&self.reader).read(&mut [0]);
        let own = self.own.load(Ordering::SeqCst) as *mut IEventHandler;
        if let Some(run_loop) = module_loop() {
            // SAFETY: the host holds the handler while it calls it.
            unsafe { run_loop.unregisterEventHandler(own) };
        }
        let _ = (&self.writer).write_all(b"x");
    }
}

/// What a twin registered with the factory's run loop, unregistered when dropped.
pub(crate) enum Registered {
    Timer(ComPtr<ITimerHandler>),
    Fd(ComPtr<IEventHandler>),
}

impl Registered {
    pub(crate) fn timer(gain: Arc<AtomicU64>) -> Option<Self> {
        let timer = ComWrapper::new(TurnDown {
            gain,
            _alive: Alive::new(),
        });
        let handler = timer.to_com_ptr::<ITimerHandler>()?;
        // SAFETY: the handler is live, and the host takes a reference of its own.
        unsafe { module_loop()?.registerTimer(handler.as_ptr(), 10) };
        Some(Self::Timer(handler))
    }

    pub(crate) fn pipe(gain: Arc<AtomicU64>) -> Option<Self> {
        let (reader, mut writer) = UnixStream::pair().ok()?;
        writer.write_all(b"x").ok()?;
        let fd = reader.as_raw_fd();
        let pipe = ComWrapper::new(Pipe {
            gain,
            reader,
            writer,
            own: AtomicUsize::new(0),
            _alive: Alive::new(),
        });
        let handler = pipe.to_com_ptr::<IEventHandler>()?;
        pipe.own.store(handler.as_ptr() as usize, Ordering::SeqCst);
        // SAFETY: as above, and the descriptor lives as long as the handler.
        unsafe { module_loop()?.registerEventHandler(handler.as_ptr(), fd) };
        Some(Self::Fd(handler))
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        let Some(run_loop) = module_loop() else {
            return;
        };
        // SAFETY: we hold a reference to the handler.
        unsafe {
            match self {
                Self::Timer(handler) => run_loop.unregisterTimer(handler.as_ptr()),
                Self::Fd(handler) => run_loop.unregisterEventHandler(handler.as_ptr()),
            };
        }
    }
}

/// Keeps the run loop that `context` offers, if it does.
///
/// # Safety
///
/// `context` must be null or a live object.
pub(crate) unsafe fn remember_module_loop(context: *mut FUnknown) {
    // SAFETY: the caller's promise.
    let found = unsafe { ComRef::from_raw(context) }.and_then(|context| context.cast::<IRunLoop>());
    if let Some(run_loop) = found {
        record("factory.runLoop");
        MODULE_LOOP.store(run_loop.into_raw() as usize, Ordering::SeqCst);
    }
}

/// Registers a timer through the factory's host object, as a plugin without a window does.
#[unsafe(no_mangle)]
extern "C" fn ArcTestModuleTimer() -> i32 {
    match module_loop() {
        Some(run_loop) => start_timer(run_loop, "module.timer"),
        None => kResultFalse,
    }
}
