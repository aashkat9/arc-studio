//! Live output through cpal: PipeWire on Linux, with ALSA as the fallback the library picks,
//! and WASAPI on Windows.

mod config;
mod enumerate;
mod live;

use std::sync::Arc;

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, StreamConfig};

use self::config::choose_config;
pub use self::enumerate::{InputDevice, OutputDevice, devices, hosts, input_devices};
use self::enumerate::{select_device, select_host};
pub use self::live::LiveStream;
use self::live::{LiveInput, build_input_stream, open_input, status_event};
use super::realtime::{CallbackThread, ignore_soft_limit, may_be_realtime};
use super::watchdog::{CallbackClock, Watchdog};
use crate::engine::{EngineInput, InputErrorSink, InputShared, InputWriter};
use crate::{AudioEngine, EngineError};

/// The default number of frames per callback.
pub const DEFAULT_BUFFER_FRAMES: u32 = daw_model::DEFAULT_BUFFER_FRAMES;

#[derive(Debug, Clone)]
/// Which sound card to open and how. `None` fields use the system's choice.
pub struct LiveOptions {
    /// The audio host, such as `PipeWire`, `ALSA` or `WASAPI`. `None` lets cpal choose.
    pub host: Option<String>,
    /// The output device's name. `None` uses the host's default.
    pub device: Option<String>,
    /// The input device's name, on the same host. `None` opens no input.
    pub input_device: Option<String>,
    /// The frames per buffer to ask for.
    pub buffer_frames: u32,
    /// Forces the rate the device runs at. `None` uses the project rate if the device offers
    /// it.
    pub output_rate: Option<u32>,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            host: None,
            device: None,
            input_device: None,
            buffer_frames: DEFAULT_BUFFER_FRAMES,
            output_rate: None,
        }
    }
}

/// An output device and the stream format chosen for it, not yet running.
pub struct CpalBackend {
    device: cpal::Device,
    config: StreamConfig,
    input: Option<InputSetup>,
    /// The engine's half of the input, until [`CpalBackend::take_input`] hands it over.
    engine_input: Option<EngineInput>,
}

/// An input device and the stream format chosen for it, not yet running.
struct InputSetup {
    device: cpal::Device,
    config: StreamConfig,
    writer: InputWriter,
    errors: InputErrorSink,
    shared: Arc<InputShared>,
}

impl CpalBackend {
    /// Picks the device and a 32-bit float format with at least two channels. The project rate
    /// is used when the device offers it; otherwise the device runs at 48 kHz or the closest
    /// rate it has, and the engine converts.
    ///
    /// # Errors
    ///
    /// Returns an [`EngineError`] when there is no such device or no usable format. An input
    /// device is opened too when the options name one. It runs at the output's rate, which must
    /// be the project rate: [`EngineError::InputRate`] otherwise.
    pub fn open(options: &LiveOptions, project_rate: u32) -> Result<Self, EngineError> {
        let host = select_host(options.host.as_deref())?;
        let device = select_device(&host, options.device.as_deref())?;
        let config = choose_config(
            &device,
            options.output_rate.unwrap_or(project_rate),
            options.buffer_frames,
        )?;
        let Some(input_name) = options.input_device.as_deref() else {
            return Ok(Self {
                device,
                config,
                input: None,
                engine_input: None,
            });
        };
        if config.sample_rate != project_rate {
            return Err(EngineError::InputRate {
                output: config.sample_rate,
                project: project_rate,
            });
        }
        let (setup, engine_input) =
            open_input(&host, input_name, project_rate, options.buffer_frames)?;
        Ok(Self {
            device,
            config,
            input: Some(setup),
            engine_input: Some(engine_input),
        })
    }

    /// The engine's half of the input, to give to [`engine_pair_with_input`]. `None` when no
    /// input device was asked for, and after the first call.
    ///
    /// [`engine_pair_with_input`]: crate::engine_pair_with_input
    pub fn take_input(&mut self) -> Option<EngineInput> {
        self.engine_input.take()
    }

    /// The rate the output stream runs at, in Hz.
    pub fn output_rate(&self) -> u32 {
        self.config.sample_rate
    }

    /// How many channels the output stream has.
    pub fn channels(&self) -> u16 {
        self.config.channels
    }

    /// The buffer size the stream will use, or `None` when the device picks its own because it
    /// did not accept the one asked for.
    pub fn buffer_frames(&self) -> Option<u32> {
        match self.config.buffer_size {
            BufferSize::Fixed(frames) => Some(frames),
            BufferSize::Default => None,
        }
    }

    /// Starts the output stream. The engine moves onto the audio thread. The input stream, if
    /// there is one, waits for [`LiveStream::set_input_active`].
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::Backend`] when the stream cannot be built or started.
    pub fn start(self, mut engine: AudioEngine) -> Result<LiveStream, EngineError> {
        ignore_soft_limit();
        let thread = Arc::new(CallbackThread::default());
        let own_thread = Arc::clone(&thread);
        let clock = Arc::new(CallbackClock::new());
        let own_clock = Arc::clone(&clock);
        let channels = usize::from(self.config.channels);
        let mut errors = engine.take_error_sink();
        let mut to_promote = Vec::new();
        if may_be_realtime(&self.device) {
            to_promote.push(Arc::clone(&thread));
        }
        let output_shared = self.input.as_ref().map(|input| Arc::clone(&input.shared));
        let input = match self.input {
            Some(input) => {
                let shared = Arc::clone(&input.shared);
                let thread = Arc::new(CallbackThread::default());
                if may_be_realtime(&input.device) {
                    to_promote.push(Arc::clone(&thread));
                }
                let stream = build_input_stream(input, Arc::clone(&thread))?;
                Some(LiveInput {
                    stream,
                    thread,
                    shared,
                })
            }
            None => None,
        };
        let stream = self
            .device
            .build_output_stream(
                self.config,
                move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    own_thread.note_current();
                    if let Some(shared) = &output_shared {
                        let timestamp = info.timestamp();
                        shared.set_output_latency(
                            timestamp.playback.duration_since(timestamp.callback),
                        );
                    }
                    own_clock.begin();
                    engine.fill(data, channels);
                    own_clock.end();
                },
                move |error| {
                    let Some(sink) = errors.as_mut() else {
                        return;
                    };
                    sink.report(status_event(&error));
                },
                None,
            )
            .map_err(backend_error)?;
        stream.play().map_err(backend_error)?;
        Ok(LiveStream {
            _watchdog: Watchdog::watch(Arc::clone(&clock), Arc::clone(&thread), to_promote),
            clock,
            _stream: stream,
            thread,
            input,
            output_rate: self.config.sample_rate,
            channels: self.config.channels,
        })
    }
}

fn backend_error(error: cpal::Error) -> EngineError {
    EngineError::Backend(error.to_string())
}
