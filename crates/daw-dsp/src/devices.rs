//! The stock devices, and the factory that builds a processor for one.

mod drum_kit;
mod eq;
mod gain;
mod synth;

use daw_model::StockDevice;

pub use drum_kit::{DrumKitProcessor, PadAudio};
pub use eq::EqProcessor;
pub use gain::GainProcessor;
pub use synth::SynthProcessor;

use crate::process::AudioProcessor;

/// Builds the processor for a device, holding the device's current parameters. Call
/// [`AudioProcessor::prepare`] before the first block. `tap` receives the output of an EQ for
/// the spectrum analyser and is ignored by devices that have no spectrum. A Drum Kit built here
/// has no audio and is silent: build one with [`DrumKitProcessor::new`] to hear it.
///
/// # Examples
///
/// ```
/// use daw_dsp::{ProcessConfig, create_processor};
/// use daw_model::{GainParams, StockDevice};
///
/// let mut processor = create_processor(&StockDevice::Gain(GainParams::default()), None);
/// processor.prepare(ProcessConfig {
///     sample_rate: 48_000.0,
///     max_block_size: 512,
///     input_channels: 2,
///     output_channels: 2,
/// });
/// assert_eq!(processor.latency_samples(), 0);
/// ```
pub fn create_processor(
    device: &StockDevice,
    tap: Option<rtrb::Producer<f32>>,
) -> Box<dyn AudioProcessor> {
    match (device, tap) {
        (StockDevice::Gain(params), _) => Box::new(GainProcessor::new(params)),
        (StockDevice::ParametricEq(params), Some(tap)) => {
            Box::new(EqProcessor::with_tap(params, tap))
        }
        (StockDevice::ParametricEq(params), None) => Box::new(EqProcessor::new(params)),
        (StockDevice::Synth(params), _) => Box::new(SynthProcessor::new(params)),
        (StockDevice::DrumKit(kit), _) => Box::new(DrumKitProcessor::new(kit, &PadAudio::new())),
    }
}
