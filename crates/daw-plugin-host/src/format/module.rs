//! A plugin library of either format.

use std::collections::BTreeSet;
use std::path::Path;

use daw_model::PluginFormat;

use crate::ScanError;
use crate::clap::loader::ClapModule;
use crate::clap::scan::read_plugins;
use crate::scan::ScanLine;
use crate::vst3::loader::{self as vst3_loader, Vst3Module};
use crate::vst3::scan as vst3_scan;

/// A loaded plugin library.
pub(crate) enum Module {
    Clap(ClapModule),
    Vst3(Vst3Module),
}

impl Module {
    pub(crate) fn load(bundle: &Path) -> Result<Self, ScanError> {
        match PluginFormat::of_bundle(bundle) {
            Some(PluginFormat::Vst3) => vst3_loader::load(bundle).map(Self::Vst3),
            Some(PluginFormat::Clap) | None => ClapModule::load(bundle).map(Self::Clap),
        }
    }

    /// Reports each plugin of the library as it goes, leaving out the IDs in `skip`.
    pub(crate) fn read_plugins(
        &self,
        bundle: &Path,
        skip: &BTreeSet<String>,
        report: &mut dyn FnMut(ScanLine),
    ) -> Result<(), ScanError> {
        match self {
            Self::Clap(module) => read_plugins(module.entry(), bundle, skip, report),
            Self::Vst3(module) => {
                vst3_scan::read_plugins(*module, bundle, skip, report);
                Ok(())
            }
        }
    }
}
