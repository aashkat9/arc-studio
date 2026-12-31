//! What a CLAP plugin can call back into. Each call only fills in the request structs.

use std::rc::Rc;
use std::sync::Arc;

use clack_extensions::gui::{GuiSize, HostGui, HostGuiImpl};
use clack_extensions::latency::{HostLatency, HostLatencyImpl};
use clack_extensions::log::{HostLog, HostLogImpl, LogSeverity};
use clack_extensions::params::{
    HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags, ParamRescanFlags,
};
#[cfg(target_os = "linux")]
use clack_extensions::posix_fd::{FdFlags, HostPosixFd, HostPosixFdImpl};
use clack_extensions::state::{HostState, HostStateImpl};
use clack_extensions::tail::{HostTail, HostTailImpl};
use clack_extensions::thread_check::{HostThreadCheck, HostThreadCheckImpl};
use clack_extensions::timer::{HostTimer, HostTimerImpl, TimerId};
use clack_extensions::voice_info::{HostVoiceInfo, HostVoiceInfoImpl};
use clack_host::prelude::*;

#[cfg(target_os = "linux")]
use crate::platform::WatchedFd;
use crate::requests::{MainRequests, SharedRequests};
use crate::thread_role;

pub(crate) struct ArcHost;

impl HostHandlers for ArcHost {
    type Shared<'a> = ClapShared;
    type MainThread<'a> = ClapMain;
    type AudioProcessor<'a> = ClapAudio;

    fn declare_extensions(builder: &mut HostExtensions<Self>, _shared: &ClapShared) {
        builder
            .register::<HostGui>()
            .register::<HostLatency>()
            .register::<HostLog>()
            .register::<HostParams>()
            .register::<HostState>()
            .register::<HostTail>()
            .register::<HostThreadCheck>()
            .register::<HostTimer>()
            .register::<HostVoiceInfo>();
        #[cfg(target_os = "linux")]
        builder.register::<HostPosixFd>();
    }
}

pub(crate) struct ClapShared(pub(crate) Arc<SharedRequests>);

impl SharedHandler<'_> for ClapShared {
    fn request_restart(&self) {
        self.0.request_restart();
    }

    // A plugin is processed or flushed in every audio callback anyway.
    fn request_process(&self) {}

    fn request_callback(&self) {
        self.0.request_callback();
    }
}

impl HostLogImpl for ClapShared {
    fn log(&self, severity: LogSeverity, message: &str) {
        // Logging allocates and locks, which the audio thread must not.
        if thread_role::is_audio() {
            return;
        }
        match severity {
            LogSeverity::Debug => tracing::debug!(target: "plugin", "{message}"),
            LogSeverity::Info => tracing::info!(target: "plugin", "{message}"),
            LogSeverity::Warning => tracing::warn!(target: "plugin", "{message}"),
            _ => tracing::error!(target: "plugin", "{message}"),
        }
    }
}

impl HostThreadCheckImpl for ClapShared {
    fn is_main_thread(&self) -> bool {
        thread_role::is_plugin_main()
    }

    fn is_audio_thread(&self) -> bool {
        thread_role::is_audio()
    }
}

impl HostParamsImplShared for ClapShared {
    // A plugin is processed or flushed in every audio callback anyway.
    fn request_flush(&self) {}
}

impl HostGuiImpl for ClapShared {
    fn resize_hints_changed(&self) {
        self.0.editor.hints_changed();
        self.0.wake();
    }

    fn request_resize(&self, new_size: GuiSize) -> Result<(), HostError> {
        self.0.editor.resize(new_size.into());
        self.0.wake();
        Ok(())
    }

    /// An open editor is always shown, and only the user opens one.
    fn request_show(&self) -> Result<(), HostError> {
        Err(HostError::Message("only the user opens an editor"))
    }

    fn request_hide(&self) -> Result<(), HostError> {
        self.0.editor.hide();
        self.0.wake();
        Ok(())
    }

    fn closed(&self, _was_destroyed: bool) {
        self.0.editor.closed();
        self.0.wake();
    }
}

pub(crate) struct ClapMain(pub(crate) Rc<MainRequests>);

impl MainThreadHandler<'_> for ClapMain {}

impl HostTimerImpl for ClapMain {
    fn register_timer(&self, period_ms: u32) -> Result<TimerId, HostError> {
        Ok(TimerId(self.0.add_timer(period_ms)))
    }

    fn unregister_timer(&self, timer_id: TimerId) -> Result<(), HostError> {
        self.0.remove_timer(timer_id.0);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn watched(fd: i32, flags: FdFlags) -> WatchedFd {
    WatchedFd {
        fd,
        read: flags.contains(FdFlags::READ),
        write: flags.contains(FdFlags::WRITE),
    }
}

#[cfg(target_os = "linux")]
impl HostPosixFdImpl for ClapMain {
    fn register_fd(&self, fd: i32, flags: FdFlags) -> Result<(), HostError> {
        if fd < 0 {
            return Err(HostError::Message("not a file descriptor"));
        }
        self.0.watch_fd(watched(fd, flags));
        Ok(())
    }

    fn modify_fd(&self, fd: i32, flags: FdFlags) -> Result<(), HostError> {
        if !self.0.change_fd(watched(fd, flags)) {
            return Err(HostError::Message("the file descriptor is not registered"));
        }
        Ok(())
    }

    fn unregister_fd(&self, fd: i32) -> Result<(), HostError> {
        self.0.forget_fd(fd);
        Ok(())
    }
}

impl HostParamsImplMainThread for ClapMain {
    fn rescan(&self, flags: ParamRescanFlags) {
        if flags.intersects(ParamRescanFlags::VALUES | ParamRescanFlags::ALL) {
            self.0.request_rescan();
        }
    }

    fn clear(&self, _param_id: ClapId, _flags: ParamClearFlags) {}
}

impl HostStateImpl for ClapMain {
    fn mark_dirty(&self) {
        self.0.mark_dirty();
    }
}

impl HostVoiceInfoImpl for ClapMain {
    fn changed(&self) {
        self.0.change_note_support();
    }
}

impl HostLatencyImpl for ClapMain {
    // Allowed only during activation, after which the latency is read anyway.
    fn changed(&self) {}
}

#[derive(Default)]
pub(crate) struct ClapAudio {
    pub(crate) tail_changed: bool,
}

impl AudioProcessorHandler<'_> for ClapAudio {}

impl HostTailImpl for ClapAudio {
    fn changed(&mut self) {
        self.tail_changed = true;
    }
}
