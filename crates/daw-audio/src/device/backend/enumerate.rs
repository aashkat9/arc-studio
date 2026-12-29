//! The audio hosts and devices this machine has.

use cpal::SupportedStreamConfigRange;
use cpal::traits::{DeviceTrait, HostTrait};

use super::backend_error;
use crate::error::EngineError;

/// An output device and what it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDevice {
    /// The device's name, as [`LiveOptions`](super::LiveOptions) takes it.
    pub name: String,
    /// The most channels any of its formats has.
    pub channels: u16,
    /// Supported rates as inclusive `(lowest, highest)` ranges.
    pub rates: Vec<(u32, u32)>,
    /// Whether the host plays through this device when no device is chosen.
    pub is_default: bool,
}

/// An input device. It lists the same things as an output device.
pub type InputDevice = OutputDevice;

/// The names of the audio hosts this build can use, such as `ALSA` and `PipeWire`.
#[must_use]
pub fn hosts() -> Vec<String> {
    cpal::available_hosts()
        .into_iter()
        .map(|id| id.name().to_owned())
        .collect()
}

/// Lists the output devices of a host.
///
/// # Errors
///
/// Returns [`EngineError::Backend`] when the host cannot be opened or enumerated.
pub fn devices(host: Option<&str>) -> Result<Vec<OutputDevice>, EngineError> {
    list_devices(host, Direction::Output)
}

/// Lists the input devices of a host.
///
/// # Errors
///
/// Returns [`EngineError::Backend`] when the host cannot be opened or enumerated.
pub fn input_devices(host: Option<&str>) -> Result<Vec<InputDevice>, EngineError> {
    list_devices(host, Direction::Input)
}

#[derive(Clone, Copy)]
enum Direction {
    Input,
    Output,
}

fn list_devices(
    host: Option<&str>,
    direction: Direction,
) -> Result<Vec<OutputDevice>, EngineError> {
    let host = select_host(host)?;
    let default_device = match direction {
        Direction::Input => host.default_input_device(),
        Direction::Output => host.default_output_device(),
    };
    let default_name = default_device.and_then(|device| device_name(&device).ok());
    let devices: Vec<cpal::Device> = match direction {
        Direction::Input => host.input_devices().map_err(backend_error)?.collect(),
        Direction::Output => host.output_devices().map_err(backend_error)?.collect(),
    };
    let mut listed = Vec::new();
    for device in devices {
        let Ok(name) = device_name(&device) else {
            continue;
        };
        let configs: Vec<SupportedStreamConfigRange> = match direction {
            Direction::Input => device
                .supported_input_configs()
                .into_iter()
                .flatten()
                .collect(),
            Direction::Output => device
                .supported_output_configs()
                .into_iter()
                .flatten()
                .collect(),
        };
        let mut channels = 0;
        let mut rates = Vec::new();
        for range in configs {
            channels = channels.max(range.channels());
            let rate_range = (range.min_sample_rate(), range.max_sample_rate());
            if !rates.contains(&rate_range) {
                rates.push(rate_range);
            }
        }
        listed.push(OutputDevice {
            is_default: default_name.as_deref() == Some(name.as_str()),
            name,
            channels,
            rates,
        });
    }
    Ok(listed)
}

pub(super) fn select_host(name: Option<&str>) -> Result<cpal::Host, EngineError> {
    let Some(name) = name else {
        return Ok(cpal::default_host());
    };
    let id = cpal::available_hosts()
        .into_iter()
        .find(|id| id.name().eq_ignore_ascii_case(name))
        .ok_or_else(|| EngineError::Backend(format!("there is no audio host named {name:?}")))?;
    cpal::host_from_id(id).map_err(backend_error)
}

fn device_name(device: &cpal::Device) -> Result<String, EngineError> {
    let description = device.description().map_err(backend_error)?;
    Ok(description.name().to_owned())
}

pub(super) fn select_device(
    host: &cpal::Host,
    name: Option<&str>,
) -> Result<cpal::Device, EngineError> {
    let Some(name) = name else {
        return host
            .default_output_device()
            .ok_or(EngineError::NoOutputDevice);
    };
    let devices = host.output_devices().map_err(backend_error)?;
    for device in devices {
        if device_name(&device).is_ok_and(|candidate| candidate == name) {
            return Ok(device);
        }
    }
    Err(EngineError::DeviceNotFound(name.to_owned()))
}

pub(super) fn select_input_device(
    host: &cpal::Host,
    name: &str,
) -> Result<cpal::Device, EngineError> {
    let devices = host.input_devices().map_err(backend_error)?;
    for device in devices {
        if device_name(&device).is_ok_and(|candidate| candidate == name) {
            return Ok(device);
        }
    }
    Err(EngineError::InputDeviceNotFound(name.to_owned()))
}
