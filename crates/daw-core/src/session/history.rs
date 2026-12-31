//! Undo, redo and the transaction that groups a drag into one step.

use std::collections::VecDeque;

use super::Session;
use crate::error::CoreError;
use crate::integrity;
use daw_model::ProjectState;

/// Most undo steps kept. Each step is a whole-project snapshot. That is cheap because the
/// state holds no audio data and its registries are persistent maps, which a snapshot shares
/// with the live state instead of copying.
const MAX_UNDO_STEPS: usize = 200;

#[derive(Debug)]
struct UndoStep {
    label: Option<String>,
    state: ProjectState,
}

#[derive(Debug)]
pub(super) struct Transaction {
    label: String,
    pub(super) before: ProjectState,
    dirty_before: bool,
    /// `apply_live` changed the state without checking it. `commit_transaction` checks once.
    pub(super) live_edits: bool,
    /// A live edit changed what the engine compiles. The rebuild waits for the commit.
    pub(super) resync_pending: bool,
}

/// What can be undone and redone, and whether the project differs from the one saved. It holds
/// snapshots only; the project being edited stays with its owner.
#[derive(Debug)]
pub(super) struct History {
    /// The state the project file holds as saved. Undo and redo compare against it to tell
    /// whether they returned to the saved project. Cloning shares structure, so this costs one
    /// handle.
    saved: ProjectState,
    dirty: bool,
    undo: VecDeque<UndoStep>,
    redo: Vec<UndoStep>,
    transaction: Option<Transaction>,
}

impl History {
    pub(super) fn new(saved: ProjectState) -> Self {
        Self {
            saved,
            dirty: false,
            undo: VecDeque::new(),
            redo: Vec::new(),
            transaction: None,
        }
    }

    pub(super) fn saved(&self) -> &ProjectState {
        &self.saved
    }

    pub(super) fn mark_saved(&mut self, state: &ProjectState) {
        self.saved = state.clone();
        self.dirty = false;
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(super) fn mark_changed(&mut self) {
        self.dirty = true;
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn undo_label(&self) -> Option<&str> {
        self.undo.back()?.label.as_deref()
    }

    /// Adds a step that goes back to `before`.
    pub(super) fn record(&mut self, label: Option<String>, before: ProjectState) {
        self.redo.clear();
        self.undo.push_back(UndoStep {
            label,
            state: before,
        });
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
    }

    /// Adds a step back to `before` for a project that was swapped for `state` whole, which may
    /// be the saved one again.
    pub(super) fn record_replacement(
        &mut self,
        label: &str,
        before: ProjectState,
        state: &ProjectState,
    ) {
        self.record(Some(label.to_owned()), before);
        self.dirty = !same_content(state, &self.saved);
    }

    pub(super) fn begin(&mut self, label: String, state: &ProjectState) {
        self.transaction = Some(Transaction {
            label,
            before: state.clone(),
            dirty_before: self.dirty,
            live_edits: false,
            resync_pending: false,
        });
    }

    pub(super) fn transaction(&self) -> Option<&Transaction> {
        self.transaction.as_ref()
    }

    pub(super) fn transaction_mut(&mut self) -> Option<&mut Transaction> {
        self.transaction.as_mut()
    }

    pub(super) fn take_transaction(&mut self) -> Option<Transaction> {
        self.transaction.take()
    }

    /// Records a taken transaction as one step, unless `state` is as it was before it. Says
    /// whether it did.
    pub(super) fn finish(&mut self, transaction: Transaction, state: &ProjectState) -> bool {
        // A step that only used up IDs, such as a copy made and taken back, changed nothing.
        if same_content(state, &transaction.before) {
            self.dirty = transaction.dirty_before;
            return false;
        }
        self.record(Some(transaction.label), transaction.before);
        true
    }

    /// Puts `state` back as it was before a taken transaction.
    pub(super) fn roll_back(&mut self, transaction: Transaction, state: &mut ProjectState) {
        *state = transaction.before;
        self.dirty = transaction.dirty_before;
    }

    /// Takes `state` back one step. False when there is none.
    pub(super) fn undo(&mut self, state: &mut ProjectState) -> bool {
        let Some(step) = self.undo.pop_back() else {
            return false;
        };
        let current = std::mem::replace(state, step.state);
        self.redo.push(UndoStep {
            label: step.label,
            state: current,
        });
        self.dirty = !same_content(state, &self.saved);
        true
    }

    /// Takes `state` forward one undone step. False when there is none.
    pub(super) fn redo(&mut self, state: &mut ProjectState) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        let current = std::mem::replace(state, step.state);
        self.undo.push_back(UndoStep {
            label: step.label,
            state: current,
        });
        self.dirty = !same_content(state, &self.saved);
        true
    }
}

impl Session {
    /// True when the state differs from what the project file holds.
    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty() || self.plugins.dirty()
    }

    /// Whether there is a step to undo.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo() || self.editor_edit.is_some()
    }

    /// Whether there is a step to redo.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Starts grouping edits, such as a knob drag, into one undo step.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::TransactionActive`] if one is already open.
    pub fn begin_transaction(&mut self, label: impl Into<String>) -> Result<(), CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        self.open_transaction(label.into());
        Ok(())
    }

    pub(super) fn open_transaction(&mut self, label: String) {
        self.history.begin(label, &self.state);
    }

    /// Ends the open transaction. Everything applied since `begin_transaction` becomes one
    /// undo step, or none if nothing changed.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::NoTransaction`] if none is open.
    pub fn commit_transaction(&mut self) -> Result<(), CoreError> {
        self.settle_editors();
        self.close_transaction()?;
        // What happened in the editors meanwhile had to wait.
        self.follow_editors();
        Ok(())
    }

    pub(super) fn close_transaction(&mut self) -> Result<(), CoreError> {
        let transaction = self
            .history
            .take_transaction()
            .ok_or(CoreError::NoTransaction)?;
        if transaction.live_edits
            && let Err(error) = integrity::check_changes(&transaction.before, &self.state)
        {
            self.history.roll_back(transaction, &mut self.state);
            // The check failure is the cause worth reporting. A failed rebuild here fails
            // again on the next edit.
            if let Err(resync) = self.resync_engine() {
                tracing::warn!(error = %resync, "could not rebuild the engine");
            }
            return Err(error);
        }

        let resync_pending = transaction.resync_pending;
        if self.history.finish(transaction, &self.state) && resync_pending {
            self.resync_engine()?;
        }
        Ok(())
    }

    /// The label of the step `undo` would revert, if it was a labelled transaction.
    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    /// Reverts the last step. Returns false when there is nothing to undo.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::TransactionActive`] while a transaction is open.
    pub fn undo(&mut self) -> Result<bool, CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        if !self.history.undo(&mut self.state) {
            return Ok(false);
        }
        self.resync_engine()?;
        Ok(true)
    }

    /// Re-applies the last undone step. Returns false when there is nothing to redo.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::TransactionActive`] while a transaction is open.
    pub fn redo(&mut self) -> Result<bool, CoreError> {
        self.ensure_writable()?;
        self.ensure_no_transaction()?;
        if !self.history.redo(&mut self.state) {
            return Ok(false);
        }
        self.resync_engine()?;
        Ok(true)
    }

    /// Fails while the user has one open. One that a plugin's editor has open ends.
    pub(super) fn ensure_no_transaction(&mut self) -> Result<(), CoreError> {
        self.settle_editors();
        if self.history.transaction().is_some() {
            return Err(CoreError::TransactionActive);
        }
        Ok(())
    }
}

/// Whether the two hold the same project. The next free ID may differ: it only moves forward,
/// also over edits that were taken back.
fn same_content(state: &ProjectState, other: &ProjectState) -> bool {
    if state.next_id == other.next_id {
        return state == other;
    }
    let mut other = other.clone();
    other.next_id = state.next_id;
    *state == other
}

#[cfg(test)]
mod tests {
    use daw_model::Tick;

    use super::*;

    /// A project told apart from others by its tempo.
    fn at_tempo(bpm: f64) -> ProjectState {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        state.tempo_map.set(Tick(0), bpm).unwrap();
        state
    }

    #[test]
    fn undo_keeps_no_more_than_the_limit() {
        let mut history = History::new(at_tempo(100.0));
        for _ in 0..=MAX_UNDO_STEPS {
            history.record(None, at_tempo(100.0));
        }
        let mut state = at_tempo(100.0);

        let undone = std::iter::from_fn(|| history.undo(&mut state).then_some(())).count();

        assert_eq!(undone, MAX_UNDO_STEPS);
    }

    #[test]
    fn a_new_step_forgets_what_could_be_redone() {
        let mut history = History::new(at_tempo(100.0));
        history.record(None, at_tempo(100.0));
        let mut state = at_tempo(110.0);
        assert!(history.undo(&mut state));
        assert!(history.can_redo());

        history.record(None, state);

        assert!(!history.can_redo());
    }

    #[test]
    fn undoing_back_to_the_saved_project_is_not_a_change() {
        let mut history = History::new(at_tempo(100.0));
        history.record(None, at_tempo(100.0));
        history.mark_changed();
        let mut state = at_tempo(110.0);

        history.undo(&mut state);
        assert!(!history.is_dirty());

        history.redo(&mut state);
        assert!(history.is_dirty());
    }

    #[test]
    fn a_transaction_that_changes_nothing_leaves_no_step() {
        let mut history = History::new(at_tempo(100.0));
        let state = at_tempo(100.0);
        history.begin("Gain".to_owned(), &state);
        history.mark_changed();

        let transaction = history.take_transaction().unwrap();

        assert!(!history.finish(transaction, &state));
        assert!(!history.can_undo());
        assert!(!history.is_dirty());
    }

    #[test]
    fn used_up_ids_leave_no_step_and_no_unsaved_change() {
        let mut history = History::new(at_tempo(100.0));
        let mut state = at_tempo(100.0);
        history.begin("Copy".to_owned(), &state);
        state.next_id += 1;
        let transaction = history.take_transaction().unwrap();
        assert!(!history.finish(transaction, &state));

        history.record(None, state.clone());
        history.mark_changed();
        let mut later = state.clone();
        later.tempo_map.set(Tick(0), 110.0).unwrap();
        assert!(history.undo(&mut later));
        assert!(!history.is_dirty());
    }
}
