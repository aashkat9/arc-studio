//! A decoded asset on disk: stereo `f32` frames at the project rate, readable at any frame
//! with one positioned read. Long assets stream from it instead of staying in RAM.
//!
//! Layout: a 32-byte header (magic, version, sample rate, frame count), then little-endian
//! `f32` pairs (left, right) with no padding.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::Decoded;

const MAGIC: [u8; 4] = *b"APLD";
const VERSION: u32 = 1;
const HEADER_BYTES: u64 = 32;
const FRAME_BYTES: usize = 8;
const BYTES_PER_FRAME: u64 = FRAME_BYTES as u64;
/// Frames converted per read, so the scratch buffer stays on the stack.
const READ_FRAMES: usize = 2048;

/// A cache file opened for reading. Reads take `&self`, so audio and prefetch threads share it
/// without a lock.
#[derive(Debug)]
pub(crate) struct DecodedFile {
    file: File,
    frames: u64,
}

impl DecodedFile {
    /// Opens a file written by [`write_decoded`]. Returns `None` for a file that is missing,
    /// cut short, from another version or at another rate, so the caller rebuilds it instead of
    /// trusting it.
    pub(crate) fn open(path: &Path, sample_rate: u32) -> Option<Self> {
        let file = File::open(path).ok()?;
        let mut header = [0_u8; HEADER_BYTES as usize];
        read_exact_at(&file, &mut header, 0).ok()?;
        if header[0..4] != MAGIC || read_u32(&header, 4) != VERSION {
            return None;
        }
        if read_u32(&header, 8) != sample_rate {
            return None;
        }
        let frames = u64::from_le_bytes(header[16..24].try_into().ok()?);
        let expected_length = frames
            .checked_mul(BYTES_PER_FRAME)?
            .checked_add(HEADER_BYTES)?;
        if file.metadata().ok()?.len() != expected_length {
            return None;
        }
        Some(Self { file, frames })
    }

    pub(crate) fn frames(&self) -> u64 {
        self.frames
    }

    /// Fills `left` and `right` (equal lengths) from `first_frame`. Frames past the end are
    /// silence. Does not allocate.
    ///
    /// # Errors
    ///
    /// Returns the read error. The buffers then hold a mix of audio and silence.
    pub(crate) fn read_frames(
        &self,
        first_frame: u64,
        left: &mut [f32],
        right: &mut [f32],
    ) -> io::Result<()> {
        let wanted = left.len().min(right.len());
        let available = self.frames.saturating_sub(first_frame).min(wanted as u64) as usize;
        left[available..wanted].fill(0.0);
        right[available..wanted].fill(0.0);

        let mut bytes = [0_u8; READ_FRAMES * FRAME_BYTES];
        let mut done = 0;
        while done < available {
            let count = (available - done).min(READ_FRAMES);
            let chunk = &mut bytes[..count * FRAME_BYTES];
            let offset = HEADER_BYTES + (first_frame + done as u64) * BYTES_PER_FRAME;
            read_exact_at(&self.file, chunk, offset)?;
            let (pairs, _) = chunk.as_chunks::<FRAME_BYTES>();
            for (index, frame) in pairs.iter().enumerate() {
                left[done + index] = read_f32(frame, 0);
                right[done + index] = read_f32(frame, 4);
            }
            done += count;
        }
        Ok(())
    }
}

/// Writes `decoded` as a cache file at `path`. The data goes to a temporary name first and is
/// renamed over `path`, so a reader never sees half a file and two processes building the same
/// file do not collide. Mono plays on both sides and files with more than two channels keep
/// their first two, like [`crate::RamSource`].
///
/// # Errors
///
/// Returns the I/O error. No temporary file is left behind.
pub(crate) fn write_decoded(path: &Path, decoded: &Decoded) -> io::Result<()> {
    let temp_path = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = write_frames(&temp_path, decoded).and_then(|()| fs::rename(&temp_path, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn write_frames(path: &Path, decoded: &Decoded) -> io::Result<()> {
    let channels = decoded.channels.max(1);
    let mut header = [0_u8; HEADER_BYTES as usize];
    header[0..4].copy_from_slice(&MAGIC);
    header[4..8].copy_from_slice(&VERSION.to_le_bytes());
    header[8..12].copy_from_slice(&decoded.sample_rate.to_le_bytes());
    header[16..24].copy_from_slice(&(decoded.frames() as u64).to_le_bytes());

    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&header)?;
    for frame in decoded.samples.chunks_exact(channels) {
        let left = frame[0];
        let right = if channels >= 2 { frame[1] } else { left };
        writer.write_all(&left.to_le_bytes())?;
        writer.write_all(&right.to_le_bytes())?;
    }
    let file = writer
        .into_inner()
        .map_err(io::IntoInnerError::into_error)?;
    file.sync_all()
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_f32(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[cfg(unix)]
fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        let read = std::os::windows::fs::FileExt::seek_read(file, buffer, offset)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buffer = &mut buffer[read..];
        offset += read as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(samples: Vec<f32>, channels: usize) -> Decoded {
        Decoded {
            samples,
            channels,
            sample_rate: 48_000,
        }
    }

    fn read(file: &DecodedFile, first: u64, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let mut left = vec![9.0; frames];
        let mut right = vec![9.0; frames];
        file.read_frames(first, &mut left, &mut right).unwrap();
        (left, right)
    }

    fn written(decoded: &Decoded) -> (tempfile::TempDir, DecodedFile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.apld");
        write_decoded(&path, decoded).unwrap();
        let file = DecodedFile::open(&path, decoded.sample_rate).unwrap();
        (dir, file)
    }

    #[test]
    fn stereo_frames_round_trip() {
        let (_dir, file) = written(&decoded(vec![1.0, -1.0, 2.0, -2.0], 2));

        assert_eq!(file.frames(), 2);
        assert_eq!(read(&file, 0, 2), (vec![1.0, 2.0], vec![-1.0, -2.0]));
    }

    #[test]
    fn mono_plays_on_both_sides() {
        let (_dir, file) = written(&decoded(vec![0.25, 0.5], 1));

        assert_eq!(read(&file, 0, 2), (vec![0.25, 0.5], vec![0.25, 0.5]));
    }

    #[test]
    fn extra_channels_are_ignored() {
        let (_dir, file) = written(&decoded(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 3));

        assert_eq!(read(&file, 0, 2), (vec![1.0, 4.0], vec![2.0, 5.0]));
    }

    #[test]
    fn reading_past_the_end_gives_silence() {
        let (_dir, file) = written(&decoded(vec![1.0, 1.0, 2.0, 2.0], 2));

        assert_eq!(
            read(&file, 1, 4),
            (vec![2.0, 0.0, 0.0, 0.0], vec![2.0, 0.0, 0.0, 0.0])
        );
        assert_eq!(read(&file, u64::MAX, 2).0, vec![0.0, 0.0]);
    }

    #[test]
    fn a_read_longer_than_the_scratch_buffer_is_exact() {
        let frames = READ_FRAMES * 2 + 5;
        let samples: Vec<f32> = (0..frames * 2).map(|index| index as f32).collect();
        let (_dir, file) = written(&decoded(samples, 2));

        let (left, right) = read(&file, 3, frames - 3);

        assert_eq!(left[0], 6.0);
        assert_eq!(right[0], 7.0);
        assert_eq!(left[left.len() - 1], ((frames - 1) * 2) as f32);
    }

    #[test]
    fn a_wrong_rate_truncated_or_foreign_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.apld");
        write_decoded(&path, &decoded(vec![1.0, 1.0, 2.0, 2.0], 2)).unwrap();

        assert!(DecodedFile::open(&path, 44_100).is_none());

        let length = fs::metadata(&path).unwrap().len();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(length - 1)
            .unwrap();
        assert!(DecodedFile::open(&path, 48_000).is_none());

        fs::write(
            &path,
            b"not a cache file at all, but long enough to hold a header",
        )
        .unwrap();
        assert!(DecodedFile::open(&path, 48_000).is_none());
        assert!(DecodedFile::open(&dir.path().join("missing"), 48_000).is_none());
    }

    #[test]
    fn writing_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        write_decoded(&dir.path().join("a.apld"), &decoded(vec![1.0, 1.0], 2)).unwrap();

        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }
}
