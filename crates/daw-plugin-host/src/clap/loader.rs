//! The one place that runs code from a CLAP file.

#![allow(unsafe_code)]

use std::path::Path;

use clack_host::prelude::PluginEntry;

use crate::ScanError;

/// A loaded CLAP library.
pub(crate) struct ClapModule(PluginEntry);

impl ClapModule {
    /// Loads the CLAP library at `bundle`.
    pub(crate) fn load(bundle: &Path) -> Result<Self, ScanError> {
        // SAFETY: loading a plugin runs whatever the file holds, and no check can make a broken
        // or hostile library sound. The user installed it in a plugin folder to have it run. The
        // callers are the scanner child, which shares nothing with a running project, and
        // `daw-plugin-main`, which loads only bundles the scanner read without crashing.
        unsafe { PluginEntry::load(bundle) }
            .map(Self)
            .map_err(|error| ScanError::Load {
                path: bundle.to_path_buf(),
                reason: error.to_string(),
            })
    }

    pub(crate) fn entry(&self) -> &PluginEntry {
        &self.0
    }
}
