//! Helpers for the unit tests.

/// Keeps the lock files and caches out of the user's folders. The first call wins, so every
/// unit test that opens a project calls this.
pub(crate) fn init_state_dir() {
    crate::use_test_state_dir();
}
