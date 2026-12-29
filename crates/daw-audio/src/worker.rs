//! A named background thread that is fed messages and joined when dropped.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

/// Owns the thread. Dropping it closes the channel, which tells the thread to return, and
/// waits for it.
pub(crate) struct Worker<M> {
    sender: Option<Sender<M>>,
    handle: Option<JoinHandle<()>>,
}

impl<M: Send + 'static> Worker<M> {
    /// A thread that cannot be started is logged, and messages to it go nowhere.
    pub(crate) fn spawn(name: &str, run: impl FnOnce(Receiver<M>) + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || run(receiver))
            .inspect_err(|error| tracing::warn!(%error, name, "could not start a thread"))
            .ok();
        Self {
            sender: Some(sender),
            handle,
        }
    }

    pub(crate) fn send(&self, message: M) {
        // Fails only when the thread is gone, and then there is nobody to tell.
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }
}

impl<M> Drop for Worker<M> {
    fn drop(&mut self) {
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
