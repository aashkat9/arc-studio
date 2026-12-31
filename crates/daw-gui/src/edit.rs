//! The edit path. A committed change stays in memory and marks the project dirty; it reaches
//! disk only when the user saves (see `save.rs`).

use std::time::{Duration, Instant};

use daw_core::Applied;
use daw_model::EditCommand;

use crate::app::App;

/// How long the wheel must rest before the next notch counts as a new undo step.
const WHEEL_GESTURE_IDLE: Duration = Duration::from_millis(400);

impl App {
    /// Applies one command. Returns what it created, or `None` when it failed (the reason is
    /// in the status line).
    pub(crate) fn apply_edit(&mut self, command: EditCommand) -> Option<Applied> {
        self.drop_undo_offer();
        let session = self.session.as_mut()?;
        match session.apply(command) {
            Ok(applied) => Some(applied),
            Err(error) => {
                self.add_status(error.to_string());
                None
            }
        }
    }

    /// Applies one step of a drag inside the open gesture. The project is checked once, when
    /// the gesture ends. Returns what it created, or `None` when it failed (the reason is in
    /// the status line).
    pub(crate) fn apply_live_edit(&mut self, command: EditCommand) -> Option<Applied> {
        self.drop_undo_offer();
        let session = self.session.as_mut()?;
        match session.apply_live(command) {
            Ok(applied) => Some(applied),
            Err(error) => {
                self.add_status(error.to_string());
                None
            }
        }
    }

    /// Opens one undo step that stays open until [`App::end_gesture`].
    pub(crate) fn begin_gesture(&mut self, label: String) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if self.gesture.is_some() {
            return;
        }
        match session.begin_transaction(label.clone()) {
            Ok(()) => self.gesture = Some(label),
            Err(error) => self.add_status(error.to_string()),
        }
    }

    /// One notch of the wheel. It joins the open wheel gesture, or opens one unless another
    /// gesture, such as a drag, is already open: that one keeps its own end.
    pub(crate) fn wheel_edit(&mut self, label: String, command: EditCommand) {
        let can_own_gesture = self.gesture.is_none() || self.wheel_gesture_last.is_some();
        self.drag_edit(label, command);
        if can_own_gesture && self.gesture.is_some() {
            self.wheel_gesture_last = Some(Instant::now());
        }
    }

    pub(crate) fn end_wheel_gesture(&mut self) {
        if self.wheel_gesture_last.take().is_some() {
            self.end_gesture();
        }
    }

    pub(crate) fn end_wheel_gesture_if_idle(&mut self, now: Instant) {
        let Some(last) = self.wheel_gesture_last else {
            return;
        };
        if now.duration_since(last) >= WHEEL_GESTURE_IDLE {
            self.end_wheel_gesture();
        }
    }

    pub(crate) fn end_gesture(&mut self) {
        if self.gesture.take().is_none() {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.commit_transaction() {
            self.add_status(error.to_string());
        }
        let moved = std::mem::take(&mut self.drag_origins);
        let tracks = moved
            .into_iter()
            .map(|(placement, lane)| (placement, lane.track));
        self.note_arrivals(tracks);
    }

    pub(crate) fn undo(&mut self) {
        self.drop_undo_offer();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.undo() {
            self.add_status(error.to_string());
        }
    }

    pub(crate) fn redo(&mut self) {
        self.drop_undo_offer();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.redo() {
            self.add_status(error.to_string());
        }
    }
}
