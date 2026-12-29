//! The editors of the instances on `daw-plugin-main`.

use std::sync::atomic::Ordering;

use daw_model::EditorState;

use crate::blame::Mark;
use crate::editor::Editor;
#[cfg(windows)]
use crate::format::Backend;
use crate::platform::WindowEvent;
#[cfg(windows)]
use crate::platform::WindowId;
#[cfg(windows)]
use crate::platform::Windows;

use super::Instances;
use super::Reply;

impl Instances {
    pub(super) fn open_editor(&mut self, key: u64, title: &str) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        let (Some(windows), true, false) = (
            &self.windows,
            instance.backend.has_editor(),
            instance.closing,
        ) else {
            return;
        };
        if instance.editor.is_some() {
            return;
        }
        // What was asked for about an earlier window does not matter to this one.
        instance.shared.take_editor_requests();
        let reply = match Editor::open(&mut instance.backend, windows, title) {
            Ok(editor) => {
                instance.editor = Some(editor);
                instance.editor_record = instance.mark.as_ref().and_then(Mark::editor_opened);
                instance.editor_open.store(true, Ordering::Relaxed);
                Reply::Editor {
                    key,
                    state: EditorState::Open,
                }
            }
            Err(reason) => Reply::EditorFailed { key, reason },
        };
        let _ = instance.replies.send(reply);
    }

    pub(super) fn close_editor(&mut self, key: u64) {
        let Some(instance) = self.live.get_mut(&key) else {
            return;
        };
        let Some(editor) = instance.editor.take() else {
            return;
        };
        instance.editor_open.store(false, Ordering::Relaxed);
        editor.close(&mut instance.backend, self.windows.as_ref());
        instance.editor_record = None;
        let state = instance.editor_state(self.windows.is_some());
        let _ = instance.replies.send(Reply::Editor { key, state });
    }

    /// Does what the plugins and the user asked for about the open editors. Ends when nothing
    /// is left, so that the thread can wait for the next window event.
    pub(super) fn update_editors(&mut self) {
        loop {
            self.follow_editor_requests();
            let Some(windows) = self.windows.as_mut() else {
                return;
            };
            let events = windows.take_events();
            if events.is_empty() {
                return;
            }
            for event in events {
                self.window_event(event);
            }
        }
    }

    fn follow_editor_requests(&mut self) {
        let mut closed = Vec::new();
        for (&key, instance) in &mut self.live {
            let (Some(editor), Some(windows)) = (instance.editor.as_mut(), &self.windows) else {
                continue;
            };
            let requested = instance.shared.take_editor_requests();
            if requested.close {
                closed.push(key);
                continue;
            }
            let _running = instance.mark.as_ref().map(Mark::enter);
            editor.follow(&mut instance.backend, windows, requested);
        }
        for key in closed {
            self.close_editor(key);
        }
    }

    fn window_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::Resized { window, size } => {
                for instance in self.live.values_mut() {
                    if let Some(editor) = instance.editor.as_mut()
                        && editor.is_in(window)
                    {
                        let _running = instance.mark.as_ref().map(Mark::enter);
                        editor.window_resized(&mut instance.backend, size);
                    }
                }
            }
            WindowEvent::CloseRequested { window } => {
                let key = self.live.iter().find_map(|(&key, instance)| {
                    let editor = instance.editor.as_ref()?;
                    editor.is_in(window).then_some(key)
                });
                if let Some(key) = key {
                    self.close_editor(key);
                }
            }
            #[cfg(not(windows))]
            WindowEvent::Key {
                key,
                pressed,
                focus,
            } => self.typed(key, pressed, &focus),
            #[cfg(windows)]
            WindowEvent::DragEnded { window } => {
                self.for_editor_in(window, Editor::fit_window);
            }
            #[cfg(windows)]
            WindowEvent::ScaleChanged { window } => {
                self.for_editor_in(window, Editor::scale_changed);
            }
            #[cfg(not(windows))]
            WindowEvent::ConnectionLost => {
                tracing::warn!("lost the connection to the display");
                self.windows = None;
                let keys: Vec<u64> = self.live.keys().copied().collect();
                for key in keys {
                    self.close_editor(key);
                }
            }
        }
    }

    /// Reports a key typed in an editor. A release is reported wherever the focus went, so
    /// that no note is left sounding.
    #[cfg(not(windows))]
    fn typed(&self, key: char, pressed: bool, focus: &[u32]) {
        let mut open = self
            .live
            .iter()
            .filter_map(|(&id, instance)| Some((id, instance, instance.editor.as_ref()?)));
        let focused = open
            .clone()
            .find(|(_, _, editor)| focus.iter().any(|&window| editor.is_in(window)));
        let target = if pressed {
            focused
        } else {
            focused.or_else(|| open.next())
        };
        let Some((id, instance, _)) = target else {
            return;
        };
        let _ = instance.replies.send(Reply::Key {
            key: id,
            typed: key,
            pressed,
        });
    }

    #[cfg(windows)]
    fn for_editor_in(&mut self, window: WindowId, act: fn(&mut Editor, &mut Backend, &Windows)) {
        let Some(windows) = &self.windows else {
            return;
        };
        for instance in self.live.values_mut() {
            if let Some(editor) = instance.editor.as_mut()
                && editor.is_in(window)
            {
                let _running = instance.mark.as_ref().map(Mark::enter);
                act(editor, &mut instance.backend, windows);
            }
        }
    }
}
