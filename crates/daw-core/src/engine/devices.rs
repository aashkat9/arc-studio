//! The sound cards, as front ends see them.

use daw_audio::{InputDevice, LiveOptions, OutputDevice};

use daw_model::AudioOutputSettings;

use crate::error::CoreError;

/// The names of the audio hosts this build can use, such as `ALSA`, `PipeWire` and `WASAPI`.
#[must_use]
pub fn audio_hosts() -> Vec<String> {
    daw_audio::hosts()
}

/// Lists the output devices of a host, or of the default host for `None`.
///
/// # Errors
///
/// Returns [`CoreError::Engine`] when the host does not exist or cannot be listed.
pub fn audio_devices(host: Option<&str>) -> Result<Vec<OutputDevice>, CoreError> {
    Ok(daw_audio::devices(host)?)
}

/// Lists the input devices of a host, or of the default host for `None`.
///
/// # Errors
///
/// Returns [`CoreError::Engine`] when the host does not exist or cannot be listed.
pub fn audio_input_devices(host: Option<&str>) -> Result<Vec<InputDevice>, CoreError> {
    Ok(daw_audio::input_devices(host)?)
}

pub(crate) fn live_options(settings: &AudioOutputSettings) -> LiveOptions {
    LiveOptions {
        host: settings.host.clone(),
        device: settings.device.clone(),
        input_device: settings.input_device.clone(),
        buffer_frames: settings.buffer_frames,
        output_rate: None,
    }
}
