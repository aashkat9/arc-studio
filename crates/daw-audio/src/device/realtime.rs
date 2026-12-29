//! Makes the audio threads realtime, and keeps the CPU limit that can come with it from ending
//! the program.
//!
//! The priority is set directly where the user may do that. Otherwise it comes from rtkit, which
//! wants a limit on how long such a thread computes without sleeping. rtkit's helper sets the
//! soft one to 50 ms, and going over it kills the process by default. The hard one is 200 ms,
//! holds for the whole process and cannot be raised again. Wine inherits it and dies loading a
//! Windows plugin, which is why rtkit is only the fallback.
#![expect(unsafe_code, reason = "signals and thread priorities need libc")]

use std::sync::{Mutex, Once, OnceLock, PoisonError};

use audio_thread_priority::{RtPriorityThreadInfo, get_current_thread_info};
use cpal::traits::DeviceTrait;

/// The priority cpal and rtkit use.
const PRIORITY: libc::c_int = 10;

/// Lets a callback run longer than one buffer. That is a dropout, not a reason to die.
pub(crate) fn ignore_soft_limit() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: ignoring a signal installs no code that could run at a bad moment.
        let earlier = unsafe { libc::signal(libc::SIGXCPU, libc::SIG_IGN) };
        if earlier == libc::SIG_ERR {
            let error = std::io::Error::last_os_error();
            tracing::warn!(%error, "a slow audio callback may end the program");
        }
    });
}

/// Whether the callback thread of this device should be realtime. cpal's own rule for ALSA:
/// anything but raw hardware can spin or wait on a sound server.
pub(crate) fn may_be_realtime(device: &cpal::Device) -> bool {
    device
        .id()
        .is_ok_and(|id| is_realtime_device(id.host(), id.id()))
}

fn is_realtime_device(host: cpal::HostId, device: &str) -> bool {
    host == cpal::HostId::PipeWire || (host == cpal::HostId::Alsa && device.starts_with("hw:"))
}

/// The thread a stream calls back on, once it has.
#[derive(Default)]
pub(crate) struct CallbackThread {
    noted: OnceLock<NotedThread>,
    /// Set by the first promotion or demotion, after which there is no promotion. Held while the
    /// priority changes, so a demotion waits for a promotion under way and has the last word.
    /// The audio thread never takes it.
    priority_decided: Mutex<bool>,
}

struct NotedThread {
    id: libc::pid_t,
    /// What rtkit needs to know.
    info: Option<RtPriorityThreadInfo>,
}

impl CallbackThread {
    /// Called from each callback. Only the first one costs system calls.
    pub(crate) fn note_current(&self) {
        self.noted.get_or_init(|| NotedThread {
            // SAFETY: it only returns a number.
            id: unsafe { libc::gettid() },
            info: get_current_thread_info().ok(),
        });
    }

    /// Makes the thread realtime, once it has been noted. It may block on D-Bus, so it is not
    /// for the thread itself.
    pub(crate) fn promote(&self) {
        let Some(noted) = self.noted.get() else {
            return;
        };
        let mut priority_decided = self
            .priority_decided
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *priority_decided {
            return;
        }
        *priority_decided = true;

        // Threads and processes started by this one must not inherit the priority.
        let policy = libc::SCHED_RR | libc::SCHED_RESET_ON_FORK;
        let priority = libc::sched_param {
            sched_priority: PRIORITY,
        };
        // SAFETY: `priority` outlives the call. A thread that is gone is an error, not a fault.
        if unsafe { libc::sched_setscheduler(noted.id, policy, &raw const priority) } == 0 {
            return;
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EPERM) {
            tracing::warn!(%error, "the audio thread is not realtime");
            return;
        }
        let Some(info) = noted.info else {
            tracing::warn!(%error, "the audio thread is not realtime");
            return;
        };
        // With 0 frames the soft limit is 50 ms at any sample rate.
        if let Err(error) = audio_thread_priority::promote_thread_to_real_time(info, 0, 48_000) {
            tracing::warn!(%error, "the audio thread is not realtime");
        }
    }

    /// Takes the thread's realtime priority away, and the limits with it. For just before the
    /// stream stops: PipeWire then walks the whole heap on this thread, which can take longer
    /// than the hard limit. A later [`Self::promote`] does nothing.
    pub(crate) fn demote(&self) {
        let mut priority_decided = self
            .priority_decided
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *priority_decided = true;
        let Some(noted) = self.noted.get() else {
            return;
        };
        // rtkit sets the flag, and only a privileged process may clear it.
        let policy = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
        let priority = libc::sched_param { sched_priority: 0 };
        // SAFETY: `priority` outlives the call. A thread that is gone is an error, not a fault.
        if unsafe { libc::sched_setscheduler(noted.id, policy, &raw const priority) } != 0 {
            let error = std::io::Error::last_os_error();
            tracing::debug!(%error, "could not lower the audio thread's priority");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_over_the_soft_limit_does_not_end_the_program() {
        ignore_soft_limit();

        // SAFETY: the signal is ignored. If it were not, this test would end here.
        assert_eq!(unsafe { libc::raise(libc::SIGXCPU) }, 0);
    }

    /// Tried on a thread of its own, which ends with whatever it was given.
    fn may_set_priority() -> bool {
        std::thread::spawn(|| {
            let priority = libc::sched_param {
                sched_priority: PRIORITY,
            };
            // SAFETY: `priority` outlives the call, and 0 is the calling thread.
            unsafe { libc::sched_setscheduler(0, libc::SCHED_RR, &raw const priority) == 0 }
        })
        .join()
        .unwrap()
    }

    fn current_policy() -> libc::c_int {
        // SAFETY: it only returns a number.
        let policy = unsafe { libc::sched_getscheduler(0) };
        policy & !libc::SCHED_RESET_ON_FORK
    }

    fn realtime_time_limit() -> (libc::rlim_t, libc::rlim_t) {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is valid for the call to write to.
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &raw mut limit) },
            0
        );
        (limit.rlim_cur, limit.rlim_max)
    }

    #[test]
    fn a_promoted_thread_is_realtime_without_a_cpu_limit() {
        // Without this, promoting would go to rtkit and limit the test process.
        if !may_set_priority() {
            eprintln!("skipped: this user may not make threads realtime");
            return;
        }
        std::thread::spawn(|| {
            let thread = CallbackThread::default();
            thread.note_current();
            let limit = realtime_time_limit();

            std::thread::scope(|scope| {
                scope.spawn(|| thread.promote());
            });

            assert_eq!(current_policy(), libc::SCHED_RR);
            assert_eq!(realtime_time_limit(), limit);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_demoted_thread_is_not_promoted_again() {
        if !may_set_priority() {
            eprintln!("skipped: this user may not make threads realtime");
            return;
        }
        std::thread::spawn(|| {
            let thread = CallbackThread::default();
            thread.note_current();

            // The watchdog can demote a thread before it got to promote it.
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    thread.demote();
                    thread.promote();
                });
            });

            assert_eq!(current_policy(), libc::SCHED_OTHER);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn only_pipewire_and_raw_alsa_hardware_are_promoted() {
        let cases = [
            (
                cpal::HostId::PipeWire,
                "alsa_output.pci.analog-stereo",
                true,
            ),
            (cpal::HostId::PipeWire, "default", true),
            (cpal::HostId::Alsa, "hw:CARD=PCH,DEV=0", true),
            (cpal::HostId::Alsa, "hw:0,0", true),
            (cpal::HostId::Alsa, "plughw:CARD=PCH,DEV=0", false),
            (cpal::HostId::Alsa, "sysdefault:CARD=PCH", false),
            (cpal::HostId::Alsa, "default", false),
            (cpal::HostId::Alsa, "pipewire", false),
            (cpal::HostId::Alsa, "pulse", false),
            (cpal::HostId::Alsa, "null", false),
        ];

        for (host, device, promoted) in cases {
            assert_eq!(
                is_realtime_device(host, device),
                promoted,
                "{host} {device}"
            );
        }
    }

    #[test]
    fn a_demoted_thread_is_not_realtime() {
        let realtime = libc::sched_param { sched_priority: 1 };
        let policy = libc::SCHED_RR | libc::SCHED_RESET_ON_FORK;
        std::thread::spawn(move || {
            // SAFETY: `realtime` outlives the call, and 0 is the calling thread.
            if unsafe { libc::sched_setscheduler(0, policy, &raw const realtime) } != 0 {
                eprintln!("skipped: this user may not make threads realtime");
                return;
            }
            let thread = CallbackThread::default();
            thread.note_current();

            std::thread::scope(|scope| {
                scope.spawn(|| thread.demote());
            });

            // SAFETY: it only returns a number.
            let policy = unsafe { libc::sched_getscheduler(0) };
            assert_eq!(policy & !libc::SCHED_RESET_ON_FORK, libc::SCHED_OTHER);
        })
        .join()
        .unwrap();
    }
}
