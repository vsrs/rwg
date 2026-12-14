//! AppKit schedules the view on its current screen. On macOS 13 a
//! CoreVideo callback only posts work, with one outstanding main-queue job.

use crate::view::RwgView;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::NSWindowOcclusionState;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVDisplayLink, CVTimeStamp};
use objc2_foundation::{NSNumber, NSRunLoop, NSRunLoopCommonModes, NSString};
use objc2_quartz_core::CADisplayLink;
use rwg_diagnostics::{Diagnostic, DiagnosticLevel};
use rwg_engine::{Document, FramePacing, Window};
use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

enum Link {
    AppKit(Retained<CADisplayLink>),
    Video(CFRetained<CVDisplayLink>),
}

impl Drop for Link {
    #[allow(deprecated)] // macOS 13
    fn drop(&mut self) {
        match self {
            Self::AppKit(link) => link.invalidate(),
            Self::Video(link) => {
                link.stop();
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Clock {
    pub pacing: FramePacing,
    link: Option<Link>,
    queued: Arc<AtomicBool>,
}

fn enqueue(window: Window, queued: &Arc<AtomicBool>) {
    if queued.swap(true, Ordering::AcqRel) {
        return;
    }
    let ticket = queued.clone();
    dispatch2::DispatchQueue::main().exec_async(move || {
        if let Some(view) = crate::platform::view_of(window) {
            view.with_state(|s, v| {
                if Arc::ptr_eq(&s.clock.queued, &ticket) {
                    ticket.store(false, Ordering::Release);
                    s.frame_tick(v);
                }
            });
        }
    });
}

impl Clock {
    pub fn stop(&mut self) {
        if self.link.take().is_some() || self.queued.load(Ordering::Acquire) {
            self.queued = Arc::default();
        }
    }

    pub fn current(&self, tick: &CADisplayLink) -> bool {
        matches!(&self.link, Some(Link::AppKit(link)) if std::ptr::eq(&**link, tick))
    }

    pub fn sync(&mut self, view: &RwgView, window: Window, doc: &Document) -> bool {
        if !(doc.animating() || doc.needs_pump())
            || !view
                .window()
                .is_some_and(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible))
        {
            self.stop();
            return false;
        }
        match self.pacing {
            FramePacing::Vsync if self.link.is_none() => {
                self.link = self.start(view, window);
                if self.link.is_none() {
                    self.pacing = FramePacing::Timer;
                    doc.diagnostics().emit(Diagnostic::new(
                        DiagnosticLevel::Warn,
                        "mac.vsync",
                        "Display link unavailable. Using the animation timer.",
                    ));
                }
            }
            FramePacing::Uncapped => enqueue(window, &self.queued),
            _ => {}
        }
        self.pacing == FramePacing::Timer
    }

    #[allow(deprecated)] // CVDisplayLink only on macOS 13
    fn start(&self, view: &RwgView, window: Window) -> Option<Link> {
        let screen = view.window()?.screen()?;
        if objc2::available!(macos = 14.0) {
            // SAFETY: RwgView implements the selector with one link
            // argument. Run on the main thread, including tracking modes.
            unsafe {
                let link = view.displayLinkWithTarget_selector(view, objc2::sel!(rwgDisplayTick:));
                link.setPreferredFramesPerSecond(screen.maximumFramesPerSecond());
                link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
                return Some(Link::AppKit(link));
            }
        }
        let number = screen
            .deviceDescription()
            .objectForKey(&NSString::from_str("NSScreenNumber"))?;
        let id = number.downcast_ref::<NSNumber>()?.unsignedIntValue();
        let mut raw = std::ptr::null_mut();
        let queued = self.queued.clone();
        let block = RcBlock::new(
            move |_: NonNull<CVDisplayLink>,
                  _: NonNull<CVTimeStamp>,
                  _: NonNull<CVTimeStamp>,
                  _: u64,
                  _: NonNull<u64>|
                  -> i32 {
                enqueue(window, &queued);
                0
            },
        );
        // SAFETY: the create rule returns a retained object. CoreVideo
        // copies the block, which captures only a window key and an atomic.
        unsafe {
            if CVDisplayLink::create_with_cg_display(id, NonNull::from(&mut raw)) != 0 {
                return None;
            }
            let link = CFRetained::from_raw(NonNull::new(raw)?);
            if link.set_output_handler(RcBlock::as_ptr(&block)) != 0 || link.start() != 0 {
                return None;
            }
            Some(Link::Video(link))
        }
    }
}
