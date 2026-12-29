//! A plugin's window: its view, and the frame the view asks things of.
#![allow(unsafe_code, non_snake_case, non_upper_case_globals)]

use std::ffi::c_void;
use std::sync::Arc;

use vst3::Steinberg::Vst::{IEditControllerTrait, ViewType};
use vst3::Steinberg::{
    FIDString, IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewContentScaleSupport,
    IPlugViewContentScaleSupportTrait, IPlugViewTrait, ViewRect, kInvalidArgument, kResultFalse,
    kResultOk, kResultTrue, tresult,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

use crate::main_thread::MainThreadCell;
#[cfg(target_os = "linux")]
use crate::run_loop::{RunLoop, run_loop_of};
use crate::shared::Shared;
use crate::{Vst3Error, Vst3Instance};

/// The longest side a view may have. A plugin's numbers are not trusted.
const LONGEST_SIDE: i32 = 16_384;

#[cfg(target_os = "windows")]
const PLATFORM: FIDString = vst3::Steinberg::kPlatformTypeHWND;
#[cfg(not(target_os = "windows"))]
const PLATFORM: FIDString = vst3::Steinberg::kPlatformTypeX11EmbedWindowID;

/// The size of a plugin's view, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewSize {
    pub width: u32,
    pub height: u32,
}

impl ViewSize {
    fn of(rect: &ViewRect) -> Option<Self> {
        let side = |from: i32, to: i32| {
            let side = to.checked_sub(from)?;
            (1..=LONGEST_SIDE).contains(&side).then_some(side as u32)
        };
        Some(Self {
            width: side(rect.left, rect.right)?,
            height: side(rect.top, rect.bottom)?,
        })
    }

    fn rect(self) -> ViewRect {
        let side = |length: u32| i32::try_from(length).unwrap_or(LONGEST_SIDE);
        ViewRect {
            left: 0,
            top: 0,
            right: side(self.width),
            bottom: side(self.height),
        }
    }
}

#[derive(Default)]
struct FrameState {
    /// Inside `resizeView`, so a further one is refused.
    resizing: bool,
    /// The size the view asked for, not yet passed on.
    asked: Option<ViewSize>,
}

/// What a view asks its host. Only the main thread is answered.
struct PlugFrame {
    shared: Arc<Shared>,
    state: MainThreadCell<FrameState>,
    /// The view's own timers and descriptors, which go when it closes.
    #[cfg(target_os = "linux")]
    run_loop: RunLoop,
}

impl Class for PlugFrame {
    #[cfg(target_os = "linux")]
    type Interfaces = (IPlugFrame, vst3::Steinberg::Linux::IRunLoop);
    #[cfg(not(target_os = "linux"))]
    type Interfaces = (IPlugFrame,);
}

#[cfg(target_os = "linux")]
impl PlugFrame {
    fn list(&self) -> &RunLoop {
        &self.run_loop
    }

    /// A view's entries are not told apart by bundle.
    fn bundle(&self) -> Option<&std::path::Path> {
        None
    }
}

#[cfg(target_os = "linux")]
run_loop_of!(PlugFrame, list, bundle);

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        // SAFETY: the plugin gives one rectangle or null, and its view or null.
        let (Some(rect), Some(view)) = (unsafe { (new_size.as_mut(), ComRef::from_raw(view)) })
        else {
            return kInvalidArgument;
        };
        let Some(size) = ViewSize::of(rect) else {
            return kInvalidArgument;
        };
        // No borrow is held while the view is called: it may call us again.
        let taken = self.state.with(|state| {
            if state.resizing {
                return false;
            }
            state.resizing = true;
            state.asked = Some(size);
            true
        });
        if taken != Some(true) {
            return kResultFalse;
        }
        // SAFETY: the view is live, since it is calling us.
        unsafe { view.onSize(new_size) };
        self.state.with(|state| state.resizing = false);
        self.shared.wake();
        kResultOk
    }
}

/// An open view. Dropping it takes it out of its window and releases it.
pub(crate) struct Editor {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<PlugFrame>,
    attached: bool,
}

impl Drop for Editor {
    fn drop(&mut self) {
        // SAFETY: the view is live, and was attached if `removed` is called.
        unsafe {
            if self.attached {
                self.view.removed();
            }
            self.view.setFrame(std::ptr::null_mut());
        }
        // Also what the plugin forgot to remove, and before the view is released.
        #[cfg(target_os = "linux")]
        self.frame.run_loop.close();
    }
}

impl Vst3Instance {
    /// Creates the view and gives it its frame. A view that does not fit this system is an
    /// error.
    ///
    /// # Errors
    ///
    /// Returns [`Vst3Error::Editor`] when the plugin has no view for this system.
    pub fn open_editor(&mut self) -> Result<(), Vst3Error> {
        self.close_editor();
        let failed = |reason: &str| Vst3Error::Editor(reason.to_owned());
        let controller = self.controller().ok_or_else(|| failed("it has none"))?;
        // SAFETY: the controller is live and the name is a constant C string. The view that
        // comes back, if any, is ours.
        let view = unsafe { ComPtr::from_raw(controller.createView(ViewType::kEditor)) }
            .ok_or_else(|| failed("it has none"))?;
        // SAFETY: the view is live and the name is a constant C string.
        if unsafe { view.isPlatformTypeSupported(PLATFORM) } != kResultOk {
            return Err(failed("it cannot draw into a window of this system"));
        }
        let frame = ComWrapper::new(PlugFrame {
            shared: self.shared(),
            state: MainThreadCell::new(FrameState::default()),
            #[cfg(target_os = "linux")]
            run_loop: RunLoop::default(),
        });
        #[cfg(target_os = "linux")]
        frame.run_loop.claim(self.shared().wake_fn(), None);
        if let Some(pointer) = frame.to_com_ptr::<IPlugFrame>() {
            // A refusal is tolerated: the view then cannot ask for a new size.
            // SAFETY: both are live, and the frame is taken back before it goes.
            unsafe { view.setFrame(pointer.as_ptr()) };
        }
        self.editor = Some(Editor {
            view,
            frame,
            attached: false,
        });
        Ok(())
    }

    /// Puts the view into `window`, an X11 window id or an `HWND`.
    ///
    /// # Errors
    ///
    /// Returns [`Vst3Error::Editor`] without a view, or when the view refuses.
    pub fn attach_editor(&mut self, window: usize) -> Result<(), Vst3Error> {
        let failed = |reason: &str| Vst3Error::Editor(reason.to_owned());
        let editor = self
            .editor
            .as_mut()
            .ok_or_else(|| failed("it is not open"))?;
        // SAFETY: the view is live, and the caller's window is what the platform type says. A
        // plugin only reads the number.
        if unsafe { editor.view.attached(window as *mut c_void, PLATFORM) } != kResultOk {
            return Err(failed("it could not be put into the window"));
        }
        editor.attached = true;
        Ok(())
    }

    /// Does nothing without a view.
    pub fn close_editor(&mut self) {
        self.editor = None;
    }

    /// `None` without a view, or while the view gives no usable size.
    #[must_use]
    pub fn editor_size(&self) -> Option<ViewSize> {
        let editor = self.editor.as_ref()?;
        let mut rect = ViewSize {
            width: 0,
            height: 0,
        }
        .rect();
        // SAFETY: the view is live, and there is room for one rectangle.
        let result = unsafe { editor.view.getSize(&mut rect) };
        (result == kResultOk).then(|| ViewSize::of(&rect))?
    }

    /// Tells the view its window has this size now. `false` when it refuses.
    pub fn set_editor_size(&mut self, size: ViewSize) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        let mut rect = size.rect();
        // SAFETY: the view is live, and the rectangle lives for the call.
        unsafe { editor.view.onSize(&mut rect) == kResultOk }
    }

    /// The nearest size to `size` that the view takes.
    #[must_use]
    pub fn adjust_editor_size(&self, size: ViewSize) -> Option<ViewSize> {
        let editor = self.editor.as_ref()?;
        let mut rect = size.rect();
        // SAFETY: as above.
        let result = unsafe { editor.view.checkSizeConstraint(&mut rect) };
        (result == kResultOk).then(|| ViewSize::of(&rect))?
    }

    #[must_use]
    pub fn can_resize_editor(&self) -> bool {
        // SAFETY: the view is live.
        self.editor
            .as_ref()
            .is_some_and(|editor| unsafe { editor.view.canResize() } == kResultTrue)
    }

    /// Tells the view the display's scale. Many views know it themselves or refuse.
    pub fn set_editor_scale(&mut self, scale: f64) {
        let Some(support) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.view.cast::<IPlugViewContentScaleSupport>())
        else {
            return;
        };
        // SAFETY: the view is live.
        unsafe { support.setContentScaleFactor(scale as f32) };
    }

    /// The timers and descriptors of the open view, which this thread runs.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn editor_run_loop(&self) -> Option<&RunLoop> {
        Some(&self.editor.as_ref()?.frame.run_loop)
    }

    /// The size the view asked for since the last call.
    pub(crate) fn take_asked_editor_size(&self) -> Option<ViewSize> {
        let editor = self.editor.as_ref()?;
        editor.frame.state.with(|state| state.asked.take())?
    }
}
