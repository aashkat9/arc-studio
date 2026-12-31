//! An asset past the streaming threshold plays from a decoded cache file. The mixdown must be
//! the same samples as when the audio is held in RAM.

mod common;

use std::path::Path;

use common::project_path;
use daw_audio::{AssetCache, compile, offline_config, render_all};
use daw_core::{ProcessKind, Session, render_mixdown};
use daw_model::{ClipId, EditCommand, OutputTarget, Tick, TrackId};
use tempfile::TempDir;

const SAMPLE_RATE: u32 = 48_000;
/// Six channels of 16-bit audio decode to 24 bytes a frame, so 1.5 million frames pass the
/// 32 MiB threshold in half a minute of audio.
const CHANNELS: u16 = 6;
const FRAMES: u32 = 1_500_000;

fn write_long_wav(path: &Path) {
    let spec = hound::WavSpec {
        channels: CHANNELS,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for frame in 0..FRAMES {
        let phase = std::f64::consts::TAU * 220.0 * f64::from(frame) / f64::from(SAMPLE_RATE);
        let sample = (phase.sin() * 12_000.0) as i16;
        writer.write_sample(sample).unwrap();
        writer.write_sample(sample / 2).unwrap();
        for _ in 2..CHANNELS {
            writer.write_sample(0_i16).unwrap();
        }
    }
    writer.finalize().unwrap();
}

#[test]
fn a_long_asset_renders_from_its_cache_file_exactly_like_ram() {
    let dir = TempDir::new().unwrap();
    let project = project_path(&dir, "long.arc");
    let wav = dir.path().join("long.wav");
    write_long_wav(&wav);
    let mut session = Session::create(&project, SAMPLE_RATE, 120.0, ProcessKind::Cli).unwrap();
    let clip = ClipId::new(
        session
            .apply(EditCommand::ClipImport { path: wav.clone() })
            .unwrap()
            .created
            .unwrap(),
    );
    let track = TrackId::new(
        session
            .apply(EditCommand::TrackAdd {
                name: "Long".to_owned(),
                output: OutputTarget::Master,
                kind: Default::default(),
            })
            .unwrap()
            .created
            .unwrap(),
    );
    session
        .apply(EditCommand::PlacementAdd {
            clip,
            track,
            start: Tick(0),
            end: None,
            sub_track: None,
        })
        .unwrap();
    let state = session.state();

    let out = dir.path().join("mix.wav");
    render_mixdown(&project, state, &out).unwrap();
    let streamed: Vec<f32> = hound::WavReader::open(&out)
        .unwrap()
        .samples::<f32>()
        .map(Result::unwrap)
        .collect();

    // The default cache keeps everything in RAM: the same project, decoded the old way.
    let ram = AssetCache::load(state, |_| std::fs::read(&wav)).unwrap();
    let rendered = render_all(&mut compile(state, &ram, offline_config(SAMPLE_RATE)).unwrap());
    let expected: Vec<f32> = rendered
        .left
        .iter()
        .zip(&rendered.right)
        .flat_map(|(left, right)| [*left, *right])
        .collect();

    assert!(expected.iter().any(|sample| sample.abs() > 0.05));
    assert_eq!(streamed, expected);
    let cache_files = common::state_dir()
        .join("decoded")
        .read_dir()
        .unwrap()
        .count();
    assert!(cache_files >= 1, "the long asset was never cached to disk");
}
