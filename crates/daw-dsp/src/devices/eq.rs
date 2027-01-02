//! The stock parametric EQ: eight biquad bands per channel.

use daw_math::{BiquadCoeffs, biquad_coeffs};
use daw_model::{EQ_BAND_COUNT, EqBand, EqBandKind, EqParam, ParamId, ParametricEqParams};

use crate::event::{Chunks, Event};
use crate::process::{AudioBuffers, AudioProcessor, ProcessConfig, ProcessContext};
use crate::ramp::{Ramp, checked_value, ramp_frames};

const DEFAULT_SAMPLE_RATE: f64 = 48_000.0;

/// Blocks are processed in stretches of at most this many frames. While a band is ramping,
/// its coefficients are recomputed once per stretch, which is fine enough to avoid zipper noise.
const COEFFICIENT_INTERVAL: usize = 32;

/// A constant far below any audible level, added to the filter input. A recursive filter
/// that decays toward silence would otherwise end up in denormal numbers, which are very slow
/// on many CPUs. With this the state settles at a tiny normal number instead.
const DENORMAL_GUARD: f64 = 1.0e-25;

#[derive(Debug)]
struct Band {
    /// What the user asked for. The audio follows through `mix`.
    enabled: bool,
    kind: EqBandKind,
    /// A kind change waits here until the band has faded out, then takes effect.
    pending_kind: Option<EqBandKind>,
    /// How much of the filtered signal is heard: 0 is the untouched input, 1 is the filter.
    /// Turning a band on or off fades this, so the switch does not click.
    mix: Ramp,
    /// The centre frequency is smoothed on a log scale, so a sweep sounds even.
    log2_freq: Ramp,
    gain_db: Ramp,
    q: Ramp,
    coeffs: BiquadCoeffs,
    needs_coefficients: bool,
    /// Transposed direct form II state, per channel.
    state: [[f64; 2]; 2],
}

impl Band {
    fn new(params: &EqBand) -> Self {
        Self {
            enabled: params.enabled,
            kind: params.kind,
            pending_kind: None,
            mix: Ramp::new(if params.enabled { 1.0 } else { 0.0 }),
            log2_freq: Ramp::new(params.freq_hz.log2()),
            gain_db: Ramp::new(params.gain_db),
            q: Ramp::new(params.q),
            coeffs: BiquadCoeffs::IDENTITY,
            needs_coefficients: true,
            state: [[0.0; 2]; 2],
        }
    }

    fn is_ramping(&self) -> bool {
        self.log2_freq.is_ramping() || self.gain_db.is_ramping() || self.q.is_ramping()
    }

    /// Whether the filter still affects the output, including while it fades out.
    fn is_audible(&self) -> bool {
        self.mix.value() > 0.0 || self.mix.is_ramping()
    }

    fn set_enabled(&mut self, enabled: bool, ramp_frames: u32) {
        self.enabled = enabled;
        if self.pending_kind.is_none() {
            self.fade_to_enabled(ramp_frames);
        }
    }

    fn fade_to_enabled(&mut self, ramp_frames: u32) {
        let target = if self.enabled { 1.0 } else { 0.0 };
        if !self.is_audible() {
            // Fading in from silence, so old filter history must not leak into the output.
            self.state = [[0.0; 2]; 2];
            self.needs_coefficients = true;
        }
        self.mix.set_target(target, ramp_frames);
    }

    /// A band that is sounding fades out before its kind changes, because a different filter
    /// shape has different internal state and would click if swapped in mid-signal.
    fn change_kind(&mut self, kind: EqBandKind, ramp_frames: u32) {
        if !self.is_audible() {
            self.kind = kind;
            self.needs_coefficients = true;
            return;
        }
        self.pending_kind = Some(kind);
        self.mix.set_target(0.0, ramp_frames);
    }

    fn update_coefficients(&mut self, sample_rate: f64) {
        self.coeffs = biquad_coeffs(
            self.kind.filter_kind(),
            self.log2_freq.value().exp2(),
            self.gain_db.value(),
            self.q.value(),
            sample_rate,
        );
        self.needs_coefficients = false;
    }

    fn snap(&mut self) {
        if let Some(kind) = self.pending_kind.take() {
            self.kind = kind;
        }
        self.mix = Ramp::new(if self.enabled { 1.0 } else { 0.0 });
        self.log2_freq.snap();
        self.gain_db.snap();
        self.q.snap();
        self.needs_coefficients = true;
    }

    fn advance(&mut self, frames: u32, ramp_frames: u32) {
        self.log2_freq.advance(frames);
        self.gain_db.advance(frames);
        self.q.advance(frames);
        self.mix.advance(frames);

        let faded_out = !self.is_audible();
        let Some(kind) = self.pending_kind else {
            return;
        };
        if faded_out {
            self.kind = kind;
            self.pending_kind = None;
            self.needs_coefficients = true;
            self.fade_to_enabled(ramp_frames);
        }
    }
}

#[derive(Debug)]
/// The eight band parametric EQ.
pub struct EqProcessor {
    bands: [Band; EQ_BAND_COUNT],
    sample_rate: f64,
    ramp_frames: u32,
    /// Feeds the spectrum analyser with the processed signal. See [`EqProcessor::with_tap`].
    tap: Option<rtrb::Producer<f32>>,
}

impl EqProcessor {
    /// A processor set to `params`.
    #[must_use]
    pub fn new(params: &ParametricEqParams) -> Self {
        Self {
            bands: std::array::from_fn(|index| Band::new(&params.bands[index])),
            sample_rate: DEFAULT_SAMPLE_RATE,
            ramp_frames: ramp_frames(DEFAULT_SAMPLE_RATE),
            tap: None,
        }
    }

    /// An EQ that also sends its output to `tap`, as the mono sum `(left + right) / 2`. When
    /// the ring is full the samples are dropped, so a slow analyser never blocks the audio.
    pub fn with_tap(params: &ParametricEqParams, tap: rtrb::Producer<f32>) -> Self {
        Self {
            tap: Some(tap),
            ..Self::new(params)
        }
    }

    /// Changes one parameter. Values are clamped to the parameter's range. Anything that is
    /// not a finite value for an existing EQ band parameter is ignored.
    ///
    /// Frequency, gain and Q glide to the new value. Turning a band on or off fades it over the
    /// same time. A kind change fades the band out, switches, and fades it back in.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let ParamId::Eq { band, param } = id else {
            return;
        };
        let Some(value) = checked_value(id, value) else {
            return;
        };
        let ramp_frames = self.ramp_frames;
        let Some(band) = self.bands.get_mut(usize::from(band)) else {
            return;
        };
        match param {
            EqParam::Enabled => band.set_enabled(value >= 0.5, ramp_frames),
            EqParam::Kind => {
                let Some(kind) = EqBandKind::ALL.get(value as usize) else {
                    return;
                };
                band.change_kind(*kind, ramp_frames);
            }
            EqParam::FreqHz => band
                .log2_freq
                .set_target((value as f32).log2(), ramp_frames),
            EqParam::GainDb => band.gain_db.set_target(value as f32, ramp_frames),
            EqParam::Q => band.q.set_target(value as f32, ramp_frames),
        }
        band.needs_coefficients = true;
    }

    fn send_to_tap(&mut self, left: &[f32], right: &[f32]) {
        let Some(tap) = self.tap.as_mut() else {
            return;
        };
        for (left, right) in left.iter().zip(right) {
            if tap.push((left + right) * 0.5).is_err() {
                return;
            }
        }
    }

    fn filter_chunk(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len() as u32;
        for band in self.bands.iter_mut().filter(|band| band.is_audible()) {
            if band.needs_coefficients || band.is_ramping() {
                band.update_coefficients(self.sample_rate);
            }
            let mut mix_at_end = band.mix;
            mix_at_end.advance(frames);
            let mix = MixSlope {
                start: band.mix.value(),
                end: mix_at_end.value(),
            };
            run_biquad(&band.coeffs, &mut band.state[0], left, mix);
            run_biquad(&band.coeffs, &mut band.state[1], right, mix);
        }
    }
}

/// How the wet/dry mix moves across one stretch of frames.
#[derive(Debug, Clone, Copy)]
struct MixSlope {
    start: f32,
    end: f32,
}

fn run_biquad(coeffs: &BiquadCoeffs, state: &mut [f64; 2], samples: &mut [f32], mix: MixSlope) {
    let [mut s1, mut s2] = *state;
    let fully_on = mix.start >= 1.0 && mix.end >= 1.0;
    let step = (mix.end - mix.start) / samples.len().max(1) as f32;
    let mut mix_now = mix.start;
    for sample in samples.iter_mut() {
        let dry = *sample;
        let input = f64::from(dry) + DENORMAL_GUARD;
        let output = coeffs.b0 * input + s1;
        s1 = coeffs.b1 * input - coeffs.a1 * output + s2;
        s2 = coeffs.b2 * input - coeffs.a2 * output;
        let wet = output as f32;
        mix_now += step;
        *sample = if fully_on {
            wet
        } else {
            dry + mix_now * (wet - dry)
        };
    }
    *state = [s1, s2];
}

impl AudioProcessor for EqProcessor {
    fn prepare(&mut self, config: ProcessConfig) {
        self.sample_rate = config.sample_rate;
        self.ramp_frames = ramp_frames(config.sample_rate);
        self.reset();
    }

    fn reset(&mut self) {
        for band in &mut self.bands {
            band.snap();
            band.state = [[0.0; 2]; 2];
        }
    }

    fn process(&mut self, ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        let frames = buffers.left.len().min(buffers.right.len());
        let mut chunks = Chunks::new(ctx.events_in, frames);
        while let Some(chunk) = chunks.next_chunk(COEFFICIENT_INTERVAL) {
            for event in chunk.events {
                if let Event::ParamChange { param, value, .. } = *event {
                    self.set_param(param, value);
                }
            }
            self.filter_chunk(
                &mut buffers.left[chunk.start..chunk.end],
                &mut buffers.right[chunk.start..chunk.end],
            );
            let chunk_frames = (chunk.end - chunk.start) as u32;
            for band in &mut self.bands {
                band.advance(chunk_frames, self.ramp_frames);
            }
        }
        self.send_to_tap(&buffers.left[..frames], &buffers.right[..frames]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EventBuffer;
    use crate::process::test_context;
    use daw_math::{FilterKind, magnitude_db};

    const RATE: f64 = 48_000.0;

    fn with_band(index: usize, band: EqBand) -> ParametricEqParams {
        let mut params = ParametricEqParams::default();
        params.bands[index] = band;
        params
    }

    fn bell(freq_hz: f32, gain_db: f32) -> EqBand {
        EqBand {
            enabled: true,
            kind: EqBandKind::Bell,
            freq_hz,
            gain_db,
            q: 1.0,
        }
    }

    fn prepared(params: &ParametricEqParams) -> EqProcessor {
        let mut processor = EqProcessor::new(params);
        processor.prepare(ProcessConfig {
            sample_rate: RATE,
            max_block_size: 512,
            input_channels: 2,
            output_channels: 2,
        });
        processor
    }

    fn run(processor: &mut EqProcessor, events: &EventBuffer, audio: &mut [f32]) {
        let mut right = audio.to_vec();
        let mut events_out = EventBuffer::new(0);
        let mut ctx = test_context(audio.len(), events, &mut events_out);
        processor.process(
            &mut ctx,
            &mut AudioBuffers {
                side: &[],
                left: audio,
                right: &mut right,
            },
        );
    }

    fn sine(freq_hz: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| (std::f64::consts::TAU * freq_hz * n as f64 / RATE).sin() as f32)
            .collect()
    }

    fn rms_of_last_half(audio: &[f32]) -> f64 {
        let tail = &audio[audio.len() / 2..];
        (tail.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / tail.len() as f64).sqrt()
    }

    fn gain_db_at(params: &ParametricEqParams, freq_hz: f64) -> f64 {
        let mut processor = prepared(params);
        let mut audio = sine(freq_hz, 24_000);
        let input_rms = rms_of_last_half(&audio);

        run(&mut processor, &EventBuffer::new(0), &mut audio);

        20.0 * (rms_of_last_half(&audio) / input_rms).log10()
    }

    #[test]
    fn a_bell_boosts_its_centre_by_the_set_gain_and_leaves_far_frequencies_alone() {
        let params = with_band(4, bell(1_000.0, 6.0));

        assert!((gain_db_at(&params, 1_000.0) - 6.0).abs() < 0.2);
        assert!(gain_db_at(&params, 100.0).abs() < 0.2);
    }

    #[test]
    fn a_low_pass_cuts_high_frequencies_by_at_least_30_db() {
        let params = with_band(
            4,
            EqBand {
                kind: EqBandKind::LowPass,
                q: 0.707,
                ..bell(1_000.0, 0.0)
            },
        );

        assert!(gain_db_at(&params, 10_000.0) < -30.0);
        assert!(gain_db_at(&params, 100.0).abs() < 0.2);
    }

    #[test]
    fn the_measured_response_matches_the_plotted_curve() {
        let params = with_band(2, bell(500.0, -9.0));
        let coeffs = biquad_coeffs(FilterKind::Bell, 500.0, -9.0, 1.0, RATE);

        let plotted = f64::from(magnitude_db(&coeffs, 700.0, RATE));

        assert!((gain_db_at(&params, 700.0) - plotted).abs() < 0.1);
    }

    #[test]
    fn disabled_bands_do_nothing() {
        let params = with_band(
            4,
            EqBand {
                enabled: false,
                ..bell(1_000.0, 12.0)
            },
        );
        let mut processor = prepared(&params);
        let mut audio = sine(1_000.0, 1_000);
        let original = audio.clone();

        run(&mut processor, &EventBuffer::new(0), &mut audio);

        assert_eq!(audio, original);
    }

    #[test]
    fn a_gain_change_glides_instead_of_jumping() {
        let params = with_band(4, bell(1_000.0, 0.0));
        let mut processor = prepared(&params);
        let mut events = EventBuffer::new(2);
        events
            .push(Event::ParamChange {
                offset: 0,
                param: "eq.4.gain_db".parse().unwrap(),
                value: 18.0,
            })
            .unwrap();
        let mut audio = sine(1_000.0, 4_800);

        run(&mut processor, &events, &mut audio);

        let first_cycle_peak = audio[..48].iter().fold(0.0_f32, |p, s| p.max(s.abs()));
        let last_cycle_peak = audio[4_700..].iter().fold(0.0_f32, |p, s| p.max(s.abs()));
        assert!(
            first_cycle_peak < 1.2,
            "starts near unity: {first_cycle_peak}"
        );
        assert!(last_cycle_peak > 6.0, "ends near +18 dB: {last_cycle_peak}");
    }

    #[test]
    fn silence_after_a_burst_stays_finite_and_decays() {
        let params = with_band(0, bell(80.0, 12.0));
        let mut processor = prepared(&params);
        let mut audio = sine(80.0, 4_800);
        audio.extend(std::iter::repeat_n(0.0, 480_000));

        run(&mut processor, &EventBuffer::new(0), &mut audio);

        assert!(audio.iter().all(|sample| sample.is_finite()));
        let tail_peak = audio[audio.len() - 1_000..]
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(tail_peak < 1e-6, "{tail_peak}");
    }

    #[test]
    fn reset_clears_the_filter_history() {
        let params = with_band(0, bell(100.0, 12.0));
        let mut processor = prepared(&params);
        run(
            &mut processor,
            &EventBuffer::new(0),
            &mut sine(100.0, 2_000),
        );

        processor.reset();
        let mut silence = vec![0.0; 256];
        run(&mut processor, &EventBuffer::new(0), &mut silence);

        assert!(silence.iter().all(|sample| sample.abs() < 1e-12));
    }

    #[test]
    fn bad_events_are_ignored() {
        let mut processor = prepared(&ParametricEqParams::default());

        processor.set_param("gain.pan".parse().unwrap(), 0.5);
        processor.set_param("eq.9.q".parse().unwrap(), 2.0);
        processor.set_param("eq.1.gain_db".parse().unwrap(), f64::INFINITY);

        assert_eq!(processor.bands[1].gain_db.target(), 0.0);
    }

    fn event_at(offset: u32, param: &str, value: f64) -> EventBuffer {
        let mut events = EventBuffer::new(2);
        events
            .push(Event::ParamChange {
                offset,
                param: param.parse().unwrap(),
                value,
            })
            .unwrap();
        events
    }

    fn peak(audio: &[f32]) -> f32 {
        audio
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn enabling_a_band_fades_in_instead_of_switching_on() {
        let mut params = with_band(4, bell(1_000.0, 12.0));
        params.bands[4].enabled = false;
        let mut processor = prepared(&params);
        let mut audio = sine(1_000.0, 4_800);
        let original = audio.clone();

        run(
            &mut processor,
            &event_at(1_000, "eq.4.enabled", 1.0),
            &mut audio,
        );

        for frame in 1_000..1_004 {
            assert!(
                (audio[frame] - original[frame]).abs() < 0.05,
                "frame {frame}"
            );
        }
        assert!(peak(&audio[4_700..]) > 3.0, "the band ends fully on");
    }

    #[test]
    fn disabling_a_band_fades_out_instead_of_switching_off() {
        let mut processor = prepared(&with_band(4, bell(1_000.0, 12.0)));
        let mut audio = sine(1_000.0, 4_800);
        let original = audio.clone();

        run(
            &mut processor,
            &event_at(2_400, "eq.4.enabled", 0.0),
            &mut audio,
        );

        let just_after: Vec<f32> = (2_400..2_448)
            .map(|frame| (audio[frame] - original[frame]).abs())
            .collect();
        assert!(peak(&just_after) > 1.0, "still mostly filtered right after");
        for frame in 4_700..4_800 {
            assert!(
                (audio[frame] - original[frame]).abs() < 1e-3,
                "frame {frame}"
            );
        }
    }

    #[test]
    fn a_kind_change_fades_out_switches_and_fades_back_in() {
        let params = with_band(4, bell(1_000.0, 12.0));
        let mut changed = prepared(&params);
        let mut unchanged = prepared(&params);
        let mut audio = sine(10_000.0, 9_600);
        let mut baseline = audio.clone();
        // Kind index 3 is the low-pass.
        let events = event_at(1_000, "eq.4.kind", 3.0);

        run(&mut changed, &events, &mut audio);
        run(&mut unchanged, &EventBuffer::new(0), &mut baseline);

        for frame in 1_000..1_004 {
            assert!(
                (audio[frame] - baseline[frame]).abs() < 0.05,
                "frame {frame}"
            );
        }
        assert!(peak(&audio[9_000..]) < 0.05, "ends as a 1 kHz low-pass");
        assert!(peak(&baseline[9_000..]) > 0.9, "a bell leaves 10 kHz alone");
    }

    fn tapped(capacity: usize) -> (EqProcessor, rtrb::Consumer<f32>) {
        let (producer, consumer) = rtrb::RingBuffer::new(capacity);
        let mut processor = EqProcessor::with_tap(&ParametricEqParams::default(), producer);
        processor.prepare(ProcessConfig {
            sample_rate: RATE,
            max_block_size: 512,
            input_channels: 2,
            output_channels: 2,
        });
        (processor, consumer)
    }

    #[test]
    fn the_tap_receives_the_processed_signal_as_mono() {
        let (mut processor, mut tap) = tapped(1_024);
        let mut audio = sine(1_000.0, 480);

        run(&mut processor, &EventBuffer::new(0), &mut audio);

        for (frame, processed) in audio.iter().enumerate() {
            let tapped = tap.pop().expect("one tap sample per frame");
            assert!((tapped - processed).abs() < 1e-6, "frame {frame}");
        }
        assert!(tap.pop().is_err());
    }

    #[test]
    fn a_full_tap_drops_samples_and_keeps_processing() {
        let (mut processor, tap) = tapped(100);
        let mut audio = sine(1_000.0, 480);
        let mut untapped = audio.clone();

        run(&mut processor, &EventBuffer::new(0), &mut audio);
        run(
            &mut prepared(&ParametricEqParams::default()),
            &EventBuffer::new(0),
            &mut untapped,
        );

        assert_eq!(tap.slots(), 100, "the ring keeps its first 100 samples");
        assert_eq!(audio, untapped);
    }

    #[test]
    fn every_parameter_of_every_kind_can_change_while_processing() {
        let mut processor = prepared(&with_band(0, bell(1_000.0, 6.0)));
        let changes = [
            (EqParam::FreqHz, 2_000.0),
            (EqParam::Q, 2.0),
            (EqParam::GainDb, -3.0),
            (EqParam::Kind, 1.0),
            (EqParam::Kind, 2.0),
            (EqParam::Kind, 3.0),
            (EqParam::Kind, 4.0),
            (EqParam::Enabled, 0.0),
            // With the band off the next kind applies at once, without a fade.
            (EqParam::Kind, 0.0),
            (EqParam::Enabled, 1.0),
        ];
        for (param, value) in changes {
            let mut events = EventBuffer::new(1);
            events
                .push(Event::ParamChange {
                    offset: 0,
                    param: ParamId::Eq { band: 0, param },
                    value,
                })
                .unwrap();
            let mut audio = vec![0.5; 4_096];

            run(&mut processor, &events, &mut audio);

            assert!(
                audio.iter().all(|sample| sample.is_finite()),
                "{param:?} {value}"
            );
        }
        assert_eq!(processor.bands[0].kind, EqBandKind::Bell);
    }
}
