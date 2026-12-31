//! The opaque state blobs of third-party plugins, held in memory and keyed by their hash. The
//! project data names a state by hash; the project file stores the bytes.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use daw_model::{DeviceKind, ProjectState};
use sha2::{Digest, Sha256};

use crate::CoreError;
use crate::project::hex;

/// The most bytes one plugin state may have.
pub const MAX_STATE_BYTES: u64 = 256 * 1024 * 1024;

// shortcut: nothing is dropped before the session ends, so every state it saw stays in memory.
// Drop the ones no project or undo step names once that shows.
#[derive(Debug, Clone, Default)]
pub(crate) struct PluginStateStore(HashMap<String, Arc<[u8]>>);

impl PluginStateStore {
    /// Keeps `bytes` and returns their hash.
    pub(crate) fn insert(&mut self, bytes: Vec<u8>) -> Result<String, CoreError> {
        check_size(bytes.len() as u64, MAX_STATE_BYTES)?;
        let sha256 = hex(&Sha256::digest(&bytes));
        self.0.insert(sha256.clone(), bytes.into());
        Ok(sha256)
    }

    pub(crate) fn get(&self, sha256: &str) -> Option<&[u8]> {
        self.0.get(sha256).map(|bytes| &**bytes)
    }

    pub(crate) fn share(&self, sha256: &str) -> Option<Arc<[u8]>> {
        self.0.get(sha256).cloned()
    }
}

pub(crate) fn check_size(size: u64, limit: u64) -> Result<(), CoreError> {
    if size > limit {
        return Err(CoreError::StateTooLarge { size, limit });
    }
    Ok(())
}

/// The hashes of the states the project's devices start from.
pub(crate) fn named_states(state: &ProjectState) -> BTreeSet<&str> {
    state
        .devices
        .values()
        .filter_map(|device| match &device.kind {
            DeviceKind::External(external) => external.state.sha256.as_deref(),
            DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_over_the_limit_is_refused() {
        assert!(check_size(4, 4).is_ok());
        assert!(matches!(
            check_size(5, 4),
            Err(CoreError::StateTooLarge { size: 5, limit: 4 })
        ));
    }
}
