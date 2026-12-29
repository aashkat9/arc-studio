//! The `fd` fault: a pipe the host has to watch.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;

use clack_extensions::posix_fd::{FdFlags, HostPosixFd, PluginPosixFdImpl};
use clack_plugin::prelude::*;

use crate::{Fault, MainThread};

pub(crate) struct Pipe {
    reader: UnixStream,
    writer: UnixStream,
}

/// A pipe with something to read in it, if `fault` asks for one.
pub(crate) fn watch_pipe(
    host: &HostMainThreadHandle,
    fault: Fault,
) -> Result<Option<Pipe>, PluginError> {
    if fault != Fault::Fd {
        return Ok(None);
    }
    let (reader, mut writer) = UnixStream::pair()?;
    writer.write_all(b"x")?;
    host.shared()
        .get_extension::<HostPosixFd>()
        .ok_or(PluginError::Message("the host watches no descriptors"))?
        .register_fd(host, reader.as_raw_fd(), FdFlags::READ)?;
    Ok(Some(Pipe { reader, writer }))
}

impl PluginPosixFdImpl for MainThread<'_> {
    /// Sets the gain once and stops watching. A second call would set another gain.
    fn on_fd(&self, fd: RawFd, _flags: FdFlags) {
        let Some(pipe) = &self.pipe else {
            return;
        };
        let first = self.shared.gain_db() != -6.0;
        self.shared.set_param(0, if first { -6.0 } else { -40.0 });
        let _ = (&pipe.reader).read(&mut [0]);
        if let Some(host) = self.host.shared().get_extension::<HostPosixFd>() {
            let _ = host.unregister_fd(&self.host, fd);
        }
        let _ = (&pipe.writer).write_all(b"x");
    }
}
