//! The recorder thread: empties the capture ring into one WAV file per armed track.
//!
//! The audio callback never touches the disk. It writes captured frames into a ring, and this
//! thread, which may block on I/O, writes them out. Each file is 24-bit PCM at the project
//! rate and is flushed about once a second, so a crash leaves a file that opens and holds
//! everything up to the last flush.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use daw_model::{TrackId, TrackInput};
use hound::{SampleFormat, WavSpec, WavWriter};
use rtrb::Consumer;

use crate::EngineError;

const DRAIN_INTERVAL: Duration = Duration::from_millis(10);
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
/// Full scale of a 24-bit sample.
const PCM24_SCALE: f32 = 8_388_607.0;

/// One take to record: which input channels feed it, and where its file goes.
#[derive(Debug, Clone)]
pub struct TakeSpec {
    /// The armed track.
    pub track: TrackId,
    /// Which input channels it records.
    pub input: TrackInput,
    /// The WAV file to create.
    pub path: PathBuf,
}

/// A take as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedTake {
    /// The track the take belongs to.
    pub track: TrackId,
    /// The finished WAV file.
    pub path: PathBuf,
    /// Frames in the file, at the project rate.
    pub frames: u64,
}

/// What the recorder thread produced.
#[derive(Debug)]
pub(crate) struct Written {
    pub(crate) takes: Vec<FinishedTake>,
    /// The first write error. The takes hold what was written before it.
    pub(crate) error: Option<String>,
}

type Writer = WavWriter<BufWriter<File>>;

struct ActiveTake {
    spec: TakeSpec,
    writer: Writer,
    frames: u64,
    /// A write failed. The file keeps what it has and gets no more.
    failed: bool,
}

/// Owns the thread. [`Recorder::stop`] ends it and gives back the capture ring.
pub(crate) struct Recorder {
    stop: Sender<()>,
    handle: JoinHandle<(Written, Consumer<f32>)>,
}

impl Recorder {
    /// Creates the files and starts the thread, which takes over `capture`.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::WriteWav`] when a file cannot be created, and
    /// [`EngineError::Io`] when the thread cannot start. Files made before the failure are
    /// removed, and `capture` goes back with the error.
    pub(crate) fn start(
        specs: Vec<TakeSpec>,
        sample_rate: u32,
        device_channels: usize,
        capture: Consumer<f32>,
    ) -> Result<Self, (EngineError, Consumer<f32>)> {
        let mut takes: Vec<ActiveTake> = Vec::with_capacity(specs.len());
        for spec in specs {
            match create_writer(&spec, sample_rate) {
                Ok(writer) => takes.push(ActiveTake {
                    spec,
                    writer,
                    frames: 0,
                    failed: false,
                }),
                Err(error) => {
                    remove_files(takes);
                    return Err((error, capture));
                }
            }
        }

        let (ring, ring_receiver) = mpsc::channel();
        let (stop, stop_receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("daw-recorder".to_owned())
            .spawn(move || run(takes, device_channels, &ring_receiver, &stop_receiver));
        match spawned {
            Ok(handle) => {
                let _ = ring.send(capture);
                Ok(Self { stop, handle })
            }
            Err(source) => {
                // The files went into the closure that never ran, and are dropped with it.
                let error = EngineError::Io {
                    path: PathBuf::from("daw-recorder"),
                    source,
                };
                Err((error, capture))
            }
        }
    }

    /// Writes what is left in the ring, finishes the files and ends the thread. The ring is
    /// `None` when the thread panicked.
    pub(crate) fn stop(self) -> (Written, Option<Consumer<f32>>) {
        let _ = self.stop.send(());
        match self.handle.join() {
            Ok((written, capture)) => (written, Some(capture)),
            Err(_) => {
                let written = Written {
                    takes: Vec::new(),
                    error: Some("the recorder thread stopped unexpectedly".to_owned()),
                };
                (written, None)
            }
        }
    }
}

fn create_writer(spec: &TakeSpec, sample_rate: u32) -> Result<Writer, EngineError> {
    let wav_spec = WavSpec {
        channels: spec.input.channel_count() as u16,
        sample_rate,
        bits_per_sample: 24,
        sample_format: SampleFormat::Int,
    };
    WavWriter::create(&spec.path, wav_spec).map_err(|source| EngineError::WriteWav {
        path: spec.path.clone(),
        source,
    })
}

fn remove_files(takes: Vec<ActiveTake>) {
    let paths: Vec<PathBuf> = takes.iter().map(|take| take.spec.path.clone()).collect();
    drop(takes);
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

fn run(
    mut takes: Vec<ActiveTake>,
    device_channels: usize,
    ring: &Receiver<Consumer<f32>>,
    stop: &Receiver<()>,
) -> (Written, Consumer<f32>) {
    let Ok(mut capture) = ring.recv() else {
        // Dropped before the ring arrived: nothing was recorded. The ring is gone with the
        // owner, so make an empty one to satisfy the return type.
        let (_, empty) = rtrb::RingBuffer::new(1);
        let written = finish(takes, None);
        return (written, empty);
    };

    let mut frames_buffer: Vec<f32> = Vec::with_capacity(capture.slots().max(1));
    let mut first_error: Option<String> = None;
    let mut last_flush = Instant::now();
    loop {
        drain(
            &mut capture,
            &mut takes,
            device_channels,
            &mut frames_buffer,
            &mut first_error,
        );
        match stop.recv_timeout(DRAIN_INTERVAL) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                drain(
                    &mut capture,
                    &mut takes,
                    device_channels,
                    &mut frames_buffer,
                    &mut first_error,
                );
                break;
            }
        }
        if last_flush.elapsed() >= FLUSH_INTERVAL {
            flush(&mut takes, &mut first_error);
            last_flush = Instant::now();
        }
    }
    let written = finish(takes, first_error);
    if let Some(error) = &written.error {
        tracing::warn!(%error, "a take could not be written in full");
    }
    (written, capture)
}

/// Moves everything in the ring into the files.
fn drain(
    capture: &mut Consumer<f32>,
    takes: &mut [ActiveTake],
    device_channels: usize,
    buffer: &mut Vec<f32>,
    first_error: &mut Option<String>,
) {
    let available = capture.slots() / device_channels * device_channels;
    if available == 0 {
        return;
    }
    buffer.clear();
    let Ok(chunk) = capture.read_chunk(available) else {
        return;
    };
    let (first, second) = chunk.as_slices();
    buffer.extend_from_slice(first);
    buffer.extend_from_slice(second);
    chunk.commit_all();

    for take in takes.iter_mut().filter(|take| !take.failed) {
        if let Err(error) = write_take(take, buffer, device_channels) {
            take.failed = true;
            first_error.get_or_insert(error);
        }
    }
}

/// Writes the channels one take listens to. A channel the device does not have is silent.
fn write_take(
    take: &mut ActiveTake,
    interleaved: &[f32],
    device_channels: usize,
) -> Result<(), String> {
    let first = usize::from(take.spec.input.first_channel);
    let count = take.spec.input.channel_count();
    for frame in interleaved.chunks_exact(device_channels) {
        for channel in first..first + count {
            let sample = frame.get(channel).copied().unwrap_or(0.0);
            take.writer
                .write_sample(to_pcm24(sample))
                .map_err(|error| format!("{}: {error}", take.spec.path.display()))?;
        }
        take.frames += 1;
    }
    Ok(())
}

fn to_pcm24(sample: f32) -> i32 {
    (sample.clamp(-1.0, 1.0) * PCM24_SCALE).round() as i32
}

fn flush(takes: &mut [ActiveTake], first_error: &mut Option<String>) {
    for take in takes.iter_mut().filter(|take| !take.failed) {
        if let Err(error) = take.writer.flush() {
            take.failed = true;
            first_error.get_or_insert(format!("{}: {error}", take.spec.path.display()));
        }
    }
}

fn finish(takes: Vec<ActiveTake>, mut error: Option<String>) -> Written {
    let mut finished = Vec::with_capacity(takes.len());
    for take in takes {
        let ActiveTake {
            spec,
            writer,
            frames,
            ..
        } = take;
        if let Err(source) = writer.finalize() {
            error.get_or_insert(format!("{}: {source}", spec.path.display()));
        }
        finished.push(FinishedTake {
            track: spec.track,
            path: spec.path,
            frames,
        });
    }
    Written {
        takes: finished,
        error,
    }
}

#[cfg(test)]
mod tests {
    use rtrb::RingBuffer;
    use tempfile::TempDir;

    use super::*;

    fn read_wav(path: &std::path::Path) -> (hound::WavSpec, Vec<i32>) {
        let mut reader = hound::WavReader::open(path).unwrap();
        let spec = reader.spec();
        let samples = reader.samples::<i32>().map(Result::unwrap).collect();
        (spec, samples)
    }

    #[test]
    fn each_take_gets_only_its_own_channels() {
        let dir = TempDir::new().unwrap();
        let mono = dir.path().join("mono.wav");
        let stereo = dir.path().join("stereo.wav");
        let specs = vec![
            TakeSpec {
                track: TrackId::new(1),
                input: TrackInput {
                    first_channel: 1,
                    stereo: false,
                },
                path: mono.clone(),
            },
            TakeSpec {
                track: TrackId::new(2),
                input: TrackInput {
                    first_channel: 2,
                    stereo: true,
                },
                path: stereo.clone(),
            },
        ];
        let (mut writer, reader) = RingBuffer::new(64);
        // Three device channels; the stereo take asks for channels 2 and 3, and 3 is missing.
        for frame in 0..4 {
            let base = frame as f32 * 0.1;
            for sample in [base, base + 0.01, base + 0.02] {
                writer.push(sample).unwrap();
            }
        }

        let recorder = Recorder::start(specs, 48_000, 3, reader).unwrap();
        let (written, ring) = recorder.stop();

        assert!(ring.is_some());
        assert_eq!(written.error, None);
        assert_eq!(written.takes.len(), 2);
        assert_eq!(written.takes[0].frames, 4);
        let (mono_spec, mono_samples) = read_wav(&mono);
        assert_eq!(mono_spec.channels, 1);
        assert_eq!(mono_spec.bits_per_sample, 24);
        assert_eq!(mono_spec.sample_rate, 48_000);
        assert_eq!(mono_samples.len(), 4);
        assert_eq!(mono_samples[1], to_pcm24(0.1 + 0.01));
        let (stereo_spec, stereo_samples) = read_wav(&stereo);
        assert_eq!(stereo_spec.channels, 2);
        assert_eq!(stereo_samples.len(), 8);
        assert_eq!(stereo_samples[2], to_pcm24(0.1 + 0.02));
        assert_eq!(stereo_samples[3], 0, "a channel the device lacks is silent");
    }

    #[test]
    fn a_file_that_cannot_be_created_stops_the_start_and_cleans_up() {
        let dir = TempDir::new().unwrap();
        let good = dir.path().join("good.wav");
        let bad = dir.path().join("missing-folder").join("bad.wav");
        let input = TrackInput {
            first_channel: 0,
            stereo: false,
        };
        let specs = vec![
            TakeSpec {
                track: TrackId::new(1),
                input,
                path: good.clone(),
            },
            TakeSpec {
                track: TrackId::new(2),
                input,
                path: bad,
            },
        ];
        let (_writer, reader) = RingBuffer::<f32>::new(8);

        let result = Recorder::start(specs, 48_000, 1, reader);

        assert!(matches!(result, Err((EngineError::WriteWav { .. }, _))));
        assert!(!good.exists(), "the first file was removed");
    }

    #[test]
    fn samples_beyond_full_scale_are_clipped() {
        assert_eq!(to_pcm24(2.0), 8_388_607);
        assert_eq!(to_pcm24(-2.0), -8_388_607);
        assert_eq!(to_pcm24(0.0), 0);
    }

    /// `/dev/full` accepts the file and refuses the data, like a disk that filled up.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_take_that_cannot_be_written_reports_the_first_error() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("full.wav");
        std::os::unix::fs::symlink("/dev/full", &path).unwrap();
        let spec = TakeSpec {
            track: TrackId::new(1),
            input: TrackInput {
                first_channel: 0,
                stereo: false,
            },
            path: path.clone(),
        };
        let (mut writer, reader) = RingBuffer::new(1 << 16);
        let Ok(recorder) = Recorder::start(vec![spec], 48_000, 1, reader) else {
            // Writing the header already failed, which is as good an outcome.
            return;
        };
        for _ in 0..40_000 {
            writer.push(0.5).unwrap();
        }
        // Long enough for the periodic flush to run.
        std::thread::sleep(FLUSH_INTERVAL + DRAIN_INTERVAL * 3);

        let (written, ring) = recorder.stop();

        assert!(
            written
                .error
                .is_some_and(|error| error.contains("full.wav"))
        );
        assert!(ring.is_some());
    }
}
