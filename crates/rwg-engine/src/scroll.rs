//! Scrolling: scroll offsets, `scroll_into_view`, fragments, the
//! scrollbars and their dragging (ADR-0101, ADR-0105, ADR-0188).

use super::*;
use rwg_value::names::ident;

#[cfg(any(feature = "table", feature = "vtree"))]
#[derive(Clone, Copy)]
pub(crate) struct Thumb {
    pub(crate) node: NodeId,
    pub(crate) y: f32,
    pub(crate) due: f64,
}

impl DocInner {
    pub(crate) fn thumb_hooks<'a>(
        &self,
        hooks: rwg_paint::PaintHooks<'a>,
    ) -> rwg_paint::PaintHooks<'a> {
        #[cfg(any(feature = "table", feature = "vtree"))]
        let hooks = hooks.with_thumb(self.animations.thumb.map(|t| (t.node, t.y)));
        hooks
    }

    pub(crate) fn thumb_offset(&self, id: NodeId) -> Point {
        let offset = self.scroll_at(id);
        #[cfg(any(feature = "table", feature = "vtree"))]
        if let Some(t) = self.animations.thumb
            && t.node == id
        {
            return Point::new(offset.x, t.y);
        }
        offset
    }

    #[cfg(any(feature = "table", feature = "vtree"))]
    fn deferred_drag(&self, id: NodeId) -> bool {
        use rwg_css::properties::ScrollbarDrag;
        let deferred = |n| {
            self.styles
                .get(&n)
                .is_some_and(|s| s.rare().scrollbar_drag == ScrollbarDrag::Deferred)
        };
        // Page scrollbars follow the same html/body rule as scroll-behavior.
        if id == self.root {
            self.html_element().is_some_and(deferred) || deferred(self.body())
        } else {
            deferred(id)
        }
    }

    #[cfg(any(feature = "table", feature = "vtree"))]
    fn supports_deferred_drag(&self, id: NodeId) -> bool {
        #[cfg(feature = "table")]
        let table = self.defer_table_thumb(id);
        #[cfg(not(feature = "table"))]
        let table = false;
        #[cfg(feature = "vtree")]
        let table = table || self.defer_tree_thumb(id);
        table
    }
}

impl Document {
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub(crate) fn settle_thumb(&mut self, release: bool) {
        let mut d = self.inner.borrow_mut();
        let Some(t) = d.animations.thumb else { return };
        if !release && t.due > d.animations.now_or_clock() {
            return;
        }
        d.animations.thumb = None;
        if d.dom.get(t.node).is_none() {
            return;
        }
        d.mark_scroll_dirty(t.node);
        self.dirty_flag.set(true);
        if d.supports_deferred_drag(t.node) {
            let cur = d.scroll_at(t.node);
            drop(d);
            self.scroll_by(t.node, 0.0, t.y - cur.y);
        }
    }

    #[cfg(any(feature = "table", feature = "vtree"))]
    pub(crate) fn adjust_virtual_scroll(&mut self, scroll: NodeId, delta: f32) {
        // Keep a wheel animation alive across a change of virtual origin.
        let mut d = self.inner.borrow_mut();
        let current = d.scroll_at(scroll);
        let moved = d.write_scroll(scroll, Point::new(current.x, current.y + delta));
        if let Some(animation) = d.animations.scrolls.get_mut(&scroll) {
            animation.from.y += moved.y;
            animation.to.y += moved.y;
        }
    }

    // --- scrolling ------------------------------------------

    /// Current scroll offset of a scroll container (or the document node for
    /// page scroll).
    pub fn scroll_offset(&self, id: NodeId) -> Point {
        self.inner.borrow().scroll_at(id)
    }

    /// Whether a smooth scroll is moving content under the pointer. Hosts
    /// can wait for the final hover target without waiting for unrelated
    /// animations (such as a looping spinner) to stop.
    pub fn hover_scrolling(&self) -> bool {
        let d = self.inner.borrow();
        let scrolls = &d.animations.scrolls;
        !scrolls.is_empty()
            && ((d.pointer_view.is_none() && scrolls.contains_key(&d.root))
                || self
                    .interaction
                    .hover_chain
                    .iter()
                    .any(|n| scrolls.contains_key(n)))
    }

    /// Scroll `id` by `(dx, dy)` px, clamped to its range, at once - a
    /// smooth scroll of `id` in flight stops (ADR-0101). Returns the applied
    /// delta (0,0 if nothing moved). Only repaints - no reflow.
    pub fn scroll_by(&mut self, id: NodeId, dx: f32, dy: f32) -> Point {
        if !dx.is_finite() || !dy.is_finite() {
            return Point::ZERO;
        }
        let mut d = self.inner.borrow_mut();
        if !d.animations.scrolls.is_empty() {
            d.animations.scrolls.remove(&id);
        }
        let cur = d.scroll_at(id);
        let delta = d.write_scroll(id, Point::new(cur.x + dx, cur.y + dy));
        drop(d);
        if delta != Point::ZERO {
            self.dirty_flag.set(true);
        }
        delta
    }

    /// Scroll `id` by `(dx, dy)` px over the next frames (ADR-0101): from
    /// where it is to where it's headed plus the delta, so repeated
    /// requests add up. Returns the delta it will have moved once there
    /// (clamped to the range).
    pub fn scroll_by_smooth(&mut self, id: NodeId, dx: f32, dy: f32) -> Point {
        if !dx.is_finite() || !dy.is_finite() {
            return Point::ZERO;
        }
        let planned =
            self.inner
                .borrow_mut()
                .smooth_scroll_by(id, dx, dy, animation::SMOOTH_SCROLL_MS);
        if planned != Point::ZERO {
            self.dirty_flag.set(true);
        }
        planned
    }

    /// Whether a mouse wheel's notches ([`wheel_notched`](Self::wheel_notched))
    /// scroll smoothly - on by default; a host turns it off when the
    /// system's animation effects are off (ADR-0111).
    pub fn set_smooth_wheel(&mut self, on: bool) {
        self.inner.borrow_mut().smooth_wheel = on;
    }

    /// Scroll `id` so its offset is `(x, y)` - smoothly or at once
    /// (ADR-0101).
    pub fn scroll_to(&mut self, id: NodeId, x: f32, y: f32, smooth: bool) -> Point {
        let cur = self.scroll_offset(id);
        if smooth {
            self.scroll_by_smooth(id, x - cur.x, y - cur.y)
        } else {
            self.scroll_by(id, x - cur.x, y - cur.y)
        }
    }

    /// Whether scroll container `id` has `scroll-behavior: smooth` - the
    /// page takes `<html>`'s, else `<body>`'s (ADR-0101).
    pub fn scrolls_smoothly(&self, id: NodeId) -> bool {
        self.inner.borrow().scrolls_smoothly(id)
    }

    /// [`scroll_by`](Self::scroll_by) or
    /// [`scroll_by_smooth`](Self::scroll_by_smooth), as the container's
    /// `scroll-behavior` says - for keyboard and in-page navigation scrolls.
    pub fn scroll_by_styled(&mut self, id: NodeId, dx: f32, dy: f32) -> Point {
        if self.scrolls_smoothly(id) {
            self.scroll_by_smooth(id, dx, dy)
        } else {
            self.scroll_by(id, dx, dy)
        }
    }

    /// The nearest scroll container at `p` (document coords) that can move in
    /// `(dx, dy)` - for routing wheel events. Falls back to the page.
    pub fn scroll_target_at(&self, p: Point, dx: f32, dy: f32) -> Option<NodeId> {
        if !p.is_finite() || !dx.is_finite() || !dy.is_finite() {
            return None;
        }
        let d = self.inner.borrow();
        // in a view's window: its own containers, never the page (ADR-0188)
        let view = d.pointer_view.filter(|&v| d.is_view_root(v));
        d.scroll_target_from(d.hit_viewport(p), dx, dy, view)
    }
}

impl DocInner {
    /// The nearest scroll container from `start` up that can move in
    /// `(dx, dy)`, else the page - or, in the view at `view` (ADR-0188),
    /// one up to its root and nothing past it.
    pub(crate) fn scroll_target_from(
        &self,
        start: Option<NodeId>,
        dx: f32,
        dy: f32,
        view: Option<NodeId>,
    ) -> Option<NodeId> {
        let d = self;
        let mut node = start;
        while let Some(n) = node {
            if d.dom.node(n).is_element()
                && let Some(cs) = d.styles.get(&n)
            {
                let scrolls_y = cs.overflow_y.is_scrollable();
                let scrolls_x = cs.overflow_x.is_scrollable();
                let (lo, hi) = d.scroll_bounds(n);
                let cur = d.scroll_at(n);
                let can_y = scrolls_y
                    && dy != 0.0
                    && ((dy > 0.0 && cur.y < hi.y) || (dy < 0.0 && cur.y > lo.y));
                let can_x = scrolls_x
                    && dx != 0.0
                    && ((dx > 0.0 && cur.x < hi.x) || (dx < 0.0 && cur.x > lo.x));
                if can_y || can_x {
                    return Some(n);
                }
            }
            if Some(n) == view {
                return None;
            }
            node = d.dom.parent(n);
        }
        if view.is_some() {
            return None;
        }
        // page scroll fallback
        let range = d.scroll_range(d.root);
        if range.y > 0.0 || range.x > 0.0 {
            Some(d.root)
        } else {
            None
        }
    }
}

impl Document {
    /// Scroll every scroll container between `target` and the page so `target`
    /// is visible - "nearest" alignment (minimal movement; a target above the
    /// port aligns to the start edge, one below to the end edge, one already
    /// visible does not move). Reads current layout, so call after a pump.
    ///
    /// Breathing room comes from CSS: **`scroll-margin`** on the target (an
    /// outset from its border box) and **`scroll-padding`** on any scroll
    /// container (an inset of its scrollport) - they add. `scroll-padding:
    /// auto` (the initial) is `0` for an inner container, but **the body's own
    /// `padding`** for the page scroller (so a Tab to the top lands where the
    /// content actually starts; `body { scroll-padding: 0 }` opts out).
    /// Values are px (`10px`, or `10px 20px` ... `margin`-style, or per-side
    /// `-top` etc.); `%` is unsupported (-> `auto`). Used by Tab / anchor
    /// navigation and hosts.
    pub fn scroll_into_view(&mut self, target: NodeId) {
        self.scroll_into_view_as(target, None);
    }

    /// [`scroll_into_view`](Self::scroll_into_view) smoothly (`Some(true)`),
    /// at once (`Some(false)`), or as each container's `scroll-behavior`
    /// says (`None`) - ADR-0101.
    pub fn scroll_into_view_as(&mut self, target: NodeId, smooth: Option<bool>) {
        // scroll-container chain (inner -> outer, page last), the target rect
        // grown by its `scroll-margin`, all under one borrow.
        let (chain, t_rect) = {
            let d = self.inner.borrow();
            let Some(mut t_rect) = d.layout.get(target).map(|b| b.border_box) else {
                return;
            };
            // `scroll-margin`'s initial is 0 (not `auto`) -> resolve to 0.
            let m = scroll_sides(d.styles.get(&target), ident::SCROLL_MARGIN);
            t_rect = t_rect.inflate(edges_or(m, rwg_geom::Edges::ZERO));
            let mut chain: Vec<NodeId> = Vec::new();
            let mut cur = d.dom.parent(target);
            while let Some(n) = cur {
                if d.dom.node(n).is_element()
                    && let Some(cs) = d.styles.get(&n)
                    && (cs.overflow_x.is_scrollable() || cs.overflow_y.is_scrollable())
                {
                    chain.push(n);
                }
                cur = d.dom.parent(n);
            }
            // the page is the outermost scroller - except for anything in the
            // pinned title strip or a fixed box, which the page scroll never
            // moves (ADR-0059, ADR-0177)
            if !d.is_unscrolled(target) {
                chain.push(d.root);
            }
            (chain, t_rect)
        };

        // `shift` = how far `target` has moved on screen from the inner scrolls
        // applied so far; outer containers see it at `t_rect - shift`.
        let mut shift = Point::ZERO;
        for c in chain {
            let (port, cur) = {
                let d = self.inner.borrow();
                let port = if c == d.root {
                    // page scroller: scrollport = viewport. `scroll-padding` off
                    // `<html>` if it carries any, else `<body>`
                    // (~ `document.scrollingElement`). An `auto` / unset side
                    // falls back to the body's own `padding`.
                    let body = d.body();
                    let html = d.dom.parent(body);
                    let has_sp = |n: &NodeId| {
                        d.styles.get(n).is_some_and(|s| {
                            ["", "-top", "-right", "-bottom", "-left"]
                                .iter()
                                .any(|sfx| s.raw_get(&format!("scroll-padding{sfx}")).is_some())
                        })
                    };
                    let sp_node = html.filter(has_sp).unwrap_or(body);
                    let body_pad = d
                        .layout
                        .get(body)
                        .map(|b| b.padding)
                        .unwrap_or(rwg_geom::Edges::ZERO);
                    let sp = edges_or(
                        scroll_sides(d.styles.get(&sp_node), ident::SCROLL_PADDING),
                        body_pad,
                    );
                    d.page_port().deflate(sp)
                } else {
                    let Some(b) = d.layout.get(c) else { continue };
                    // inner container: `content_box` already excludes its own
                    // padding; `scroll-padding: auto` -> 0 here.
                    let sp = edges_or(
                        scroll_sides(d.styles.get(&c), ident::SCROLL_PADDING),
                        rwg_geom::Edges::ZERO,
                    );
                    b.content_box.deflate(sp)
                };
                (port, d.scroll_at(c))
            };
            let rel_x = (t_rect.x - shift.x) - port.x - cur.x;
            let rel_y = (t_rect.y - shift.y) - port.y - cur.y;
            let dx = scroll_align_delta(rel_x, t_rect.w, port.w);
            let dy = scroll_align_delta(rel_y, t_rect.h, port.h);
            if dx != 0.0 || dy != 0.0 {
                let applied = match smooth {
                    Some(true) => self.scroll_by_smooth(c, dx, dy),
                    Some(false) => self.scroll_by(c, dx, dy),
                    None => self.scroll_by_styled(c, dx, dy),
                };
                shift.x += applied.x;
                shift.y += applied.y;
            }
        }
    }

    /// Resolve a URL fragment (the part after `#`, already percent-decoded) and
    /// scroll it into view. `""` / `"top"` -> the top of the page. An id that
    /// resolves to nothing is a no-op (still "handled" - no navigation).
    /// Returns whether a target element was found.
    pub fn scroll_to_fragment(&mut self, frag: &str) -> bool {
        if frag.is_empty() || frag.eq_ignore_ascii_case("top") {
            let root = self.inner.borrow().root;
            self.scroll_by(root, 0.0, -1.0e9);
            return true;
        }
        let target = self.element_by_id(frag).or_else(|| {
            // legacy `<a name>` anchors
            self.query(&format!("[name={}]", css_quote(frag)))
        });
        match target {
            Some(t) => {
                self.scroll_into_view(t);
                true
            }
            None => false,
        }
    }

    /// Built-in default for an un-prevented `navigate` event (ADR-0034). Logs
    /// it; a host replaces this by adding a `navigate` listener that calls
    /// `preventDefault()` (and does its own routing). `aux` = the activation
    /// was a modified or middle click ("open elsewhere").
    pub(crate) fn navigate_default(&mut self, _link: NodeId, href: &str, aux: bool) {
        let message = if aux {
            format!("navigate -> {href}  (modified/middle click)")
        } else {
            format!("navigate -> {href}")
        };
        self.diagnostics.emit(Diagnostic::new(
            DiagnosticLevel::Info,
            "engine.navigate",
            message,
        ));
    }

    /// Scrollbar geometry of a scroll frame (`document()` for the page), in
    /// document coords, or `None` if it has no bars.
    pub fn scrollbar_geom(&self, id: NodeId) -> Option<rwg_paint::ScrollbarGeom> {
        let d = self.inner.borrow();
        if id == d.root {
            drop(d);
            return self.inner.borrow().page_scrollbar_geom();
        }
        let b = d.layout.get(id)?;
        let cs = d.styles.get(&id)?;
        let (_, _, kind) = rwg_paint::scroll_axes(cs, b);
        if kind == rwg_paint::ScrollbarKind::None {
            return None;
        }
        Some(rwg_paint::scroll_frame_geom(
            b,
            cs,
            rwg_paint::corners_of(cs, b.border_box),
            d.thumb_offset(id),
        ))
    }

    /// Which scrollbar part (if any) is at document point `p`.
    pub fn scrollbar_at(&self, p: Point) -> Option<ScrollbarPart> {
        if !p.is_finite() {
            return None;
        }
        // (node, the page scroll that applies to its box - none inside the
        // pinned title strip, ADR-0059), innermost-first
        let (root, chain) = {
            let d = self.inner.borrow();
            let mut chain = Vec::new();
            let mut n = d.hit_viewport(p);
            while let Some(x) = n {
                if d.dom.node(x).is_element() {
                    chain.push((x, d.page_scroll_for(x)));
                }
                n = d.dom.parent(x);
            }
            (d.root, chain)
        };

        // page bars first (drawn on top, fixed to the viewport); not in a
        // view's window (ADR-0188)
        if self.inner.borrow().pointer_view.is_none()
            && self.bar_shown(root)
            && let Some(g) = self.scrollbar_geom(root)
            && let Some(part) = geom_hit(g, p, root)
        {
            return Some(part);
        }
        // then element scroll frames, innermost-first
        for (n, page) in chain {
            let pe = Point::new(p.x + page.x, p.y + page.y);
            if self.bar_shown(n)
                && let Some(g) = self.scrollbar_geom(n)
                && let Some(part) = geom_hit(g, pe, n)
            {
                return Some(part);
            }
        }
        None
    }

    /// A scroll frame's bars can be hit: reserved ones always, an overlay
    /// one only while it shows (ADR-0100).
    pub(crate) fn bar_shown(&self, n: NodeId) -> bool {
        let d = self.inner.borrow();
        if n == d.root {
            return d.page_bars_reserved() || d.page_bar_alpha() > 0.0;
        }
        let (Some(cs), Some(b)) = (d.styles.get(&n), d.layout.get(n)) else {
            return true;
        };
        rwg_paint::scroll_axes(cs, b).2 != rwg_paint::ScrollbarKind::Overlay
            || cs.rare().overlay_bar_alpha > 0.0
            || cs.inh().scrollbar_reveal == rwg_css::properties::ScrollbarReveal::Always
    }

    /// The pointer moved to `p` (ADR-0105). Holds the overlay bar whose
    /// strip it's on, when that bar's `scrollbar-reveal` shows it there or
    /// it shows already. Shows the `hover` bars of the scrollers it's
    /// over. With a button down (a drag) or the pointer captured, the
    /// held bar stays as it is and nothing new shows.
    pub(crate) fn overlay_bars_follow_pointer(&mut self, p: Point, held: u8) {
        use rwg_css::properties::ScrollbarReveal;
        if held != 0 || self.interaction.pointer_capture.is_some() || !p.is_finite() {
            return;
        }
        // the overlay scroll frames the pointer is over, innermost-first,
        // with the page scroll that applies to each and their mode
        let (root, page, frames) = {
            let d = self.inner.borrow();
            let frames: SmallVec<[(NodeId, Point, ScrollbarReveal); 4]> = self
                .interaction
                .hover_chain
                .iter()
                .filter_map(|&n| {
                    let (cs, b) = (d.styles.get(&n)?, d.layout.get(n)?);
                    (rwg_paint::scroll_axes(cs, b).2 == rwg_paint::ScrollbarKind::Overlay)
                        .then(|| (n, d.page_scroll_for(n), cs.inh().scrollbar_reveal))
                })
                .collect();
            // the page's overlay bar isn't in a view's window (ADR-0188)
            let page = (!d.page_bars_reserved() && d.pointer_view.is_none())
                .then(|| d.styles.get(&d.body()).map(|s| s.inh().scrollbar_reveal))
                .flatten();
            (d.root, page, frames)
        };
        let on_bar = |doc: &Self, n: NodeId, p: Point, reveal: ScrollbarReveal| {
            doc.scrollbar_geom(n)
                .is_some_and(|g| geom_hit(g, p, n).is_some())
                && (reveal != ScrollbarReveal::Scroll || doc.bar_shown(n))
        };
        // the page's bars first (drawn on top, fixed to the viewport)
        let mut hold = page.filter(|&r| on_bar(self, root, p, r)).map(|_| root);
        if hold.is_none() {
            hold = frames
                .iter()
                .find(|&&(n, page, r)| on_bar(self, n, Point::new(p.x + page.x, p.y + page.y), r))
                .map(|&(n, ..)| n);
        }
        let mut d = self.inner.borrow_mut();
        for &(n, _, r) in &frames {
            if r == ScrollbarReveal::Hover {
                d.overlay_bar_reveal(n);
            }
        }
        if page == Some(ScrollbarReveal::Hover) {
            d.overlay_bar_reveal(root);
        }
        d.hold_overlay_bar(hold);
    }

    /// End a thumb drag at the host's button-up position. The release
    /// need not be preceded by a move at the same coordinates.
    pub fn scrollbar_drag_end_at(&mut self, pos: Point) -> bool {
        self.interaction.mouse = pos;
        self.scrollbar_drag_end()
    }

    /// Release thumb capture at the last known position (also on native
    /// capture loss). Restore content hover after committing a pending seek.
    pub fn scrollbar_drag_end(&mut self) -> bool {
        #[cfg(any(feature = "table", feature = "vtree"))]
        self.settle_thumb(true);
        let p = self.interaction.mouse;
        // the drag's end is its `scrollend`, if it moved (ADR-0110)
        let captured = {
            let mut d = self.inner.borrow_mut();
            let now = d.animations.now_or_clock();
            let captured = d.animations.scroll_drag.take();
            if let Some(n) = captured
                && let Some(due) = d.animations.scroll_ends.get_mut(&n)
            {
                *due = now;
                self.dirty_flag.set(true);
            }
            captured.is_some()
        };
        if captured {
            // Native capture can deliver a release outside the viewport.
            let size = {
                let d = self.inner.borrow();
                d.pointer_view
                    .and_then(|root| d.views.iter().find(|v| v.root == root))
                    .map_or(d.viewport, |v| v.size)
            };
            if !(p.x >= 0.0 && p.y >= 0.0 && p.x < size.w && p.y < size.h) {
                return self.pointer_left();
            }
            self.refresh_hover();
        }
        self.overlay_bars_follow_pointer(p, 0);
        self.needs_pump()
    }

    /// Move a scrollbar thumb so its start edge is at `thumb_start` (document
    /// px along the bar's axis). Content follows the thumb by default.
    /// With `scrollbar-drag: deferred`, large virtual tables and trees
    /// update after 120 ms of rest or on release (ADR-0340).
    pub fn scrollbar_drag_to(&mut self, part: ScrollbarPart, thumb_start: f32) {
        if !thumb_start.is_finite() {
            return;
        }
        let Some(g) = self.scrollbar_geom(part.node) else {
            return;
        };
        let d = self.inner.borrow();
        let (lo, hi) = d.scroll_bounds(part.node);
        let style = if part.node == d.root && !d.page_bars_reserved() {
            rwg_paint::ScrollbarStyle::OVERLAY
        } else {
            let node = if part.node == d.root {
                d.body()
            } else {
                part.node
            };
            d.styles
                .get(&node)
                .map(|cs| rwg_paint::ScrollbarStyle::of(cs))
                .unwrap_or(rwg_paint::ScrollbarStyle::OVERLAY)
        };
        drop(d);
        let (start0, travel) = g.thumb_travel(part.axis == SbAxis::Y, style.thumb_block);
        if travel <= 0.0 {
            return;
        }
        // Hosts that first report a drag on motion still get capture.
        if self.inner.borrow().animations.scroll_drag != Some(part.node) {
            self.scrollbar_drag_start(part, self.interaction.mouse);
        }
        let (lo, hi) = match part.axis {
            SbAxis::Y => (lo.y, hi.y),
            SbAxis::X => (lo.x, hi.x),
        };
        let t = ((thumb_start - start0) / travel).clamp(0.0, 1.0);
        let want = lo + t * (hi - lo);
        #[cfg(any(feature = "table", feature = "vtree"))]
        if part.axis == SbAxis::Y {
            let mut d = self.inner.borrow_mut();
            if d.deferred_drag(part.node) && d.supports_deferred_drag(part.node) {
                d.animations.scrolls.remove(&part.node);
                if d.thumb_offset(part.node).y != want {
                    d.animations.thumb = Some(Thumb {
                        node: part.node,
                        y: want,
                        due: d.animations.now_or_clock() + 120.0,
                    });
                    d.overlay_bar_activity(part.node);
                    d.mark_scroll_dirty(part.node);
                    self.dirty_flag.set(true);
                }
                return;
            }
            // A live move supersedes any preview queued before a mode change.
            if d.animations.thumb.is_some_and(|t| t.node == part.node) {
                d.animations.thumb = None;
                d.mark_scroll_dirty(part.node);
                self.dirty_flag.set(true);
            }
        }
        let cur = self.scroll_offset(part.node);
        match part.axis {
            SbAxis::Y => {
                self.scroll_by(part.node, 0.0, want - cur.y);
            }
            SbAxis::X => {
                self.scroll_by(part.node, want - cur.x, 0.0);
            }
        }
    }
}
