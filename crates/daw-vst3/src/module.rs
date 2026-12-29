//! Loaded libraries and their factories. Each is loaded once and kept forever.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use vst3::Steinberg::{
    FUnknown, IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactory3,
    IPluginFactory3Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2, PFactoryInfo, kResultOk,
};
use vst3::{ComPtr, ComWrapper};

use crate::host_app::HostApp;
#[cfg(target_os = "linux")]
use crate::host_app::ModuleHost;
use crate::loader;
use crate::text::c_str_to_string;
use crate::{ClassId, Vst3Error};

/// The most classes read from one factory.
const MAX_CLASSES: i32 = 1024;
/// The category of classes that are plugins.
const AUDIO_CLASS: &str = "Audio Module Class";

/// The libraries loaded so far. The caller keeps one, on its plugin main thread.
#[derive(Default)]
pub struct Modules {
    by_path: HashMap<PathBuf, Vst3Module>,
    /// Whether modules are offered the run loop, on Linux.
    run_loop: bool,
}

impl Modules {
    /// Modules that are offered [`crate::RunLoop::of_modules`] on Linux. The caller then has
    /// to run it: a JUCE plugin that has it stops its own message thread.
    #[must_use]
    pub fn with_run_loop() -> Self {
        Self {
            run_loop: true,
            ..Self::default()
        }
    }

    /// Opens the library of `bundle`, or returns the one already open.
    ///
    /// # Errors
    ///
    /// Returns an error when the bundle has no library for this processor, or it cannot be opened.
    pub fn load(&mut self, bundle: &Path) -> Result<Vst3Module, Vst3Error> {
        let library = loader::library_path(bundle)?;
        let library = library.canonicalize().map_err(|error| Vst3Error::Open {
            path: library.clone(),
            reason: error.to_string(),
        })?;
        if let Some(module) = self.by_path.get(&library) {
            return Ok(*module);
        }
        let opened = loader::open(&library)?;
        let module = Vst3Module::new(opened, self.run_loop.then_some(bundle));
        self.by_path.insert(library, module);
        Ok(module)
    }
}

struct ModuleInner {
    factory: ComPtr<IPluginFactory>,
    /// The factory keeps this pointer without a reference of its own.
    _host: Option<ComPtr<FUnknown>>,
}

/// A loaded library.
#[derive(Clone, Copy)]
pub struct Vst3Module {
    inner: &'static ModuleInner,
    pub(crate) bridged: bool,
    _main_thread: PhantomData<*const ()>,
}

/// A plugin a library holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    pub id: ClassId,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub sub_categories: Vec<String>,
}

impl Vst3Module {
    /// `run_loop` names the bundle when the module is offered the run loop.
    fn new(opened: loader::Opened, run_loop: Option<&Path>) -> Self {
        let loader::Opened { factory, bridged } = opened;
        let host = factory.cast::<IPluginFactory3>().and_then(|factory3| {
            let host = module_host(run_loop)?;
            // SAFETY: the host object is never freed, as the factory may keep the pointer.
            unsafe { factory3.setHostContext(host.as_ptr()) };
            Some(host)
        });
        let inner = Box::leak(Box::new(ModuleInner {
            factory,
            _host: host,
        }));
        Self {
            inner,
            bridged,
            _main_thread: PhantomData,
        }
    }

    pub(crate) fn factory(&self) -> &'static ComPtr<IPluginFactory> {
        &self.inner.factory
    }

    /// The plugins of this library.
    #[must_use]
    pub fn classes(&self) -> Vec<ClassInfo> {
        let factory = self.factory();
        let factory2 = factory.cast::<IPluginFactory2>();
        // SAFETY: the factory fills the struct it is given, which is plain data.
        let factory_vendor = unsafe {
            let mut info: PFactoryInfo = std::mem::zeroed();
            if factory.getFactoryInfo(&mut info) == kResultOk {
                c_str_to_string(&info.vendor)
            } else {
                String::new()
            }
        };
        // SAFETY: as above.
        let count = unsafe { factory.countClasses() }.clamp(0, MAX_CLASSES);

        (0..count)
            .filter_map(|index| {
                // SAFETY: as above.
                unsafe {
                    let mut full: PClassInfo2 = std::mem::zeroed();
                    if let Some(factory2) = &factory2
                        && factory2.getClassInfo2(index, &mut full) == kResultOk
                    {
                        return (c_str_to_string(&full.category) == AUDIO_CLASS).then(|| {
                            ClassInfo {
                                id: ClassId::from_tuid(&full.cid),
                                name: c_str_to_string(&full.name),
                                vendor: Some(c_str_to_string(&full.vendor))
                                    .filter(|vendor| !vendor.is_empty())
                                    .unwrap_or_else(|| factory_vendor.clone()),
                                version: c_str_to_string(&full.version),
                                sub_categories: split_sub_categories(&c_str_to_string(
                                    &full.subCategories,
                                )),
                            }
                        });
                    }
                    let mut basic: PClassInfo = std::mem::zeroed();
                    if factory.getClassInfo(index, &mut basic) != kResultOk
                        || c_str_to_string(&basic.category) != AUDIO_CLASS
                    {
                        return None;
                    }
                    Some(ClassInfo {
                        id: ClassId::from_tuid(&basic.cid),
                        name: c_str_to_string(&basic.name),
                        vendor: factory_vendor.clone(),
                        version: String::new(),
                        sub_categories: Vec::new(),
                    })
                }
            })
            .collect()
    }
}

/// The object a factory is given.
fn module_host(run_loop: Option<&Path>) -> Option<ComPtr<FUnknown>> {
    #[cfg(target_os = "linux")]
    if let Some(bundle) = run_loop {
        return ComWrapper::new(ModuleHost::new(bundle.to_owned())).to_com_ptr::<FUnknown>();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = run_loop;
    ComWrapper::new(HostApp::new(None)).to_com_ptr::<FUnknown>()
}

fn split_sub_categories(joined: &str) -> Vec<String> {
    joined
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}
