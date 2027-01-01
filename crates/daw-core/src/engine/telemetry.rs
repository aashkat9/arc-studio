//! The engine's readings and events as plain `daw-model` data, so front ends never touch an
//! engine type.

use std::collections::BTreeMap;

use daw_audio::AudioStatusEvent;
use daw_model::{
    AudioEvent, HealthTelemetry, InputTelemetry, MeterLevel, ProjectState, RecordingProgress,
    Spectrum, Telemetry, TransportTelemetry,
};

use crate::engine::EngineHandle;

pub(crate) fn audio_event(event: AudioStatusEvent) -> AudioEvent {
    match event {
        AudioStatusEvent::XrunDetected => AudioEvent::Glitch,
        AudioStatusEvent::StreamError(message) => AudioEvent::StreamError(message),
        AudioStatusEvent::DeviceLost => AudioEvent::DeviceLost,
        AudioStatusEvent::DiskTooSlow => AudioEvent::DiskTooSlow,
        AudioStatusEvent::InputDropout => AudioEvent::InputDropout,
        AudioStatusEvent::RecordingDropout => AudioEvent::RecordingDropout,
        AudioStatusEvent::CallbackOverran => AudioEvent::AudioTooSlow {
            plugin: None,
            stuck: false,
        },
        AudioStatusEvent::CallbackStuck => AudioEvent::AudioTooSlow {
            plugin: None,
            stuck: true,
        },
    }
}

fn meter_level(level: daw_audio::Level) -> MeterLevel {
    MeterLevel {
        left: level.left,
        right: level.right,
        rms: level.rms,
    }
}

pub(crate) fn read_telemetry(engine: &mut EngineHandle, state: &ProjectState) -> Telemetry {
    let buffer_frames = engine.buffer_frames();
    let controller = engine.controller();
    let transport = controller.transport();
    let health = controller.health();
    let meters = controller.meters();

    // A device without a spectrum tap (everything but a parametric EQ) simply has none.
    let spectra = state
        .devices
        .keys()
        .filter_map(|id| {
            let view = controller.spectrum(*id)?;
            let spectrum = Spectrum {
                bins_db: view.bins_db.to_vec(),
                bin_width_hz: view.bin_width_hz,
            };
            Some((*id, spectrum))
        })
        .collect();

    let input = read_input(controller);

    Telemetry {
        // The session fills this in.
        plugins: BTreeMap::new(),
        plugin_texts: Default::default(),
        transport: TransportTelemetry {
            playing: transport.playing,
            looping: transport.looping,
            position_tick: transport.position_tick,
            position_samples: transport.position_samples,
            length_samples: controller.length_samples(),
        },
        health: HealthTelemetry {
            xrun_count: health.xrun_count,
            cpu_load_pct: health.cpu_load_pct,
            output_rate_hz: controller.output_rate(),
            buffer_frames,
        },
        tracks: meters
            .tracks
            .into_iter()
            .map(|(track, level)| (track, meter_level(level)))
            .collect(),
        groups: meters
            .groups
            .into_iter()
            .map(|(group, level)| (group, meter_level(level)))
            .collect(),
        chains: meters
            .chains
            .into_iter()
            .map(|(chain, level)| (chain, meter_level(level)))
            .collect(),
        master: meter_level(meters.master),
        devices: meters
            .devices
            .into_iter()
            .map(|(device, level)| (device, meter_level(level)))
            .collect(),
        spectra,
        input,
    }
}

fn read_input(controller: &mut daw_audio::EngineController) -> Option<InputTelemetry> {
    if controller.input_channels() == 0 {
        return None;
    }
    let round_trip_frames = controller.round_trip_frames().unwrap_or(0);
    let recording = controller
        .recording_progress()
        .map(|(start_samples, frames)| RecordingProgress {
            start_samples,
            frames: frames.saturating_sub(u64::from(round_trip_frames)),
        });
    Some(InputTelemetry {
        channels: controller
            .input_levels()
            .into_iter()
            .map(meter_level)
            .collect(),
        round_trip_frames,
        recording,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_event_has_its_own_audio_event() {
        let cases = [
            (AudioStatusEvent::XrunDetected, AudioEvent::Glitch),
            (
                AudioStatusEvent::StreamError("x".to_owned()),
                AudioEvent::StreamError("x".to_owned()),
            ),
            (AudioStatusEvent::DeviceLost, AudioEvent::DeviceLost),
            (AudioStatusEvent::DiskTooSlow, AudioEvent::DiskTooSlow),
            (AudioStatusEvent::InputDropout, AudioEvent::InputDropout),
            (
                AudioStatusEvent::RecordingDropout,
                AudioEvent::RecordingDropout,
            ),
        ];
        for (status, expected) in cases {
            assert_eq!(audio_event(status), expected);
        }
    }
}
