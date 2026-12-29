mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::project_path;
use daw_core::{CoreError, Peaks, ProcessKind, Session, waveform_peaks_cached};
use daw_model::{Asset, EditCommand};
use tempfile::TempDir;

const FRAMES: u64 = 1_000;

/// A float WAV whose samples are known exactly: `value(frame, channel)`.
fn write_wav(path: &Path, channels: u16, value: impl Fn(u64, u16) -> f32) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for frame in 0..FRAMES {
        for channel in 0..channels {
            writer.write_sample(value(frame, channel)).unwrap();
        }
    }
    writer.finalize().unwrap();
}

fn ramp(frame: u64) -> f32 {
    frame as f32 / 1_000.0
}

/// A project file that holds `ramp.wav` and the asset that describes it, with a cache folder of
/// its own for the peaks.
struct Rig {
    dir: TempDir,
    project: PathBuf,
    asset: Asset,
}

impl Rig {
    fn cache_dir(&self) -> PathBuf {
        self.dir.path().join("peaks-cache")
    }

    fn cache_file(&self) -> PathBuf {
        self.cache_dir()
            .join(format!("{}.peaks", self.asset.sha256))
    }

    fn peaks(&self) -> Result<Peaks, CoreError> {
        waveform_peaks_cached(&self.project, &self.asset, Some(&self.cache_dir()))
    }
}

fn rig_with_wav(channels: u16, value: impl Fn(u64, u16) -> f32) -> Rig {
    let dir = TempDir::new().unwrap();
    let wav = dir.path().join("ramp.wav");
    write_wav(&wav, channels, value);
    let project = project_path(&dir, "peaks.arc");
    let mut session = Session::create_default(&project, ProcessKind::Cli).unwrap();
    session
        .apply(EditCommand::ClipImport { path: wav })
        .unwrap();
    let asset = session.state().assets.values().next().unwrap().clone();
    drop(session);
    Rig {
        dir,
        project,
        asset,
    }
}

fn buckets(peaks: &Peaks, level: usize) -> Vec<(f32, f32)> {
    peaks.levels[level]
        .buckets
        .iter()
        .map(|bucket| (bucket.min, bucket.max))
        .collect()
}

#[test]
fn a_ramp_has_the_min_and_max_of_each_bucket() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));

    let peaks = rig.peaks().unwrap();

    let sizes: Vec<u32> = peaks.levels.iter().map(|l| l.frames_per_bucket).collect();
    assert_eq!(sizes, [64, 256, 1_024, 4_096, 16_384]);
    assert_eq!(peaks.channels, 1);

    // 1000 frames in buckets of 64: 15 whole ones and a partial one of 40.
    let level0 = buckets(&peaks, 0);
    assert_eq!(level0.len(), 16);
    assert_eq!(level0[0], (ramp(0), ramp(63)));
    assert_eq!(level0[15], (ramp(960), ramp(999)));

    // Level 1 merges four level-0 buckets: frames 0..=255, then 768..=999.
    let level1 = buckets(&peaks, 1);
    assert_eq!(level1.len(), 4);
    assert_eq!(level1[0], (ramp(0), ramp(255)));
    assert_eq!(level1[3], (ramp(768), ramp(999)));

    assert_eq!(buckets(&peaks, 2), [(ramp(0), ramp(999))]);
    assert_eq!(buckets(&peaks, 4), [(ramp(0), ramp(999))]);
}

#[test]
fn channels_are_stored_side_by_side_in_each_bucket() {
    let rig = rig_with_wav(2, |frame, channel| match channel {
        0 => ramp(frame),
        _ => -ramp(frame),
    });

    let peaks = rig.peaks().unwrap();

    assert_eq!(peaks.channels, 2);
    let level0 = buckets(&peaks, 0);
    assert_eq!(level0.len(), 32);
    assert_eq!(level0[0], (ramp(0), ramp(63)));
    assert_eq!(level0[1], (-ramp(63), -ramp(0)));
    assert_eq!(level0[30], (ramp(960), ramp(999)));
    assert_eq!(level0[31], (-ramp(999), -ramp(960)));
}

#[test]
fn a_second_call_reads_the_cache_not_the_project_file() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    let first = rig.peaks().unwrap();
    assert!(rig.cache_file().is_file());

    fs::remove_file(&rig.project).unwrap();
    let second = rig.peaks().unwrap();

    assert_eq!(first, second);
}

#[test]
fn a_damaged_cache_is_rebuilt() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    let first = rig.peaks().unwrap();
    let cached = fs::read(rig.cache_file()).unwrap();
    fs::write(rig.cache_file(), &cached[..cached.len() / 2]).unwrap();

    let rebuilt = rig.peaks().unwrap();

    assert_eq!(rebuilt, first);
    assert_eq!(fs::read(rig.cache_file()).unwrap(), cached);
}

#[test]
fn a_cache_for_another_length_is_not_used() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    rig.peaks().unwrap();
    fs::remove_file(&rig.project).unwrap();
    let longer = Asset {
        frames: FRAMES + 1,
        ..rig.asset.clone()
    };

    // With the cache rejected and the project gone, the only possible answer is an error.
    let result = waveform_peaks_cached(&rig.project, &longer, Some(&rig.cache_dir()));

    assert!(result.is_err());
}

#[test]
fn a_hash_that_is_not_a_plain_name_is_never_used_as_a_cache_path() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    let hostile = Asset {
        sha256: "../../evil".to_owned(),
        ..rig.asset.clone()
    };

    let result = waveform_peaks_cached(&rig.project, &hostile, Some(&rig.cache_dir()));

    // The stored audio does not have that hash, so it is not loaded either.
    assert!(matches!(result, Err(CoreError::Decode(_))));
    assert!(!rig.cache_dir().join("../evil.peaks").exists());
    assert!(!rig.cache_dir().exists() || fs::read_dir(rig.cache_dir()).unwrap().next().is_none());
}

#[test]
fn an_asset_path_that_is_not_a_stored_name_is_refused() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    let outside = Asset {
        path: "../ramp.wav".to_owned(),
        ..rig.asset.clone()
    };

    let result = waveform_peaks_cached(&rig.project, &outside, Some(&rig.cache_dir()));

    assert!(matches!(result, Err(CoreError::InvalidAssetPath { .. })));
}

#[test]
fn an_asset_the_project_does_not_hold_is_a_decode_error() {
    let rig = rig_with_wav(1, |frame, _| ramp(frame));
    let missing = Asset {
        path: "audio/nothing_here.wav".to_owned(),
        sha256: "feedface".to_owned(),
        ..rig.asset.clone()
    };

    let result = waveform_peaks_cached(&rig.project, &missing, Some(&rig.cache_dir()));

    assert!(matches!(result, Err(CoreError::Decode(_))));
}
