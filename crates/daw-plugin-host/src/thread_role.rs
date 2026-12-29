//! Which of CLAP's thread roles the current thread has, for the `thread-check` extension.

use std::cell::Cell;

thread_local! {
    static PLUGIN_MAIN: Cell<bool> = const { Cell::new(false) };
    static AUDIO: Cell<bool> = const { Cell::new(false) };
}

/// Called once, by `daw-plugin-main`.
pub(crate) fn mark_plugin_main() {
    PLUGIN_MAIN.set(true);
}

pub(crate) fn is_plugin_main() -> bool {
    PLUGIN_MAIN.get()
}

pub(crate) fn is_audio() -> bool {
    AUDIO.get()
}

/// Gives the current thread the audio role until dropped.
pub(crate) struct AudioRole {
    before: bool,
}

impl AudioRole {
    pub(crate) fn enter() -> Self {
        Self {
            before: AUDIO.replace(true),
        }
    }
}

impl Drop for AudioRole {
    fn drop(&mut self) {
        AUDIO.set(self.before);
    }
}
