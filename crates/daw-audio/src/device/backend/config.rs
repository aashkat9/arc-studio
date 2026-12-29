//! Which stream configuration to ask a device for.

use cpal::traits::DeviceTrait;
use cpal::{
    BufferSize, SampleFormat, StreamConfig, SupportedBufferSize, SupportedStreamConfigRange,
};

use super::backend_error;
use crate::engine::MAX_INPUT_CHANNELS;
use crate::error::EngineError;

/// Used when the device cannot run at the project rate.
const PREFERRED_FALLBACK_RATE: u32 = 48_000;

/// The input format with the most channels up to [`MAX_INPUT_CHANNELS`], so every input of an
/// audio interface can be chosen without opening dozens of channels.
pub(super) fn choose_input_config(
    device: &cpal::Device,
    rate: u32,
    buffer_frames: u32,
) -> Result<StreamConfig, EngineError> {
    let ranges: Vec<_> = device
        .supported_input_configs()
        .map_err(backend_error)?
        .filter(|range| {
            range.sample_format() == SampleFormat::F32
                && (range.min_sample_rate()..=range.max_sample_rate()).contains(&rate)
        })
        .collect();
    let within_cap = ranges
        .iter()
        .filter(|range| usize::from(range.channels()) <= MAX_INPUT_CHANNELS)
        .max_by_key(|range| range.channels());
    let range = within_cap
        .or_else(|| ranges.iter().min_by_key(|range| range.channels()))
        .ok_or_else(|| {
            EngineError::NoUsableInputFormat(format!(
                "none of its formats are 32-bit float at {rate} Hz"
            ))
        })?;
    Ok(StreamConfig {
        channels: range.channels(),
        sample_rate: rate,
        buffer_size: buffer_size(range, buffer_frames),
    })
}

fn buffer_size(range: &SupportedStreamConfigRange, buffer_frames: u32) -> BufferSize {
    match range.buffer_size() {
        SupportedBufferSize::Range { min, max } if (*min..=*max).contains(&buffer_frames) => {
            BufferSize::Fixed(buffer_frames)
        }
        _ => BufferSize::Default,
    }
}

pub(super) fn choose_config(
    device: &cpal::Device,
    wanted_rate: u32,
    buffer_frames: u32,
) -> Result<StreamConfig, EngineError> {
    let mut ranges: Vec<_> = device
        .supported_output_configs()
        .map_err(backend_error)?
        .filter(|range| range.sample_format() == SampleFormat::F32 && range.channels() >= 2)
        .collect();
    if ranges.is_empty() {
        return Err(EngineError::NoUsableFormat(
            "none of its formats are f32 with two or more channels".to_owned(),
        ));
    }
    // Stereo formats first, so a surround format is only used when nothing else fits.
    ranges.sort_by_key(|range| range.channels());

    let offers_wanted_rate = |range: &&cpal::SupportedStreamConfigRange| {
        (range.min_sample_rate()..=range.max_sample_rate()).contains(&wanted_rate)
    };
    let (range, rate) = match ranges.iter().find(offers_wanted_rate) {
        Some(range) => (range, wanted_rate),
        None => {
            let range = &ranges[0];
            let rate =
                PREFERRED_FALLBACK_RATE.clamp(range.min_sample_rate(), range.max_sample_rate());
            (range, rate)
        }
    };

    Ok(StreamConfig {
        channels: range.channels(),
        sample_rate: rate,
        buffer_size: buffer_size(range, buffer_frames),
    })
}
