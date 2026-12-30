//! The paint phase: full and incremental (subtree splice, ADR-0028) repaint,
//! the page scrollbar, patching the retained list on a page scroll
//! (ADR-0065), and behavior overlays.

use super::*;
use rwg_value::names::ident;

/// `NodeSpan` owner of the page scrollbar's commands in the display list.
/// Never a DOM node key (those are slotmap keys; this one's index part is
/// past any real arena).
pub(crate) const PAGE_SCROLLBAR_SPAN: u64 = u64::MAX;

/// What [`DocInner::page_scrollbar_paint`] resolved: the page scrollbar's
/// tracks/thumbs (one pair per axis; empty rects are skipped) and colours.
#[derive(Default)]
pub(crate) struct PageScrollbarPaint {
    bars: [(Rect, Rect); 2],
    reserved: bool,
    thumb: rwg_value::Color,
    track: rwg_value::Color,
}

impl PageScrollbarPaint {
    fn draw(&self, canvas: &mut dyn rwg_gfx::Canvas) {
        for &(tr, th) in &self.bars {
            if self.track.a > 0 && !tr.is_empty() {
                let r = (tr.w.min(tr.h) * 0.5).min(2.0);
                canvas.fill_round_rect(tr, rwg_gfx::Corners::uniform(r), self.track);
            }
            if !th.is_empty() {
                let half = th.w.min(th.h) * 0.5;
                let r = if self.reserved { half.min(2.0) } else { half };
                canvas.fill_round_rect(th, rwg_gfx::Corners::uniform(r), self.thumb);
            }
        }
    }
}

/// [`DocInner::viewport_offset_of`] over disjoint field borrows (usable from
/// `repaint_incremental`, which holds `&mut` to other `DocInner` fields).
/// `unscrolled` is [`DocInner::unscrolled`]: a subtree painted apart (the
/// title strip, a fixed box, a view) takes the scroll of what's inside it
/// only - nothing above it moves it, the page scroll included.
pub(crate) fn viewport_offset(
    dom: &Dom,
    scroll: &NodeMap<Point>,
    _root: NodeId,
    unscrolled: &[NodeId],
    n: NodeId,
) -> Point {
    let mut off = Point::ZERO;
    if unscrolled.contains(&n) {
        return off;
    }
    for a in dom.ancestors(n) {
        if let Some(s) = scroll.get(&a) {
            off.x += s.x;
            off.y += s.y;
        }
        if unscrolled.contains(&a) {
            break;
        }
    }
    off
}

impl DocInner {
    // Script components update their DOM and have no native paint hook.
    // A native behavior on the same host still needs the forced repaint.
    pub(crate) fn has_native_paint(&self, id: NodeId) -> bool {
        #[cfg(feature = "script")]
        {
            self.behaviors.get(&id).is_some_and(|list| {
                list.iter()
                    .any(|a| !matches!(a.key, behavior::BehaviorKey::Component(_)))
            })
        }
        #[cfg(not(feature = "script"))]
        self.behaviors.contains_key(&id)
    }

    /// Re-record only a scroll frame's shell, preserving all child commands.
    /// A balanced content transform separates its prefix and suffix. Inline
    /// content, behaviors, sticky boxes and changed command shapes use the
    /// ordinary repaint path. Shares the list's owner lookup with repaint.
    pub(crate) fn patch_element_scroll(&self, list: &mut DisplayList, n: NodeId) -> Option<Rect> {
        use rwg_gfx::DrawCmd;
        if !self.sticky_nodes.is_empty()
            || self.layout.inline_of(n).is_some()
            || self.behaviors.contains_key(&n)
            || self.view_of(n).is_some()
        {
            return None;
        }
        let span = list.span_for_owner(rwg_dom::node_key(n))?;
        let (start, end) = (span.start as usize, span.end as usize);
        let b = self.layout.get(n)?;
        let cs = self.styles.get(&n)?;
        let (x, y, _) = rwg_paint::scroll_axes(cs, b);
        if !(x || y) {
            return None;
        }
        let skip: Vec<_> = self.dom.children(n).collect();
        let fallback = ComputedStyle::initial();
        let mut shell = RecordingCanvas::new(self.viewport);
        rwg_paint::paint_subtree_skipping_with_hooks(
            &mut shell,
            &self.dom,
            &self.layout,
            n,
            |id| self.styles.get(&id).map(|s| &**s).unwrap_or(&fallback),
            |id| self.scroll_at(id),
            self.thumb_hooks(rwg_paint::PaintHooks::new(None)),
            Some(&|url| self.resolve_image(url)),
            &skip,
        );
        let shell = shell.finish();
        let cmds = shell.cmds();
        // The frame's content clip immediately precedes its scroll transform.
        let at = cmds
            .windows(2)
            .position(|w| matches!(w, [DrawCmd::PushClip { .. }, DrawCmd::PushTransform(_)]))?
            + 1;
        if !matches!(cmds.get(at + 1), Some(DrawCmd::PopTransform)) {
            return None;
        }
        let tail = cmds.len() - at - 1;
        if end < start + cmds.len() {
            return None;
        }
        let old = list.cmds();
        for (i, cmd) in cmds[..=at].iter().enumerate() {
            if std::mem::discriminant(old.get(start + i)?) != std::mem::discriminant(cmd) {
                return None;
            }
        }
        for (a, c) in old[end - tail..end].iter().zip(&cmds[at + 1..]) {
            if std::mem::discriminant(a) != std::mem::discriminant(c) {
                return None;
            }
        }
        for (i, cmd) in cmds[..=at].iter().enumerate() {
            list.set_cmd(start + i, cmd.clone());
        }
        for (i, cmd) in cmds[at + 1..].iter().enumerate() {
            list.set_cmd(end - tail + i, cmd.clone());
        }
        let off = self.viewport_offset_of(n);
        Some(
            b.border_box
                .inflate(rwg_paint::ink_overflow(cs))
                .translate(Point::new(-off.x, -off.y)),
        )
    }

    /// An inline element's boxes, one per line it's on, in layout space
    /// (ADR-0235): it has no box of its own, its block's lines have these.
    /// Empty for an element with a box, or not on a line.
    pub(crate) fn inline_box_rects(&self, n: NodeId) -> Vec<Rect> {
        for a in self.dom.ancestors(n) {
            if let (Some(il), Some(bl)) = (self.layout.inline_of(a), self.layout.get(a)) {
                let o = bl.content_box;
                return il
                    .boxes
                    .iter()
                    .filter(|b| b.node == n)
                    .map(|b| Rect::new(o.x + b.rect.x, o.y + b.rect.y, b.rect.w, b.rect.h))
                    .collect();
            }
        }
        Vec::new()
    }

    /// All paint paths hide even a steady caret in an inactive window.
    /// Copy the frame state so incremental paint can borrow the display list.
    pub(crate) fn caret_visibility(&self) -> impl Fn(&ComputedStyle) -> bool + use<> {
        let active = self.window_active;
        let phase = self.caret_phase;
        let system = self.system_caret_blink;
        move |style| active && (phase || behavior::caret_blink_ms(style, system).is_none())
    }

    /// A [`rwg_paint::PaintOverlay`] that lets each element's attached
    /// behaviors paint themselves (a text `<input>`'s value / caret /
    /// selection, ADR-0038).
    pub(crate) fn behavior_overlay(&self) -> impl Fn(&mut dyn rwg_gfx::Canvas, NodeId, Rect) + '_ {
        let behaviors = &self.behaviors;
        let styles = &self.styles;
        let dom = &self.dom;
        let caret_visible = self.caret_visibility();
        move |canvas, id, content_box| {
            #[cfg(feature = "tree")]
            crate::tree::paint_overlay(canvas, dom, &self.trees, id);
            let Some(list) = behaviors.get(&id) else {
                return;
            };
            let Some(style) = styles.get(&id).map(|r| &**r) else {
                return;
            };
            for a in list {
                a.ctl.paint(&mut behavior::BehaviorPaintCtx {
                    canvas: &mut *canvas,
                    dom,
                    node: id,
                    content_box,
                    style,
                    caret_on: caret_visible(style),
                });
            }
        }
    }

    pub(crate) fn repaint(&self) -> (DisplayList, usize) {
        let mut canvas = RecordingCanvas::new(self.viewport);
        let bg = self
            .styles
            .get(&self.body())
            .map(|s| s.background_color)
            .filter(|c| c.a > 0)
            .unwrap_or(rwg_value::Color::WHITE);
        canvas.fill_rect(Rect::new(0.0, 0.0, self.viewport.w, self.viewport.h), bg);

        let body = self.body();
        let styles = &self.styles;
        let scroll = &self.scroll;
        let fallback = ComputedStyle::initial();
        let overlay = self.behavior_overlay();
        let hooks = self.thumb_hooks(rwg_paint::PaintHooks::new(Some(&overlay)));
        #[cfg(feature = "tree")]
        let underlay = |canvas: &mut dyn rwg_gfx::Canvas, id: NodeId, _| {
            crate::tree::paint_underlay(
                canvas,
                &self.dom,
                &self.trees,
                id,
                Some(&|url| self.resolve_image(url)),
            )
        };
        #[cfg(feature = "tree")]
        let hooks = hooks.with_underlay(Some(&underlay));
        let image_of = |url: &str| self.resolve_image(url);

        // page scroll: the root scroller has no CSS `overflow`, so paint applies
        // a whole-tree translate here - always recorded (identity at the top)
        // so a later page scroll only patches its matrix (`patch_page_scroll`)
        let page = scroll.get(&self.root).copied().unwrap_or(Point::ZERO);
        let title = self.pinned.map(|(t, _)| t);
        // keep page content out of the reserved scrollbar gutter and out of
        // the pinned title strip (ADR-0059); fixed boxes too (ADR-0177)
        let port = self.page_port();
        let clip_page = self.page_bars_reserved() || port.y > 0.0;
        if clip_page {
            canvas.push_clip_rect(
                Rect::new(
                    self.page_left(),
                    port.y,
                    port.w - self.page_sb,
                    port.h - self.page_sb_h,
                ),
                rwg_gfx::Corners::uniform(0.0),
            );
        }
        let page_transform_at = canvas.list().len();
        canvas.push_transform(rwg_geom::Affine::translate(-page.x, -page.y));
        let style_of = |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback);
        let scroll_of = |id| scroll.get(&id).copied().unwrap_or(Point::ZERO);
        rwg_paint::paint_subtree_skipping_with_hooks(
            &mut canvas,
            &self.dom,
            &self.layout,
            body,
            style_of,
            scroll_of,
            hooks,
            Some(&image_of),
            &self.unscrolled,
        );
        canvas.pop_transform();
        // fixed boxes: over the page, unscrolled (ADR-0177) - a page scroll
        // patches the transform above and leaves them as they are
        for &f in self.fixed_boxes() {
            rwg_paint::paint_subtree_with_hooks(
                &mut canvas,
                &self.dom,
                &self.layout,
                f,
                style_of,
                scroll_of,
                hooks,
                Some(&image_of),
            );
        }
        if clip_page {
            canvas.pop_clip();
        }

        // page scrollbar - its own span, so a page scroll re-emits just it
        let bar = self.page_scrollbar_paint();
        canvas.enter_node(PAGE_SCROLLBAR_SPAN);
        bar.draw(&mut canvas);
        canvas.leave_node();

        // the pinned chrome `<title>` strip: unscrolled, unclipped, on top
        // (ADR-0059) - its own scroll containers still scroll as usual.
        if let Some(t) = title {
            rwg_paint::paint_subtree_with_hooks(
                &mut canvas,
                &self.dom,
                &self.layout,
                t,
                style_of,
                scroll_of,
                hooks,
                Some(&image_of),
            );
        }
        (canvas.finish(), page_transform_at)
    }

    /// Geometry + colours of the page scrollbar as of now - reserved-gutter
    /// bar fixed to the viewport, or a translucent overlay pill if no gutter
    /// was reserved. Empty when the page doesn't scroll.
    pub(crate) fn page_scrollbar_paint(&self) -> PageScrollbarPaint {
        let Some(g) = self.page_scrollbar_geom() else {
            return PageScrollbarPaint::default();
        };
        let reserved = self.page_bars_reserved();
        let (thumb, track) = self
            .styles
            .get(&self.body())
            .filter(|_| reserved)
            .map(|s| (s.inh().scrollbar_color.0, s.inh().scrollbar_color.1))
            .unwrap_or_else(|| {
                // an overlay pill: shown after a scroll, faded out (ADR-0100)
                let a = self.page_bar_alpha();
                (
                    rwg_value::Color::rgba(0, 0, 0, (100.0 * a).round() as u8),
                    rwg_value::Color::TRANSPARENT,
                )
            });
        // an overlay thumb is thin unless the pointer is on it (ADR-0112)
        let (v_thumb, h_thumb) = if reserved {
            (g.v_thumb, g.h_thumb)
        } else {
            let now = self.animations.now_or_clock();
            let wide = self.animations.page_bar_width.map_or(0.0, |w| w.at(now));
            (
                rwg_paint::overlay_thumb(g.v_thumb, true, wide),
                rwg_paint::overlay_thumb(g.h_thumb, false, wide),
            )
        };
        PageScrollbarPaint {
            bars: [(g.v_track, v_thumb), (g.h_track, h_thumb)],
            reserved,
            thumb,
            track,
        }
    }

    /// Apply a page scroll to the retained `list` in place: rewrite the page
    /// `PushTransform`'s matrix and re-emit the page scrollbar's span. Every
    /// other command stays as recorded - a page scroll moves everything by
    /// the same offset, nothing needs re-recording. `false` (the caller then
    /// repaints) when the list doesn't have the expected shape.
    pub(crate) fn patch_page_scroll(&mut self, list: &mut DisplayList) -> bool {
        let Some(at) = self.page_transform_at else {
            return false;
        };
        if !matches!(
            list.cmds().get(at),
            Some(rwg_gfx::DrawCmd::PushTransform(_))
        ) {
            return false;
        }
        let Some(span) = list
            .spans()
            .iter()
            // Only the pinned title is painted after the page scrollbar.
            .rfind(|s| s.owner == PAGE_SCROLLBAR_SPAN)
            .copied()
        else {
            return false;
        };
        let page = self.scroll_at(self.root);
        list.set_cmd(
            at,
            rwg_gfx::DrawCmd::PushTransform(rwg_geom::Affine::translate(-page.x, -page.y)),
        );
        let bar = self.page_scrollbar_paint();
        self.paint_scratch.reset(self.viewport);
        self.paint_scratch.enter_node(PAGE_SCROLLBAR_SPAN);
        bar.draw(&mut self.paint_scratch);
        self.paint_scratch.leave_node();
        let sub = self.paint_scratch.list();
        list.splice_subtree(
            span.start as usize..span.end as usize,
            sub.cmds(),
            sub.spans(),
        );
        true
    }

    /// What a scoped restyle of `roots` has to repaint (ADR-0173): the
    /// topmost of the elements whose style `changed`, and a root carrying a
    /// native control, which may paint from its state alone (a checkbox's
    /// mark) with no style of its own to change. A root whose style didn't
    /// change isn't repainted for its descendants' sake: the pointer
    /// entering the page puts `:hover` on `<html>` and `<body>`, and
    /// repainting from `<html>` is repainting everything.
    ///
    /// `changed` comes in as the changed elements and leaves as the roots,
    /// in place; `true` when a control root joined with no style change of
    /// its own (it forces a paint).
    pub(crate) fn repaint_roots(&self, roots: &[NodeId], changed: &mut Vec<NodeId>) -> bool {
        let mut forced = false;
        for &r in roots {
            if self.has_native_paint(r)
                && !changed.contains(&r)
                && !self.dom.ancestors(r).any(|a| changed.contains(&a))
            {
                crate::frame_mark!("forced", rwg_dom::node_key(r), 0, 0, 0);
                changed.push(r);
                forced = true;
            }
        }
        // an ancestor changed too: its repaint covers this one. A hover
        // changes a few elements -- a scan; a mass change gets a set.
        if changed.len() > 16 {
            let set: rwg_dom::NodeSet = changed.iter().copied().collect();
            changed.retain(|&n| !self.dom.ancestors(n).any(|a| set.contains(&a)));
        } else {
            let mut keep = [true; 16];
            for (i, &n) in changed.iter().enumerate() {
                keep[i] = !self.dom.ancestors(n).any(|a| changed.contains(&a));
            }
            let mut i = 0;
            changed.retain(|_| {
                i += 1;
                keep[i - 1]
            });
        }
        forced
    }

    /// Patch `list` in place for a **paint-only** change confined to `roots`
    /// (the subtrees the staged restyle touched), instead of rebuilding the
    /// whole thing in [`repaint`](Self::repaint). Returns the damage rect (union
    /// of the changed boxes) on success, `None` to fall back to a full repaint.
    ///
    /// **Why:** `:hover`, a class toggle, a focus ring - anything paint-only -
    /// fires on every pointer-move over a list. A full [`repaint`] re-walks the
    /// whole box tree and reallocates every `DrawCmd` each of those frames:
    /// milliseconds of CPU and megabytes of transient allocation while the mouse
    /// moves, i.e. battery. This re-emits only the box that changed and splices
    /// it into the retained list (see `rwg_gfx::NodeSpan` / ADR-0028). Safe for
    /// any subtree: `rwg_paint` reorders positioned / z-indexed boxes only among
    /// direct siblings, so a box's command span is always contiguous and
    /// balanced regardless of positioning.
    pub(crate) fn repaint_incremental(
        &mut self,
        list: &mut DisplayList,
        roots: &[NodeId],
    ) -> Option<Rect> {
        if list.spans().is_empty() {
            return None; // last full paint predates spans, or nothing painted
        }
        #[cfg(feature = "table")]
        if roots.iter().any(|&r| {
            self.dom
                .child_elements(r)
                .any(|c| rwg_paint::table_rowspan(&self.dom, c))
        }) {
            // A spanning cell's retained span follows its sibling rows.
            return None;
        }
        // An inline element has no span of its own: its block's lines paint
        // it, so its block repaints (ADR-0235) - the nearest ancestor with a
        // span. One under another root goes: that root repaints it.
        let has_span = |n: NodeId| list.span_for_owner(rwg_dom::node_key(n)).is_some();
        let lifted: Vec<NodeId>;
        let roots = if roots
            .iter()
            .any(|&r| self.dom.node(r).is_element() && !has_span(r))
        {
            let mut up = Vec::with_capacity(roots.len());
            for &r in roots {
                let owner = std::iter::once(r)
                    .chain(self.dom.ancestors(r))
                    .find(|&a| self.dom.node(a).is_element() && has_span(a))?;
                if !up.contains(&owner) {
                    up.push(owner);
                }
            }
            let nested = |n: NodeId| self.dom.ancestors(n).any(|a| up.contains(&a));
            lifted = up.iter().copied().filter(|&n| !nested(n)).collect();
            &lifted[..]
        } else {
            roots
        };
        // The pinned chrome `<title>` strip and fixed boxes are painted in
        // their own passes, outside `<body>`'s span (ADR-0059, ADR-0177): a
        // root that's a strict ancestor of one (`body:window-inactive
        // .titlebar` restyles from `<body>`) re-emits with it skipped, so it
        // needs its own re-emit too.
        let under_root = |t: &NodeId| {
            !roots.contains(t)
                && roots
                    .iter()
                    .any(|&r| self.dom.ancestors(*t).any(|a| a == r))
        };
        let with_apart: Vec<NodeId>;
        // (a view's root isn't in this list at all, ADR-0188)
        let apart = &self.unscrolled[..self.fixed_end];
        let roots = if apart.iter().any(under_root) {
            let extra = apart.iter().copied().filter(under_root);
            with_apart = roots.iter().copied().chain(extra).collect();
            &with_apart[..]
        } else {
            roots
        };
        // Pre-check every root has a span before mutating anything.
        for &root in roots {
            if !self.dom.node(root).is_element() {
                return None;
            }
            let key = rwg_dom::node_key(root);
            list.span_for_owner(key)?;
        }

        #[cfg(any(feature = "table", feature = "vtree"))]
        let thumb = self.animations.thumb.map(|t| (t.node, t.y));
        let caret_visible = self.caret_visibility();
        let DocInner {
            dom,
            styles,
            scroll,
            layout,
            viewport,
            root: doc_root,
            unscrolled,
            paint_scratch,
            behaviors,
            #[cfg(feature = "tree")]
            trees,
            doc_id,
            stale_ink,
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            image_animations,
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            animations,
            ..
        } = self;
        // reborrow shared so the paint closures stay `Fn`
        let (dom, styles, scroll, behaviors) = (&*dom, &*styles, &*scroll, &*behaviors);
        // the host, not `DocInner::resolve_image` - that takes `&self`,
        // which would need the *whole* struct and conflict with the disjoint
        // field borrows just above
        let doc_id = *doc_id;
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        let image_of = |url: &str| image_animations.resolve(doc_id, url, animations.now);
        #[cfg(not(any(feature = "animated-gif", feature = "animated-webp")))]
        let image_of = |url: &str| crate::host::resolve_image(doc_id, url);
        let overlay = |canvas: &mut dyn rwg_gfx::Canvas, id: NodeId, content_box: Rect| {
            #[cfg(feature = "tree")]
            crate::tree::paint_overlay(canvas, dom, trees, id);
            let Some(bl) = behaviors.get(&id) else { return };
            let Some(style) = styles.get(&id).map(|r| &**r) else {
                return;
            };
            for a in bl {
                a.ctl.paint(&mut behavior::BehaviorPaintCtx {
                    canvas: &mut *canvas,
                    dom,
                    node: id,
                    content_box,
                    style,
                    caret_on: caret_visible(style),
                });
            }
        };
        let hooks = rwg_paint::PaintHooks::new(Some(&overlay));
        #[cfg(any(feature = "table", feature = "vtree"))]
        let hooks = hooks.with_thumb(thumb);
        #[cfg(feature = "tree")]
        let underlay = |canvas: &mut dyn rwg_gfx::Canvas, id: NodeId, _| {
            crate::tree::paint_underlay(canvas, dom, trees, id, Some(&image_of))
        };
        #[cfg(feature = "tree")]
        let hooks = hooks.with_underlay(Some(&underlay));
        let fallback = ComputedStyle::initial();
        let mut damage: Option<Rect> = None;
        for &root in roots {
            let key = rwg_dom::node_key(root);
            let span = *list.span_for_owner(key)?;
            let bbox = layout.get(root).map(|b| b.border_box);

            // pooled recorder - no per-frame allocation
            paint_scratch.reset(*viewport);
            rwg_paint::paint_subtree_skipping_with_hooks(
                paint_scratch,
                dom,
                layout,
                root,
                |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback),
                |id| scroll.get(&id).copied().unwrap_or(Point::ZERO),
                hooks,
                Some(&image_of),
                unscrolled,
            );
            let sub = paint_scratch.list();
            crate::frame_mark!("splice", sub.len(), sub.spans().len(), span.start, span.end);
            list.splice_subtree(
                span.start as usize..span.end as usize,
                sub.cmds(),
                sub.spans(),
            );

            if let Some(b) = bbox {
                // `damage` is what a window backend `InvalidateRect`s. Two
                // corrections vs the raw `border_box`:
                //  * viewport space - subtract every scroll ancestor's offset
                //    (page scroller included, unless inside the pinned title
                //    strip or a fixed box - ADR-0059, ADR-0177), so a change
                //    inside a scrolled
                //    `overflow:auto` list invalidates the right pixels;
                //  * ink overflow - grow by an outset `box-shadow`'s reach, so
                //    a shadow that changes with the box (faded under `opacity`)
                //    doesn't ghost outside the invalidated region.
                let off = viewport_offset(dom, scroll, *doc_root, unscrolled, root);
                // Start from the root's own border box + ink overflow, then
                // union in every painted descendant's box-shadow ink. A `:hover`
                // matches the target *and its ancestors*, so the coalesced
                // restyle root is often an ancestor (`.row`) of the box whose
                // shadow actually changed (`.card`) - and that shadow paints
                // below the ancestor's border box. Without this the faded
                // shadow strip under an `opacity` hover never gets invalidated
                // and ghosts.
                let root_cs = styles.get(&root).map(|r| &**r).unwrap_or(&fallback);
                let mut ink = b.inflate(rwg_paint::ink_overflow(root_cs));
                // a list item's marker paints outside its box (ADR-0172)
                if let Some(m) = layout.marker_of(root) {
                    ink = ink.union(m.rect);
                }
                // the root's transform moves all of it (ADR-0095)
                let moved = rwg_paint::box_matrix(root_cs, layout, root, b);
                // an inline element's shadow past its boxes on the lines
                // (ADR-0235)
                let inline_ink = |x: NodeId, ink: &mut Rect| {
                    let (Some(il), Some(xb)) = (layout.inline_of(x), layout.get(x)) else {
                        return;
                    };
                    let o = xb.content_box;
                    for ib in &il.boxes {
                        let Some(cs) = styles.get(&ib.node) else {
                            continue;
                        };
                        let over = rwg_paint::ink_overflow(cs);
                        if over != rwg_geom::Edges::ZERO {
                            let r =
                                Rect::new(o.x + ib.rect.x, o.y + ib.rect.y, ib.rect.w, ib.rect.h);
                            *ink = ink.union(r.inflate(over));
                        }
                    }
                };
                inline_ink(root, &mut ink);
                for d in dom.descendants_iter(root) {
                    inline_ink(d, &mut ink);
                    if !dom.node(d).is_element() {
                        continue;
                    }
                    let Some(cs) = styles.get(&d) else { continue };
                    // a shadow / ring past its box, or a transform moving it
                    // (ADR-0095)
                    if (rwg_paint::ink_overflow(cs) != rwg_geom::Edges::ZERO
                        || cs.raw_get(ident::TRANSFORM).is_some())
                        && let Some(db) = layout.get(d).map(|x| x.border_box)
                    {
                        ink = ink.union(rwg_paint::ink_bounds(cs, db));
                    }
                    if let Some(m) = layout.marker_of(d) {
                        ink = ink.union(m.rect);
                    }
                    // a stuck box paints where its offset moved it (ADR-0174)
                    let stuck = layout.sticky_offset(d);
                    if stuck != Point::ZERO
                        && let Some(db) = layout.get(d).map(|x| x.border_box)
                    {
                        ink = ink.union(db.translate(stuck));
                    }
                }
                // a `::before` / `::after` may be placed outside its owner
                // (ADR-0180)
                if dom.has_pseudos() {
                    for d in std::iter::once(root).chain(dom.descendants_iter(root)) {
                        for w in [rwg_dom::Pseudo::Before, rwg_dom::Pseudo::After] {
                            if let Some(pb) = dom.pseudo(d, w).and_then(|p| layout.get(p)) {
                                ink = ink.union(pb.border_box);
                            }
                        }
                    }
                }
                if let Some(m) = moved {
                    ink = rwg_paint::transformed_bounds(m, ink);
                }
                // and so does a stuck ancestor: a button in a toolbar stuck
                // to the page repaints where the toolbar is (ADR-0174)
                if layout.has_sticky() {
                    for a in dom.ancestors(root) {
                        ink = ink.translate(layout.sticky_offset(a));
                    }
                }
                let b = ink.translate(Point::new(-off.x, -off.y));
                damage = Some(damage.map_or(b, |d: Rect| d.union(b)));
            }
        }
        // where restyled boxes painted before (`DocInner::stale_ink`)
        for (n, r) in stale_ink.drain(..) {
            if dom.get(n).is_some() {
                let off = viewport_offset(dom, scroll, *doc_root, unscrolled, n);
                let r = r.translate(Point::new(-off.x, -off.y));
                damage = Some(damage.map_or(r, |d: Rect| d.union(r)));
            }
        }
        damage
    }

    /// Scrollbar geometry for the page scroller, or `None` if the page fits.
    pub(crate) fn page_scrollbar_geom(&self) -> Option<rwg_paint::ScrollbarGeom> {
        let range = self.scroll_range(self.root);
        let (ox, oy) = (range.x > 0.5, range.y > 0.5);
        if !ox && !oy {
            return None;
        }
        // the scrollport, below the pinned title strip if any (ADR-0059);
        // `root_size` counts that strip, the scrollable content doesn't.
        let inner = self.page_port();
        let client = Size::new(
            (self.viewport.w - self.page_sb).max(0.0),
            (self.viewport.h - self.page_sb_h - inner.y).max(0.0),
        );
        let content = Size::new(client.w + range.x, client.h + range.y);
        // reserved bar in the gutter carved out by `relayout`; fall back to an
        // overlay if for some reason no gutter was reserved (e.g. viewport too
        // narrow). Page bar runs the full viewport height (`ends: 0`), no radius.
        let (kind, sb) = if self.page_bars_reserved() {
            let base = self
                .styles
                .get(&self.body())
                .map(|s| rwg_paint::ScrollbarStyle::of(s))
                .unwrap_or(rwg_paint::ScrollbarStyle::OVERLAY);
            (
                rwg_paint::ScrollbarKind::Reserved,
                rwg_paint::ScrollbarStyle {
                    ends: Some(0.0),
                    // a right-to-left page's gutter is on the left
                    // (`relayout`, ADR-0202)
                    rtl: self.page_rtl(),
                    ..base
                },
            )
        } else {
            (
                rwg_paint::ScrollbarKind::Overlay,
                rwg_paint::ScrollbarStyle {
                    rtl: self.page_rtl(),
                    ..rwg_paint::ScrollbarStyle::OVERLAY
                },
            )
        };
        let (v, h, _) = rwg_paint::scroll_frame_tracks(inner, &sb, 0.0, ox, oy, kind);
        Some(rwg_paint::scrollbar_geom(
            v,
            h,
            content,
            client,
            self.thumb_offset(self.root),
            &sb,
        ))
    }
}
