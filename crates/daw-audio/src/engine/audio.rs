//! Everything that runs on the audio thread. Nothing here allocates, frees or blocks.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use assert_no_alloc::assert_no_alloc;
use rtrb::{Consumer, Producer, PushError};
use triple_buffer::Input;

use super::input::InputPort;
use super::output_resampler::OutputResampler;
use super::{
    EngineCommand, EngineStats, HeldNotes, LOAD_SMOOTHING, MAX_CALLBACK_FRAMES, PreviewPlayer,
    TransportCommand, TransportSnapshot,
};
use crate::EngineError;
use crate::denormals::without_denormals;
use crate::graph::{Graph, InputBlock, SwapPacket};
use crate::status::{AudioStatusEvent, ErrorSink};

/// How much of a callback goes to draining what a reset left sounding. Nothing else is heard
/// meanwhile, and the rest is headroom for a plugin's slow block.
const DRAIN_SHARE: f64 = 0.6;
/// How long playback waits for that, for a plugin that never goes quiet.
const DRAIN_LIMIT: Duration = Duration::from_secs(3);
/// The block that hands processors the note-offs after a reset.
const NOTE_OFF_FRAMES: usize = 64;

/// What the engine does for a note sounded from outside the clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Audition {
    Idle,
    Held,
    /// Released, with this many frames of the instrument's tail left to render while stopped.
    Tail(u64),
}

pub(super) struct Playback {
    pub(super) graph: Graph,
    pub(super) playing: bool,
    /// The graph position the next frame is rendered at.
    pub(super) position: u64,
    pub(super) loop_range: Option<(u64, u64)>,
    /// Armed tracks play their input instead of their clips. The loop is ignored, so the
    /// frames captured stay in step with the position.
    pub(super) recording: bool,
    pub(super) audition: Audition,
    /// The last block was not rendered.
    pub(super) silent: bool,
}

impl Playback {
    /// Renders project-rate frames. A block that crosses the loop end is split there, so the
    /// loop is sample accurate. `input` holds the sound card frames that came in with the
    /// block.
    fn render(&mut self, left: &mut [f32], right: &mut [f32], input: InputBlock<'_>) {
        if !self.playing {
            self.render_stopped(left, right, input);
            return;
        }
        // Playback renders the graph anyway, so a released audition has nothing to wait for.
        if matches!(self.audition, Audition::Tail(_)) {
            self.audition = Audition::Idle;
        }
        let input = InputBlock {
            playing: true,
            recording: self.recording,
            loop_range: self.loop_range,
            ..input
        };
        let loop_range = if self.recording {
            None
        } else {
            self.loop_range
        };
        let total = left.len().min(right.len());
        let mut done = 0;
        while done < total {
            let mut frames = total - done;
            if let Some((start, end)) = loop_range {
                if self.position >= end {
                    self.position = start;
                }
                frames = frames.min((end - self.position) as usize);
            }
            self.graph.process_without_denormals(
                self.position,
                &mut left[done..done + frames],
                &mut right[done..done + frames],
                input.slice(done, frames),
            );
            self.position += frames as u64;
            done += frames;
        }
    }

    /// With the transport stopped, only a monitored input, an auditioned note or an open plugin
    /// window makes sound, and the position stays where it is.
    fn render_stopped(&mut self, left: &mut [f32], right: &mut [f32], input: InputBlock<'_>) {
        let open_window = self.graph.wants_to_run();
        if self.audition == Audition::Idle
            && !open_window
            && !self.graph.monitors_input(false, false)
        {
            left.fill(0.0);
            right.fill(0.0);
            self.silent = true;
            return;
        }
        // Voices held since the graph went quiet would sound as the window opens.
        if self.silent && open_window {
            self.graph.reset();
        }
        self.silent = false;
        let input = InputBlock {
            playing: false,
            recording: false,
            loop_range: self.loop_range,
            ..input
        };
        self.graph
            .process_without_denormals(self.position, left, right, input);
        if let Audition::Tail(remaining) = self.audition {
            self.audition = match remaining.saturating_sub(left.len() as u64) {
                0 => Audition::Idle,
                remaining => Audition::Tail(remaining),
            };
        }
    }
}

/// The audio-thread half of the engine. Give it to a backend, or call [`AudioEngine::fill`]
/// yourself in tests.
pub struct AudioEngine {
    pub(super) playback: Playback,
    pub(super) resampler: Option<OutputResampler>,
    pub(super) input: Option<InputPort>,
    pub(super) commands: Consumer<EngineCommand>,
    pub(super) garbage: Producer<Box<SwapPacket>>,
    pub(super) staging: Vec<Option<Box<SwapPacket>>>,
    pub(super) status: Producer<AudioStatusEvent>,
    pub(super) stream_errors: Option<ErrorSink>,
    pub(super) transport: Input<TransportSnapshot>,
    pub(super) stats: Arc<EngineStats>,
    /// The graph position the prefetch thread follows.
    pub(super) playhead: Arc<AtomicU64>,
    pub(super) project_rate: u32,
    pub(super) output_rate: u32,
    pub(super) preview: PreviewPlayer,
    pub(super) left: Vec<f32>,
    pub(super) right: Vec<f32>,
    pub(super) smoothed_load: f32,
    /// While a reset's leftovers drain, how long that has taken.
    pub(super) draining: Option<Duration>,
}

impl AudioEngine {
    /// The sink for the stream's error callback. Can be taken once.
    pub fn take_error_sink(&mut self) -> Option<ErrorSink> {
        self.stream_errors.take()
    }

    /// The rate `fill` produces frames at, in Hz.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    /// Fills one output buffer of interleaved `f32` frames. The first two channels get left
    /// and right (a mono device gets their average) and the rest stay silent. This is the
    /// whole audio callback, and it does not allocate, free or block.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        assert_no_alloc(|| without_denormals(|| self.fill_without_guards(out, channels)));
    }

    fn fill_without_guards(&mut self, out: &mut [f32], channels: usize) {
        let started = Instant::now();
        let channels = channels.max(1);

        self.apply_commands();
        self.flush_garbage();
        let draining = self.drain_tails(started, out.len() / channels);
        for block in out.chunks_mut(MAX_CALLBACK_FRAMES * channels) {
            self.render_block(block, channels, draining);
        }
        // Here rather than in the playback, which does not run at all while stopped behind a
        // resampler.
        self.playback.graph.flush_idle();
        let dropped_midi = self.playback.graph.take_dropped_midi_events();
        self.stats
            .dropped_midi_events
            .fetch_add(dropped_midi, Ordering::Relaxed);
        self.playhead
            .store(self.playback.position, Ordering::Relaxed);
        self.publish_transport();
        self.record_timing(started.elapsed(), out.len() / channels);
    }

    fn apply_commands(&mut self) {
        loop {
            match self.commands.peek() {
                Err(_) => return,
                Ok(EngineCommand::Swap(_)) if !self.has_staging_room() => return,
                Ok(_) => {}
            }
            let Ok(command) = self.commands.pop() else {
                return;
            };
            self.apply(command);
        }
    }

    fn apply(&mut self, command: EngineCommand) {
        let graph = &mut self.playback.graph;
        match command {
            EngineCommand::SetParam {
                device,
                param,
                value,
            } => {
                // Any other error is a device the graph does not have, which the next swap
                // fixes.
                if let Err(EngineError::EventBufferFull) = graph.set_param(device, param, value) {
                    self.stats
                        .dropped_param_events
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
            EngineCommand::SetTrackMixer {
                track,
                gain_db,
                pan,
            } => {
                let _ = graph.set_track_mixer(track, gain_db, pan);
            }
            EngineCommand::SetGroupMixer {
                group,
                gain_db,
                pan,
            } => {
                let _ = graph.set_group_mixer(group, gain_db, pan);
            }
            EngineCommand::SetChainMixer {
                chain,
                gain_db,
                pan,
            } => {
                let _ = graph.set_chain_mixer(chain, gain_db, pan);
            }
            EngineCommand::SetMasterGain { gain_db } => {
                let _ = graph.set_master_gain(gain_db);
            }
            EngineCommand::Transport(command) => self.apply_transport(command),
            EngineCommand::StartRecording => self.start_recording(),
            EngineCommand::StopRecording => self.end_recording(),
            EngineCommand::Audition(note) => self.apply_audition(note),
            EngineCommand::Preview { samples, gain } => self.preview.play(samples, gain),
            EngineCommand::Swap(mut packet) => {
                let dropped = graph.apply_swap(&mut packet);
                self.stats
                    .dropped_param_events
                    .fetch_add(dropped, Ordering::Relaxed);
                self.retire(packet);
            }
            EngineCommand::Reset => self.reset(),
        }
    }

    fn apply_audition(&mut self, notes: Option<HeldNotes>) {
        if notes.is_some() {
            let wakes_a_silent_graph = !self.playback.playing
                && self.playback.audition == Audition::Idle
                && !self.playback.graph.wants_to_run()
                && !self.playback.graph.monitors_input(false, false);
            // Voices held over a pause would sound with the note.
            if wakes_a_silent_graph {
                self.reset();
            }
            self.playback.audition = Audition::Held;
        } else if self.playback.audition == Audition::Held {
            let tail = self.playback.graph.audition_tail_samples();
            self.playback.audition = Audition::Tail(tail);
        }
        self.playback.graph.set_audition(notes);
    }

    fn apply_transport(&mut self, command: TransportCommand) {
        match command {
            TransportCommand::Play => {
                // A stopped graph may not have run since a row was muted.
                if !self.playback.playing {
                    self.playback.graph.snap_rows();
                }
                self.playback.playing = true;
            }
            TransportCommand::Pause => {
                self.end_recording();
                self.playback.playing = false;
                // The graph runs on for an open plugin window, where held notes would ring.
                if self.playback.graph.wants_to_run() {
                    self.reset();
                }
            }
            TransportCommand::Stop => {
                self.end_recording();
                self.playback.playing = false;
                self.playback.position = 0;
                self.reset();
            }
            TransportCommand::Seek(position) => {
                // A jump would leave a gap in the take, so it ends the recording.
                self.end_recording();
                self.playback.position = position;
                self.reset();
            }
            TransportCommand::SetLoop(range) => {
                self.playback.loop_range = range.filter(|(start, end)| start < end);
            }
        }
    }

    fn start_recording(&mut self) {
        let Some(port) = self.input.as_mut() else {
            return;
        };
        port.start_capture();
        self.playback.recording = true;
    }

    fn end_recording(&mut self) {
        self.playback.recording = false;
        if let Some(port) = self.input.as_mut() {
            port.stop_capture();
        }
    }

    fn reset(&mut self) {
        self.playback.graph.reset();
        if let Some(resampler) = self.resampler.as_mut() {
            resampler.reset();
        }
        if self.playback.graph.is_ringing() {
            // The held notes have to end first, or they would sound for as long as it drained.
            self.playback.graph.process_without_denormals(
                self.playback.position,
                &mut self.left[..NOTE_OFF_FRAMES],
                &mut self.right[..NOTE_OFF_FRAMES],
                InputBlock::none(false),
            );
            self.draining = Some(Duration::ZERO);
        }
    }

    /// Spends part of a callback of `frames` using up what a reset left sounding, such as a
    /// reverb the plugin did not clear. Returns whether it did: that callback plays nothing
    /// else, as there may not be time for both.
    fn drain_tails(&mut self, started: Instant, frames: usize) -> bool {
        let Some(waited) = self.draining else {
            return false;
        };
        let period = Duration::from_secs_f64(frames as f64 / f64::from(self.output_rate));
        let graph = &mut self.playback.graph;
        if waited < DRAIN_LIMIT && graph.drain(started + period.mul_f64(DRAIN_SHARE)) {
            self.draining = Some(waited + period);
        } else {
            // What the note-off block left in them belongs to the old position.
            graph.clear_delays();
            self.draining = None;
        }
        true
    }

    fn has_staging_room(&self) -> bool {
        self.staging.iter().any(Option::is_none)
    }

    /// Holds a retired packet until the garbage queue has room. Only called when
    /// [`AudioEngine::has_staging_room`] was true.
    fn retire(&mut self, packet: Box<SwapPacket>) {
        match self.staging.iter_mut().find(|entry| entry.is_none()) {
            Some(entry) => *entry = Some(packet),
            // Unreachable: swaps wait for room. Leaking is better than freeing here.
            None => std::mem::forget(packet),
        }
    }

    fn flush_garbage(&mut self) {
        for entry in &mut self.staging {
            let Some(packet) = entry.take() else {
                continue;
            };
            match self.garbage.push(packet) {
                Ok(()) => {}
                Err(PushError::Full(packet)) => {
                    *entry = Some(packet);
                    return;
                }
            }
        }
    }

    fn render_block(&mut self, block: &mut [f32], channels: usize, draining: bool) {
        let frames = block.len() / channels;
        let left = &mut self.left[..frames];
        let right = &mut self.right[..frames];
        let input = match self.input.as_mut() {
            Some(port) => {
                port.pull(frames);
                port.meter(f64::from(self.project_rate));
                if self.playback.playing && self.playback.recording && !draining {
                    port.capture(self.playback.position);
                }
                port.block(false, false)
            }
            None => InputBlock::none(false),
        };
        let renders = self.playback.playing
            || self.playback.audition != Audition::Idle
            || self.playback.graph.wants_to_run();
        match self.resampler.as_mut() {
            _ if draining => {
                left.fill(0.0);
                right.fill(0.0);
            }
            Some(resampler) if renders => {
                let playback = &mut self.playback;
                resampler.render(left, right, &mut |l, r| {
                    playback.render(l, r, InputBlock::none(true));
                });
            }
            Some(_) => {
                self.playback.silent = true;
                left.fill(0.0);
                right.fill(0.0);
            }
            None => self.playback.render(left, right, input),
        }
        // Added after the song, so it is heard while stopped and never reaches a render, a
        // recording or the meters.
        self.preview.mix(left, right);

        for (frame, samples) in block.chunks_exact_mut(channels).enumerate() {
            samples.fill(0.0);
            if channels == 1 {
                samples[0] = f32::midpoint(left[frame], right[frame]);
            } else {
                samples[0] = left[frame];
                samples[1] = right[frame];
            }
        }
    }

    fn publish_transport(&mut self) {
        let resampler_delay = self.resampler.as_ref().map_or(0, |resampler| {
            resampler.delay_frames() as u64 * u64::from(self.project_rate)
                / u64::from(self.output_rate)
        });
        let heard_behind = self.playback.graph.latency_samples() + resampler_delay;
        self.transport.write(TransportSnapshot {
            playing: self.playback.playing,
            position_samples: self.playback.position.saturating_sub(heard_behind),
            looping: self.playback.loop_range.is_some(),
        });
    }

    fn record_timing(&mut self, elapsed: Duration, frames: usize) {
        let period = Duration::from_secs_f64(frames as f64 / f64::from(self.output_rate));
        if period.is_zero() {
            return;
        }
        if elapsed > period {
            self.stats.xruns.fetch_add(1, Ordering::Relaxed);
            let _ = self.status.push(AudioStatusEvent::XrunDetected);
        }
        let load = (elapsed.as_secs_f64() / period.as_secs_f64()) as f32;
        self.smoothed_load += (load - self.smoothed_load) * LOAD_SMOOTHING;
        self.stats
            .cpu_load_bits
            .store(self.smoothed_load.to_bits(), Ordering::Relaxed);
    }
}
