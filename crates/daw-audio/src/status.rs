//! What the audio threads report to the control thread.

use rtrb::Producer;

/// Something worth telling the user about the audio stream.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioStatusEvent {
    /// The callback took longer than the time the buffer covers.
    XrunDetected,
    /// The stream or a part of the engine failed; the text says how.
    StreamError(String),
    /// The sound card went away.
    DeviceLost,
    /// A callback ran so long that it lost its realtime priority. The stream has to be opened
    /// again to get it back.
    CallbackOverran,
    /// A callback has not returned for seconds. The stream is of no more use.
    CallbackStuck,
    /// Audio streamed from disk was not loaded in time and played as silence.
    DiskTooSlow,
    /// The input and the output drifted apart and a few frames were repeated or skipped.
    InputDropout,
    /// The recorder could not keep up and part of the take was lost.
    RecordingDropout,
}

/// Where a stream's error callback reports to. The callback runs on another thread than the
/// audio callback, so it has a queue of its own.
pub struct ErrorSink(pub(crate) Producer<AudioStatusEvent>);

impl ErrorSink {
    /// Queues `event` for the control thread. It is dropped when the queue is full.
    pub fn report(&mut self, event: AudioStatusEvent) {
        let _ = self.0.push(event);
    }
}
