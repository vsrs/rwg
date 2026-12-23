//! Hover tips (ADR-0060, ADR-0254), timed as `rwg-win` times them: the
//! engine answers *what* tip is under the pointer and for which region
//! (`Document::tooltip`); *when* to show it is the host's.
//!
//! - A tip shows after the pointer rests in its region for the initial
//!   delay: the user's `NSInitialToolTipDelay`, or AppKit's own second.
//! - Moving within the same region (the same `TooltipKey`) neither
//!   restarts the delay nor moves a shown tip.
//! - It hides after ten times the delay.
//! - Wheel and trackpad input restart the delay for the final hovered row.
//! - A click, a key or the window going inactive dismiss it,
//!   and it stays dismissed until the pointer reaches another tip.
//!
//! The tip itself is a view of the page (`Document::open_tip`): its
//! `<rwg-tip>`, styled by the page's CSS, in a window of its own
//! (`views`).

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::{Retained, Weak};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, NSUserDefaults};
use rwg_dom::NodeId;
use rwg_engine::{Document, Tooltip, TooltipKey};

use crate::view::RwgView;
use crate::window::WindowState;

/// AppKit's own initial delay when the user set none, ms.
const DEFAULT_DELAY_MS: isize = 1000;

fn initial_delay_ms() -> u32 {
    let key = NSString::from_str("NSInitialToolTipDelay");
    let d = NSUserDefaults::standardUserDefaults();
    let ms = if d.objectForKey(&key).is_some() {
        d.integerForKey(&key)
    } else {
        DEFAULT_DELAY_MS
    };
    ms.clamp(100, 5_000) as u32
}

/// A window's tip state machine; see the module docs for the rules.
#[derive(Default)]
pub(crate) struct Tips {
    /// the tip under the pointer (shown, or waiting out the delay)
    current: Option<Tooltip>,
    /// the tip shown: its `<rwg-tip>`
    shown: Option<NodeId>,
    /// dismissed: hidden until the pointer reaches a different tip
    suppressed: Option<TooltipKey>,
    after_wheel: bool,
    show_timer: Option<Retained<NSTimer>>,
    hide_timer: Option<Retained<NSTimer>>,
}

impl Tips {
    /// After a pointer move: `tip` is the engine's tip there now.
    pub(crate) fn update(&mut self, view: &RwgView, tip: Option<Tooltip>, doc: &mut Document) {
        let key = tip.as_ref().map(|t| t.key);
        if key == self.current.as_ref().map(|t| t.key) {
            // same region; a dynamic tip may have changed in place
            let changed = matches!((&tip, &self.current),
                (Some(a), Some(b)) if a.text != b.text || a.html != b.html);
            self.current = tip;
            if changed && self.shown.is_some() {
                self.hide(doc);
                self.show(view, doc);
            }
            return;
        }
        self.hide(doc);
        if self.suppressed.is_some() && self.suppressed != key {
            self.suppressed = None;
        }
        self.current = tip;
        stop(&mut self.show_timer);
        if self.current.is_some() && self.suppressed.is_none() {
            self.show_timer = Some(once(view, initial_delay_ms(), WindowState::tip_due));
        }
    }

    /// Each wheel event invalidates the previous one-shot timer. Resolve
    /// the row only once scrolling settles, even without another mouse move.
    pub(crate) fn wheel(&mut self, view: &RwgView, doc: &mut Document) {
        self.clear(doc);
        self.after_wheel = true;
        self.show_timer = Some(once(view, initial_delay_ms(), WindowState::tip_due));
    }

    /// The delay is over.
    pub(crate) fn due(&mut self, view: &RwgView, doc: &mut Document) {
        stop(&mut self.show_timer);
        if self.after_wheel {
            if doc.hover_scrolling() {
                self.show_timer = Some(once(view, 50, WindowState::tip_due));
                return;
            }
            self.after_wheel = false;
            self.current = doc.tooltip();
        }
        if self.suppressed.is_none() && self.shown.is_none() {
            self.show(view, doc);
        }
    }

    /// A click, a key, the window going inactive, the tip's own
    /// time up: hide it until the pointer reaches another.
    pub(crate) fn dismiss(&mut self, doc: &mut Document) {
        self.after_wheel = false;
        self.hide(doc);
        stop(&mut self.show_timer);
        self.suppressed = self.current.as_ref().map(|t| t.key);
    }

    /// The pointer left the window, or it's going: forget it all.
    pub(crate) fn clear(&mut self, doc: &mut Document) {
        self.after_wheel = false;
        self.hide(doc);
        stop(&mut self.show_timer);
        self.current = None;
        self.suppressed = None;
    }

    fn show(&mut self, view: &RwgView, doc: &mut Document) {
        let Some(tip) = &self.current else { return };
        let Some(tip) = doc.resolve_tooltip(tip) else {
            return;
        };
        self.shown = Some(doc.open_tip(&tip));
        stop(&mut self.hide_timer);
        self.hide_timer = Some(once(view, initial_delay_ms() * 10, WindowState::tip_over));
    }

    fn hide(&mut self, doc: &mut Document) {
        if let Some(root) = self.shown.take() {
            doc.close_tip(root);
        }
        stop(&mut self.hide_timer);
    }
}

impl WindowState {
    /// The show delay ran out.
    fn tip_due(&mut self, view: &RwgView) {
        self.tips.due(view, &mut self.doc);
        self.pump_and_present(view);
    }

    /// The shown tip's time is up.
    fn tip_over(&mut self, view: &RwgView) {
        self.tips.dismiss(&mut self.doc);
        self.pump_and_present(view);
    }

    /// After a pointer move: the tip under it now.
    pub(crate) fn sync_tip(&mut self, view: &RwgView) {
        if self.tips.after_wheel {
            return;
        }
        let tip = self.doc.tooltip();
        self.tips.update(view, tip, &mut self.doc);
        self.close_tip_now(view);
    }

    /// A click or a key: the tip goes.
    pub(crate) fn dismiss_tip(&mut self, view: &RwgView) {
        self.tips.dismiss(&mut self.doc);
        self.close_tip_now(view);
    }

    /// A tip just hidden goes now, not with the next frame.
    fn close_tip_now(&mut self, view: &RwgView) {
        if self.doc.needs_pump() {
            self.pump_and_present(view);
        }
    }
}

fn stop(t: &mut Option<Retained<NSTimer>>) {
    if let Some(t) = t.take() {
        t.invalidate();
    }
}

/// A timer firing once after `ms`, running `tick` on `view`'s window - in
/// every run loop mode; it holds the view weakly.
fn once(view: &RwgView, ms: u32, tick: fn(&mut WindowState, &RwgView)) -> Retained<NSTimer> {
    let weak = Weak::from_retained(&view.retain());
    let block = RcBlock::new(move |_: NonNull<NSTimer>| {
        if let Some(v) = weak.load() {
            v.with_state(tick);
        }
    });
    // SAFETY: a block the timer retains, on the main run loop
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}
