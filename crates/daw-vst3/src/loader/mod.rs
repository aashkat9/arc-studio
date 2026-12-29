//! Finding and opening VST3 libraries. A library is never unloaded.

mod arch;
mod bundle;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

use std::path::Path;

pub use bundle::library_path;
use vst3::ComPtr;
use vst3::Steinberg::IPluginFactory;

use crate::Vst3Error;

pub(crate) struct Opened {
    pub factory: ComPtr<IPluginFactory>,
    /// A Windows plugin behind vstbridge or yabridge.
    pub bridged: bool,
}

/// Opens `library`, runs its entry point and returns its factory.
pub(crate) fn open(library: &Path) -> Result<Opened, Vst3Error> {
    let failed = |reason: String| Vst3Error::Open {
        path: library.to_path_buf(),
        reason,
    };
    #[cfg(target_os = "linux")]
    let (factory, bridged) = linux::factory(library).map_err(failed)?;
    #[cfg(target_os = "windows")]
    let (factory, bridged) = (windows::factory(library).map_err(failed)?, false);

    // SAFETY: `GetPluginFactory` returns an interface pointer whose reference is ours, or null.
    #[allow(unsafe_code)]
    let factory = unsafe { ComPtr::from_raw(factory) };
    let factory = factory.ok_or_else(|| failed("GetPluginFactory returned null".to_owned()))?;
    Ok(Opened { factory, bridged })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_no_library_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("Fake.vst3");
        std::fs::write(&fake, "not a library").unwrap();

        let error = open(&library_path(&fake).unwrap()).err().unwrap();

        assert!(matches!(error, Vst3Error::Open { .. }), "{error}");
    }
}
