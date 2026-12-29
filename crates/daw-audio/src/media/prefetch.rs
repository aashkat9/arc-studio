//! The disk prefetch thread: keeps the chunks that the playhead is about to reach loaded in
//! every [`StreamSource`], so the audio thread never waits for the disk.
//!
//! The thread follows the playhead the audio thread publishes, reads ahead of it (and past a
//! loop end, to the loop start), and fills the chunk slots that nothing needs any more.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::media::stream::{CHUNK_FRAMES, SLOTS, StreamRegion, StreamSource};
use crate::worker::Worker;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// How far ahead of the playhead chunks are kept loaded.
const LOOKAHEAD_SECONDS: f64 = 2.0;
/// How much audio must be loaded before playback starts, and how much of a loop start is
/// loaded ahead of the loop end.
const READY_SECONDS: f64 = 0.5;

pub(crate) enum PrefetchMessage {
    /// Everything the engine plays from disk, replacing the earlier plan.
    Plan(Vec<StreamRegion>),
    /// The loop range in graph samples, or `None` when not looping.
    Loop(Option<(u64, u64)>),
}

/// Owns the prefetch thread. The thread stops when this is dropped.
pub(crate) struct Prefetcher {
    worker: Worker<PrefetchMessage>,
    failures: Arc<ReadFailures>,
}

/// The disk reads that failed, for the control thread to report. Neither side is the audio
/// thread, so a mutex is fine.
#[derive(Default)]
struct ReadFailures {
    count: AtomicU64,
    last: Mutex<String>,
}

impl ReadFailures {
    fn record(&self, message: String) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = message;
        self.count.fetch_add(1, Ordering::Release);
    }
}

impl Prefetcher {
    /// `playhead` is the graph position the audio thread publishes.
    // shortcut: the thread runs at normal priority. Lower it when profiling shows the disk
    // reads competing with the audio threads.
    pub(crate) fn spawn(playhead: Arc<AtomicU64>, sample_rate: u32) -> Self {
        let failures = Arc::new(ReadFailures::default());
        let thread_failures = Arc::clone(&failures);
        let worker = Worker::spawn("daw-prefetch", move |receiver| {
            run(&receiver, &playhead, sample_rate, &thread_failures);
        });
        Self { worker, failures }
    }

    /// Chunks that could not be read. A chunk that keeps failing counts once until a read of
    /// it works.
    pub(crate) fn read_errors(&self) -> u64 {
        self.failures.count.load(Ordering::Acquire)
    }

    pub(crate) fn last_read_error(&self) -> String {
        self.failures
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn send(&self, message: PrefetchMessage) {
        self.worker.send(message);
    }
}

/// Frames of audio that must be loaded before playback starts.
pub(crate) fn ready_frames(sample_rate: u32) -> u64 {
    seconds_to_frames(READY_SECONDS, sample_rate)
}

fn seconds_to_frames(seconds: f64, sample_rate: u32) -> u64 {
    (seconds * f64::from(sample_rate)).round() as u64
}

/// Whether every chunk the graph reads while playing `from..from + frames` is loaded.
pub(crate) fn window_loaded(regions: &[StreamRegion], from: u64, frames: u64) -> bool {
    regions.iter().all(|region| {
        region
            .chunks(from, from.saturating_add(frames))
            .all(|chunk| region.source.has_chunk(chunk))
    })
}

/// Reads that found their chunk missing, summed over the distinct sources in `regions`.
pub(crate) fn total_misses(regions: &[StreamRegion]) -> u64 {
    let mut by_source = BTreeMap::new();
    for region in regions {
        by_source.insert(Arc::as_ptr(&region.source) as usize, region.source.misses());
    }
    by_source.values().sum()
}

/// A chunk some region will read soon.
struct Wanted<'a> {
    source: &'a Arc<StreamSource>,
    chunk: u64,
    /// The graph time it is first read at. Earlier chunks load first.
    due: u64,
}

/// The chunks to have loaded when the playhead is at `position`, the soonest first, at most
/// `SLOTS` per source so they always fit.
fn wanted_chunks<'a>(
    regions: &'a [StreamRegion],
    loop_range: Option<(u64, u64)>,
    position: u64,
    sample_rate: u32,
) -> Vec<Wanted<'a>> {
    let lookahead = seconds_to_frames(LOOKAHEAD_SECONDS, sample_rate);
    let loop_ahead = seconds_to_frames(READY_SECONDS, sample_rate);

    // (from, to, due time of `from`): the playhead's window, and the loop start after it.
    let mut windows = Vec::new();
    match loop_range {
        Some((loop_start, loop_end)) => {
            // Past the loop end the audio thread wraps to the start on its next block.
            let position = if position >= loop_end {
                loop_start
            } else {
                position
            };
            let to = position.saturating_add(lookahead).min(loop_end);
            windows.push((position, to, position));
            if position.saturating_add(lookahead) > loop_end {
                let due = position + (loop_end - position);
                windows.push((loop_start, loop_start.saturating_add(loop_ahead), due));
            }
        }
        None => windows.push((position, position.saturating_add(lookahead), position)),
    }

    let mut wanted = Vec::new();
    for (from, to, window_due) in windows {
        for region in regions {
            for chunk in region.chunks(from, to) {
                let due = window_due + region.due(chunk).saturating_sub(from);
                wanted.push(Wanted {
                    source: &region.source,
                    chunk,
                    due,
                });
            }
        }
    }
    wanted.sort_by_key(|entry| entry.due);

    let mut seen = BTreeSet::new();
    let mut per_source: Vec<(usize, usize)> = Vec::new();
    wanted.retain(|entry| {
        let source = Arc::as_ptr(entry.source) as usize;
        if !seen.insert((source, entry.chunk)) {
            return false;
        }
        match per_source.iter_mut().find(|(known, _)| *known == source) {
            Some((_, count)) if *count >= SLOTS => false,
            Some((_, count)) => {
                *count += 1;
                true
            }
            None => {
                per_source.push((source, 1));
                true
            }
        }
    });
    wanted
}

fn run(
    receiver: &Receiver<PrefetchMessage>,
    playhead: &AtomicU64,
    sample_rate: u32,
    failures: &ReadFailures,
) {
    // Chunks whose last read failed, so the retries do not flood the log.
    let mut failing = BTreeSet::new();
    let mut regions: Vec<StreamRegion> = Vec::new();
    let mut loop_range = None;
    let mut left = vec![0.0_f32; CHUNK_FRAMES];
    let mut right = vec![0.0_f32; CHUNK_FRAMES];
    loop {
        let message = if regions.is_empty() {
            // Nothing streams, so there is nothing to poll for.
            match receiver.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            }
        } else {
            match receiver.recv_timeout(POLL_INTERVAL) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        for message in message.into_iter().chain(receiver.try_iter()) {
            match message {
                PrefetchMessage::Plan(plan) => regions = plan,
                PrefetchMessage::Loop(range) => loop_range = range,
            }
        }
        fill_wanted(
            &regions,
            loop_range,
            playhead,
            sample_rate,
            &mut left,
            &mut right,
            &mut |source, chunk, result| match result {
                Ok(()) => {
                    failing.remove(&(source, chunk));
                }
                Err(error) => {
                    if failing.insert((source, chunk)) {
                        tracing::warn!(chunk, %error, "could not read streamed audio");
                        failures.record(error.to_string());
                    }
                }
            },
        );
    }
}

/// Loads what is missing, nearest first. Stops early when the playhead has moved on a chunk,
/// so a seek is not stuck behind reads for the old position.
fn fill_wanted(
    regions: &[StreamRegion],
    loop_range: Option<(u64, u64)>,
    playhead: &AtomicU64,
    sample_rate: u32,
    left: &mut [f32],
    right: &mut [f32],
    loaded: &mut dyn FnMut(usize, u64, io::Result<()>),
) {
    let started_at = playhead.load(Ordering::Relaxed);
    let wanted = wanted_chunks(regions, loop_range, started_at, sample_rate);
    for entry in &wanted {
        if entry.source.has_chunk(entry.chunk) {
            continue;
        }
        let keep: Vec<u64> = wanted
            .iter()
            .filter(|other| Arc::ptr_eq(other.source, entry.source))
            .map(|other| other.chunk)
            .collect();
        let Some(slot) = entry.source.free_slot(&keep) else {
            continue;
        };
        // A failed read is retried on the next pass; meanwhile the chunk plays as silence.
        let result = entry.source.load_chunk(slot, entry.chunk, left, right);
        loaded(Arc::as_ptr(entry.source) as usize, entry.chunk, result);

        let moved = playhead.load(Ordering::Relaxed).abs_diff(started_at);
        if moved >= CHUNK_FRAMES as u64 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AudioSource;
    use crate::media::stream::tests::{load, numbered_file};

    const RATE: u32 = 48_000;

    fn region(frames: usize, start: u64, source_offset: u64) -> StreamRegion {
        let (dir, file) = numbered_file(frames);
        // The file stays open after its directory is gone, which is all the tests need.
        drop(dir);
        StreamRegion {
            source: Arc::new(StreamSource::new(file)),
            start,
            end: start + frames as u64,
            source_offset,
        }
    }

    fn chunks_of(wanted: &[Wanted<'_>]) -> Vec<u64> {
        wanted.iter().map(|entry| entry.chunk).collect()
    }

    #[test]
    fn a_chunk_that_cannot_be_read_is_counted_once() {
        let (dir, file) = numbered_file(CHUNK_FRAMES);
        // Cut the file short under the open handle, so every read of it fails.
        std::fs::File::options()
            .write(true)
            .open(dir.path().join("a.apld"))
            .unwrap()
            .set_len(0)
            .unwrap();
        let prefetch = Prefetcher::spawn(Arc::new(AtomicU64::new(0)), RATE);
        prefetch.send(PrefetchMessage::Plan(vec![StreamRegion {
            source: Arc::new(StreamSource::new(file)),
            start: 0,
            end: CHUNK_FRAMES as u64,
            source_offset: 0,
        }]));

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while prefetch.read_errors() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Several more retries happen in this time, and none of them counts again.
        std::thread::sleep(POLL_INTERVAL * 5);

        assert_eq!(prefetch.read_errors(), 1);
        assert!(!prefetch.last_read_error().is_empty());
    }

    #[test]
    fn the_chunks_for_two_seconds_ahead_are_wanted_soonest_first() {
        let regions = [region(RATE as usize * 10, 0, 0)];

        let wanted = wanted_chunks(&regions, None, 0, RATE);

        // Two seconds at 48 kHz is 96 000 frames: chunks 0..=5.
        assert_eq!(chunks_of(&wanted), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn the_loop_start_is_wanted_before_the_loop_end() {
        let regions = [region(RATE as usize * 10, 0, 0)];
        let loop_end = RATE as u64;

        let wanted = wanted_chunks(&regions, Some((0, loop_end)), loop_end - 100, RATE);

        // Chunks of the last 100 frames (chunk 2), then the start of the loop (0 and 1).
        assert_eq!(chunks_of(&wanted), [2, 0, 1]);
    }

    #[test]
    fn past_the_loop_end_the_loop_start_is_wanted() {
        let regions = [region(RATE as usize * 10, 0, 0)];

        let wanted = wanted_chunks(&regions, Some((0, 1000)), 5000, RATE);

        assert_eq!(wanted[0].chunk, 0);
    }

    #[test]
    fn a_source_never_wants_more_chunks_than_it_has_slots() {
        let regions = [region(CHUNK_FRAMES * 100, 0, 0)];

        // A 120 s sample rate makes the two-second window 100 chunks long.
        let wanted = wanted_chunks(&regions, None, 0, CHUNK_FRAMES as u32 * 50);

        assert_eq!(wanted.len(), SLOTS);
    }

    #[test]
    fn two_placements_of_one_source_share_chunks() {
        let first = region(CHUNK_FRAMES * 4, 0, 0);
        let second = StreamRegion {
            start: 10,
            ..first.clone()
        };
        let regions = [first, second];

        let wanted = wanted_chunks(&regions, None, 0, RATE);

        assert_eq!(chunks_of(&wanted), [0, 1, 2, 3]);
    }

    #[test]
    fn filling_loads_the_wanted_chunks_and_a_window_check_sees_them() {
        let regions = [region(RATE as usize * 4, 0, 0)];
        let playhead = AtomicU64::new(0);
        let mut left = vec![0.0; CHUNK_FRAMES];
        let mut right = vec![0.0; CHUNK_FRAMES];
        assert!(!window_loaded(&regions, 0, ready_frames(RATE)));

        fill_wanted(
            &regions,
            None,
            &playhead,
            RATE,
            &mut left,
            &mut right,
            &mut |_, _, _| {},
        );

        assert!(window_loaded(&regions, 0, ready_frames(RATE)));
        assert!(regions[0].source.has_chunk(5));
        assert!(!regions[0].source.has_chunk(6));
    }

    #[test]
    fn moving_the_playhead_replaces_chunks_nothing_needs() {
        let regions = [region(CHUNK_FRAMES * 60, 0, 0)];
        let playhead = AtomicU64::new(0);
        let mut left = vec![0.0; CHUNK_FRAMES];
        let mut right = vec![0.0; CHUNK_FRAMES];
        fill_wanted(
            &regions,
            None,
            &playhead,
            RATE,
            &mut left,
            &mut right,
            &mut |_, _, _| {},
        );
        for chunk in 6..SLOTS as u64 {
            load(&regions[0].source, chunk);
        }

        playhead.store(CHUNK_FRAMES as u64 * 40, Ordering::Relaxed);
        fill_wanted(
            &regions,
            None,
            &playhead,
            RATE,
            &mut left,
            &mut right,
            &mut |_, _, _| {},
        );

        assert!(regions[0].source.has_chunk(40));
        assert!(regions[0].source.has_chunk(45));
        assert!(!regions[0].source.has_chunk(0));
    }

    #[test]
    fn the_total_counts_a_shared_source_once() {
        let first = region(CHUNK_FRAMES, 0, 0);
        let second = first.clone();
        first.source.read_frames(0, &mut [0.0; 4], &mut [0.0; 4]);

        assert_eq!(total_misses(&[first, second]), 1);
    }
}
