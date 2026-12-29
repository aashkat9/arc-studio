//! What the test files share.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use daw_vst3::{ActivateConfig, ClassId, Modules, RenderMode, Vst3Error, Vst3Instance, Vst3Module};
use daw_vst3_test_plugin as plugin;
use daw_vst3_test_plugin::Probe;
use tempfile::TempDir;

pub const CONFIG: ActivateConfig = ActivateConfig {
    sample_rate: 48_000.0,
    max_frames: 512,
};

/// A copy of the test plugin of its own, loaded.
pub struct Bundle {
    _dir: TempDir,
    pub path: PathBuf,
    pub probe: Probe,
    pub modules: Modules,
    /// How often an instance has woken the host.
    pub wakes: Arc<AtomicUsize>,
}

impl Bundle {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = plugin::install(dir.path(), "test").unwrap();
        let probe = Probe::open(&path).unwrap();
        Self {
            _dir: dir,
            path,
            probe,
            modules: Modules::default(),
            wakes: Arc::default(),
        }
    }

    pub fn module(&mut self) -> Vst3Module {
        self.modules.load(&self.path).unwrap()
    }

    pub fn create(&mut self, class: &str) -> Result<Vst3Instance, Vst3Error> {
        let wakes = Arc::clone(&self.wakes);
        let wake = Arc::new(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        });
        Vst3Instance::create(self.module(), id(class), RenderMode::Live, wake)
    }

    /// An instance, with the calls of loading and creating forgotten.
    pub fn instance(&mut self, class: &str) -> Vst3Instance {
        let instance = self.create(class).unwrap();
        let _ = self.probe.take_calls();
        instance
    }
}

pub fn id(text: &str) -> ClassId {
    text.parse().unwrap()
}
