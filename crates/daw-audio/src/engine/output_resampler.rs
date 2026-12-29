//! Converts the engine's project-rate output to the sound card's rate, in real time.

use audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::EngineError;

/// Output frames the resampler produces per call.
const OUTPUT_CHUNK_FRAMES: usize = 256;
const SINC_LENGTH: usize = 128;
const SINC_OVERSAMPLING: usize = 128;

/// Sinc resampling from the project rate to the device rate. Every buffer is allocated in
/// [`OutputResampler::new`], so [`OutputResampler::render`] never allocates.
pub(crate) struct OutputResampler {
    inner: Async<f32>,
    input: Vec<Vec<f32>>,
    output: Vec<Vec<f32>>,
    /// Converted frames waiting to be handed out, per channel.
    queue: Vec<Vec<f32>>,
    queued_frames: usize,
}

impl OutputResampler {
    /// `max_request_frames` is the most output frames one [`OutputResampler::render`] call
    /// will ask for.
    pub(crate) fn new(
        project_rate: u32,
        output_rate: u32,
        max_request_frames: usize,
    ) -> Result<Self, EngineError> {
        let parameters =
            SincInterpolationParameters::new(SINC_LENGTH, WindowFunction::BlackmanHarris2)
                .oversampling_factor(SINC_OVERSAMPLING)
                .interpolation(SincInterpolationType::Cubic);
        let inner = Async::<f32>::new_sinc(
            f64::from(output_rate) / f64::from(project_rate),
            1.0,
            &parameters,
            OUTPUT_CHUNK_FRAMES,
            2,
            FixedAsync::Output,
        )
        .map_err(|error| EngineError::Resampler(error.to_string()))?;

        let input_frames = inner.input_frames_max();
        let output_frames = inner.output_frames_max();
        Ok(Self {
            inner,
            input: vec![vec![0.0; input_frames]; 2],
            output: vec![vec![0.0; output_frames]; 2],
            queue: vec![vec![0.0; max_request_frames + output_frames]; 2],
            queued_frames: 0,
        })
    }

    /// How many output frames lie between the project audio that was just rendered and what
    /// has been handed to the sound card: the filter's delay plus converted frames still
    /// waiting in the queue.
    pub(crate) fn delay_frames(&self) -> usize {
        self.inner.output_delay() + self.queued_frames
    }

    /// Forgets everything in flight, so the next frames start from silence.
    pub(crate) fn reset(&mut self) {
        self.inner.reset();
        self.queued_frames = 0;
    }

    /// Fills `left` and `right` (equal lengths, at most `max_request_frames`) with converted
    /// audio. `produce` renders project-rate frames into the slices it is given.
    pub(crate) fn render(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        produce: &mut dyn FnMut(&mut [f32], &mut [f32]),
    ) {
        let wanted = left.len().min(right.len());
        while self.queued_frames < wanted {
            if !self.convert_next_chunk(produce) {
                left.fill(0.0);
                right.fill(0.0);
                return;
            }
        }

        for (queue, out) in self.queue.iter_mut().zip([&mut *left, &mut *right]) {
            out.copy_from_slice(&queue[..wanted]);
            queue.copy_within(wanted..self.queued_frames, 0);
        }
        self.queued_frames -= wanted;
    }

    /// Renders and converts one chunk into the queue. Returns false when the resampler fails.
    fn convert_next_chunk(&mut self, produce: &mut dyn FnMut(&mut [f32], &mut [f32])) -> bool {
        let input_frames = self.inner.input_frames_next();
        let [input_left, input_right] = &mut self.input[..] else {
            return false;
        };
        produce(
            &mut input_left[..input_frames],
            &mut input_right[..input_frames],
        );

        let Ok(input) = SequentialSliceOfVecs::new(&self.input, 2, input_frames) else {
            return false;
        };
        let output_frames = self.inner.output_frames_next();
        let Ok(mut output) = SequentialSliceOfVecs::new_mut(&mut self.output, 2, output_frames)
        else {
            return false;
        };
        let Ok((_, produced)) = self.inner.process_into_buffer(&input, &mut output, None) else {
            return false;
        };

        for (queue, converted) in self.queue.iter_mut().zip(&self.output) {
            queue[self.queued_frames..self.queued_frames + produced]
                .copy_from_slice(&converted[..produced]);
        }
        self.queued_frames += produced;
        true
    }
}
