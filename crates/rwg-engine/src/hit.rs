//! Scroll geometry and hit-testing. Hit-testing mirrors paint (ADR-0064):
//! paint order, `transform`, `visibility`, `pointer-events` (ADR-0066), with
//! lazily built subtree bounds for pruning.

use super::*;
use rwg_value::names::ident;

const GROUP_SIZE: usize = 128;

pub(super) struct HitBounds {
    rects: NodeMap<Rect>,
    groups: NodeMap<Vec<HitGroup>>,
    structure: u64,
    inputs: u64,
}

/// A contiguous run in the sibling chain. Store the actual extrema so
/// rounding a width back to a right edge cannot reject a valid hit.
struct HitGroup {
    last: NodeId,
    len: usize,
    min: Point,
    max: Point,
}

impl HitGroup {
    fn push(groups: &mut Vec<Self>, dom: &Dom, child: NodeId, rect: Option<Rect>) {
        // Pseudos and filtered children can break the raw sibling chain.
        if let Some(g) = groups.last_mut()
            && g.len < GROUP_SIZE
            && dom.node(child).prev_sibling == Some(g.last)
        {
            g.last = child;
            g.len += 1;
        } else {
            groups.push(Self {
                last: child,
                len: 1,
                min: Point::new(f32::INFINITY, f32::INFINITY),
                max: Point::new(f32::NEG_INFINITY, f32::NEG_INFINITY),
            });
        }
        if let Some(r) = rect {
            let g = groups.last_mut().unwrap();
            g.min.x = g.min.x.min(r.x);
            g.min.y = g.min.y.min(r.y);
            g.max.x = g.max.x.max(r.right());
            g.max.y = g.max.y.max(r.bottom());
        }
    }

    fn contains(&self, p: Point) -> bool {
        p.y >= self.min.y && p.y < self.max.y && p.x >= self.min.x && p.x < self.max.x
    }
}

impl HitBounds {
    /// Gather a few overlapping boxes in reverse document order. On heavy
    /// overlap use the ordinary traversal instead of buffering all siblings.
    fn candidates(&self, dom: &Dom, id: NodeId, p: Point) -> Option<SmallVec<[NodeId; 8]>> {
        let groups = self.groups.get(&id)?;
        // DOM edits may precede the next pump. A same-parent reorder can
        // preserve layout inputs, while e.g. closing details changes only inputs.
        if self.structure != dom.structure_epoch() || self.inputs != dom.layout_inputs_epoch() {
            return None;
        }
        let mut hits = SmallVec::new();
        for g in groups.iter().rev().filter(|g| g.contains(p)) {
            let mut child = Some(g.last);
            for _ in 0..g.len {
                let c = child?;
                if self.rects.get(&c).is_some_and(|r| r.contains(p)) {
                    if hits.len() == hits.capacity() {
                        return None;
                    }
                    hits.push(c);
                }
                child = dom.node(c).prev_sibling;
            }
        }
        Some(hits)
    }
}

impl DocInner {
    pub(crate) fn scroll_at(&self, id: NodeId) -> Point {
        self.scroll.get(&id).copied().unwrap_or(Point::ZERO)
    }

    /// The page scroller's scrollport, in viewport coords: the whole viewport,
    /// minus the pinned chrome `<title>` strip on top (ADR-0059).
    pub(crate) fn page_port(&self) -> Rect {
        let top = self.pinned.map_or(0.0, |(_, h)| h);
        Rect::new(0.0, top, self.viewport.w, (self.viewport.h - top).max(0.0))
    }

    /// The page's bars have room of their own (ADR-0023, ADR-0218), not
    /// overlay ones.
    pub(crate) fn page_bars_reserved(&self) -> bool {
        self.page_sb > 0.5 || self.page_sb_h > 0.5
    }

    /// The page reads right to left - `<html>`'s `direction`, else the
    /// body's: its vertical bar is on the left and it scrolls sideways from
    /// its right edge (ADR-0202).
    pub(crate) fn page_rtl(&self) -> bool {
        self.html_element()
            .or(Some(self.body()))
            .and_then(|n| self.styles.get(&n))
            .is_some_and(|s| s.direction.is_rtl())
    }

    /// The x where the page's scrollport starts: after its vertical bar's
    /// room in a right-to-left page.
    pub(crate) fn page_left(&self) -> f32 {
        if self.page_rtl() { self.page_sb } else { 0.0 }
    }

    /// `n` is in the pinned chrome `<title>` (ADR-0059) or a `position:
    /// fixed` box (ADR-0177): the page scroll doesn't move it.
    pub(crate) fn is_unscrolled(&self, n: NodeId) -> bool {
        !self.unscrolled.is_empty()
            && std::iter::once(n)
                .chain(self.dom.ancestors(n))
                .any(|a| self.unscrolled.contains(&a))
    }

    /// The `position: fixed` boxes, in paint order (ADR-0177).
    pub(crate) fn fixed_boxes(&self) -> &[NodeId] {
        &self.unscrolled[usize::from(self.pinned.is_some())..self.fixed_end]
    }

    /// The page scroll offset that applies to `n`'s box - zero inside the
    /// pinned chrome `<title>` strip (ADR-0059) and fixed boxes (ADR-0177),
    /// the page scroll elsewhere.
    pub(crate) fn page_scroll_for(&self, n: NodeId) -> Point {
        if self.is_unscrolled(n) {
            Point::ZERO
        } else {
            self.scroll_at(self.root)
        }
    }

    /// How far `n`'s box is drawn from its layout (document) position: the
    /// sum of every scroll container ancestor's offset, page scroller
    /// included unless `n` sits in the pinned chrome `<title>` strip
    /// (ADR-0059) or a fixed box (ADR-0177). Subtract it from a
    /// [`LayoutTree`] rect to get viewport coords.
    pub(crate) fn viewport_offset_of(&self, n: NodeId) -> Point {
        viewport_offset(&self.dom, &self.scroll, self.root, &self.unscrolled, n)
    }

    /// Element under viewport point `p` - the pinned chrome `<title>` strip
    /// first, unscrolled (it paints on top of the page, ADR-0059), then the
    /// fixed boxes, topmost first (ADR-0177), then the scrolled page. A
    /// point inside the strip that misses every title box hits nothing (the
    /// page content is clipped out of the strip).
    pub(crate) fn hit_viewport(&self, p: Point) -> Option<NodeId> {
        let hit = self.hit_viewport_box(p)?;
        // a `::before` / `::after` is part of its owner (ADR-0180)
        Some(if self.dom.is_pseudo(hit) {
            self.dom.parent(hit).unwrap_or(hit)
        } else {
            hit
        })
    }

    /// [`Self::hit_viewport`]'s box, a pseudo-element's own included.
    fn hit_viewport_box(&self, p: Point) -> Option<NodeId> {
        // a view's window: its own coordinates, nothing else in it (ADR-0188)
        if let Some(v) = self.pointer_view {
            return self
                .is_view_root(v)
                .then(|| self.hit_recurse(v, p))
                .flatten();
        }
        if let Some((t, h)) = self.pinned {
            if let Some(hit) = self.hit_recurse(t, p) {
                return Some(hit);
            }
            if p.y < h {
                return None;
            }
        }
        // the page bars' room: the page and its fixed boxes are clipped out
        // of it (a horizontal bar's lies over content, ADR-0218)
        let in_room = |at: f32, end: f32, room: f32| room > 0.5 && at >= end - room && at < end;
        // the vertical bar's room: on the left of a right-to-left page
        let v_room = if self.page_rtl() {
            self.page_sb > 0.5 && p.x >= 0.0 && p.x < self.page_sb
        } else {
            in_room(p.x, self.viewport.w, self.page_sb)
        };
        if v_room || in_room(p.y, self.viewport.h, self.page_sb_h) {
            return None;
        }
        for &f in self.fixed_boxes().iter().rev() {
            if let Some(hit) = self.hit_recurse(f, p) {
                return Some(hit);
            }
        }
        let page = self.scroll_at(self.root);
        self.hit_recurse(self.body(), Point::new(p.x + page.x, p.y + page.y))
    }

    /// The lowest and highest scroll offset of `id`: `0 ..= range`, but along
    /// x `-range ..= 0` in a right-to-left box, whose scroll origin is its
    /// right edge (ADR-0202) - as browsers' `scrollLeft`.
    pub(crate) fn scroll_bounds(&self, id: NodeId) -> (Point, Point) {
        let r = self.scroll_range(id);
        let rtl = if id == self.root {
            self.page_rtl()
        } else {
            self.styles.get(&id).is_some_and(|s| s.direction.is_rtl())
        };
        if rtl {
            (Point::new(-r.x, 0.0), Point::new(0.0, r.y))
        } else {
            (Point::ZERO, r)
        }
    }

    /// `p` clamped to `id`'s [`scroll_bounds`](Self::scroll_bounds).
    pub(crate) fn clamp_scroll(&self, id: NodeId, p: Point) -> Point {
        let (lo, hi) = self.scroll_bounds(id);
        Point::new(p.x.clamp(lo.x, hi.x), p.y.clamp(lo.y, hi.y))
    }

    /// max scroll offset for a scroll container
    pub(crate) fn scroll_range(&self, id: NodeId) -> Point {
        if id == self.root {
            // what's left of the viewport by the bars' room (ADR-0218); a
            // right-to-left page's content starts after the left one
            let size = self.layout.root_size;
            return Point::new(
                (size.w - self.page_left() - (self.viewport.w - self.page_sb)).max(0.0),
                (size.h - (self.viewport.h - self.page_sb_h)).max(0.0),
            );
        }
        match self.layout.get(id) {
            Some(b) => Point::new(
                (b.scroll_size.w - b.content_box.w).max(0.0),
                (b.scroll_size.h - b.content_box.h).max(0.0),
            ),
            None => Point::ZERO,
        }
    }

    /// The element under `p` in `id`'s subtree (`p` in `id`'s parent's
    /// coordinates), mirroring paint exactly (`rwg_paint::paint_subtree`):
    /// siblings in reverse paint order - positioned / `z-index` boxes
    /// (`rwg_paint::paints_layered`) last-painted-first, then in-flow boxes in
    /// reverse document order - each box's `transform` undone before testing
    /// it and its subtree, `visibility: hidden` subtrees skipped like paint
    /// skips them. Subtrees whose hit bounds (`hit_bounds`) miss the point
    /// are never entered. For wide parents, exclude whole groups by their
    /// bounds before testing paint order (ADR-0347). Cost depends on scans,
    /// overlapping candidate subtrees and inline fragments; layered siblings
    /// also require a collected, sorted list. There is no depth-only bound.
    /// The first query after invalidation additionally builds all hit bounds
    /// in a post-order tree pass.
    pub(crate) fn hit_recurse(&self, id: NodeId, p: Point) -> Option<NodeId> {
        self.ensure_hit_bounds();
        let bounds = self.hit_bounds.borrow();
        let bounds = bounds.as_ref().expect("just built");
        if !bounds.rects.get(&id).is_some_and(|b| b.contains(p)) {
            return None;
        }
        self.hit_in(bounds, id, p)
    }

    fn hit_in(&self, bounds: &HitBounds, id: NodeId, p: Point) -> Option<NodeId> {
        // `transform` moves the box and everything in it: test in its own
        // (untransformed) space. A singular matrix collapses it - unhittable.
        let p = match self.transform_of(id) {
            Some(m) => m.invert()?.transform_point(p),
            None => p,
        };
        // A clipping container (overflow != visible) clips its subtree to its
        // *content box* (padding box minus the reserved scrollbar gutter). A
        // point outside that - including in the gutter - can't hit descendants,
        // and we must bail *before* applying this container's scroll offset.
        if let Some(cs) = self.styles.get(&id)
            && (cs.overflow_x.is_scroll_frame() || cs.overflow_y.is_scroll_frame())
        {
            match self.layout.get(id) {
                Some(b) if b.content_box.contains(p) => {}
                // still allow hitting the container itself (padding / gutter)
                Some(b) if b.border_box.contains(p) => {
                    return (self.dom.node(id).is_element() && self.is_target(id)).then_some(id);
                }
                _ => return None,
            }
        }

        // children were painted translated by -scroll(id)
        let s = self.scroll_at(id);
        let cp = Point::new(p.x + s.x, p.y + s.y);
        let visit = |c: NodeId| -> Option<NodeId> {
            if !self.dom.node(c).is_element() {
                return None;
            }
            // the pinned title strip and fixed boxes are hit separately,
            // unscrolled (`hit_viewport`, ADR-0059, ADR-0177)
            if self.unscrolled.contains(&c) {
                return None;
            }
            // (`pointer-events: none` is checked where a box would become
            // the target, not here: it's inherited, and a descendant that
            // sets `auto` again is still hit)
            if let Some(cs) = self.styles.get(&c)
                && (cs.display == rwg_css::properties::Display::None
                    || cs.visibility != rwg_css::properties::Visibility::Visible)
            {
                return None;
            }
            if !bounds.rects.get(&c).is_some_and(|b| b.contains(cp)) {
                return None;
            }
            self.hit_in(bounds, c, cp)
        };
        #[cfg(feature = "table")]
        if let Some(rows) = self.table_span_rows.get(&id) {
            for &row in rows.iter().rev() {
                if self.dom.get(row).is_none() {
                    continue;
                }
                if let Some(hit) = visit(row) {
                    let cell = std::iter::once(hit)
                        .chain(self.dom.ancestors(hit))
                        .take_while(|&n| n != row)
                        .find(|&n| self.dom.parent(n) == Some(row));
                    if cell.is_some_and(|n| rwg_paint::table_rowspan(&self.dom, n)) {
                        return Some(hit);
                    }
                }
            }
        }
        // topmost first: the reverse of paint's order (in-flow children in
        // document order, then the layered ones sorted by (z-index, order))
        let layered = |c: NodeId| {
            self.dom.node(c).is_element()
                && self.layout.get(c).is_some()
                && self
                    .styles
                    .get(&c)
                    .is_some_and(|cs| rwg_paint::paints_layered(cs))
        };
        if let Some(mut candidates) = bounds.candidates(&self.dom, id, cp) {
            // Stable ties retain reverse DOM order. Even negative layers
            // paint above in-flow boxes. Read the current style on every hit.
            candidates.sort_by_key(|&c| {
                std::cmp::Reverse(layered(c).then(|| self.styles[&c].rare().z_index.unwrap_or(0)))
            });
            if let Some(hit) = candidates.into_iter().find_map(visit) {
                return Some(hit);
            }
        } else if self.dom.box_children(id).any(layered) {
            let mut layers: Vec<(i32, usize, NodeId)> = self
                .dom
                .box_children(id)
                .enumerate()
                .filter(|&(_, c)| layered(c))
                .map(|(i, c)| {
                    let z = self
                        .styles
                        .get(&c)
                        .and_then(|cs| cs.rare().z_index)
                        .unwrap_or(0);
                    (z, i, c)
                })
                .collect();
            layers.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
            for &(_, _, c) in layers.iter().rev() {
                if let Some(hit) = visit(c) {
                    return Some(hit);
                }
            }
            for c in self.dom.box_children_rev(id).filter(|&c| !layered(c)) {
                if let Some(hit) = visit(c) {
                    return Some(hit);
                }
            }
        } else {
            for c in self.dom.box_children_rev(id) {
                if let Some(hit) = visit(c) {
                    return Some(hit);
                }
            }
        }
        // Inline descendants (`<a>` / `<span>` in a text flow) have no
        // `BoxLayout` - resolve a hit against this block's inline fragments by
        // node identity, so a click on any line of a wrapped inline link lands
        // on the link, not the block.
        if let (Some(il), Some(cb)) = (
            self.layout.inline_of(id),
            self.layout.get(id).map(|b| b.content_box),
        ) {
            #[cfg(feature = "tree")]
            let cb = self.layout.native_rows.get(&id).map_or(cb, |r| r.inner);
            for f in &il.fragments {
                // the rect first: cheaper than the style lookup
                if let Some(n) = f.node
                    && n != id
                    && Rect::new(cb.x + f.rect.x, cb.y + f.rect.y, f.rect.w, f.rect.h).contains(cp)
                    && self.is_target(n)
                {
                    return Some(n);
                }
            }
            // an inline element's padding and border (ADR-0235): its box
            // on the line, inner boxes first
            for b in il.boxes.iter().rev() {
                if b.node != id
                    && Rect::new(cb.x + b.rect.x, cb.y + b.rect.y, b.rect.w, b.rect.h).contains(cp)
                    && self.is_target(b.node)
                {
                    return Some(b.node);
                }
            }
        }
        if self.dom.node(id).is_element()
            && self.is_target(id)
            && let Some(b) = self.layout.get(id)
            && b.border_box.contains(p)
        {
            return Some(id);
        }
        None
    }

    /// Can `id` itself be a hit-test target? Not with `pointer-events: none` -
    /// the point then falls through to whatever is underneath.
    pub(crate) fn is_target(&self, id: NodeId) -> bool {
        // an inert element (ADR-0185) is passed through like
        // `pointer-events: none`; what inherits it is inert too
        self.styles.get(&id).is_none_or(|cs| {
            cs.pointer_events != rwg_css::properties::PointerEvents::None
                && cs.inh().interactivity == rwg_css::properties::Interactivity::Auto
        })
    }

    /// `n` is inert (`interactivity: inert`, ADR-0185): no focus, no hits.
    pub(crate) fn is_inert(&self, n: NodeId) -> bool {
        self.styles
            .get(&n)
            .is_some_and(|cs| cs.inh().interactivity == rwg_css::properties::Interactivity::Inert)
    }

    /// The matrix paint applies to `id`'s box - its sticky offset and its
    /// `transform` (ADR-0174) - if any.
    pub(crate) fn transform_of(&self, id: NodeId) -> Option<rwg_geom::Affine> {
        let cs = self.styles.get(&id)?;
        if cs.raw_get(ident::TRANSFORM).is_none()
            && self.layout.sticky_offset(id) == rwg_geom::Point::ZERO
        {
            return None;
        }
        let bb = self.layout.get(id)?.border_box;
        rwg_paint::box_matrix(cs, &self.layout, id, bb)
    }

    /// Build `hit_bounds` if an invalidation dropped it: one post-order pass
    /// over the tree (see the field's docs). Wide parents also record child
    /// bounds in content coordinates, including inside clips, so scrolling
    /// only changes the query point. The cached map and temporary
    /// traversal stack can grow with the document's node count.
    pub(crate) fn ensure_hit_bounds(&self) {
        if self.hit_bounds.borrow().is_some() {
            return;
        }
        let mut out: NodeMap<Rect> =
            NodeMap::with_capacity_and_hasher(self.styles.len() + 8, Default::default());
        let mut groups = NodeMap::default();
        let mut stack: Vec<(NodeId, bool)> = vec![(self.root, false)];
        while let Some((n, children_done)) = stack.pop() {
            if !children_done {
                stack.push((n, true));
                let start = stack.len();
                for c in self.dom.box_children(n) {
                    if self.dom.node(c).is_element() {
                        stack.push((c, false));
                    }
                }
                let count = stack.len() - start;
                if count >= 2 * GROUP_SIZE {
                    groups.insert(n, Vec::with_capacity(count.div_ceil(GROUP_SIZE)));
                }
                continue;
            }
            let mut b = self.layout.get(n).map(|l| l.border_box);
            let clips = self.styles.get(&n).is_some_and(|cs| {
                cs.overflow_x.is_scroll_frame() || cs.overflow_y.is_scroll_frame()
            });
            let mut runs = groups.get_mut(&n);
            if !clips || runs.is_some() {
                for c in self.dom.box_children(n) {
                    let rect = out.get(&c).copied();
                    if let Some(g) = &mut runs {
                        HitGroup::push(g, &self.dom, c, rect);
                    }
                    if !clips && let Some(cb) = rect {
                        b = Some(b.map_or(cb, |r| r.union(cb)));
                    }
                }
            }
            if let Some(r) = b {
                let r = match self.transform_of(n) {
                    Some(m) => m.transform_rect_bounds(r),
                    None => r,
                };
                out.insert(n, r);
            }
        }
        *self.hit_bounds.borrow_mut() = Some(HitBounds {
            rects: out,
            groups,
            structure: self.dom.structure_epoch(),
            inputs: self.dom.layout_inputs_epoch(),
        });
    }
}

impl Document {
    // --- hit testing ------------------------------------------

    pub fn hit_test(&self, p: Point) -> Option<NodeId> {
        if !p.is_finite() {
            return None;
        }
        self.inner.borrow().hit_viewport(p)
    }

    /// `app-region` at `p` (ADR-0058), for a custom title bar's
    /// `WM_NCHITTEST` - a thin wrapper over [`Self::hit_test`], not a
    /// separate ancestor scan: whatever element ordinary hit-testing already
    /// resolves to at that point is the one whose own `app-region` counts
    /// (`app-region` isn't inherited), which is what lets a plain button
    /// "punch a hole" in a `drag` background for free.
    pub fn hit_test_chrome(&self, p: Point) -> crate::events::ChromeHit {
        use rwg_css::properties::AppRegion;
        let Some(id) = self.hit_test(p) else {
            return crate::events::ChromeHit::Client;
        };
        let region = self
            .inner
            .borrow()
            .styles
            .get(&id)
            .map(|cs| cs.rare().app_region)
            .unwrap_or_default();
        match region {
            AppRegion::None => crate::events::ChromeHit::Client,
            AppRegion::Drag => crate::events::ChromeHit::Drag,
            AppRegion::Minimize => crate::events::ChromeHit::Minimize,
            AppRegion::Maximize => crate::events::ChromeHit::Maximize,
            AppRegion::Close => crate::events::ChromeHit::Close,
        }
    }

    /// The hover tip for the element under the pointer, as of the last
    /// [`pointer_moved`](Self::pointer_moved) (ADR-0060) - the host decides
    /// *when* to show it (a hover delay, hiding on click / key / wheel); the
    /// engine only answers *what* and *for which region*. No second hit-test:
    /// it reuses the hover chain the move already resolved, so polling this
    /// on every pointer move is cheap.
    ///
    /// Walks from the hovered element up through its ancestors. At each
    /// element, its behaviors' [`Behavior::tooltip_at`] answer first, then
    /// its `title` attribute; the first one found wins. As in browsers, a
    /// `title=""` (or a behavior hit with empty text) stops the walk - it
    /// suppresses an ancestor's tip rather than falling through to it.
    ///
    /// An element listening for `tooltiprequest` (ADR-0170) ends the walk
    /// with a tip to resolve: a host calls [`Self::resolve_tooltip`] when it
    /// shows it, and the event runs then, not on every move.
    pub fn tooltip(&self) -> Option<Tooltip> {
        let target = *self.interaction.hover_chain.first()?;
        self.tooltip_from(target, None)
    }

    /// The tip a host shows for `tip` (ADR-0170): `tip` itself, or for one
    /// asking, the `tooltiprequest` event's answer. A listener answering
    /// gives the tip; one calling `preventDefault()` gives none; no answer
    /// falls back to the element's own `title` / `tooltip` / `tooltipid`,
    /// then its ancestors'.
    pub fn resolve_tooltip(&mut self, tip: &Tooltip) -> Option<Tooltip> {
        if !tip.request {
            return Some(tip.clone());
        }
        let owner = tip.key.node;
        let ev = self.dispatch(
            crate::events::Event::new(EventKind::TooltipRequest, owner)
                .no_bubble()
                .with_data(EventData::TooltipRequest(
                    crate::events::TooltipRequestData::default(),
                )),
        );
        self.drain_deferred(ev.default_prevented());
        if ev.default_prevented() {
            return None;
        }
        match ev.data {
            EventData::TooltipRequest(crate::events::TooltipRequestData { html: Some(html) }) => {
                Some(Tooltip {
                    text: String::new(),
                    html: Some(html),
                    request: false,
                    ..tip.clone()
                })
            }
            _ => self.tooltip_from(owner, Some(owner)),
        }
    }

    /// [`Self::tooltip`]'s walk from `start`; `answered` already had its
    /// `tooltiprequest` and isn't asked again.
    pub(crate) fn tooltip_from(&self, start: NodeId, answered: Option<NodeId>) -> Option<Tooltip> {
        let p = self.interaction.mouse;
        let d = self.inner.borrow();
        let mut cur = Some(start);
        while let Some(n) = cur {
            // A mousemove listener can remove the target before the host
            // queries its tooltip, ahead of the next interaction cleanup.
            if !d.dom.get(n)?.is_element() {
                break; // reached the document node
            }
            let off = d.viewport_offset_of(n);
            let to_viewport = |r: Rect| r.translate(Point::new(-off.x, -off.y));
            if let Some(list) = d.behaviors.get(&n) {
                let dp = Point::new(p.x + off.x, p.y + off.y);
                for a in list {
                    if let Some(hit) = a.ctl.tooltip_at(n, dp) {
                        if hit.text.is_empty() {
                            return None;
                        }
                        return Some(Tooltip {
                            text: hit.text,
                            html: None,
                            request: false,
                            region: to_viewport(hit.region),
                            key: TooltipKey::new(n, hit.region),
                        });
                    }
                }
            }
            // `title`, then the HTML ones (ADR-0169); an empty one
            // suppresses any tip inherited from an ancestor
            let tip = |text: String, html: Option<String>| {
                let bb = d.layout.get(n).map(|b| b.border_box).unwrap_or_default();
                Some(Tooltip {
                    text,
                    html,
                    request: false,
                    region: to_viewport(bb),
                    key: TooltipKey::new(n, bb),
                })
            };
            // a listener answers when the tip shows (ADR-0170)
            if answered != Some(n) && self.listens_for_tooltip(&d, n) {
                let bb = d.layout.get(n).map(|b| b.border_box).unwrap_or_default();
                return Some(Tooltip {
                    text: String::new(),
                    html: None,
                    request: true,
                    region: to_viewport(bb),
                    key: TooltipKey::new(n, bb),
                });
            }
            // a view's root titles its window, not a tip; what's around
            // it isn't in that window (ADR-0188)
            let view_root = d.is_view_root(n);
            if !view_root && let Some(text) = d.dom.get_attribute(n, ident::TITLE) {
                if text.is_empty() {
                    return None;
                }
                return tip(text.to_string(), None);
            }
            if let Some(src) = d.dom.get_attribute(n, ident::TOOLTIP) {
                if src.is_empty() {
                    return None;
                }
                return tip(
                    String::new(),
                    Some(format!("<popup role=tooltip>{src}</popup>")),
                );
            }
            if let Some(id) = d.dom.get_attribute(n, ident::TOOLTIPID) {
                let el = d.dom.element_by_id(id)?;
                return tip(String::new(), Some(tooltip_root(&d.dom.outer_html(el))));
            }
            cur = if view_root { None } else { d.dom.parent(n) };
        }
        None
    }

    /// Whether `n` has a `tooltiprequest` listener, native or script.
    pub(crate) fn listens_for_tooltip(&self, d: &DocInner, n: NodeId) -> bool {
        d.listeners.listens(n, EventKind::TooltipRequest) || {
            #[cfg(feature = "script")]
            {
                self.script.as_ref().is_some_and(|s| {
                    s.has_listeners(
                        rwg_dom::node_key(n),
                        EventKind::TooltipRequest.as_str(),
                        false,
                    )
                })
            }
            #[cfg(not(feature = "script"))]
            {
                false
            }
        }
    }

    /// Whether `prefers-color-scheme: dark` currently matches - the value
    /// last given to [`Self::set_dark_mode`]. A host uses it to theme its own
    /// secondary surfaces (a tooltip window, ADR-0060) the same way.
    pub fn dark_mode(&self) -> bool {
        self.inner.borrow().stylist.media.dark
    }
}
