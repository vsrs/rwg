//! Hover tooltips (ADR-0060). The engine only answers *what* tip belongs
//! under the pointer and for which region ([`rwg_engine::Document::tooltip`]);
//! *when* to show it is this host's job, following the standard Win32
//! tooltip timing:
//!
//! * a tip appears after the pointer rests in its region for the initial
//!   delay - `GetDoubleClickTime()`, the same default a common-controls
//!   tooltip uses for `TTDT_INITIAL`;
//! * moving within the same region (same [`TooltipKey`]) neither restarts
//!   the delay nor moves a visible tip;
//! * it auto-hides after 10x the initial delay (`TTDT_AUTOPOP`'s default);
//! * the wheel hides the tip and restarts the delay. Resolve the final
//!   hover target once scrolling settles, even if the pointer never moves;
//! * a click or key press dismisses it, and it stays
//!   dismissed until the pointer reaches a *different* tip (the common
//!   controls behave the same: clicking a toolbar button doesn't re-pop its
//!   tip while the cursor is still on it).
//!
//! The tip itself is a view of the page's document (ADR-0223):
//! [`Document::open_tip`] puts it in a `<rwg-tip>` element, which the page's
//! CSS styles (`popup[role="tooltip"] { ... }`) over the UA sheet's
//! defaults, and the view window code shows it in a `WS_POPUP` under the
//! pointer (`window/view_window.rs`). That window never takes activation
//! and is transparent to the mouse, so the window under it keeps receiving
//! every message exactly as if it weren't there; corners and shadow come
//! from DWM / the window class (`DWMWCP_ROUNDSMALL`, `CS_DROPSHADOW`),
//! matching Windows 11 tips. Its size is [`fit_tip`]'s.

use rwg_dom::NodeId;
use rwg_engine::{Document, Tooltip, TooltipKey};
use rwg_geom::Size;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// `SetTimer` id on the owner window: the initial show delay elapsed.
pub(crate) const TOOLTIP_SHOW_TIMER: usize = crate::timers::TOOLTIP_SHOW;
/// `SetTimer` id on the owner window: the visible tip's auto-hide elapsed.
pub(crate) const TOOLTIP_HIDE_TIMER: usize = crate::timers::TOOLTIP_HIDE;

/// Widest a tip's window gets, engine px.
#[cfg(test)]
const MAX_WIDTH: f32 = rwg_engine::tip::TIP_MAX_WIDTH;
/// Gap between the cursor's hotspot and the tip's top edge, engine px - about
/// a standard arrow cursor's height, so the tip sits just below the cursor.
pub(crate) const CURSOR_GAP: f32 = 20.0;
/// Extra px on the measured tip size.
#[cfg(test)]
const FIT_SLACK: f32 = rwg_engine::tip::TIP_FIT_SLACK;

fn initial_delay_ms() -> u32 {
    // SAFETY: plain FFI call: valid arguments, no pointers kept past the call
    unsafe { GetDoubleClickTime() }.clamp(100, 5_000)
}

/// Per-window tooltip state machine; see the module docs for the rules.
/// Showing and hiding open and close the document's tip view: the caller
/// polls the document's view requests afterwards.
#[derive(Default)]
pub(crate) struct TooltipController {
    /// the tip under the pointer right now (shown or still waiting out the
    /// initial delay)
    current: Option<Tooltip>,
    /// the tip this window shows: its `<rwg-tip>`
    shown: Option<NodeId>,
    /// a tip dismissed by click / key / auto-hide: stays hidden until
    /// the pointer moves to a tip with a different key
    suppressed: Option<TooltipKey>,
    /// A show message queued before the last notch can outlive SetTimer.
    wheel_deadline: Option<Instant>,
}

impl TooltipController {
    /// Reuse the show timer even if there is no tip at the start of the
    /// scroll. The row that comes to rest under the pointer may have one.
    pub(crate) fn wheel(&mut self, owner: HWND, doc: &mut Document) {
        self.hide(owner, doc);
        self.current = None;
        self.suppressed = None;
        let delay = initial_delay_ms();
        self.wheel_deadline = Some(Instant::now() + Duration::from_millis(delay.into()));
        // SAFETY: replaces the owner's existing timer, no callback or pointers.
        if unsafe { SetTimer(Some(owner), TOOLTIP_SHOW_TIMER, delay, None) } == 0 {
            self.wheel_deadline = None;
        }
    }

    /// Re-evaluate after a pointer move.
    pub(crate) fn update(&mut self, owner: HWND, doc: &mut Document) {
        if self.wheel_deadline.is_some() {
            // Mouse moves during a scroll must not arm a tip for a passing row.
            return;
        }
        let tip = doc.tooltip();
        let new_key = tip.as_ref().map(|t| t.key);
        if new_key == self.current.as_ref().map(|t| t.key) {
            // same region; a dynamic tip may have changed its content in place
            let changed = matches!((&tip, &self.current),
                (Some(a), Some(b)) if a.text != b.text || a.html != b.html);
            self.current = tip;
            if changed && self.shown.is_some() {
                self.hide(owner, doc);
                self.show(owner, doc);
            }
            return;
        }
        self.hide(owner, doc);
        if self.suppressed.is_some() && self.suppressed != new_key {
            self.suppressed = None;
        }
        self.current = tip;
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            if self.current.is_some() && self.suppressed.is_none() {
                SetTimer(Some(owner), TOOLTIP_SHOW_TIMER, initial_delay_ms(), None);
            } else {
                let _ = KillTimer(Some(owner), TOOLTIP_SHOW_TIMER);
            }
        }
    }

    /// `TOOLTIP_SHOW_TIMER` fired.
    pub(crate) fn on_show_timer(&mut self, owner: HWND, doc: &mut Document) {
        if let Some(deadline) = self.wheel_deadline {
            // SetTimer repeats. Leave it armed for a stale message or if
            // a short system delay elapsed before the last scroll frame.
            if Instant::now() < deadline || doc.hover_scrolling() {
                return;
            }
            self.wheel_deadline = None;
            self.current = doc.tooltip();
        }
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            let _ = KillTimer(Some(owner), TOOLTIP_SHOW_TIMER);
        }
        if self.suppressed.is_none() && self.shown.is_none() {
            self.show(owner, doc);
        }
    }

    /// `TOOLTIP_HIDE_TIMER` fired (auto-hide).
    pub(crate) fn on_hide_timer(&mut self, owner: HWND, doc: &mut Document) {
        if self.shown.is_some() {
            self.dismiss(owner, doc);
        }
    }

    /// Click / key / auto-hide: hide, and keep this tip hidden
    /// until the pointer reaches a different one.
    pub(crate) fn dismiss(&mut self, owner: HWND, doc: &mut Document) {
        if self.wheel_deadline.take().is_some() {
            self.current = doc.tooltip();
        }
        self.hide(owner, doc);
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            let _ = KillTimer(Some(owner), TOOLTIP_SHOW_TIMER);
        }
        self.suppressed = self.current.as_ref().map(|t| t.key);
    }

    /// The pointer left the window (or it's being destroyed): forget it all.
    pub(crate) fn clear(&mut self, owner: HWND, doc: &mut Document) {
        self.hide(owner, doc);
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            let _ = KillTimer(Some(owner), TOOLTIP_SHOW_TIMER);
        }
        self.current = None;
        self.suppressed = None;
        self.wheel_deadline = None;
    }

    fn show(&mut self, owner: HWND, doc: &mut Document) {
        let Some(tip) = &self.current else { return };
        // a `tooltiprequest` tip asks its owner now (ADR-0170)
        let Some(tip) = doc.resolve_tooltip(tip) else {
            return;
        };
        self.shown = Some(doc.open_tip(&tip));
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            SetTimer(
                Some(owner),
                TOOLTIP_HIDE_TIMER,
                initial_delay_ms() * 10,
                None,
            );
        }
    }

    fn hide(&mut self, owner: HWND, doc: &mut Document) {
        if let Some(root) = self.shown.take() {
            doc.close_tip(root);
        }
        // SAFETY: timer calls on the owner's live window handle; no pointers involved
        unsafe {
            let _ = KillTimer(Some(owner), TOOLTIP_HIDE_TIMER);
        }
    }
}

/// The tip's window size: [`Document::fit_tip`], the engine's, for every
/// host.
pub(crate) fn fit_tip(
    doc: &mut Document,
    measure: &mut dyn rwg_layout::TextMeasure,
    root: NodeId,
) -> Size {
    doc.fit_tip(measure, root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page whose `#t` element has a tip, the tip open as a view and
    /// fitted: the page, the tip's root and its size.
    fn tip_for(
        page: &str,
        measure: &mut dyn rwg_layout::TextMeasure,
        dark: bool,
    ) -> (Document, NodeId, Size) {
        let mut doc = Document::new();
        doc.set_dark_mode(dark);
        doc.set_viewport(Size::new(800.0, 600.0));
        doc.load_html(page);
        doc.pump(measure);
        let t = doc.query("#t").expect("#t");
        let b = doc.box_of(t).unwrap();
        doc.pointer_moved(
            rwg_geom::Point::new(b.x + 1.0, b.y + 1.0),
            Default::default(),
            0,
        );
        let tip = doc.tooltip().expect("a tip");
        let root = doc.open_tip(&tip);
        let size = fit_tip(&mut doc, measure, root);
        (doc, root, size)
    }

    fn text_page(text: &str) -> String {
        format!(
            "<style>body{{margin:0}}</style><div id=t title=\"{}\">x</div>",
            text.replace('"', "&quot;")
        )
    }

    /// The tip's element in its view: its box.
    fn tip_box(doc: &Document, root: NodeId) -> rwg_geom::Rect {
        let tip = doc.dom().children(root).next().unwrap();
        doc.box_of(tip).unwrap()
    }

    /// Distinct baselines the tip's glyphs are drawn on.
    fn glyph_rows(doc: &Document, root: NodeId) -> Vec<f32> {
        let mut rows: Vec<f32> = Vec::new();
        for c in doc.view_display_list(root).unwrap().cmds() {
            if let rwg_gfx::DrawCmd::Glyphs { origin, .. } = c
                && !rows.iter().any(|y| (y - origin.y).abs() < 0.5)
            {
                rows.push(origin.y);
            }
        }
        rows
    }

    #[test]
    fn surface_frame_consumes_fit_slack_without_changing_text_rows() {
        let mut measure = rwg_text::default_engine();
        for scale in [1.0_f32, 1.25, 1.5] {
            for dark in [false, true] {
                for text in [
                    "Settings",
                    "Open https://example.com/users/1285",
                    "one\ntwo",
                ] {
                    let (mut doc, root, size) = tip_for(&text_page(text), measure.as_mut(), dark);
                    let rows = glyph_rows(&doc, root);
                    let surface = Size::new(
                        (size.w * scale).ceil() / scale,
                        (size.h * scale).ceil() / scale,
                    );
                    doc.set_view_surface_size(root, surface);
                    doc.pump(measure.as_mut());
                    let expected = rwg_geom::Rect::new(0.0, 0.0, surface.w, surface.h);
                    assert_eq!(doc.box_of(root), Some(expected));
                    assert_eq!(tip_box(&doc, root), expected);
                    assert_eq!(
                        glyph_rows(&doc, root),
                        rows,
                        "surface fitting does not rewrap {text}"
                    );
                    assert!(
                        doc.view_display_list(root)
                            .unwrap()
                            .cmds()
                            .iter()
                            .any(|c| matches!(c,
                        rwg_gfx::DrawCmd::Border { outer, .. } if *outer == expected))
                    );
                    // Invalid native sizes cannot poison the fitted geometry.
                    for invalid in [
                        Size::new(f32::NAN, 30.0),
                        Size::new(30.0, f32::INFINITY),
                        Size::new(0.0, 30.0),
                    ] {
                        doc.set_view_surface_size(root, invalid);
                        doc.pump(measure.as_mut());
                        assert_eq!(tip_box(&doc, root), expected);
                    }
                    // Intrinsic remeasurement must not inherit the surface frame.
                    let measured = fit_tip(&mut doc, measure.as_mut(), root);
                    assert_eq!(measured, size);
                }
            }
        }
    }

    /// Real DirectWrite measurement: a tip must come out as one line that
    /// fits its window. `.../users/1285` (and `.../12`) used to wrap after
    /// "Open" - the rounded box width fed back as the size was a fraction
    /// of a px narrower than the text; `.../933` happened to round up and
    /// was fine.
    #[test]
    fn single_line_tips_fit_their_window_without_wrapping() {
        let mut measure = rwg_text::default_engine();
        let mut one_line_h = None;
        for text in [
            "Open https://example.com/users/12",
            "Open https://example.com/users/933",
            "Open https://example.com/users/1285",
            "Open https://example.com/users/3485",
            "Close",
        ] {
            for dark in [false, true] {
                let (doc, root, size) = tip_for(&text_page(text), measure.as_mut(), dark);
                let b = tip_box(&doc, root);
                assert!(
                    b.right() <= size.w && b.bottom() <= size.h,
                    "{text:?}: {b:?} fits {size:?}"
                );
                let h = *one_line_h.get_or_insert(b.h);
                assert_eq!(
                    b.h, h,
                    "{text:?}: one line, like every other single-line tip"
                );
                // ...and *painted* on one line - the box alone said so even
                // while the paint pass re-wrapped the text (rwg-layout's
                // `layout_inline_in_box`)
                let rows = glyph_rows(&doc, root);
                assert_eq!(rows.len(), 1, "{text:?}: glyph rows at {rows:?}");
            }
        }
    }

    #[test]
    fn multi_line_tips_keep_their_lines() {
        let mut measure = rwg_text::default_engine();
        let (doc, root, _) = tip_for(&text_page("one"), measure.as_mut(), false);
        let one = tip_box(&doc, root).h;
        let (doc, root, size) = tip_for(
            &text_page("first line\nsecond line"),
            measure.as_mut(),
            false,
        );
        let two = tip_box(&doc, root);
        assert!(two.h > one * 1.4, "two lines: {} vs {one}", two.h);
        assert_eq!(glyph_rows(&doc, root).len(), 2);
        assert!(two.bottom() <= size.h);
    }

    /// A long tip wraps at the UA's `max-width`, and its window holds it.
    #[test]
    fn a_long_tip_wraps_at_its_widest() {
        let mut measure = rwg_text::default_engine();
        let text = "word ".repeat(60);
        let (doc, root, size) = tip_for(&text_page(&text), measure.as_mut(), false);
        let b = tip_box(&doc, root);
        assert!(b.w <= 400.0, "{b:?}");
        assert!(size.w <= MAX_WIDTH + FIT_SLACK + 1.0, "{size:?}");
        assert!(glyph_rows(&doc, root).len() > 1);
        assert!(b.bottom() <= size.h);
    }

    /// A rich tip (ADR-0169) takes the page's CSS - its `[role=tooltip]`
    /// rule over the defaults, its rules for the content, its custom
    /// properties - but not the page's `body` rules for the page's box.
    #[test]
    fn a_rich_tip_takes_the_pages_css_but_not_its_body_rules() {
        let mut measure = rwg_text::default_engine();
        let (doc, root, size) = tip_for(
            "<style>:root{--accent:#00aa00} body{margin:40px;background-color:#ff0000;\
             font-size:30px} popup[role=tooltip]{background-color:#123456;padding:3px}\
             b{color:var(--accent)}</style>\
             <p id=t tooltip=\"<b>Bold</b> tip\">page</p>",
            measure.as_mut(),
            false,
        );
        let b = tip_box(&doc, root);
        assert_eq!((b.x, b.y), (0.0, 0.0), "the page's body margin stays out");
        assert!(b.right() <= size.w && b.bottom() <= size.h);
        let list = doc.view_display_list(root).unwrap();
        let fills: Vec<rwg_value::Color> = list
            .cmds()
            .iter()
            .filter_map(|c| match c {
                rwg_gfx::DrawCmd::FillRect { color, .. }
                | rwg_gfx::DrawCmd::FillRoundRect { color, .. }
                | rwg_gfx::DrawCmd::BackgroundRect { color, .. }
                | rwg_gfx::DrawCmd::BackgroundRoundRect { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(
            fills.contains(&rwg_value::Color::rgb(0x12, 0x34, 0x56)),
            "{fills:?}"
        );
        assert!(
            !fills.contains(&rwg_value::Color::rgb(0xff, 0, 0)),
            "no page body background"
        );
        let glyph_colors: Vec<rwg_value::Color> = list
            .cmds()
            .iter()
            .filter_map(|c| match c {
                rwg_gfx::DrawCmd::Glyphs { color, .. } => Some(*color),
                _ => None,
            })
            .collect();
        assert!(
            glyph_colors.contains(&rwg_value::Color::rgb(0, 0xaa, 0)),
            "the page's rule and variable reach the content: {glyph_colors:?}"
        );
        // the page's 30px body font doesn't: the tip keeps its own size
        assert!(b.h < 40.0, "{b:?}");
    }

    /// The controller's rules (ADR-0060) on a page's tips (ADR-0223): the
    /// tip shows when the delay ends, not before; moving inside its region
    /// keeps it; a dismissed tip stays hidden there until another region;
    /// leaving clears it; a tip whose content changes in place is shown
    /// again. The timers are the thread's (no window): only their effects
    /// are driven here.
    #[test]
    fn the_controller_shows_dismisses_and_clears() {
        let mut measure = rwg_text::default_engine();
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.load_html(
            "<style>body{margin:0} div{height:50px}</style>\
             <div id=a title=A></div><div id=b title=B></div><div id=c></div>",
        );
        doc.pump(measure.as_mut());
        let owner = HWND::default();
        let mut c = TooltipController::default();
        let at = |c: &mut TooltipController, doc: &mut Document, y: f32| {
            doc.pointer_moved(rwg_geom::Point::new(5.0, y), Default::default(), 0);
            c.update(owner, doc);
        };
        let text = |doc: &Document| {
            let root = doc.tip_view()?;
            Some(doc.dom().text_content(root))
        };

        at(&mut c, &mut doc, 10.0);
        assert_eq!(doc.tip_view(), None, "not before the delay");
        c.on_show_timer(owner, &mut doc);
        assert_eq!(text(&doc).as_deref(), Some("A"));
        at(&mut c, &mut doc, 30.0);
        assert_eq!(text(&doc).as_deref(), Some("A"), "the same region keeps it");

        // a title changed in place: shown again, with the new text
        let a = doc.query("#a").unwrap();
        doc.set_attribute(a, "title", "A2");
        doc.pump(measure.as_mut());
        at(&mut c, &mut doc, 31.0);
        assert_eq!(text(&doc).as_deref(), Some("A2"));

        // dismissed: hidden, and the show delay doesn't bring it back
        c.dismiss(owner, &mut doc);
        assert_eq!(doc.tip_view(), None);
        at(&mut c, &mut doc, 32.0);
        c.on_show_timer(owner, &mut doc);
        assert_eq!(doc.tip_view(), None, "suppressed in its region");
        // another region lifts it
        at(&mut c, &mut doc, 60.0);
        c.on_show_timer(owner, &mut doc);
        assert_eq!(text(&doc).as_deref(), Some("B"));
        // auto-hide is a dismissal
        c.on_hide_timer(owner, &mut doc);
        assert_eq!(doc.tip_view(), None);

        // no tip under the pointer hides one; leaving forgets it all
        at(&mut c, &mut doc, 10.0);
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_some());
        at(&mut c, &mut doc, 120.0);
        assert_eq!(doc.tip_view(), None, "off every tip");
        at(&mut c, &mut doc, 10.0);
        c.on_show_timer(owner, &mut doc);
        c.clear(owner, &mut doc);
        assert_eq!(doc.tip_view(), None);
        at(&mut c, &mut doc, 10.0);
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_some(), "cleared, not suppressed");
    }

    #[test]
    fn wheel_waits_for_the_last_notch_and_resolves_the_final_row() {
        let owner = HWND::default();
        let mut c = TooltipController::default();
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.load_html(
            "<style>body{margin:0} section{height:48px;overflow:auto} div{height:24px}</style>\
             <section><div title=A></div><div title=B></div><div title=C></div>\
             <div title=D></div><div title=E></div><div></div></section>",
        );
        let frame = |doc: &mut Document, ms| {
            doc.set_animation_time(ms);
            doc.pump(&mut rwg_engine::CrudeText);
        };
        frame(&mut doc, 0.0);
        let p = rwg_geom::Point::new(5.0, 10.0);
        doc.pointer_moved(p, Default::default(), 0);
        c.update(owner, &mut doc);
        c.on_show_timer(owner, &mut doc);
        assert_eq!(doc.dom().text_content(doc.tip_view().unwrap()), "A");

        c.wheel(owner, &mut doc);
        assert!(doc.tip_view().is_none());
        doc.wheel_notched(p, 0.0, 48.0, Default::default());
        frame(&mut doc, 75.0);
        c.update(owner, &mut doc);
        c.wheel_deadline = Some(Instant::now());
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_none(), "scroll is still moving");
        c.wheel(owner, &mut doc);
        doc.wheel_notched(p, 0.0, 48.0, Default::default());
        frame(&mut doc, 225.0);
        c.on_hide_timer(owner, &mut doc);
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_none(), "old timer messages are stale");
        assert!(c.wheel_deadline.is_some());
        c.wheel_deadline = Some(Instant::now());
        c.on_show_timer(owner, &mut doc);
        assert_eq!(doc.dom().text_content(doc.tip_view().unwrap()), "E");

        // Fine steps scroll immediately. A click or leave cancels the wait.
        c.wheel(owner, &mut doc);
        doc.wheel(p, 0.0, -24.0, Default::default());
        c.dismiss(owner, &mut doc);
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_none());
        c.wheel(owner, &mut doc);
        c.clear(owner, &mut doc);
        c.on_show_timer(owner, &mut doc);
        assert!(doc.tip_view().is_none());
        assert!(c.wheel_deadline.is_none());
    }
}
