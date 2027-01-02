//! A live plugin instance as an engine processor.

use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::TrySendError;
use std::time::{Duration, Instant};

use daw_dsp::{
    AudioBuffers, AudioProcessor, Event, EventBuffer, ProcessConfig, ProcessContext, SideBuffer,
    TransportInfo,
};
use daw_model::{DeviceCategory, NoteSupport};

use crate::blame::Mark;
use crate::events::{PluginEdits, PluginOutput, plugin_output};
use crate::format::{Notes, ProcessFault, Processor, Tail};
use crate::host::{Mailbox, Message};
use crate::thread_role::AudioRole;

/// Frames of silence for a plugin whose editor is open while nothing plays.
const IDLE_FRAMES: usize = 64;
/// Frames of silence per call while draining: larger, so that fewer calls are needed.
const DRAIN_FRAMES: usize = 512;
/// Below this, -60 dBFS, a plugin's output counts as quiet.
const QUIET_PEAK: f32 = 0.001;
/// How long a plugin has to be quiet before it is done sounding, longer than the gap between
/// the echoes of a delay.
const QUIET_SECONDS: f64 = 1.0;
const BAD_BLOCKS_BEFORE_FAILING: u32 = 10;
const MAX_TAIL_SECONDS: f64 = 30.0;
/// The release an instrument that says nothing about its tail is given.
const UNKNOWN_GENERATOR_TAIL_SECONDS: f64 = 5.0;
/// A block that takes this long is named as what held up the audio.
const SLOW_BLOCK: Duration = Duration::from_millis(100);
/// What the times in [`Health`] count from.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Nanoseconds since [`EPOCH`], never zero.
fn now() -> u64 {
    (EPOCH.elapsed().as_nanos() as u64).max(1)
}

fn taken_since(began: u64) -> Duration {
    Duration::from_nanos(now().saturating_sub(began))
}

#[derive(Debug, Default)]
struct Health {
    bad_block: AtomicBool,
    failed: AtomicBool,
    /// When the running block began. Zero between blocks.
    block_began: AtomicU64,
    slow: AtomicBool,
}

/// Whether a node has done something wrong since it was created.
#[derive(Debug, Clone, Default)]
pub struct NodeHealth(Arc<Health>);

impl NodeHealth {
    /// Whether any block failed or was not a number.
    #[must_use]
    pub fn had_bad_block(&self) -> bool {
        self.0.bad_block.load(Ordering::Relaxed)
    }

    /// Whether a block took far too long since the last call, or one is doing so now.
    #[must_use]
    pub fn take_slow(&self) -> bool {
        let began = self.0.block_began.load(Ordering::Relaxed);
        let running_long = began != 0 && taken_since(began) >= SLOW_BLOCK;
        self.0.slow.swap(false, Ordering::Relaxed) || running_long
    }

    /// Whether the node has given up: it now passes audio through or is silent.
    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.0.failed.load(Ordering::Relaxed)
    }
}

/// What `daw-plugin-main` found out while creating an instance.
pub(crate) struct NodeSetup {
    pub(crate) key: u64,
    pub(crate) mark: Option<Mark>,
    pub(crate) processor: Processor,
    pub(crate) mailbox: Mailbox,
    pub(crate) config: ProcessConfig,
    pub(crate) receives_midi: bool,
    pub(crate) note_support: NoteSupport,
    /// Whether the plugin replaces the block it processes.
    pub(crate) has_output: bool,
    pub(crate) category: DeviceCategory,
    pub(crate) latency: u32,
    pub(crate) editor_open: Arc<AtomicBool>,
}

/// One plugin instance in the engine. Dropping it deactivates the instance, which stays open
/// unless it was closed.
pub struct PluginAudioNode {
    key: u64,
    /// Records this node's calls into the plugin.
    mark: Option<Mark>,
    /// Taken only when the node is dropped. Boxed when the node is made, so that sending it
    /// back allocates nothing and the message stays small.
    processor: Option<Box<Processor>>,
    mailbox: Mailbox,
    output_events: PluginOutput,
    receives_midi: bool,
    /// As of the activation. Later changes reach the engine from the rack.
    note_support: NoteSupport,
    has_output: bool,
    category: DeviceCategory,
    sample_rate: f64,
    latency_samples: u32,
    tail_samples: u32,
    bad_blocks: u32,
    failed: bool,
    health: NodeHealth,
    editor_open: Arc<AtomicBool>,
    /// As of the last block.
    transport: Option<TransportInfo>,
    idle_frames: usize,
    drain_frames: usize,
    /// Frames since the output was last heard or a note was struck.
    quiet_frames: u32,
}

impl PluginAudioNode {
    pub(crate) fn new(setup: NodeSetup) -> (Box<Self>, NodeHealth, PluginEdits) {
        let max_frames = setup.config.max_block_size;
        let health = NodeHealth::default();
        let (output_events, edits) = plugin_output();
        let mut node = Box::new(Self {
            key: setup.key,
            mark: setup.mark,
            processor: Some(Box::new(setup.processor)),
            mailbox: setup.mailbox,
            output_events,
            receives_midi: setup.receives_midi,
            note_support: setup.note_support,
            has_output: setup.has_output,
            category: setup.category,
            sample_rate: setup.config.sample_rate,
            latency_samples: setup.latency,
            tail_samples: 0,
            bad_blocks: 0,
            failed: false,
            health: health.clone(),
            editor_open: setup.editor_open,
            transport: None,
            idle_frames: IDLE_FRAMES.min(max_frames),
            drain_frames: DRAIN_FRAMES.min(max_frames),
            quiet_frames: u32::MAX,
        });
        node.tail_samples = node.default_tail();
        (node, health, edits)
    }

    fn samples(&self, seconds: f64) -> u32 {
        // Both factors are small and positive.
        (seconds * self.sample_rate) as u32
    }

    fn default_tail(&self) -> u32 {
        match self.category {
            DeviceCategory::Generator => self.samples(UNKNOWN_GENERATOR_TAIL_SECONDS),
            DeviceCategory::Effect => 0,
        }
    }

    /// Asks the plugin how long it sounds on. Only the audio thread may.
    fn read_tail(&mut self) {
        let longest = self.samples(MAX_TAIL_SECONDS);
        let Some(tail) = self
            .processor
            .as_mut()
            .and_then(|processor| processor.tail())
        else {
            return;
        };
        self.tail_samples = match tail {
            Tail::Samples(frames) => frames.min(longest),
            Tail::Infinite => longest,
        };
    }

    /// An effect that cannot run passes its input on; an instrument is silent.
    fn stand_in(&self, buffers: &mut AudioBuffers, frames: usize) {
        if self.category == DeviceCategory::Effect {
            return;
        }
        buffers.left[..frames].fill(0.0);
        buffers.right[..frames].fill(0.0);
    }

    fn fail(&mut self) {
        self.failed = true;
        self.health.0.failed.store(true, Ordering::Relaxed);
    }

    /// Runs the plugin over one block. `false` when the block is unusable.
    fn run(&mut self, ctx: &ProcessContext, buffers: &mut AudioBuffers) -> bool {
        let frames = ctx.num_frames;
        if let Some(processor) = self.processor.as_mut() {
            processor.queue(
                ctx.events_in.as_slice(),
                Notes::Send,
                &mut self.output_events,
            );
        }
        self.transport = Some(ctx.transport);
        // A slow attack is not heard yet, and still has to be drained.
        let struck = ctx
            .events_in
            .as_slice()
            .iter()
            .any(|event| matches!(event, Event::NoteOn { .. }));
        if struck {
            self.quiet_frames = 0;
        }
        let left = &mut buffers.left[..frames];
        let right = &mut buffers.right[..frames];
        if !self.call_process(self.transport, left, right, buffers.side) {
            return false;
        }
        // Without an output the block is the input, which is not the plugin's fault.
        !self.has_output
            || left
                .iter()
                .chain(right.iter())
                .all(|sample| sample.is_finite())
    }

    /// Runs the plugin on the block and what is queued.
    fn call_process(
        &mut self,
        transport: Option<TransportInfo>,
        left: &mut [f32],
        right: &mut [f32],
        side: &[SideBuffer],
    ) -> bool {
        let Some(processor) = self.processor.as_mut() else {
            return false;
        };
        let began = now();
        self.health.0.block_began.store(began, Ordering::Relaxed);
        let result = processor.process(
            transport.as_ref(),
            left,
            right,
            side,
            &mut self.output_events,
        );
        self.health.0.block_began.store(0, Ordering::Relaxed);
        if taken_since(began) >= SLOW_BLOCK {
            self.health.0.slow.store(true, Ordering::Relaxed);
        }
        match result {
            Ok(()) => {
                if self.has_output {
                    self.listen(left, right);
                }
                true
            }
            Err(ProcessFault::NotStarted) => {
                self.fail();
                false
            }
            Err(ProcessFault::Failed) => false,
        }
    }

    /// Counts how long the output has been quiet.
    fn listen(&mut self, left: &[f32], right: &[f32]) {
        let heard = left
            .iter()
            .chain(right)
            .any(|sample| sample.abs() > QUIET_PEAK);
        self.quiet_frames = if heard {
            0
        } else {
            self.quiet_frames.saturating_add(left.len() as u32)
        };
    }

    /// Runs the plugin on `frames` of silence and drops what comes out.
    fn process_silence(&mut self, frames: usize) {
        let transport = self.transport.map(|transport| TransportInfo {
            playing: false,
            ..transport
        });
        let mut left = [0.0; DRAIN_FRAMES];
        let mut right = [0.0; DRAIN_FRAMES];
        self.call_process(transport, &mut left[..frames], &mut right[..frames], &[]);
    }
}

impl AudioProcessor for PluginAudioNode {
    /// The instance was activated for its one configuration when it was created.
    fn prepare(&mut self, config: ProcessConfig) {
        debug_assert_eq!(config.sample_rate, self.sample_rate);
        let _role = AudioRole::enter();
        let _running = self.mark.as_ref().map(Mark::enter);
        self.read_tail();
    }

    fn reset(&mut self) {
        let _role = AudioRole::enter();
        let _running = self.mark.as_ref().map(Mark::enter);
        if let Some(processor) = self.processor.as_mut() {
            processor.reset();
        }
    }

    fn is_ringing(&self) -> bool {
        !self.failed && self.quiet_frames < self.samples(QUIET_SECONDS)
    }

    fn drain(&mut self) {
        let _role = AudioRole::enter();
        let _running = self.mark.as_ref().map(Mark::enter);
        self.process_silence(self.drain_frames);
    }

    fn receives_midi(&self) -> bool {
        self.receives_midi
    }

    fn note_support(&self) -> NoteSupport {
        self.note_support
    }

    fn wants_to_run(&self) -> bool {
        !self.failed && self.editor_open.load(Ordering::Relaxed)
    }

    fn latency_samples(&self) -> u32 {
        self.latency_samples
    }

    fn tail_samples(&self) -> u32 {
        self.tail_samples
    }

    /// Gives a plugin that is not processing its parameter changes, and takes those it made
    /// itself. Not every plugin asks for that, so it is done each time. Some tell what is done in
    /// their editor only while they process, so with an open editor they do. Notes are not sent.
    fn flush(&mut self, events_in: &EventBuffer) -> bool {
        if self.failed {
            return true;
        }
        let _role = AudioRole::enter();
        let _running = self.mark.as_ref().map(Mark::enter);
        if let Some(processor) = self.processor.as_mut() {
            processor.queue(events_in.as_slice(), Notes::Drop, &mut self.output_events);
        }
        if self.editor_open.load(Ordering::Relaxed) {
            self.process_silence(self.idle_frames);
            return true;
        }
        if let Some(processor) = self.processor.as_mut() {
            processor.flush(&mut self.output_events);
        }
        true
    }

    fn process(&mut self, ctx: &mut ProcessContext, buffers: &mut AudioBuffers) {
        let frames = ctx.num_frames;
        if self.failed {
            self.stand_in(buffers, frames);
            return;
        }
        let _role = AudioRole::enter();
        let _running = self.mark.as_ref().map(Mark::enter);
        if self.run(ctx, buffers) {
            self.bad_blocks = 0;
        } else {
            buffers.left[..frames].fill(0.0);
            buffers.right[..frames].fill(0.0);
            self.health.0.bad_block.store(true, Ordering::Relaxed);
            self.bad_blocks += 1;
            if self.bad_blocks >= BAD_BLOCKS_BEFORE_FAILING {
                self.fail();
            }
            if let Some(processor) = self.processor.as_mut() {
                processor.reset();
            }
        }
        let tail_changed = self
            .processor
            .as_mut()
            .is_some_and(|processor| processor.take_tail_changed());
        if tail_changed {
            self.read_tail();
        }
    }
}

impl Drop for PluginAudioNode {
    fn drop(&mut self) {
        let Some(mut processor) = self.processor.take() else {
            return;
        };
        {
            // Otherwise deactivating would stop it from the main thread.
            let _role = AudioRole::enter();
            let _running = self.mark.as_ref().map(Mark::enter);
            processor.stop();
        }
        let retire = Message::Retire {
            key: self.key,
            processor,
        };
        // Never waits: a hung thread's queue stays full. What cannot be sent is leaked, as
        // dropping it here would destroy a plugin off its main thread.
        if let Err(TrySendError::Full(message)) = self.mailbox.try_send(retire) {
            std::mem::forget(message);
        }
    }
}
