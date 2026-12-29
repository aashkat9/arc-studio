//! Audio sources that read a decoded cache file instead of keeping the audio in RAM.
//!
//! [`StreamSource`] is for live playback: the audio thread only copies chunks that the prefetch
//! thread has already loaded, and plays silence for a chunk that is not there yet.
//! [`FileSource`] is for offline rendering, which may block on the disk.

use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use crate::AudioSource;
use crate::media::decoded_file::DecodedFile;

/// Frames in one chunk, about a third of a second at 48 kHz.
pub(crate) const CHUNK_FRAMES: usize = 16_384;
/// Chunks one source keeps in RAM. With [`CHUNK_FRAMES`] that is about 3 MiB per streamed asset.
pub(crate) const SLOTS: usize = 24;

const EMPTY: u64 = u64::MAX;

/// One chunk of audio. The prefetch thread is the only writer and the audio thread reads
/// without locking, so the slot is a seqlock: `sequence` is odd while a write is in progress,
/// and a reader that sees it change while copying discards the copy. The samples are atomics
/// (relaxed) because the workspace forbids `unsafe`, and so a torn read is a wrong value that
/// the sequence check throws away, not undefined behaviour.
struct Slot {
    sequence: AtomicU64,
    chunk: AtomicU64,
    /// `f32` bits: the left block, then the right block, `CHUNK_FRAMES` each.
    samples: Box<[AtomicU32]>,
}

impl Slot {
    fn new() -> Self {
        Self {
            sequence: AtomicU64::new(0),
            chunk: AtomicU64::new(EMPTY),
            samples: (0..CHUNK_FRAMES * 2).map(|_| AtomicU32::new(0)).collect(),
        }
    }
}

/// A decoded asset on disk, with the newest chunks of it in RAM. Several placements can share
/// one source at different positions.
pub(crate) struct StreamSource {
    file: DecodedFile,
    slots: Box<[Slot]>,
    /// Reads that found their chunk missing and played silence.
    misses: AtomicU64,
}

impl StreamSource {
    pub(crate) fn new(file: DecodedFile) -> Self {
        Self {
            file,
            slots: (0..SLOTS).map(|_| Slot::new()).collect(),
            misses: AtomicU64::new(0),
        }
    }

    pub(crate) fn frames(&self) -> u64 {
        self.file.frames()
    }

    /// The RAM the chunk slots take.
    pub(crate) fn ram_bytes() -> usize {
        SLOTS * CHUNK_FRAMES * 2 * std::mem::size_of::<f32>()
    }

    pub(crate) fn misses(&self) -> u64 {
        self.misses.load(Ordering::Relaxed)
    }

    /// Whether `chunk` can be read right now. Callable from any thread.
    pub(crate) fn has_chunk(&self, chunk: u64) -> bool {
        self.slots.iter().any(|slot| {
            slot.sequence.load(Ordering::Acquire) % 2 == 0
                && slot.chunk.load(Ordering::Relaxed) == chunk
        })
    }

    /// A slot whose chunk is empty or not in `keep`, for the prefetch thread to overwrite.
    pub(crate) fn free_slot(&self, keep: &[u64]) -> Option<usize> {
        self.slots.iter().position(|slot| {
            let chunk = slot.chunk.load(Ordering::Relaxed);
            chunk == EMPTY || !keep.contains(&chunk)
        })
    }

    /// Reads `chunk` from the file into `slot`. `left` and `right` are scratch buffers of
    /// [`CHUNK_FRAMES`] each. The slot is only touched once the read has worked, so a failed
    /// read leaves what was there playable.
    ///
    /// Only the prefetch thread may call this: the slot protocol has one writer.
    ///
    /// # Errors
    ///
    /// Returns the error of the disk read.
    pub(crate) fn load_chunk(
        &self,
        slot: usize,
        chunk: u64,
        left: &mut [f32],
        right: &mut [f32],
    ) -> io::Result<()> {
        self.file
            .read_frames(chunk * CHUNK_FRAMES as u64, left, right)?;

        let slot = &self.slots[slot];
        let sequence = slot.sequence.load(Ordering::Relaxed);
        slot.sequence.store(sequence + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.chunk.store(chunk, Ordering::Relaxed);
        let (left_cells, right_cells) = slot.samples.split_at(CHUNK_FRAMES);
        for (cell, sample) in left_cells.iter().zip(left.iter()) {
            cell.store(sample.to_bits(), Ordering::Relaxed);
        }
        for (cell, sample) in right_cells.iter().zip(right.iter()) {
            cell.store(sample.to_bits(), Ordering::Relaxed);
        }
        slot.sequence.store(sequence + 2, Ordering::Release);
        Ok(())
    }

    /// Copies frames `first..first + left.len()` of `chunk` out of its slot. Returns `false`
    /// when the chunk is not loaded, or was overwritten while copying.
    fn copy_from_chunk(
        &self,
        chunk: u64,
        first: usize,
        left: &mut [f32],
        right: &mut [f32],
    ) -> bool {
        for slot in &self.slots {
            let sequence = slot.sequence.load(Ordering::Acquire);
            if sequence % 2 == 1 || slot.chunk.load(Ordering::Relaxed) != chunk {
                continue;
            }
            let (left_cells, right_cells) = slot.samples.split_at(CHUNK_FRAMES);
            let wanted = left.len();
            for (sample, cell) in left.iter_mut().zip(&left_cells[first..first + wanted]) {
                *sample = f32::from_bits(cell.load(Ordering::Relaxed));
            }
            for (sample, cell) in right.iter_mut().zip(&right_cells[first..first + wanted]) {
                *sample = f32::from_bits(cell.load(Ordering::Relaxed));
            }
            fence(Ordering::Acquire);
            return slot.sequence.load(Ordering::Relaxed) == sequence;
        }
        false
    }
}

impl AudioSource for StreamSource {
    fn read_frames(&self, offset: u64, left: &mut [f32], right: &mut [f32]) {
        let wanted = left.len().min(right.len());
        let frames = self.frames();
        let mut done = 0;
        while done < wanted {
            let frame = offset.saturating_add(done as u64);
            if frame >= frames {
                break;
            }
            let within = (frame % CHUNK_FRAMES as u64) as usize;
            let in_chunk = CHUNK_FRAMES - within;
            let in_file = (frames - frame).min(CHUNK_FRAMES as u64) as usize;
            let count = (wanted - done).min(in_chunk).min(in_file);

            let left_part = &mut left[done..done + count];
            let right_part = &mut right[done..done + count];
            let chunk = frame / CHUNK_FRAMES as u64;
            if !self.copy_from_chunk(chunk, within, left_part, right_part) {
                left_part.fill(0.0);
                right_part.fill(0.0);
                self.misses.fetch_add(1, Ordering::Relaxed);
            }
            done += count;
        }
        left[done..wanted].fill(0.0);
        right[done..wanted].fill(0.0);
    }
}

/// A decoded asset read straight from its cache file on every call. Only offline rendering uses
/// it, so the read may block.
pub(crate) struct FileSource {
    file: DecodedFile,
}

impl FileSource {
    pub(crate) fn new(file: DecodedFile) -> Self {
        Self { file }
    }
}

impl AudioSource for FileSource {
    // shortcut: a failed read renders as silence, because the trait has no way to report it.
    // Make the render fail instead if a bad disk during an export becomes a real case.
    fn read_frames(&self, offset: u64, left: &mut [f32], right: &mut [f32]) {
        if self.file.read_frames(offset, left, right).is_err() {
            left.fill(0.0);
            right.fill(0.0);
        }
    }
}

/// Where a streamed asset plays: the stream's part of a `ClipRegion`, in graph time.
#[derive(Clone)]
pub(crate) struct StreamRegion {
    pub(crate) source: Arc<StreamSource>,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) source_offset: u64,
}

impl StreamRegion {
    /// The chunks this region reads while the graph plays `from..to`.
    pub(crate) fn chunks(&self, from: u64, to: u64) -> Range<u64> {
        let from = from.max(self.start);
        let to = to.min(self.end);
        if from >= to {
            return 0..0;
        }
        let first_frame = self.source_offset + (from - self.start);
        let last_frame = self.source_offset + (to - self.start) - 1;
        let frames = self.source.frames();
        if first_frame >= frames {
            return 0..0;
        }
        let last_frame = last_frame.min(frames - 1);
        let chunk_frames = CHUNK_FRAMES as u64;
        first_frame / chunk_frames..last_frame / chunk_frames + 1
    }

    /// The graph time at which playback reaches the first frame of `chunk`.
    pub(crate) fn due(&self, chunk: u64) -> u64 {
        let source_frame = chunk * CHUNK_FRAMES as u64;
        self.start + source_frame.saturating_sub(self.source_offset)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Decoded;
    use crate::media::decoded_file::write_decoded;

    /// A cache file whose left channel holds the frame number and whose right holds its
    /// negative, so every frame can be told apart.
    pub(crate) fn numbered_file(frames: usize) -> (tempfile::TempDir, DecodedFile) {
        let samples = (0..frames)
            .flat_map(|frame| [frame as f32, -(frame as f32)])
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.apld");
        let decoded = Decoded {
            samples,
            channels: 2,
            sample_rate: 48_000,
        };
        write_decoded(&path, &decoded).unwrap();
        (dir, DecodedFile::open(&path, 48_000).unwrap())
    }

    pub(crate) fn load(source: &StreamSource, chunk: u64) {
        let mut left = vec![0.0; CHUNK_FRAMES];
        let mut right = vec![0.0; CHUNK_FRAMES];
        let resident: Vec<u64> = (0..64).filter(|chunk| source.has_chunk(*chunk)).collect();
        let slot = source.free_slot(&resident).unwrap();
        source
            .load_chunk(slot, chunk, &mut left, &mut right)
            .unwrap();
    }

    fn read(source: &StreamSource, offset: u64, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![9.0; frames];
        let mut right = vec![9.0; frames];
        source.read_frames(offset, &mut left, &mut right);
        (left, right)
    }

    #[test]
    fn a_loaded_chunk_is_read_back() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 2);
        let source = StreamSource::new(file);
        load(&source, 0);

        let (left, right) = read(&source, 5, 3);

        assert_eq!(left, [5.0, 6.0, 7.0]);
        assert_eq!(right, [-5.0, -6.0, -7.0]);
        assert_eq!(source.misses(), 0);
    }

    #[test]
    fn a_read_across_a_chunk_boundary_uses_both_chunks() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 2);
        let source = StreamSource::new(file);
        load(&source, 0);
        load(&source, 1);
        let boundary = CHUNK_FRAMES as u64;

        let (left, _) = read(&source, boundary - 1, 2);

        assert_eq!(left, [(boundary - 1) as f32, boundary as f32]);
        assert_eq!(source.misses(), 0);
    }

    #[test]
    fn a_missing_chunk_plays_silence_and_counts_a_miss() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 2);
        let source = StreamSource::new(file);
        load(&source, 0);

        let (left, right) = read(&source, CHUNK_FRAMES as u64, 4);

        assert_eq!(left, [0.0; 4]);
        assert_eq!(right, [0.0; 4]);
        assert_eq!(source.misses(), 1);
    }

    #[test]
    fn reading_past_the_end_is_silence_and_not_a_miss() {
        let (_dir, file) = numbered_file(10);
        let source = StreamSource::new(file);
        load(&source, 0);

        let (left, _) = read(&source, 8, 4);

        assert_eq!(left, [8.0, 9.0, 0.0, 0.0]);
        assert_eq!(read(&source, u64::MAX, 2).0, [0.0, 0.0]);
        assert_eq!(source.misses(), 0);
    }

    #[test]
    fn a_free_slot_never_takes_a_chunk_that_is_kept() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 30);
        let source = StreamSource::new(file);
        for chunk in 0..SLOTS as u64 {
            load(&source, chunk);
        }
        let keep: Vec<u64> = (0..SLOTS as u64).collect();

        assert_eq!(source.free_slot(&keep), None);
        assert!(source.free_slot(&keep[1..]).is_some());
    }

    #[test]
    fn has_chunk_follows_what_is_loaded() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 2);
        let source = StreamSource::new(file);

        assert!(!source.has_chunk(0));
        load(&source, 0);
        assert!(source.has_chunk(0));
        assert!(!source.has_chunk(1));
    }

    #[test]
    fn a_reader_never_sees_a_torn_chunk() {
        // Chunk 0 and chunk 1 hold different values. The writer flips one slot between them
        // while a reader copies it: every successful read must be all one chunk.
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 2);
        let source = Arc::new(StreamSource::new(file));
        load(&source, 0);
        let writer_source = Arc::clone(&source);
        let writer = std::thread::spawn(move || {
            let mut left = vec![0.0; CHUNK_FRAMES];
            let mut right = vec![0.0; CHUNK_FRAMES];
            for round in 0..2000_u64 {
                writer_source
                    .load_chunk(0, round % 2, &mut left, &mut right)
                    .unwrap();
            }
        });

        let mut left = vec![0.0; 64];
        let mut right = vec![0.0; 64];
        let mut copied = 0;
        while !writer.is_finished() {
            for chunk in 0..2_u64 {
                let first = (chunk * CHUNK_FRAMES as u64) as f32;
                if source.copy_from_chunk(chunk, 100, &mut left, &mut right) {
                    copied += 1;
                    let expected = first + 100.0;
                    assert!(
                        left.iter()
                            .enumerate()
                            .all(|(i, v)| *v == expected + i as f32)
                    );
                }
            }
        }
        writer.join().unwrap();
        assert!(copied > 0);
    }

    #[test]
    fn a_region_lists_the_chunks_a_window_touches() {
        let (_dir, file) = numbered_file(CHUNK_FRAMES * 4);
        let region = StreamRegion {
            source: Arc::new(StreamSource::new(file)),
            start: 1000,
            end: 1000 + CHUNK_FRAMES as u64 * 2,
            source_offset: CHUNK_FRAMES as u64,
        };

        assert_eq!(region.chunks(0, 1000), 0..0);
        assert_eq!(region.chunks(0, 1001), 1..2);
        assert_eq!(region.chunks(0, u64::MAX), 1..3);
        assert_eq!(region.due(1), 1000);
        assert_eq!(region.due(2), 1000 + CHUNK_FRAMES as u64);
    }
}
