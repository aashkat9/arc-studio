//! What a plugin asks of its host. It may call from any thread, also from inside `process`.
#![allow(unsafe_code, non_snake_case, non_upper_case_globals)]

use std::sync::Arc;

use vst3::Class;
use vst3::Steinberg::Vst::{
    IComponentHandler, IComponentHandler2, IComponentHandler2Trait, IComponentHandlerTrait,
    ParamID, ParamValue, RestartFlags_,
};
use vst3::Steinberg::{
    FIDString, TBool, int32, kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
};

use crate::edits::{self, EditSender, ParamEdit};
use crate::main_thread::MainThreadCell;
use crate::shared::Shared;

pub(crate) struct ComponentHandler {
    shared: Arc<Shared>,
    /// To the processor of the newest activation.
    sender: MainThreadCell<Option<EditSender>>,
}

impl ComponentHandler {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            sender: MainThreadCell::new(None),
        }
    }

    pub(crate) fn connect(&self, sender: EditSender) {
        self.sender.with(|current| *current = Some(sender));
    }

    /// Passes an edit on to the processor. Does nothing on another thread.
    pub(crate) fn edit(&self, edit: ParamEdit) {
        self.sender
            .with(|sender| edits::send(&self.shared, sender.as_mut(), edit));
    }

    /// The start or end of a gesture, which only the main thread can report in order.
    fn gesture(&self, edit: ParamEdit) -> tresult {
        if !self.sender.is_here() {
            return kResultFalse;
        }
        if !self.shared.is_quiet() {
            self.edit(edit);
        }
        kResultOk
    }
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        self.gesture(ParamEdit::Begin { id })
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if value.is_nan() {
            return kInvalidArgument;
        }
        let value = value.clamp(0.0, 1.0);
        if self.sender.is_here() {
            if !self.shared.is_quiet() {
                self.edit(ParamEdit::Value { id, value });
            }
            return kResultOk;
        }
        if let Some(params) = self.shared.params()
            && let Some(index) = params.ids.index(id)
        {
            params.late_edits.set(index, value);
            self.shared.wake();
        }
        kResultOk
    }

    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        self.gesture(ParamEdit::End { id })
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        let reload = RestartFlags_::kReloadComponent as int32;
        let mut wanted = flags & !reload;
        if self.sender.is_here() && self.shared.is_quiet() {
            wanted &= !(RestartFlags_::kParamValuesChanged as int32);
        }
        if wanted != 0 {
            self.shared.request_restart(wanted);
        }
        if flags & reload == 0 {
            kResultOk
        } else {
            kNotImplemented
        }
    }
}

impl IComponentHandler2Trait for ComponentHandler {
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        let ours = self.sender.is_here() && self.shared.is_quiet();
        if state != 0 && !ours {
            self.shared.set_dirty();
        }
        kResultOk
    }

    unsafe fn requestOpenEditor(&self, _: FIDString) -> tresult {
        kNotImplemented
    }

    unsafe fn startGroupEdit(&self) -> tresult {
        kNotImplemented
    }

    unsafe fn finishGroupEdit(&self) -> tresult {
        kNotImplemented
    }
}
