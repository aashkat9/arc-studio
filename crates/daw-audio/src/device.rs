//! The sound card: opening its streams and keeping their threads in order.

pub(crate) mod backend;
#[cfg_attr(not(target_os = "linux"), path = "device/realtime_other.rs")]
mod realtime;
mod watchdog;
