//! The audio half of a plugin. It runs on any one thread and never allocates, locks or waits.
#![allow(unsafe_code, non_upper_case_globals)]

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use vst3::Steinberg::Vst::{
    Event, Event_, Event__type0, IAudioProcessor, IAudioProcessorTrait, IEventList,
    IParameterChanges, NoteOffEvent, NoteOnEvent, ProcessContext, ProcessContext_, ProcessData,
    ProcessSetup, SymbolicSampleSizes_,
};
use vst3::Steinberg::{kNotImplemented, kResultOk};
use vst3::{ComPtr, ComWrapper, Interface};

use crate::buffers::Buffers;
use crate::edits::{EditReceiver, ParamEdit};
use crate::lists::{EventList, ParameterChanges};
use crate::shared::{CHANNELS, CONTROLLERS, Shared};

/// Where the project is during a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    pub playing: bool,
    pub tempo: f64,
    pub time_signature: (u16, u16),
    /// Project time.
    pub samples: i64,
    /// Musical position in quarter notes, the unit of the next two as well.
    pub quarters: f64,
    pub bar_start: f64,
    pub loop_range: Option<(f64, f64)>,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: false,
            tempo: 120.0,
            time_signature: (4, 4),
            samples: 0,
            quarters: 0.0,
            bar_start: 0.0,
            loop_range: None,
        }
    }
}

/// Why a block was not processed. The audio is as it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProcessError {
    #[error("the plugin refused to start processing ({0})")]
    Refused(i32),
    #[error("the plugin failed to process ({0})")]
    Failed(i32),
    #[error("the block's sides differ in length, or it is longer than the plugin was set up for")]
    BadBlock,
    #[error("a thread of the plugin holds one of the host's lists")]
    Busy,
}

/// The audio half of an active plugin. While it exists, the instance cannot be deactivated.
pub struct Vst3Processor {
    processor: ComPtr<IAudioProcessor>,
    buffers: Buffers,
    input_events: ComWrapper<EventList>,
    output_events: ComWrapper<EventList>,
    input_params: ComWrapper<ParameterChanges>,
    output_params: ComWrapper<ParameterChanges>,
    refused: Arc<AtomicU32>,
    shared: Arc<Shared>,
    edits: EditReceiver,
    process_mode: i32,
    sample_rate: f64,
    max_frames: usize,
    transport: Transport,
    /// Samples processed so far.
    continuous: i64,
    processing: bool,
    /// The input lists could not be emptied after the last call.
    stale_input: bool,
    /// Not `Sync`.
    _one_thread: PhantomData<Cell<()>>,
    /// Last, so that the instance is free only after everything above is released.
    _in_use: Arc<()>,
}

// SAFETY: the only fields that are not `Send` are the channel pointers in `buffers`, which
// point into memory that `buffers` owns. The standard lets `process` and `setProcessing` run
// on a thread other than the one that made the plugin.
unsafe impl Send for Vst3Processor {}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<Vst3Processor>();
};

impl std::fmt::Debug for Vst3Processor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vst3Processor").finish_non_exhaustive()
    }
}

/// The interface pointer of one of our lists, without a reference of its own.
fn pointer<I: Interface, C>(list: &ComWrapper<C>) -> *mut I
where
    C: vst3::Class,
{
    list.as_com_ref::<I>()
        .map_or(std::ptr::null_mut(), |list| list.as_ptr())
}

impl Vst3Processor {
    pub(crate) fn new(
        processor: ComPtr<IAudioProcessor>,
        buffers: Buffers,
        setup: &ProcessSetup,
        shared: Arc<Shared>,
        edits: EditReceiver,
        in_use: Arc<()>,
    ) -> Self {
        let refused = Arc::new(AtomicU32::new(0));
        let events = || ComWrapper::new(EventList::new(Arc::clone(&refused)));
        let params = || ComWrapper::new(ParameterChanges::new(Arc::clone(&refused)));
        Self {
            processor,
            buffers,
            input_events: events(),
            output_events: events(),
            input_params: params(),
            output_params: params(),
            refused,
            shared,
            edits,
            process_mode: setup.processMode,
            sample_rate: setup.sampleRate,
            max_frames: usize::try_from(setup.maxSamplesPerBlock).unwrap_or(0),
            transport: Transport::default(),
            continuous: 0,
            processing: false,
            stale_input: false,
            _one_thread: PhantomData,
            _in_use: in_use,
        }
    }

    /// Queues a note for the next call. `note_id` is the caller's, and the same one ends the
    /// note; VST3 keeps -10000 to -1000 for itself, so give 0 or more. `false` when the list is full or the note does not
    /// exist: the caller keeps it.
    pub fn note_on(
        &mut self,
        offset: u32,
        channel: u8,
        key: u8,
        velocity: f32,
        note_id: i32,
    ) -> bool {
        if velocity.is_nan() {
            return false;
        }
        let note = NoteOnEvent {
            channel: i16::from(channel),
            pitch: i16::from(key),
            tuning: 0.0,
            velocity: velocity.clamp(0.0, 1.0),
            length: 0,
            noteId: note_id,
        };
        self.push_note(
            offset,
            channel,
            key,
            Event_::EventTypes_::kNoteOnEvent as u16,
            Event__type0 { noteOn: note },
        )
    }

    /// As [`Self::note_on`].
    pub fn note_off(&mut self, offset: u32, channel: u8, key: u8, note_id: i32) -> bool {
        let note = NoteOffEvent {
            channel: i16::from(channel),
            pitch: i16::from(key),
            velocity: 0.0,
            noteId: note_id,
            tuning: 0.0,
        };
        self.push_note(
            offset,
            channel,
            key,
            Event_::EventTypes_::kNoteOffEvent as u16,
            Event__type0 { noteOff: note },
        )
    }

    fn push_note(
        &mut self,
        offset: u32,
        channel: u8,
        key: u8,
        kind: u16,
        note: Event__type0,
    ) -> bool {
        if channel > 15 || key > 127 || !self.inputs_ready() {
            return false;
        }
        self.input_events.push(Event {
            busIndex: 0,
            sampleOffset: i32::try_from(offset).unwrap_or(i32::MAX),
            ppqPosition: 0.0,
            flags: 0,
            r#type: kind,
            __field0: note,
        })
    }

    /// Queues a parameter's normalized value for the next call. `false` when the list is full.
    pub fn set_param(&mut self, offset: u32, id: u32, value: f64) -> bool {
        if value.is_nan() || !self.inputs_ready() {
            return false;
        }
        let offset = i32::try_from(offset).unwrap_or(i32::MAX);
        let value = value.clamp(0.0, 1.0);
        if !self.input_params.add_point(id, offset, value) {
            return false;
        }
        self.tell_controller(id, value);
        true
    }

    /// Queues a MIDI controller: 0 to 127, 128 for aftertouch, 129 for pitch bend, with its
    /// value from 0 to 1. `true` also when the plugin does not map it.
    pub fn controller(&mut self, offset: u32, channel: u8, controller: u8, value: f64) -> bool {
        let (channel, controller) = (usize::from(channel), usize::from(controller));
        if channel >= CHANNELS || controller >= CONTROLLERS || value.is_nan() {
            return false;
        }
        match self.shared.mapped(channel, controller) {
            Some(id) => self.set_param(offset, id, value),
            None => true,
        }
    }

    /// Queues what the user did in the plugin's window at frame 0 of the next call, and shows
    /// it to `each`. Call it before the block's own events. `false` when the start or end of a
    /// gesture was lost.
    pub fn apply_edits(&mut self, each: impl FnMut(ParamEdit)) -> bool {
        if self.inputs_ready() {
            let params = &self.input_params;
            self.edits.apply(
                &self.shared,
                |id, value| params.add_point(id, 0, value),
                each,
            );
        }
        !self.shared.take_gesture_lost()
    }

    fn tell_controller(&self, id: u32, value: f64) {
        if let Some(params) = self.shared.params()
            && let Some(index) = params.ids.index(id)
        {
            params.to_controller.set(index, value);
        }
    }

    /// Whether events, values or edits wait for the next call.
    pub fn has_pending(&self) -> bool {
        !self.input_events.is_empty()
            || !self.input_params.is_empty()
            || !self.edits.is_empty(&self.shared)
    }

    /// Processes the block in place, starting the plugin first if needed. `side` gives the
    /// signal of side inputs by bus index, each as long as the block; one the activation did
    /// not name is ignored.
    ///
    /// # Errors
    ///
    /// Returns an error when the block is not processed; `left` and `right` are then
    /// unchanged. What was queued is not sent again if the plugin failed with it.
    pub fn process<'a>(
        &mut self,
        transport: &Transport,
        left: &mut [f32],
        right: &mut [f32],
        side: impl Iterator<Item = (u32, &'a [f32], &'a [f32])>,
    ) -> Result<(), ProcessError> {
        let frames = left.len();
        if right.len() != frames || frames > self.max_frames {
            return Err(ProcessError::BadBlock);
        }
        self.transport = *transport;
        if frames == 0 {
            return self.flush();
        }
        self.prepare_lists()?;
        self.start()?;
        // `frames` is at most `max_frames`, which came from an `i32`.
        self.limit_offsets(frames as i32 - 1);
        self.buffers.fill(left, right, side);
        self.call(frames as i32)?;
        self.buffers.copy_output(left, right);
        Ok(())
    }

    /// Hands over what is queued, without audio. It does not start the plugin.
    ///
    /// # Errors
    ///
    /// Returns an error when the plugin fails or one of the lists is in use.
    pub fn flush(&mut self) -> Result<(), ProcessError> {
        self.prepare_lists()?;
        self.limit_offsets(0);
        self.call(0)
    }

    /// The last value of each parameter the plugin changed in the last call.
    pub fn output_params(&self, each: impl FnMut(u32, f64)) {
        self.output_params.for_each_last(each);
    }

    /// Tells the plugin that no audio follows. The next block starts it again, so this is also
    /// the reset.
    pub fn stop(&mut self) {
        if std::mem::take(&mut self.processing) {
            // SAFETY: the processor is active and processing.
            unsafe { self.processor.setProcessing(0) };
        }
    }

    /// Entries refused since the last time because a list was full or in use.
    pub fn take_refused(&mut self) -> u32 {
        self.refused.swap(0, Ordering::Relaxed)
    }

    fn start(&mut self) -> Result<(), ProcessError> {
        if self.processing {
            return Ok(());
        }
        // SAFETY: the processor is active.
        let result = unsafe { self.processor.setProcessing(1) };
        // u-he plugins do not implement it.
        if result != kResultOk && result != kNotImplemented {
            return Err(ProcessError::Refused(result));
        }
        self.processing = true;
        Ok(())
    }

    fn clear_inputs(&self) -> bool {
        let events = self.input_events.clear();
        let params = self.input_params.clear();
        events && params
    }

    /// Whether the input lists hold only what has not been sent yet.
    fn inputs_ready(&mut self) -> bool {
        if self.stale_input {
            self.stale_input = !self.clear_inputs();
        }
        if self.stale_input {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        !self.stale_input
    }

    fn prepare_lists(&mut self) -> Result<(), ProcessError> {
        let events = self.output_events.clear();
        let params = self.output_params.clear();
        if events && params && self.inputs_ready() {
            Ok(())
        } else {
            Err(ProcessError::Busy)
        }
    }

    fn limit_offsets(&self, last: i32) {
        self.input_events.limit_offsets(last);
        self.input_params.limit_offsets(last);
    }

    fn context(&self) -> ProcessContext {
        use ProcessContext_::StatesAndFlags_::*;

        let transport = &self.transport;
        let mut state = kTempoValid
            | kTimeSigValid
            | kProjectTimeMusicValid
            | kBarPositionValid
            | kContTimeValid;
        if transport.playing {
            state |= kPlaying;
        }
        if transport.loop_range.is_some() {
            state |= kCycleValid | kCycleActive;
        }
        let (cycle_start, cycle_end) = transport.loop_range.unwrap_or_default();
        // iPlug2 loops forever on a tempo of 0.
        let tempo = if transport.tempo > 0.0 && transport.tempo.is_finite() {
            transport.tempo
        } else {
            120.0
        };
        let (mut numerator, mut denominator) = transport.time_signature;
        if numerator == 0 || denominator == 0 {
            (numerator, denominator) = (4, 4);
        }

        // SAFETY: the context is plain data, and all zeros is one.
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.state = state as u32;
        context.sampleRate = self.sample_rate;
        context.projectTimeSamples = transport.samples;
        context.continousTimeSamples = self.continuous;
        context.projectTimeMusic = transport.quarters;
        context.barPositionMusic = transport.bar_start;
        context.cycleStartMusic = cycle_start;
        context.cycleEndMusic = cycle_end;
        context.tempo = tempo;
        context.timeSigNumerator = i32::from(numerator);
        context.timeSigDenominator = i32::from(denominator);
        context
    }

    /// Calls the plugin with `frames` samples, or with no buses at all for 0, and empties the
    /// input lists.
    fn call(&mut self, frames: i32) -> Result<(), ProcessError> {
        let mut context = self.context();
        let mut data = ProcessData {
            processMode: self.process_mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: frames,
            numInputs: 0,
            numOutputs: 0,
            inputs: std::ptr::null_mut(),
            outputs: std::ptr::null_mut(),
            inputParameterChanges: pointer::<IParameterChanges, _>(&self.input_params),
            outputParameterChanges: pointer::<IParameterChanges, _>(&self.output_params),
            inputEvents: pointer::<IEventList, _>(&self.input_events),
            outputEvents: pointer::<IEventList, _>(&self.output_events),
            processContext: &mut context,
        };
        if frames > 0 {
            let [inputs, outputs] = self.buffers.buses();
            data.numInputs = inputs.len() as i32;
            data.numOutputs = outputs.len() as i32;
            data.inputs = inputs.as_mut_ptr();
            data.outputs = outputs.as_mut_ptr();
        }
        // SAFETY: everything `data` points to lives until the call returns, and every channel
        // has room for `frames` samples.
        let result = unsafe { self.processor.process(&mut data) };

        // Whatever the result, so that nothing is sent twice.
        self.stale_input = !self.clear_inputs();
        self.continuous = self.continuous.wrapping_add(i64::from(frames));
        self.output_params
            .for_each_last(|id, value| self.tell_controller(id, value));
        if result == kResultOk {
            Ok(())
        } else {
            Err(ProcessError::Failed(result))
        }
    }

    /// The four lists, for checking their reference counts.
    #[cfg(test)]
    pub(crate) fn lists(
        &self,
    ) -> (
        ComWrapper<EventList>,
        ComWrapper<EventList>,
        ComWrapper<ParameterChanges>,
        ComWrapper<ParameterChanges>,
    ) {
        (
            self.input_events.clone(),
            self.output_events.clone(),
            self.input_params.clone(),
            self.output_params.clone(),
        )
    }
}

impl Drop for Vst3Processor {
    fn drop(&mut self) {
        self.stop();
        self.edits.retire(&self.shared);
    }
}
