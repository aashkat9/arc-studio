//! Renders a melody through a VST3 plugin to a WAV file; an effect gets a 440 Hz tone:
//! `cargo run -p daw-vst3 --release --example render -- <bundle> <out.wav>`.

use std::error::Error;
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use daw_vst3::{
    ActivateConfig, Activation, BusDirection, BusKind, Modules, RenderMode, Tail, Transport,
    Vst3Instance, Vst3Module, Vst3Processor,
};

const SAMPLE_RATE: u32 = 48_000;
const FRAMES: usize = 512;
/// Half a second, a quarter note at 120 BPM.
const NOTE_FRAMES: usize = SAMPLE_RATE as usize / 2;
/// C major from C4.
const MELODY: [u8; 8] = [60, 62, 64, 65, 67, 69, 71, 72];
const MAX_TAIL_FRAMES: usize = 5 * SAMPLE_RATE as usize;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(bundle), Some(out)) = (args.next(), args.next()) else {
        eprintln!("usage: render <bundle.vst3> <out.wav>");
        return ExitCode::FAILURE;
    };
    match render(&bundle, &out) {
        Ok(peak) if peak > 0.0 && peak.is_finite() => {
            println!("peak: {peak}");
            ExitCode::SUCCESS
        }
        Ok(peak) => {
            eprintln!("the result is silent or not finite, peak: {peak}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// The first class with a note input, or else the first class.
fn open(module: Vst3Module) -> Result<(Vst3Instance, bool), Box<dyn Error>> {
    let classes = module.classes();
    for class in &classes {
        let instance =
            Vst3Instance::create(module, class.id, RenderMode::Offline, Arc::new(|| {}))?;
        let plays_notes = instance
            .buses()
            .iter()
            .any(|bus| bus.kind == BusKind::Event && bus.direction == BusDirection::Input);
        if plays_notes {
            println!("instrument: {}", class.name);
            return Ok((instance, true));
        }
    }
    let class = classes.first().ok_or("the bundle holds no plugin")?;
    println!("effect: {}", class.name);
    Ok((
        Vst3Instance::create(module, class.id, RenderMode::Offline, Arc::new(|| {}))?,
        false,
    ))
}

/// Writes the file and returns the loudest sample, or infinity if one is not finite.
fn render(bundle: &Path, out: &Path) -> Result<f32, Box<dyn Error>> {
    let (mut instance, plays_notes) = open(Modules::default().load(bundle)?)?;
    let Activation {
        tail,
        mut processor,
        ..
    } = instance.activate(
        ActivateConfig {
            sample_rate: f64::from(SAMPLE_RATE),
            max_frames: FRAMES as u32,
        },
        &[],
    )?;
    let tail_frames = match tail {
        Tail::None => 0,
        Tail::Samples(samples) => MAX_TAIL_FRAMES.min(samples as usize),
        Tail::Infinite => MAX_TAIL_FRAMES,
    };

    // As in the application, audio runs on a thread other than the plugin's own.
    let audio = std::thread::scope(|scope| {
        scope
            .spawn(|| play(&mut processor, plays_notes, tail_frames))
            .join()
    });
    let (left, right) = audio.map_err(|_| "the audio thread panicked")??;
    drop(processor);

    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(out, spec)?;
    let mut peak = 0.0_f32;
    for (&left, &right) in left.iter().zip(&right) {
        for sample in [left, right] {
            writer.write_sample(sample)?;
            peak = if sample.is_finite() {
                peak.max(sample.abs())
            } else {
                f32::INFINITY
            };
        }
    }
    writer.finalize()?;
    Ok(peak)
}

fn play(
    processor: &mut Vst3Processor,
    plays_notes: bool,
    tail_frames: usize,
) -> Result<(Vec<f32>, Vec<f32>), daw_vst3::ProcessError> {
    let song_frames = MELODY.len() * NOTE_FRAMES;
    let total = song_frames + tail_frames;
    let (mut left, mut right) = (vec![0.0; total], vec![0.0; total]);
    if !plays_notes {
        for (frame, (left, right)) in left[..song_frames].iter_mut().zip(&mut right).enumerate() {
            let phase = TAU * 440.0 * frame as f64 / f64::from(SAMPLE_RATE);
            *left = (phase.sin() * 0.5) as f32;
            *right = *left;
        }
    }

    let blocks = left.chunks_mut(FRAMES).zip(right.chunks_mut(FRAMES));
    for (block, (left, right)) in blocks.enumerate() {
        let start = block * FRAMES;
        if plays_notes {
            // The note ends first, then the next one starts.
            for (index, &key) in MELODY.iter().enumerate() {
                for (frame, on) in [
                    (index * NOTE_FRAMES, true),
                    ((index + 1) * NOTE_FRAMES, false),
                ] {
                    if !(start..start + left.len()).contains(&frame) {
                        continue;
                    }
                    let offset = (frame - start) as u32;
                    if on {
                        processor.note_on(offset, 0, key, 0.8, i32::from(key));
                    } else {
                        processor.note_off(offset, 0, key, i32::from(key));
                    }
                }
            }
        }
        let quarters = start as f64 / NOTE_FRAMES as f64;
        let transport = Transport {
            playing: true,
            samples: start as i64,
            quarters,
            bar_start: (quarters / 4.0).floor() * 4.0,
            ..Transport::default()
        };
        processor.process(&transport, left, right, std::iter::empty())?;
    }
    Ok((left, right))
}
