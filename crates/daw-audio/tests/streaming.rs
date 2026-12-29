//! Audio streamed from disk through the prefetch thread against the same audio held in RAM.
//! The graph is the same either way, so the two must render identical samples.

mod common;

use std::thread;
use std::time::{Duration, Instant};

use common::{SAMPLE_RATE, TestProject, sine_audio, wav_bytes};
use daw_audio::{
    AssetCache, AudioEngine, AudioStatusEvent, EngineController, QueueSizes, StreamConfig,
    StreamMode, compile, engine_pair, offline_config, render_all,
};
use daw_model::{OutputTarget, Tick, TickRange};

const BLOCK: usize = 1024;
/// Frames per tick at 120 BPM and 960 PPQN, and 48 kHz.
const FRAMES_PER_TICK: u64 = 25;
const SONG_FRAMES: usize = 150_000;

struct Fixture {
    project: TestProject,
    wav: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let mut project = TestProject::new();
        let track = project.add_track(OutputTarget::Master);
        let samples = sine_audio(440.0, 0.5, SONG_FRAMES, SAMPLE_RATE);
        project.place_audio(
            track,
            samples.clone(),
            0,
            SONG_FRAMES as u64 / FRAMES_PER_TICK,
        );
        project.set_asset_hashes("sine");
        Self {
            project,
            wav: wav_bytes(&samples, SAMPLE_RATE),
        }
    }

    fn cache(&self, streaming: StreamConfig) -> AssetCache {
        let mut cache = AssetCache::new(streaming);
        cache
            .update(&self.project.state, |_| Ok(self.wav.clone()))
            .unwrap();
        cache
    }

    fn ram_cache(&self) -> AssetCache {
        self.cache(StreamConfig::default())
    }

    /// Every asset streams, however short.
    fn stream_cache(&self, dir: &tempfile::TempDir, mode: StreamMode) -> AssetCache {
        self.cache(StreamConfig::new(dir.path().to_path_buf(), mode).with_threshold(0))
    }
}

/// A running engine with its audio thread played by the test.
struct Rig<'a> {
    controller: EngineController,
    engine: AudioEngine,
    fixture: &'a Fixture,
    cache: &'a AssetCache,
    events: Vec<AudioStatusEvent>,
}

impl<'a> Rig<'a> {
    fn new(fixture: &'a Fixture, cache: &'a AssetCache) -> Self {
        let config = offline_config(SAMPLE_RATE);
        let (mut controller, engine) =
            engine_pair(config, SAMPLE_RATE, QueueSizes::default()).unwrap();
        controller.sync(&fixture.project.state, cache).unwrap();
        Self {
            controller,
            engine,
            fixture,
            cache,
            events: Vec::new(),
        }
    }

    fn maintain(&mut self) {
        let events = self
            .controller
            .maintain(&self.fixture.project.state, self.cache)
            .unwrap();
        self.events.extend(events);
    }

    /// Runs the audio thread and the housekeeping until a held Play has gone out.
    fn wait_until_playing(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut block = vec![0.0; BLOCK * 2];
        while self.controller.waiting_to_play() {
            assert!(
                Instant::now() < deadline,
                "the audio never finished loading"
            );
            self.engine.fill(&mut block, 2);
            self.maintain();
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Plays `blocks` blocks a little faster than real time and returns the left channel.
    fn play_blocks(&mut self, blocks: usize) -> Vec<f32> {
        let mut left = Vec::with_capacity(blocks * BLOCK);
        let mut block = vec![0.0; BLOCK * 2];
        for index in 0..blocks {
            self.engine.fill(&mut block, 2);
            left.extend(block.as_chunks::<2>().0.iter().map(|frame| frame[0]));
            if index % 8 == 0 {
                self.maintain();
            }
            thread::sleep(Duration::from_millis(2));
        }
        left
    }

    fn assert_no_disk_warning(&self) {
        assert!(!self.events.contains(&AudioStatusEvent::DiskTooSlow));
    }
}

/// Plays from `start` for `blocks` blocks, optionally inside a loop given in frames.
fn play_from(
    fixture: &Fixture,
    cache: &AssetCache,
    start: u64,
    looping: Option<(u64, u64)>,
    blocks: usize,
) -> Vec<f32> {
    let mut rig = Rig::new(fixture, cache);
    if let Some((from, to)) = looping {
        rig.controller.set_loop(Some(TickRange {
            start: Tick(from / FRAMES_PER_TICK),
            end: Tick(to / FRAMES_PER_TICK),
        }));
    }
    rig.controller.seek_samples(start);
    rig.controller.play();
    rig.wait_until_playing();
    let left = rig.play_blocks(blocks);
    rig.assert_no_disk_warning();
    left
}

/// Plays, seeks to `target` while playing, and returns what plays after the seek.
fn seek_while_playing(
    fixture: &Fixture,
    cache: &AssetCache,
    target: u64,
    blocks: usize,
) -> Vec<f32> {
    let mut rig = Rig::new(fixture, cache);
    rig.controller.play();
    rig.wait_until_playing();
    rig.play_blocks(10);

    rig.controller.seek_samples(target);
    rig.wait_until_playing();
    let left = rig.play_blocks(blocks);
    rig.assert_no_disk_warning();
    left
}

#[test]
fn streamed_audio_plays_exactly_like_ram_audio() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let ram = fixture.ram_cache();
    let streamed = fixture.stream_cache(&dir, StreamMode::Live);

    let expected = play_from(&fixture, &ram, 0, None, 140);
    let actual = play_from(&fixture, &streamed, 0, None, 140);

    assert!(expected.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(actual, expected);
}

#[test]
fn playing_from_the_middle_waits_for_the_audio_and_then_matches() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let ram = fixture.ram_cache();
    let streamed = fixture.stream_cache(&dir, StreamMode::Live);

    let expected = play_from(&fixture, &ram, 90_000, None, 50);
    let actual = play_from(&fixture, &streamed, 90_000, None, 50);

    assert!(expected.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(actual, expected);
}

#[test]
fn a_seek_while_playing_resumes_at_the_new_position_without_gaps() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let ram = fixture.ram_cache();
    let streamed = fixture.stream_cache(&dir, StreamMode::Live);

    let expected = seek_while_playing(&fixture, &ram, 100_000, 40);
    let actual = seek_while_playing(&fixture, &streamed, 100_000, 40);

    assert!(expected.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(actual, expected);
}

#[test]
fn a_loop_wraps_without_a_gap() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let ram = fixture.ram_cache();
    let streamed = fixture.stream_cache(&dir, StreamMode::Live);
    let looping = Some((40_000, 90_000));

    // 120 blocks is 122 880 frames: more than two trips round a 50 000 frame loop.
    let expected = play_from(&fixture, &ram, 80_000, looping, 120);
    let actual = play_from(&fixture, &streamed, 80_000, looping, 120);

    assert!(expected.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(actual, expected);
}

#[test]
fn a_play_waits_while_the_audio_loads_and_goes_out_once_it_has() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let streamed = fixture.stream_cache(&dir, StreamMode::Live);
    let mut rig = Rig::new(&fixture, &streamed);

    // The audio thread has not run, so the prefetch thread still follows position 0 and has
    // not loaded anything near 100 000.
    rig.controller.seek_samples(100_000);
    rig.controller.play();

    assert!(rig.controller.waiting_to_play());
    rig.wait_until_playing();
    assert!(!rig.controller.waiting_to_play());
}

#[test]
fn rendering_offline_from_the_cache_file_matches_ram() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let ram = fixture.ram_cache();
    let streamed = fixture.stream_cache(&dir, StreamMode::Offline);
    let config = offline_config(SAMPLE_RATE);

    let expected = render_all(&mut compile(&fixture.project.state, &ram, config).unwrap());
    let actual = render_all(&mut compile(&fixture.project.state, &streamed, config).unwrap());

    assert!(expected.left.iter().any(|sample| sample.abs() > 0.1));
    assert_eq!(actual, expected);
}

#[test]
fn a_cache_file_is_decoded_once_and_reused() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let streaming = StreamConfig::new(dir.path().to_path_buf(), StreamMode::Live).with_threshold(0);
    let mut reads = 0;

    for _ in 0..2 {
        let mut cache = AssetCache::new(streaming.clone());
        cache
            .update(&fixture.project.state, |_| {
                reads += 1;
                Ok(fixture.wav.clone())
            })
            .unwrap();
    }

    assert_eq!(reads, 1);
}

fn cache_files(dir: &tempfile::TempDir) -> usize {
    dir.path().read_dir().unwrap().count()
}

#[test]
fn a_short_asset_stays_in_ram_and_a_streamed_one_holds_only_its_chunks() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let streaming = StreamConfig::new(dir.path().to_path_buf(), StreamMode::Live);

    let short = fixture.cache(streaming.clone());
    assert_eq!(short.total_bytes(), SONG_FRAMES * 2 * 4);
    assert_eq!(cache_files(&dir), 0);

    let streamed = fixture.cache(streaming.with_threshold(0));
    // 24 chunk slots of 16 384 stereo frames, whatever the asset's length.
    assert_eq!(streamed.total_bytes(), 3 * 1024 * 1024);
    assert_eq!(cache_files(&dir), 1);
}

#[test]
fn an_unwritable_cache_folder_keeps_the_audio_in_ram_with_a_warning() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("not-a-folder");
    std::fs::write(&blocked, b"x").unwrap();
    let streaming = StreamConfig::new(blocked, StreamMode::Live).with_threshold(0);

    let cache = fixture.cache(streaming);

    assert_eq!(cache.total_bytes(), SONG_FRAMES * 2 * 4);
    assert!(
        cache
            .warnings()
            .iter()
            .any(|warning| warning.contains("stays in RAM"))
    );
}
