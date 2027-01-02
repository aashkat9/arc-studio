//! Builds small projects in memory, with audio that never touches the disk.
#![allow(dead_code)]

use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use daw_audio::{AssetCache, RamSource};
use daw_dsp::{AudioBuffers, AudioProcessor, Event, PlayedNoteId, ProcessConfig, ProcessContext};
use daw_model::{
    Asset, AssetId, AudioClip, Chain, ChainId, Clip, ClipId, Container, DeviceCategory, DeviceId,
    DeviceInstance, DeviceKind, DeviceTarget, DrumKit, ExternalDevice, Group, GroupId, LayoutItem,
    MidiClip, MidiController, MidiNote, MidiPart, MixerChannel, NoteId, NoteSupport, OutputTarget,
    Pad, PadLayer, PartNumber, Placement, PlacementId, PluginFormat, ProjectState, SendEdge,
    SidechainEdge, SidechainSource, StockDevice, SubTrack, SubTrackId, Tick, TickRange, Track,
    TrackId, TrackKind,
};

pub const SAMPLE_RATE: u32 = 48_000;

/// At 120 BPM and 960 ticks per quarter note, one tick is 25 frames.
pub const FRAMES_PER_TICK: u64 = 25;

pub struct TestProject {
    pub state: ProjectState,
    pub assets: AssetCache,
    sample_rate: u32,
}

impl TestProject {
    pub fn new() -> Self {
        Self::with_rate(SAMPLE_RATE)
    }

    pub fn with_rate(sample_rate: u32) -> Self {
        Self {
            state: ProjectState::new(sample_rate, 120.0).unwrap(),
            assets: AssetCache::default(),
            sample_rate,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Gives every asset the same content hash, which names its decoded cache file.
    pub fn set_asset_hashes(&mut self, sha256: &str) {
        let assets: Vec<_> = self.state.assets.keys().copied().collect();
        for id in assets {
            self.state.assets.get_mut(&id).unwrap().sha256 = sha256.to_owned();
        }
    }

    pub fn remove_device(&mut self, track: TrackId, device: DeviceId) {
        self.state.devices.remove(&device);
        self.state
            .tracks
            .get_mut(&track)
            .unwrap()
            .device_chain
            .retain(|id| *id != device);
    }

    /// Adds a track panned hard left, so its left channel carries its full level.
    pub fn add_track(&mut self, output: OutputTarget) -> TrackId {
        let id = TrackId::new(self.state.allocate_id());
        let mut track = Track::new(format!("track {id}"), output);
        track.pan = -1.0;
        self.state.tracks.insert(id, track);
        self.state.layout.push(LayoutItem::Track(id));
        id
    }

    /// Puts loose tracks in a new group at the bottom. It is panned to the centre, which leaves
    /// the level alone.
    pub fn add_group(&mut self, tracks: &[TrackId]) -> GroupId {
        let id = GroupId::new(self.state.allocate_id());
        let mut group = Group::new(format!("group {id}"));
        group.tracks = tracks.to_vec();
        let layout = &mut self.state.layout;
        layout.retain(|item| !matches!(item, LayoutItem::Track(track) if tracks.contains(track)));
        layout.push(LayoutItem::Group(id));
        self.state.groups.insert(id, group);
        id
    }

    pub fn group(&mut self, id: GroupId) -> &mut Group {
        self.state.groups.get_mut(&id).unwrap()
    }

    pub fn add_sub_track(&mut self, track: TrackId) -> SubTrackId {
        let id = SubTrackId::new(self.state.allocate_id());
        let row = SubTrack {
            name: "row".to_owned(),
            mute: false,
            solo: false,
            gain_db: 0.0,
        };
        self.state.sub_tracks.insert(id, row);
        let track = self.state.tracks.get_mut(&track).unwrap();
        track.sub_tracks.push(id);
        id
    }

    pub fn row(&mut self, id: SubTrackId) -> &mut SubTrack {
        self.state.sub_tracks.get_mut(&id).unwrap()
    }

    /// Moves the placement made last to a sub-track.
    pub fn move_last_to(&mut self, row: SubTrackId) {
        let id = *self.state.placements.keys().next_back().unwrap();
        self.state.placements.get_mut(&id).unwrap().sub_track = Some(row);
    }

    pub fn add_send(&mut self, from_track: TrackId, to_bus: TrackId, pre_fader: bool) {
        self.state.routing.sends.push(SendEdge {
            from: MixerChannel::Track(from_track),
            to_bus,
            gain_db: 0.0,
            pre_fader,
        });
    }

    /// Adds a third-party effect that no machine has. It plays when it is given a ready node.
    pub fn add_plugin(&mut self, target: DeviceTarget) -> DeviceId {
        let external = ExternalDevice {
            format: PluginFormat::Clap,
            plugin_id: "test.absent".to_owned(),
            plugin_name: "Absent".to_owned(),
            vendor: String::new(),
            plugin_version: "1.0".to_owned(),
            category: DeviceCategory::Effect,
            bundle_hint: None,
            state: Default::default(),
            params: Default::default(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        };
        let id = self.register_device(DeviceKind::External(external));
        self.devices_of(target).push(id);
        id
    }

    pub fn add_sidechain(
        &mut self,
        from: SidechainSource,
        pre_fader: bool,
        to_device: DeviceId,
        port: u32,
    ) {
        self.state.routing.sidechains.push(SidechainEdge {
            from,
            pre_fader,
            to_device,
            port,
        });
    }

    pub fn add_device(&mut self, track: TrackId, device: StockDevice) -> DeviceId {
        if device.category() == DeviceCategory::Generator {
            self.state.tracks.get_mut(&track).unwrap().kind = TrackKind::Instrument;
        }
        self.add_device_to(DeviceTarget::Track(track), device)
    }

    pub fn add_device_to(&mut self, target: DeviceTarget, device: StockDevice) -> DeviceId {
        let id = self.register_device(DeviceKind::Stock(device));
        self.devices_of(target).push(id);
        id
    }

    /// Puts the devices at `range` of a chain in a container with one chain, which plays part 1
    /// when it holds a track's instrument.
    pub fn wrap(&mut self, target: DeviceTarget, range: Range<usize>) -> (DeviceId, ChainId) {
        let start = range.start;
        let devices: Vec<DeviceId> = self.devices_of(target).drain(range).collect();
        let has_instrument = devices
            .iter()
            .any(|id| self.state.devices[id].category() == DeviceCategory::Generator);
        let category = if has_instrument {
            DeviceCategory::Generator
        } else {
            DeviceCategory::Effect
        };
        let chains = Vec::new();
        let container = self.register_device(DeviceKind::Container(Container { category, chains }));
        self.devices_of(target).insert(start, container);
        let chain = self.add_chain(container);
        self.chain(chain).devices = devices;
        if has_instrument && matches!(target, DeviceTarget::Track(_)) {
            self.chain(chain).part = Some(PartNumber::FIRST);
        }
        (container, chain)
    }

    /// Puts the devices of a container's first chain where the container is.
    pub fn unwrap(&mut self, target: DeviceTarget, container: DeviceId) {
        let kind = self.state.devices.remove(&container).unwrap().kind;
        let DeviceKind::Container(found) = kind else {
            panic!("not a container");
        };
        let devices = self.state.chains.remove(&found.chains[0]).unwrap().devices;
        let siblings = self.devices_of(target);
        let position = siblings.iter().position(|id| *id == container).unwrap();
        siblings.splice(position..=position, devices);
    }

    pub fn add_chain(&mut self, container: DeviceId) -> ChainId {
        let id = ChainId::new(self.state.allocate_id());
        self.state.chains.insert(id, Chain::new("chain".to_owned()));
        let kind = &mut self.state.devices.get_mut(&container).unwrap().kind;
        let DeviceKind::Container(found) = kind else {
            panic!("not a container");
        };
        found.chains.push(id);
        id
    }

    pub fn chain(&mut self, id: ChainId) -> &mut Chain {
        self.state.chains.get_mut(&id).unwrap()
    }

    fn devices_of(&mut self, target: DeviceTarget) -> &mut Vec<DeviceId> {
        match target {
            DeviceTarget::Master => &mut self.state.master.device_chain,
            DeviceTarget::Track(id) => &mut self.state.tracks.get_mut(&id).unwrap().device_chain,
            DeviceTarget::Group(id) => &mut self.group(id).device_chain,
            DeviceTarget::Chain(id) => &mut self.chain(id).devices,
        }
    }

    fn register_device(&mut self, kind: DeviceKind) -> DeviceId {
        let id = DeviceId::new(self.state.allocate_id());
        self.state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: "device".to_owned(),
                bypassed: false,
                kind,
            },
        );
        id
    }

    /// Registers stereo audio at the project rate, plays all of it as one clip on `track`
    /// from `start_tick`, and lets the placement run for `placement_ticks`.
    pub fn place_audio(
        &mut self,
        track: TrackId,
        samples: Vec<f32>,
        start_tick: u64,
        placement_ticks: u64,
    ) {
        let frames = (samples.len() / 2) as u64;
        let asset_id = AssetId::new(self.state.allocate_id());
        self.state.assets.insert(
            asset_id,
            Asset {
                path: "unused.wav".to_owned(),
                sample_rate: self.sample_rate,
                channels: 2,
                frames,
                sha256: String::new(),
            },
        );
        self.assets
            .insert(asset_id, Arc::new(RamSource::new(samples.into(), 2)));

        let clip_id = ClipId::new(self.state.allocate_id());
        self.state.clips.insert(
            clip_id,
            Clip::Audio(AudioClip {
                asset: asset_id,
                source_start: 0,
                source_length: frames,
                gain_db: 0.0,
            }),
        );
        let placement_id = PlacementId::new(self.state.allocate_id());
        self.state.placements.insert(
            placement_id,
            Placement {
                clip: clip_id,
                track,
                range: TickRange {
                    start: Tick(start_tick),
                    end: Tick(start_tick + placement_ticks),
                },
                source_offset_samples: 0,
                source_offset_ticks: 0,
                sub_track: None,
            },
        );
    }

    /// Adds a Drum Kit with a pad on each of `notes`, each a constant 0.5 for `frames` frames.
    /// It reloads the assets, so call it before `place_audio`.
    pub fn add_drum_kit(&mut self, track: TrackId, notes: &[u8], frames: usize) -> DeviceId {
        let asset = self.add_pad_asset(frames);
        let pads = notes
            .iter()
            .map(|&note| {
                let pad = Pad {
                    name: "pad".to_owned(),
                    layers: vec![PadLayer {
                        asset,
                        file: "pad.wav".to_owned(),
                        from: 1,
                    }],
                    gain_db: 0.0,
                    pan: -1.0,
                    tune_semitones: 0.0,
                    choke: 0,
                    start: 0.0,
                    length: 1.0,
                    decay_s: 0.0,
                    gate: false,
                };
                (note, pad)
            })
            .collect();
        let device = self.add_device(track, StockDevice::DrumKit(DrumKit { pads }));
        self.load_pads(frames);
        device
    }

    pub fn add_pad_asset(&mut self, frames: usize) -> AssetId {
        let id = AssetId::new(self.state.allocate_id());
        self.state.assets.insert(
            id,
            Asset {
                path: "pad.wav".to_owned(),
                sample_rate: self.sample_rate,
                channels: 1,
                frames: frames as u64,
                sha256: String::new(),
            },
        );
        id
    }

    /// Loads the audio of the pads, `frames` frames of 0.5 for each asset not loaded yet.
    pub fn load_pads(&mut self, frames: usize) {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for _ in 0..frames {
            writer.write_sample(0.5_f32).unwrap();
        }
        writer.finalize().unwrap();
        self.assets
            .update(&self.state, |_| Ok(bytes.get_ref().clone()))
            .unwrap();
    }

    /// Places a new MIDI clip of `length` ticks on `track` from `start_tick`, all of it. Makes
    /// it an instrument track, the only kind that has notes.
    pub fn place_midi(
        &mut self,
        track: TrackId,
        notes: &[MidiNote],
        controllers: &[MidiController],
        start_tick: u64,
        length: u64,
    ) -> ClipId {
        self.state.tracks.get_mut(&track).unwrap().kind = TrackKind::Instrument;
        let notes = notes
            .iter()
            .map(|note| (NoteId::new(self.state.allocate_id()), *note))
            .collect();
        let clip = ClipId::new(self.state.allocate_id());
        self.state.clips.insert(
            clip,
            Clip::Midi(MidiClip {
                grown_from: None,
                length: Tick(length),
                parts: std::iter::once((
                    PartNumber::FIRST,
                    MidiPart {
                        notes,
                        controllers: controllers.to_vec(),
                    },
                ))
                .collect(),
            }),
        );
        let placement = PlacementId::new(self.state.allocate_id());
        self.state.placements.insert(
            placement,
            Placement {
                clip,
                track,
                range: TickRange {
                    start: Tick(start_tick),
                    end: Tick(start_tick + length),
                },
                source_offset_samples: 0,
                source_offset_ticks: 0,
                sub_track: None,
            },
        );
        clip
    }

    /// Part 1 of a clip made with `place_midi`.
    pub fn midi_part(&mut self, clip: ClipId) -> &mut MidiPart {
        self.midi_clip(clip)
            .parts
            .get_mut(&PartNumber::FIRST)
            .expect("the clip has a part 1")
    }

    /// The contents of a clip made with `place_midi`.
    pub fn midi_clip(&mut self, clip: ClipId) -> &mut MidiClip {
        match self.state.clips.get_mut(&clip) {
            Some(Clip::Midi(midi)) => midi,
            other => panic!("not a MIDI clip: {other:?}"),
        }
    }
}

pub fn note(start: u64, length: u64, pitch: u8) -> MidiNote {
    MidiNote {
        start: Tick(start),
        length: Tick(length),
        pitch,
        velocity: 100,
        channel: 0,
    }
}

pub fn cc(tick: u64, controller: u8, value: u8) -> MidiController {
    MidiController {
        tick: Tick(tick),
        channel: 0,
        controller,
        value,
    }
}

/// What a [`MidiRecorder`] got: the graph position of each MIDI event, and the event with its
/// offset set to zero and its note ID to the first.
pub type MidiLog = Arc<Mutex<Vec<(u64, Event)>>>;

/// A silent device that writes down the MIDI it receives.
pub struct MidiRecorder {
    pub log: MidiLog,
    pub latency: u32,
    pub receives_midi: bool,
    /// Records the note IDs as sent. Otherwise every note is logged with the first one, so
    /// that tests can name the events they expect.
    pub keeps_ids: bool,
    pub note_support: NoteSupport,
}

impl MidiRecorder {
    pub fn new(log: &MidiLog) -> Self {
        Self {
            log: Arc::clone(log),
            latency: 0,
            receives_midi: true,
            keeps_ids: false,
            note_support: NoteSupport::Overlapping,
        }
    }
}

impl AudioProcessor for MidiRecorder {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn latency_samples(&self) -> u32 {
        self.latency
    }
    fn receives_midi(&self) -> bool {
        self.receives_midi
    }
    fn note_support(&self) -> NoteSupport {
        self.note_support
    }
    fn process(&mut self, ctx: &mut ProcessContext, _buffers: &mut AudioBuffers) {
        let mut log = self.log.lock().unwrap();
        for event in ctx.events_in.as_slice() {
            assert!((event.offset() as usize) < ctx.num_frames);
            let at = ctx.steady_time_samples + u64::from(event.offset());
            let mut event = *event;
            match &mut event {
                Event::NoteOn { offset, id, .. } | Event::NoteOff { offset, id, .. } => {
                    *offset = 0;
                    if !self.keeps_ids {
                        *id = PlayedNoteId::FIRST;
                    }
                }
                Event::MidiCc { offset, .. } => *offset = 0,
                Event::ParamChange { .. } => continue,
            }
            log.push((at, event));
        }
    }
}

pub fn on(key: u8) -> Event {
    Event::NoteOn {
        offset: 0,
        channel: 0,
        key,
        velocity: 100,
        id: PlayedNoteId::FIRST,
    }
}

pub fn off(key: u8) -> Event {
    Event::NoteOff {
        offset: 0,
        channel: 0,
        key,
        id: PlayedNoteId::FIRST,
    }
}

pub fn control(controller: u8, value: u8) -> Event {
    Event::MidiCc {
        offset: 0,
        channel: 0,
        controller,
        value,
    }
}

/// The keys still held after `log`. Panics when a held key starts again or a free one ends.
pub fn held_keys(log: &MidiLog) -> BTreeSet<u8> {
    let mut held = BTreeSet::new();
    for (at, event) in log.lock().unwrap().iter() {
        match event {
            Event::NoteOn { key, .. } => assert!(held.insert(*key), "{key} restarts at {at}"),
            Event::NoteOff { key, .. } => assert!(held.remove(key), "{key} ends twice at {at}"),
            _ => {}
        }
    }
    held
}

/// A stereo 32-bit float WAV file of interleaved `samples`.
pub fn wav_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut cursor = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
    for sample in samples {
        writer.write_sample(*sample).unwrap();
    }
    writer.finalize().unwrap();
    cursor.into_inner()
}

/// `frames` stereo frames, each holding `value` on both channels.
pub fn constant_audio(value: f32, frames: usize) -> Vec<f32> {
    vec![value; frames * 2]
}

/// `frames` stereo frames of a sine at `amplitude`.
pub fn sine_audio(freq_hz: f64, amplitude: f32, frames: usize, sample_rate: u32) -> Vec<f32> {
    (0..frames)
        .flat_map(|frame| {
            let phase = std::f64::consts::TAU * freq_hz * frame as f64 / f64::from(sample_rate);
            let sample = phase.sin() as f32 * amplitude;
            [sample, sample]
        })
        .collect()
}

/// Runs an engine's `fill` on its own thread, so tests can tell the audio thread from the
/// control thread (the test's own thread).
pub struct AudioThread {
    requests: std::sync::mpsc::Sender<usize>,
    replies: std::sync::mpsc::Receiver<Vec<f32>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl AudioThread {
    pub fn spawn(mut engine: daw_audio::AudioEngine, frames_per_call: usize) -> Self {
        let (requests, request_receiver) = std::sync::mpsc::channel::<usize>();
        let (reply_sender, replies) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            while let Ok(calls) = request_receiver.recv() {
                let mut left = Vec::with_capacity(calls * frames_per_call);
                let mut block = vec![0.0; frames_per_call * 2];
                for _ in 0..calls {
                    engine.fill(&mut block, 2);
                    left.extend(block.as_chunks::<2>().0.iter().map(|frame| frame[0]));
                }
                let _ = reply_sender.send(left);
            }
        });
        Self {
            requests,
            replies,
            handle: Some(handle),
        }
    }

    /// Calls `fill` that many times and returns the left channel.
    pub fn run(&self, calls: usize) -> Vec<f32> {
        self.requests.send(calls).unwrap();
        self.replies.recv().unwrap()
    }
}

impl Drop for AudioThread {
    fn drop(&mut self) {
        // Closing the request channel ends the thread's loop.
        let (closed, _) = std::sync::mpsc::channel();
        self.requests = closed;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Puts the main input on the left and the first side input on the right, both late by its
/// latency, and counts how often it runs.
pub struct SideProbe {
    left: VecDeque<f32>,
    right: VecDeque<f32>,
    latency: u32,
    pub runs: Arc<AtomicUsize>,
}

impl SideProbe {
    pub fn new(latency: u32) -> Self {
        // Room for the one frame pushed before one is taken, so it never allocates.
        let silence = || {
            let mut line = VecDeque::with_capacity(latency as usize + 1);
            line.resize(latency as usize, 0.0);
            line
        };
        Self {
            left: silence(),
            right: silence(),
            latency,
            runs: Arc::default(),
        }
    }
}

impl AudioProcessor for SideProbe {
    fn prepare(&mut self, _config: ProcessConfig) {}
    fn reset(&mut self) {}
    fn latency_samples(&self) -> u32 {
        self.latency
    }
    fn process(&mut self, _ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        self.runs.fetch_add(1, Ordering::Relaxed);
        for (frame, left) in buffers.left.iter_mut().enumerate() {
            let side = buffers.side.first().map_or(0.0, |side| side.left[frame]);
            self.left.push_back(*left);
            self.right.push_back(side);
            *left = self.left.pop_front().unwrap();
            buffers.right[frame] = self.right.pop_front().unwrap();
        }
    }
}
