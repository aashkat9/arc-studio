//! A VST3 library for the tests of `daw-vst3`. Its classes misbehave in chosen ways, and it
//! records the calls the host makes.
//!
//! [`install`] builds a bundle, and [`Probe`] reads what the loaded library saw. Every test
//! installs its own copy, so tests that run side by side share nothing.
// Enum constants are `u32` on Linux and `i32` on Windows, so each is cast to its field's type.
#![allow(clippy::unnecessary_cast)]

mod audio;
mod build;
mod commands;
mod controller;
mod effect;
mod factory;
mod handler;
mod messages;
mod probe;
#[cfg(target_os = "linux")]
mod run_loop;
mod state;
mod synth;
mod thread;
mod twin;
mod view;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

pub use build::{install, library};
pub use handler::HandlerCall;
pub use probe::Probe;
pub use twin::{CRASH_ENV, GESTURE_VALUE, gain_value, latency_value, preset};

/// The class IDs, as `daw-vst3` prints them.
macro_rules! class_ids {
    ($($(#[$doc:meta])* $name:ident = $number:literal;)*) => {
        $($(#[$doc])* pub const $name: &str = concat!("415243415445535400000000000000", $number);)*
    };
}
class_ids! {
    /// An effect with a separate controller, latency, a tail and three parameters.
    GAIN = "01";
    /// An instrument whose component and controller are one object.
    SYNTH = "02";
    /// `initialize` fails.
    FAILS_INIT = "03";
    /// `setBusArrangements` turns every bus off.
    RESETS_BUSES = "04";
    /// No bus is active by default, and the input refuses to be activated.
    QUIET_BUSES = "05";
    /// Names no controller.
    NO_CONTROLLER = "06";
    /// Names a controller whose `initialize` fails.
    BROKEN_CONTROLLER = "07";
    /// Stays mono.
    MONO = "08";
    /// `setActive(true)` fails.
    REFUSES_ACTIVE = "09";
    /// Reports impossible counts and text without an end.
    WILD_COUNTS = "0A";
    /// `setProcessing` is not implemented.
    NO_SET_PROCESSING = "0B";
    /// One extra bus each way, off by default. It writes to every channel it is given.
    AUX_BUSES = "0C";
    /// Asks for no process context, but fails without a complete one.
    NEEDS_CONTEXT = "0D";
    /// Every block fails and leaves noise in the output.
    FAILS_PROCESS = "0E";
    /// Puts more into the output lists than they hold.
    OUTPUT_FLOOD = "0F";
    /// Marks its output silent but leaves noise in it.
    SILENT_FLAG = "10";
    /// Its controller counts its parameters only once 100 more blocks have run.
    WAITS_FOR_BLOCKS = "11";
    /// Its controller does what it is asked but answers `kResultFalse`.
    FALSE_RESULTS = "12";
    /// `setState` returns `kResultFalse`.
    REFUSES_STATE = "13";
    /// Sends messages and calls the handler from inside `process`.
    CALLS_FROM_AUDIO = "14";
    /// Sends more messages from `process` than a host holds, and ones it must refuse.
    MESSAGE_FLOOD = "15";
    /// Aborts the process in `initialize`.
    CRASHES = "16";
    /// Behaves as the CLAP test gain does: -60 to 12 dB, a delay it reports, a tail, a meter.
    TWIN_GAIN = "17";
    /// Behaves as the CLAP test synth does.
    TWIN_SYNTH = "18";
    /// A twin gain that outputs NaN.
    TWIN_NAN = "19";
    /// A twin gain that changes 1,000 parameters in every block.
    TWIN_FLOOD = "1A";
    /// A twin gain that takes a second to activate.
    TWIN_SLOW = "1B";
    /// A twin gain that asks for a restart in every block.
    TWIN_RESTART_LOOP = "1C";
    /// A twin gain that aborts while activating.
    TWIN_CRASH_ACTIVATE = "1D";
    /// A twin gain that aborts in the first block.
    TWIN_CRASH_PROCESS = "1E";
    /// A twin gain that flips a value no parameter shows once it is set to -12 dB.
    TWIN_SELF_EDIT = "1F";
    /// A twin gain that never finishes saving its state.
    TWIN_HANG_SAVE = "20";
    /// A twin gain that keeps the CPU busy for half a second in every block.
    TWIN_BURN = "21";
    /// A twin gain that answers every block with an error.
    TWIN_ERRORS = "22";
    /// A twin gain that never finishes activating.
    TWIN_HANG_ACTIVATE = "23";
    /// A twin gain that refuses to start processing the first time.
    TWIN_REFUSES_ONCE = "24";
    /// A twin gain with a window of 400 by 300.
    TWIN_EDITOR = "25";
    /// Its window cannot be resized.
    TWIN_EDITOR_FIXED = "26";
    /// Its window has no size until it is attached.
    TWIN_EDITOR_LATE_SIZE = "27";
    /// Its window refuses the frame and the scale.
    TWIN_EDITOR_REFUSES = "28";
    /// Its window cannot be attached.
    TWIN_EDITOR_ATTACH_FAILS = "29";
    /// Its window asks for a new size from inside `attached` and from inside `onSize`.
    TWIN_EDITOR_RESIZES = "2A";
    /// Its window starts a timer and never removes it.
    TWIN_EDITOR_LEAVES_TIMERS = "2B";
    /// A twin gain that turns itself down to -6 dB from a timer of the factory's run loop. Linux.
    TWIN_TIMER = "2C";
    /// A twin gain that turns itself down once told about a file descriptor it registered with
    /// the factory's run loop, and stops watching it. Linux.
    TWIN_FD = "2D";
    /// "Side Input": a stereo effect with a stereo side input, which is all it puts out.
    SIDE_INPUT = "2E";
    /// "Side Input" with a mono side input.
    SIDE_INPUT_MONO = "2F";
    /// "Side Input" with a side input of four channels.
    SIDE_INPUT_QUAD = "30";
}

static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LIVE: AtomicUsize = AtomicUsize::new(0);

fn record(call: impl Into<String>) {
    CALLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(call.into());
}

/// Held by every component and controller, to count the ones not yet freed.
struct Alive;

impl Alive {
    fn new() -> Self {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}
