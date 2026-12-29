//! Opening VST3 bundles.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use daw_vst3::Modules;
pub(crate) use daw_vst3::Vst3Module;

use crate::ScanError;

thread_local! {
    /// The libraries this thread has opened. Each is opened once.
    static MODULES: RefCell<Modules> = RefCell::default();
}

/// Has this thread offer its modules the run loop, which it then has to run. For
/// `daw-plugin-main`, before it loads anything.
pub(crate) fn offer_run_loop() {
    MODULES.set(Modules::with_run_loop());
}

/// Loads the VST3 library of `bundle`.
pub(crate) fn load(bundle: &Path) -> Result<Vst3Module, ScanError> {
    MODULES
        .with_borrow_mut(|modules| modules.load(bundle))
        .map_err(|error| ScanError::Load {
            path: bundle.to_path_buf(),
            reason: error.to_string(),
        })
}

/// The file that holds the code of `bundle`, `None` when it has none for this system.
pub(crate) fn code_file(bundle: &Path) -> Option<PathBuf> {
    daw_vst3::library_path(bundle).ok()
}
