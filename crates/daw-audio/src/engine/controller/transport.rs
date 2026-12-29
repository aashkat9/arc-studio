//! Play, pause, stop, seek and loop.

use std::collections::VecDeque;
use std::time::Instant;

use daw_model::{Tick, TickRange, tick_to_sample};
use rtrb::Producer;

use super::EngineController;
use crate::engine::PLAY_WAIT_LIMIT;
use crate::engine::command::{EngineCommand, TransportCommand};

/// The transport commands on their way to the audio thread, and what they asked for.
#[derive(Default)]
pub(super) struct TransportQueue {
    /// Commands that did not fit in the queue, or a Play that is being held, in order.
    deferred: VecDeque<TransportCommand>,
    /// The last of Play, Pause and Stop that was sent said Play.
    play_requested: bool,
    /// Where the transport was last moved to, until a Play leaves from there.
    last_seek: Option<u64>,
    /// When a Play started waiting for streamed audio to load.
    play_held_since: Option<Instant>,
    pub(super) loop_range: Option<(u64, u64)>,
}

impl TransportQueue {
    /// `is_loading` says whether the audio at the last seek, or at the playhead for `None`, has
    /// yet to be loaded from disk.
    pub(super) fn send(
        &mut self,
        command: TransportCommand,
        commands: &mut Producer<EngineCommand>,
        is_loading: impl FnMut(Option<u64>) -> bool,
    ) {
        match command {
            TransportCommand::Play => self.play_requested = true,
            TransportCommand::Pause => self.play_requested = false,
            TransportCommand::Stop => {
                self.play_requested = false;
                self.last_seek = Some(0);
            }
            TransportCommand::Seek(position) => self.last_seek = Some(position),
            TransportCommand::SetLoop(_) => {}
        }
        self.deferred.push_back(command);
        self.flush(commands, is_loading);
    }

    /// Sends what is waiting. A Play is held while audio loads, up to [`PLAY_WAIT_LIMIT`].
    pub(super) fn flush(
        &mut self,
        commands: &mut Producer<EngineCommand>,
        mut is_loading: impl FnMut(Option<u64>) -> bool,
    ) {
        while let Some(command) = self.deferred.front().copied() {
            if command == TransportCommand::Play && is_loading(self.last_seek) {
                let held_since = *self.play_held_since.get_or_insert_with(Instant::now);
                if held_since.elapsed() < PLAY_WAIT_LIMIT {
                    return;
                }
            }
            if commands.push(EngineCommand::Transport(command)).is_err() {
                return;
            }
            self.deferred.pop_front();
            if command == TransportCommand::Play {
                self.last_seek = None;
                self.play_held_since = None;
            }
        }
    }

    pub(super) fn play_requested(&self) -> bool {
        self.play_requested
    }

    pub(super) fn is_holding_play(&self) -> bool {
        self.play_held_since.is_some()
    }
}

impl EngineController {
    /// Starts playing, once any streamed audio is loaded.
    pub fn play(&mut self) {
        self.send_transport(TransportCommand::Play);
    }

    /// Stops where it is.
    pub fn pause(&mut self) {
        self.send_transport(TransportCommand::Pause);
    }

    /// Pauses, rewinds to the start and clears all processor history.
    pub fn stop(&mut self) {
        self.send_transport(TransportCommand::Stop);
    }

    /// Moves the transport to `tick`.
    pub fn seek(&mut self, tick: Tick) {
        self.seek_samples(self.ticks_to_samples(tick));
    }

    /// Moves the transport. While playing audio from disk, playback pauses at the new position
    /// and resumes once that audio is loaded.
    pub fn seek_samples(&mut self, position: u64) {
        let resume_when_loaded = self.queue.play_requested() && self.disk.has_streams();
        if resume_when_loaded {
            self.send_transport(TransportCommand::Pause);
        }
        self.send_transport(TransportCommand::Seek(position));
        if resume_when_loaded {
            self.send_transport(TransportCommand::Play);
        }
    }

    /// Loops `range`, or stops looping for `None`.
    pub fn set_loop(&mut self, range: Option<TickRange>) {
        let samples = range.map(|range| {
            (
                self.ticks_to_samples(range.start),
                self.ticks_to_samples(range.end),
            )
        });
        self.queue.loop_range = samples.filter(|(start, end)| start < end);
        self.disk.set_loop(self.queue.loop_range);
        self.send_transport(TransportCommand::SetLoop(samples));
    }

    fn ticks_to_samples(&self, tick: Tick) -> u64 {
        tick_to_sample(
            tick,
            &self.committed.tempo_map,
            self.config.sample_rate as u32,
        )
    }

    fn send_transport(&mut self, command: TransportCommand) {
        let sample_rate = self.config.sample_rate as u32;
        let disk = &self.disk;
        self.queue.send(command, &mut self.commands, |seek| {
            disk.is_loading(seek, sample_rate)
        });
    }

    pub(super) fn flush_transport(&mut self) {
        let sample_rate = self.config.sample_rate as u32;
        let disk = &self.disk;
        self.queue.flush(&mut self.commands, |seek| {
            disk.is_loading(seek, sample_rate)
        });
    }

    /// Whether a Play is waiting for audio streamed from disk to load. Keep calling
    /// [`EngineController::maintain`] meanwhile: it sends the Play once the audio is there.
    pub fn waiting_to_play(&self) -> bool {
        self.queue.is_holding_play()
    }
}

#[cfg(test)]
mod tests {
    use rtrb::RingBuffer;

    use super::*;

    fn sent(commands: &mut rtrb::Consumer<EngineCommand>) -> Vec<TransportCommand> {
        std::iter::from_fn(|| match commands.pop() {
            Ok(EngineCommand::Transport(command)) => Some(command),
            _ => None,
        })
        .collect()
    }

    #[test]
    fn a_play_is_held_while_audio_loads_and_what_follows_keeps_its_place() {
        let (mut producer, mut consumer) = RingBuffer::new(8);
        let mut queue = TransportQueue::default();

        queue.send(TransportCommand::Seek(64), &mut producer, |_| true);
        queue.send(TransportCommand::Play, &mut producer, |seek| {
            seek == Some(64)
        });
        queue.send(TransportCommand::Pause, &mut producer, |_| true);

        assert!(queue.is_holding_play());
        assert_eq!(sent(&mut consumer), [TransportCommand::Seek(64)]);

        queue.flush(&mut producer, |_| false);

        assert!(!queue.is_holding_play());
        assert_eq!(
            sent(&mut consumer),
            [TransportCommand::Play, TransportCommand::Pause]
        );
    }
}
