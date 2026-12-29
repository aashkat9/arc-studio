use std::path::Path;

use daw_audio::{AudioInfo, Decoded, decode_file, decode_file_streaming, probe_file, resample};

fn sine(sample_rate: u32, seconds: u32, channels: usize) -> Decoded {
    let frames = (sample_rate * seconds) as usize;
    let mut samples = Vec::with_capacity(frames * channels);
    for frame in 0..frames {
        let phase = frame as f32 / sample_rate as f32 * 440.0 * std::f32::consts::TAU;
        for _ in 0..channels {
            samples.push(phase.sin());
        }
    }
    Decoded {
        samples,
        channels,
        sample_rate,
    }
}

#[test]
fn resample_44100_to_48000_keeps_one_second_of_frames() {
    let resampled = resample(sine(44_100, 1, 2), 48_000).unwrap();

    assert_eq!(resampled.sample_rate, 48_000);
    assert_eq!(resampled.channels, 2);
    assert!(resampled.frames().abs_diff(48_000) <= 2);
}

#[test]
fn resample_same_rate_returns_input_unchanged() {
    let original = sine(48_000, 1, 2);
    let expected = original.samples.clone();

    let resampled = resample(original, 48_000).unwrap();

    assert_eq!(resampled.samples, expected);
}

#[test]
fn decode_file_reads_every_packet_of_a_wav() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sine.wav");
    write_wav(&path, &sine(44_100, 2, 2));

    let decoded = decode_file(&path).unwrap();

    assert_eq!(decoded.sample_rate, 44_100);
    assert_eq!(decoded.channels, 2);
    assert_eq!(decoded.frames(), 88_200);
}

/// Minimal 16-bit PCM WAV writer so the decode test needs no extra dependency.
fn write_wav(path: &Path, audio: &Decoded) {
    let data: Vec<u8> = audio
        .samples
        .iter()
        .flat_map(|s| ((s * i16::MAX as f32) as i16).to_le_bytes())
        .collect();
    let channels = audio.channels as u16;
    let byte_rate = audio.sample_rate * u32::from(channels) * 2;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(channels.to_le_bytes());
    wav.extend(audio.sample_rate.to_le_bytes());
    wav.extend(byte_rate.to_le_bytes());
    wav.extend((channels * 2).to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    std::fs::write(path, wav).unwrap();
}

/// Lossy codecs add encoder delay and padding, so allow a few thousand frames of slack.
fn assert_decodes_half_second_stereo_tone(fixture: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);

    let decoded = decode_file(&path).unwrap();

    assert_eq!(decoded.sample_rate, 44_100);
    assert_eq!(decoded.channels, 2);
    assert!(
        decoded.frames().abs_diff(22_050) <= 3_000,
        "got {} frames",
        decoded.frames()
    );
    assert!(
        decoded.samples.iter().any(|s| s.abs() > 0.05),
        "decoded audio is silent"
    );
}

#[test]
fn decode_file_reads_flac() {
    assert_decodes_half_second_stereo_tone("tone.flac");
}

#[test]
fn decode_file_reads_ogg_vorbis() {
    assert_decodes_half_second_stereo_tone("tone.ogg");
}

#[test]
fn decode_file_reads_mp3() {
    assert_decodes_half_second_stereo_tone("tone.mp3");
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn info_by_decoding(path: &Path) -> AudioInfo {
    let decoded = decode_file(path).unwrap();
    AudioInfo {
        sample_rate: decoded.sample_rate,
        channels: decoded.channels,
        frames: decoded.frames() as u64,
    }
}

/// Import trusts `probe_file`, so its frame count must match a full decode for every format,
/// including those where it reads the header instead of decoding.
#[test]
fn probe_file_agrees_with_a_full_decode_for_every_format() {
    let folder = tempfile::tempdir().unwrap();
    let wav = folder.path().join("sine.wav");
    write_wav(&wav, &sine(44_100, 1, 2));
    let paths = [
        wav,
        fixture("tone.flac"),
        fixture("tone.ogg"),
        fixture("tone.mp3"),
    ];

    for path in paths {
        assert_eq!(
            probe_file(&path).unwrap(),
            info_by_decoding(&path),
            "{}",
            path.display()
        );
    }
}

/// Peaks are built from the streamed chunks, so they must add up to the whole decode.
#[test]
fn streaming_decode_hands_over_exactly_the_samples_decode_file_returns() {
    for name in ["tone.flac", "tone.ogg", "tone.mp3"] {
        let path = fixture(name);
        let whole = decode_file(&path).unwrap();

        let mut joined = Vec::new();
        let mut chunks = 0;
        let info = decode_file_streaming(&path, |chunk| {
            joined.extend_from_slice(chunk);
            chunks += 1;
        })
        .unwrap();

        assert_eq!(joined, whole.samples, "{name}");
        assert_eq!(
            (info.sample_rate, info.channels),
            (whole.sample_rate, whole.channels)
        );
        assert!(chunks > 1, "{name} should arrive in several packets");
    }
}
