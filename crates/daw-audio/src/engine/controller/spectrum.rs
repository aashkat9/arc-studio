//! The spectrum taps of the parametric EQs.

use std::collections::BTreeMap;

use daw_model::DeviceId;
use rtrb::Consumer;
use triple_buffer::{Output, triple_buffer};

use super::EngineController;
use crate::engine::analysis::{
    AnalysisMessage, FFT_SIZE, SPECTRUM_BINS, SPECTRUM_FLOOR_DB, SpectrumView, spawn_analyser,
};
use crate::worker::Worker;

struct SpectrumSlot {
    output: Output<Vec<f32>>,
    bin_width_hz: f32,
}

/// The analyser thread and the latest spectrum of each tapped device.
pub(super) struct Spectra {
    analyser: Worker<AnalysisMessage>,
    slots: BTreeMap<DeviceId, SpectrumSlot>,
}

impl Spectra {
    pub(super) fn new() -> Self {
        Self {
            analyser: spawn_analyser(),
            slots: BTreeMap::new(),
        }
    }

    pub(super) fn add(&mut self, device: DeviceId, samples: Consumer<f32>, sample_rate: f32) {
        let (input, output) = triple_buffer(&vec![SPECTRUM_FLOOR_DB; SPECTRUM_BINS]);
        self.slots.insert(
            device,
            SpectrumSlot {
                output,
                bin_width_hz: sample_rate / FFT_SIZE as f32,
            },
        );
        self.analyser.send(AnalysisMessage::AddTap {
            device,
            samples,
            spectrum: input,
            sample_rate,
        });
    }

    pub(super) fn remove(&mut self, device: DeviceId) {
        self.analyser.send(AnalysisMessage::RemoveTap(device));
        self.slots.remove(&device);
    }
}

impl EngineController {
    /// The latest spectrum of a parametric EQ, once the analyser has produced one.
    pub fn spectrum(&mut self, device: DeviceId) -> Option<SpectrumView<'_>> {
        let slot = self.spectra.slots.get_mut(&device)?;
        let bins_db = slot.output.read();
        Some(SpectrumView {
            bins_db,
            bin_width_hz: slot.bin_width_hz,
        })
    }
}
