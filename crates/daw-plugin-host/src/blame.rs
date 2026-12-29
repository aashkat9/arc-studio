//! Which plugin was being called when the process died. Before calling into a plugin, a thread
//! writes its device's ID into a slot of a memory-mapped file and clears it afterwards. The
//! stores need no system call, so the audio thread may make them, and the system keeps them
//! however the process ends.

#![allow(unsafe_code)]

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use daw_model::DeviceId;
use memmap2::{MmapOptions, MmapRaw};

/// One slot for each thread that calls into plugins, then those for open editors.
const FIRST_EDITOR_SLOT: usize = 3;
const SLOTS: usize = 16;
const BYTES: usize = SLOTS * size_of::<u64>();

/// The thread that is calling.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Caller {
    Audio,
    Render,
    Main,
}

fn file_beside(marker: &Path) -> PathBuf {
    marker.with_file_name("running-plugins")
}

/// What an earlier process left behind.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Blamed {
    /// Devices whose plugin was being called.
    pub running: BTreeSet<DeviceId>,
    /// Devices whose plugin only had its window open.
    pub editing: BTreeSet<DeviceId>,
}

/// Reads and removes what was recorded beside the loading marker at `marker`. Only for a
/// process that holds the project's lock.
#[must_use]
pub fn take_blame(marker: &Path) -> Blamed {
    let file = file_beside(marker);
    let Ok(bytes) = fs::read(&file) else {
        return Blamed::default();
    };
    if let Err(error) = fs::remove_file(&file) {
        tracing::warn!(%error, "could not clear the record of running plugins");
    }
    let mut blamed = Blamed::default();
    for (slot, value) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let Some(id) = u64::from_ne_bytes(*value).checked_sub(1) else {
            continue;
        };
        if slot < FIRST_EDITOR_SLOT {
            blamed.running.insert(DeviceId::new(id));
        } else {
            blamed.editing.insert(DeviceId::new(id));
        }
    }
    blamed.editing.retain(|id| !blamed.running.contains(id));
    blamed
}

/// The mapped file.
#[derive(Debug)]
pub(crate) struct Blame {
    map: MmapRaw,
}

impl Blame {
    /// The record beside the loading marker at `marker`. `None`, with a warning, when the file
    /// cannot be mapped: plugins then run unrecorded.
    pub(crate) fn beside(marker: &Path) -> Option<Arc<Self>> {
        match Self::open(&file_beside(marker)) {
            Ok(blame) => Some(Arc::new(blame)),
            Err(error) => {
                tracing::warn!(%error, "cannot record which plugin is running");
                None
            }
        }
    }

    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.set_len(BYTES as u64)?;
        let map = MmapOptions::new().len(BYTES).map_raw(&file)?;
        Ok(Self { map })
    }

    fn slot(&self, index: usize) -> &AtomicU64 {
        assert!(index < SLOTS);
        // SAFETY: the mapping is `BYTES` long, so `index` is inside it, and page-aligned, so
        // the pointer is aligned. It lives as long as `self`, and this process reaches it only
        // through these atomics. The project's lock keeps another Arc off the file.
        unsafe { &*self.map.as_mut_ptr().cast::<AtomicU64>().add(index) }
    }
}

/// One device as one thread records it.
#[derive(Debug, Clone)]
pub(crate) struct Mark {
    blame: Arc<Blame>,
    caller: Caller,
    device: DeviceId,
}

impl Mark {
    pub(crate) fn new(blame: Arc<Blame>, caller: Caller, device: DeviceId) -> Self {
        Self {
            blame,
            caller,
            device,
        }
    }

    pub(crate) fn for_caller(&self, caller: Caller) -> Self {
        Self::new(Arc::clone(&self.blame), caller, self.device)
    }

    fn value(&self) -> u64 {
        // Zero means an empty slot.
        self.device.get().saturating_add(1)
    }

    /// Records a call until the result is dropped. Safe on the audio thread.
    pub(crate) fn enter(&self) -> Running {
        let index = self.caller as usize;
        // `Relaxed` is enough: the call into the plugin that follows cannot be moved across
        // this, and the reader is a later process.
        let previous = self.blame.slot(index).swap(self.value(), Ordering::Relaxed);
        Running {
            blame: Arc::clone(&self.blame),
            index,
            previous,
        }
    }

    /// Records an open editor until the result is dropped. `None` when too many are open.
    pub(crate) fn editor_opened(&self) -> Option<Running> {
        let index = (FIRST_EDITOR_SLOT..SLOTS).find(|&index| {
            self.blame
                .slot(index)
                .compare_exchange(0, self.value(), Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        })?;
        Some(Running {
            blame: Arc::clone(&self.blame),
            index,
            previous: 0,
        })
    }
}

/// Puts the slot back as it was.
#[derive(Debug)]
pub(crate) struct Running {
    blame: Arc<Blame>,
    index: usize,
    previous: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.blame
            .slot(self.index)
            .store(self.previous, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_still_recorded_is_read_back_once() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("loading-plugin");
        let blame = Blame::beside(&marker).unwrap();
        let mark = |caller, id| Mark::new(Arc::clone(&blame), caller, DeviceId::new(id));

        let outer = mark(Caller::Main, 1).enter();
        drop(mark(Caller::Main, 2).enter());
        drop(mark(Caller::Audio, 3).enter());
        let window = mark(Caller::Main, 4).editor_opened();
        drop(mark(Caller::Main, 5).editor_opened());
        // As if the process died here.
        std::mem::forget((outer, window));

        let blamed = take_blame(&marker);
        assert_eq!(blamed.running, BTreeSet::from([DeviceId::new(1)]));
        assert_eq!(blamed.editing, BTreeSet::from([DeviceId::new(4)]));
        assert_eq!(take_blame(&marker), Blamed::default());
    }
}
