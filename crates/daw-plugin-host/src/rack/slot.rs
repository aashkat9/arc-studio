//! One device's place in the rack.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use daw_model::EditorState;

use crate::events::PluginEdits;
use crate::format::NodeRequest;
use crate::host::Message;
use crate::node::NodeHealth;

/// After this many restarts within [`RESTART_WINDOW`], a plugin's requests are ignored for
/// [`RESTART_PAUSE`].
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(10);
const RESTART_PAUSE: Duration = Duration::from_secs(60);
pub(super) enum Phase {
    Loading,
    Active {
        health: NodeHealth,
        latency_samples: u32,
        note_support: daw_model::NoteSupport,
    },
    /// Waiting for the old node to be dropped.
    Restarting,
    Failed(String),
}

pub(super) struct Slot {
    pub(super) key: u64,
    pub(super) request: NodeRequest,
    pub(super) generation: u64,
    pub(super) phase: Phase,
    /// A message the plugin thread had no room for yet.
    pub(super) unsent: Option<Message>,
    pub(super) restarts: VecDeque<Instant>,
    pub(super) ignore_restarts_until: Option<Instant>,
    /// Whether the instance ever had a node, so that it has a state worth saving.
    pub(super) loaded: bool,
    /// The side inputs the current activation was sent with.
    pub(super) sent_inputs: Vec<u32>,
    /// Whether the active plugin has to be restarted to switch a side input.
    pub(super) switches_inputs: bool,
    /// Parameter values as of the last activation.
    pub(super) values: BTreeMap<u32, f64>,
    /// The value, as bits, whose text was last asked for.
    pub(super) asked_texts: BTreeMap<u32, u64>,
    pub(super) texts: BTreeMap<u32, String>,
    pub(super) editor: EditorState,
    /// The title of the editor's window while the user wants it open. Survives the plugin
    /// being loaded again.
    pub(super) editor_title: Option<String>,
    /// What the user does in the editor: the queue of the newest node last, after those of
    /// older ones that still hold something.
    pub(super) edits: VecDeque<PluginEdits>,
    /// Asked to be read again, and not answered yet.
    pub(super) rescanning: bool,
}

impl Slot {
    /// Whether a plugin restored from `request` differs from this one. Parameter values do
    /// not: the engine sends those.
    pub(super) fn is_replaced_by(&self, request: &NodeRequest) -> bool {
        let old = &self.request;
        old.bundle != request.bundle
            || old.plugin_id != request.plugin_id
            || old.category != request.category
            || old.origin != request.origin
    }

    /// Whether the instance can be asked for its state.
    pub(super) fn can_capture(&self) -> bool {
        self.loaded && !matches!(self.phase, Phase::Failed(_))
    }

    /// Whether another restart is allowed now, counting it if so.
    pub(super) fn allow_restart(&mut self, now: Instant) -> bool {
        if self.ignore_restarts_until.is_some_and(|until| now < until) {
            return false;
        }
        self.restarts
            .retain(|&at| now.duration_since(at) < RESTART_WINDOW);
        if self.restarts.len() >= MAX_RESTARTS {
            self.ignore_restarts_until = Some(now + RESTART_PAUSE);
            tracing::warn!(
                plugin = %self.request.name,
                "asks to restart again and again, so it is ignored for a while"
            );
            return false;
        }
        self.restarts.push_back(now);
        true
    }
}
