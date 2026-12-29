//! cpal makes its own threads realtime outside Linux, with no CPU limit, so there is nothing to do
//! here.

pub(crate) fn ignore_soft_limit() {}

pub(crate) fn may_be_realtime(_device: &cpal::Device) -> bool {
    false
}

#[derive(Default)]
pub(crate) struct CallbackThread {}

impl CallbackThread {
    pub(crate) fn note_current(&self) {}

    pub(crate) fn promote(&self) {}

    pub(crate) fn demote(&self) {}
}
