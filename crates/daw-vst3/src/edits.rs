//! What the user does in the plugin's window, on its way to the processor: a ring, and for
//! what does not fit, a table of the newest values.

use rtrb::{Consumer, Producer, RingBuffer};

use crate::shared::Shared;

const CAPACITY: usize = 1024;

/// What the user did to a parameter in the plugin's window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamEdit {
    Begin { id: u32 },
    Value { id: u32, value: f64 },
    End { id: u32 },
}

struct Entry {
    edit: ParamEdit,
    /// The edit's number among those of its parameter; 0 for the start or end of a gesture.
    number: u32,
}

pub(crate) struct EditSender(Producer<Entry>);

pub(crate) struct EditReceiver(Consumer<Entry>);

pub(crate) fn channel() -> (EditSender, EditReceiver) {
    let (producer, consumer) = RingBuffer::new(CAPACITY);
    (EditSender(producer), EditReceiver(consumer))
}

/// Sends an edit to the processor, or keeps it for the next one. Main thread only.
pub(crate) fn send(shared: &Shared, sender: Option<&mut EditSender>, edit: ParamEdit) {
    let Some(params) = shared.params() else {
        return;
    };
    let ring = sender
        .map(|sender| &mut sender.0)
        .filter(|ring| !ring.is_abandoned());
    // While older values wait in the table, newer ones must not overtake them in the ring.
    let ring = ring.filter(|_| params.edit_overflow.is_empty());

    let ParamEdit::Value { id, value } = edit else {
        let sent = ring.is_some_and(|ring| ring.push(Entry { edit, number: 0 }).is_ok());
        if !sent {
            shared.lose_gesture();
        }
        return;
    };
    let Some(index) = params.ids.index(id) else {
        return;
    };
    let number = params.next_edit(index);
    let sent = ring.is_some_and(|ring| ring.push(Entry { edit, number }).is_ok());
    if !sent {
        params.edit_overflow.set(index, value);
    }
}

impl EditReceiver {
    /// Gives `accept` every waiting value, oldest first, and `each` what it accepted. Values
    /// that `accept` refuses stay for the next call.
    pub(crate) fn apply(
        &mut self,
        shared: &Shared,
        mut accept: impl FnMut(u32, f64) -> bool,
        mut each: impl FnMut(ParamEdit),
    ) {
        let Some(params) = shared.params() else {
            return;
        };
        while let Ok(entry) = self.0.peek() {
            let (edit, number) = (entry.edit, entry.number);
            if let ParamEdit::Value { id, value } = edit {
                if !accept(id, value) {
                    return;
                }
                if let Some(index) = params.ids.index(id) {
                    params.edit_applied(index, number);
                }
            }
            // It was just seen, so it is there.
            let _ = self.0.pop();
            each(edit);
        }
        params.edit_overflow.take(
            |_| true,
            |index| {
                // Read before the value, so that a newer edit is never counted as taken.
                let number = params.newest_edit(index);
                let id = params.ids.id(index);
                let value = params.edit_overflow.get(index);
                let accepted = accept(id, value);
                if accepted {
                    params.edit_applied(index, number);
                    each(ParamEdit::Value { id, value });
                }
                accepted
            },
        );
    }

    /// Whether no edit waits.
    pub(crate) fn is_empty(&self, shared: &Shared) -> bool {
        self.0.is_empty()
            && shared
                .params()
                .is_none_or(|params| params.edit_overflow.is_empty())
    }

    /// Keeps the values that were never taken for the next processor. Does not allocate.
    // shortcut: an edit sent between this and the drop of the ring is lost; hand the ring back
    // to the main thread if that ever shows.
    pub(crate) fn retire(&mut self, shared: &Shared) {
        let Some(params) = shared.params() else {
            return;
        };
        // What the table holds now is newer than anything in the ring.
        let waiting = self.0.slots();
        let Ok(entries) = self.0.read_chunk(waiting) else {
            return;
        };
        let (first, second) = entries.as_slices();
        // Newest first, so that the first value seen of a parameter is the one to keep.
        for entry in second.iter().chain(first.iter()).rev() {
            let ParamEdit::Value { id, value } = entry.edit else {
                shared.lose_gesture();
                continue;
            };
            if let Some(index) = params.ids.index(id)
                && !params.edit_overflow.is_set(index)
            {
                params.edit_overflow.set(index, value);
            }
        }
        entries.commit_all();
    }
}
