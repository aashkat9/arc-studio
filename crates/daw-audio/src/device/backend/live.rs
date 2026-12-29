//! A running stream, and the input stream that feeds it.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, StreamTrait};

use super::config::choose_input_config;
use super::enumerate::select_input_device;
use super::{InputSetup, backend_error};
use crate::device::realtime::CallbackThread;
use crate::device::watchdog::{CallbackClock, Watchdog};
use crate::engine::MAX_CALLBACK_FRAMES;
use crate::engine::{EngineInput, InputShared, input_link};
use crate::{AudioStatusEvent, EngineError};

/// A running output stream, and the input stream next to it when there is one. Dropping it
/// stops the sound.
pub struct LiveStream {
    /// Before the stream, so it stops watching first.
    pub(super) _watchdog: Watchdog,
    pub(super) clock: Arc<CallbackClock>,
    pub(super) _stream: cpal::Stream,
    pub(super) thread: Arc<CallbackThread>,
    pub(super) input: Option<LiveInput>,
    /// The rate the device opens at by default, in Hz.
    pub output_rate: u32,
    /// How many output channels the device has by default.
    pub channels: u16,
}

/// An input stream, which runs only while something needs it.
pub(super) struct LiveInput {
    pub(super) stream: cpal::Stream,
    pub(super) thread: Arc<CallbackThread>,
    pub(super) shared: Arc<InputShared>,
}

impl LiveStream {
    /// What became of a callback that ran far too long, if one did.
    pub fn callback_event(&self) -> Option<AudioStatusEvent> {
        self.clock.take_event()
    }

    /// Leaves a stream whose callback never returns as it is. Dropping it would wait for that
    /// callback, so the thread, the engine and the device stay taken until the program ends.
    pub fn abandon(self) {
        std::mem::forget(self);
    }

    /// Starts or stops the input stream. While it is stopped the system shows the microphone as
    /// free. Does nothing without an input device.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::Backend`] when the stream cannot start. A device that cannot stop
    /// keeps running, which only costs the indicator.
    pub fn set_input_active(&self, active: bool) -> Result<(), EngineError> {
        let Some(input) = &self.input else {
            return Ok(());
        };
        if input.shared.is_paused() != active {
            return Ok(());
        }
        if active {
            input.stream.play().map_err(backend_error)?;
        } else if let Err(error) = input.stream.pause() {
            tracing::debug!(%error, "could not stop the input stream");
            return Ok(());
        }
        input.shared.set_paused(!active);
        Ok(())
    }
}

/// The streams stop after this, on the threads that lose their priority here.
impl Drop for LiveStream {
    fn drop(&mut self) {
        self.thread.demote();
        if let Some(input) = &self.input {
            input.thread.demote();
        }
    }
}

pub(super) fn build_input_stream(
    input: InputSetup,
    thread: Arc<CallbackThread>,
) -> Result<cpal::Stream, EngineError> {
    let InputSetup {
        device,
        config,
        mut writer,
        mut errors,
        shared: _,
    } = input;
    device
        .build_input_stream(
            config,
            move |data: &[f32], info: &cpal::InputCallbackInfo| {
                thread.note_current();
                let timestamp = info.timestamp();
                writer.write(data, timestamp.callback.duration_since(timestamp.capture));
            },
            move |error| errors.report(status_event(&error)),
            None,
        )
        .map_err(backend_error)
}

/// Picks the input device and a 32-bit float format at `rate`, and makes the rings between the
/// input stream and the engine.
pub(super) fn open_input(
    host: &cpal::Host,
    name: &str,
    rate: u32,
    buffer_frames: u32,
) -> Result<(InputSetup, EngineInput), EngineError> {
    let device = select_input_device(host, name)?;
    let config = choose_input_config(&device, rate, buffer_frames)?;
    let (writer, errors, engine_input) = input_link(
        usize::from(config.channels),
        buffer_frames as usize,
        rate,
        MAX_CALLBACK_FRAMES,
    );
    let shared = Arc::clone(&engine_input.shared);
    shared.hold_until_resumed();
    let setup = InputSetup {
        device,
        config,
        writer,
        errors,
        shared,
    };
    Ok((setup, engine_input))
}

pub(super) fn status_event(error: &cpal::Error) -> AudioStatusEvent {
    match error.kind() {
        cpal::ErrorKind::DeviceNotAvailable => AudioStatusEvent::DeviceLost,
        cpal::ErrorKind::Xrun => AudioStatusEvent::XrunDetected,
        _ => AudioStatusEvent::StreamError(error.to_string()),
    }
}
