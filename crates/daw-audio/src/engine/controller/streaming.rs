//! Keeping audio streamed from disk loaded, and saying when it was not.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::engine::DISK_WARNING_INTERVAL;
use crate::media::prefetch::{
    PrefetchMessage, Prefetcher, ready_frames, total_misses, window_loaded,
};
use crate::media::stream::StreamRegion;
use crate::status::AudioStatusEvent;

/// The prefetch thread and the regions it feeds.
pub(super) struct DiskStreaming {
    /// The graph position the prefetch thread follows.
    playhead: Arc<AtomicU64>,
    /// Started with the first schedule that plays audio from disk.
    prefetch: Option<Prefetcher>,
    /// The regions of the running schedule that play audio from disk.
    regions: Vec<StreamRegion>,
    reported_misses: u64,
    last_disk_warning: Option<Instant>,
    reported_read_errors: u64,
    last_read_warning: Option<Instant>,
}

impl DiskStreaming {
    pub(super) fn new(playhead: Arc<AtomicU64>) -> Self {
        Self {
            playhead,
            prefetch: None,
            regions: Vec::new(),
            reported_misses: 0,
            last_disk_warning: None,
            reported_read_errors: 0,
            last_read_warning: None,
        }
    }

    /// Tells the prefetch thread what to keep loaded, starting it with the first plan that
    /// plays audio from disk.
    pub(super) fn send_plan(
        &mut self,
        regions: &[StreamRegion],
        sample_rate: u32,
        loop_range: Option<(u64, u64)>,
    ) {
        if self.prefetch.is_none() {
            if regions.is_empty() {
                return;
            }
            let prefetch = Prefetcher::spawn(Arc::clone(&self.playhead), sample_rate);
            prefetch.send(PrefetchMessage::Loop(loop_range));
            self.prefetch = Some(prefetch);
        }
        if let Some(prefetch) = &self.prefetch {
            prefetch.send(PrefetchMessage::Plan(regions.to_vec()));
        }
    }

    /// Takes the regions of the schedule that was just queued.
    pub(super) fn set_regions(&mut self, regions: Vec<StreamRegion>) {
        self.regions = regions;
    }

    pub(super) fn set_loop(&self, loop_range: Option<(u64, u64)>) {
        if let Some(prefetch) = &self.prefetch {
            prefetch.send(PrefetchMessage::Loop(loop_range));
        }
    }

    pub(super) fn has_streams(&self) -> bool {
        !self.regions.is_empty()
    }

    /// Whether the first half second from where playback starts, the last seek or else the
    /// playhead, is not loaded yet.
    pub(super) fn is_loading(&self, last_seek: Option<u64>, sample_rate: u32) -> bool {
        if self.regions.is_empty() {
            return false;
        }
        let position = last_seek.unwrap_or_else(|| self.playhead.load(Ordering::Relaxed));
        !window_loaded(&self.regions, position, ready_frames(sample_rate))
    }

    /// [`AudioStatusEvent::DiskTooSlow`] when streamed audio missed since the last look,
    /// at most once per [`DISK_WARNING_INTERVAL`].
    pub(super) fn disk_event(&mut self) -> Option<AudioStatusEvent> {
        let misses = total_misses(&self.regions);
        let grew = misses > self.reported_misses;
        self.reported_misses = misses;
        if !grew {
            return None;
        }
        let recently_warned = self
            .last_disk_warning
            .is_some_and(|warned| warned.elapsed() < DISK_WARNING_INTERVAL);
        if recently_warned {
            return None;
        }
        self.last_disk_warning = Some(Instant::now());
        Some(AudioStatusEvent::DiskTooSlow)
    }

    /// A [`AudioStatusEvent::StreamError`] when streamed audio could not be read since the
    /// last look, at most once per [`DISK_WARNING_INTERVAL`].
    pub(super) fn read_error_event(&mut self) -> Option<AudioStatusEvent> {
        let prefetch = self.prefetch.as_ref()?;
        let errors = prefetch.read_errors();
        if errors <= self.reported_read_errors {
            return None;
        }
        let recently_warned = self
            .last_read_warning
            .is_some_and(|warned| warned.elapsed() < DISK_WARNING_INTERVAL);
        if recently_warned {
            return None;
        }
        self.reported_read_errors = errors;
        self.last_read_warning = Some(Instant::now());
        Some(AudioStatusEvent::StreamError(format!(
            "could not read streamed audio: {}",
            prefetch.last_read_error()
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::media::AudioSource;
    use crate::media::stream::{StreamSource, tests::numbered_file};

    fn region(source: Arc<StreamSource>) -> StreamRegion {
        StreamRegion {
            source,
            start: 0,
            end: 64,
            source_offset: 0,
        }
    }

    fn disk() -> DiskStreaming {
        DiskStreaming::new(Arc::new(AtomicU64::new(0)))
    }

    #[test]
    fn a_missed_disk_read_is_reported_at_most_once_an_interval() {
        let mut disk = disk();
        let (_dir, file) = numbered_file(64);
        let source = Arc::new(StreamSource::new(file));
        disk.set_regions(vec![region(Arc::clone(&source))]);
        let miss = || source.read_frames(0, &mut [0.0; 8], &mut [0.0; 8]);

        assert_eq!(disk.disk_event(), None);
        miss();
        assert_eq!(disk.disk_event(), Some(AudioStatusEvent::DiskTooSlow));
        miss();
        assert_eq!(disk.disk_event(), None);

        disk.last_disk_warning = Instant::now().checked_sub(DISK_WARNING_INTERVAL);
        miss();
        assert_eq!(disk.disk_event(), Some(AudioStatusEvent::DiskTooSlow));
    }

    #[test]
    fn a_failed_disk_read_is_reported_with_its_reason() {
        let mut disk = disk();
        let (dir, file) = numbered_file(64);
        std::fs::File::options()
            .write(true)
            .open(dir.path().join("a.apld"))
            .unwrap()
            .set_len(0)
            .unwrap();
        assert_eq!(disk.read_error_event(), None);
        disk.send_plan(&[region(Arc::new(StreamSource::new(file)))], 48_000, None);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut event = None;
        while event.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            event = disk.read_error_event();
        }

        assert!(matches!(
            event,
            Some(AudioStatusEvent::StreamError(message))
                if message.starts_with("could not read streamed audio: ")
        ));
        assert_eq!(disk.read_error_event(), None);
    }
}
