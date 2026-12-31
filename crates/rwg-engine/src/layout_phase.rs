//! The layout phase: laying out `<body>` (and the pinned chrome title strip,
//! ADR-0059, and `position: fixed` boxes, ADR-0177) through `rwg-layout`,
//! plus the text-measure adapter.

use super::*;

pub(crate) struct MeasureAdapter<'a>(
    pub(crate) &'a mut dyn TextMeasure,
    /// the document's remembered label widths
    pub(crate) &'a LabelWidths,
);

/// A label and the font it's set in: what its width depends on.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct LabelKey {
    backend: Option<u64>,
    text: Box<str>,
    family: byteyarn::Yarn,
    size: u32,
    weight: u16,
    italic: bool,
    spacing: u32,
}

/// Labels' widths measured once: a `<select>` measures all its options on
/// every layout (ADR-0224), and a long list would make a new text layout
/// for each. Forgotten with the page, and all at once past
/// [`LabelWidths::MAX`].
#[derive(Default)]
pub(crate) struct LabelWidths(RefCell<HashMap<LabelKey, f32>>);

impl LabelWidths {
    const MAX: usize = 4096;

    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

impl rwg_layout::FontMetricsProvider for MeasureAdapter<'_> {
    fn font_metrics(&mut self, style: &ComputedStyle) -> rwg_layout::FontMetrics {
        self.0.font_metrics(style)
    }
}

impl rwg_layout::TextShaper for MeasureAdapter<'_> {
    fn cache_shaping(&self) -> bool {
        self.0.cache_shaping()
    }
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> rwg_layout::Shaped {
        self.0.shape(text, style)
    }
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> rwg_layout::Shaped {
        self.0.shape_dir(text, style, rtl)
    }
    fn shape_override(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        rtl: bool,
    ) -> rwg_layout::Shaped {
        self.0.shape_override(text, style, rtl)
    }
    fn bidi_levels(&mut self, text: &str, rtl: Option<bool>) -> Vec<u8> {
        self.0.bidi_levels(text, rtl)
    }
}

impl TextMeasure for MeasureAdapter<'_> {
    fn layout_cache_key(&self) -> Option<u64> {
        self.0.layout_cache_key()
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        self.0.measure(text, style, avail)
    }
    fn label_width(&mut self, text: &str, style: &ComputedStyle) -> f32 {
        let key = LabelKey {
            backend: self.0.layout_cache_key(),
            text: text.into(),
            family: style.font_family.clone(),
            size: style.font_size.to_bits(),
            weight: style.font_weight,
            italic: style.font_style != rwg_css::properties::FontStyle::Normal,
            spacing: style.inh().letter_spacing.to_bits(),
        };
        if let Some(&w) = self.1.0.borrow().get(&key) {
            return w;
        }
        let w = self.0.label_width(text, style);
        let mut cache = self.1.0.borrow_mut();
        if cache.len() >= LabelWidths::MAX {
            cache.clear();
        }
        cache.insert(key, w);
        w
    }
}

impl DocInner {
    /// The page's `scrollbar-gutter`: `<html>`'s if it sets one, else
    /// `<body>`'s (ADR-0088) - the way `scroll-padding` is read for the page.
    pub(crate) fn page_scrollbar_gutter(&self) -> rwg_css::properties::ScrollbarGutter {
        use rwg_css::properties::ScrollbarGutter as Mode;
        let of = |n: Option<NodeId>| {
            n.and_then(|n| self.styles.get(&n))
                .map_or(Mode::Auto, |s| s.rare().scrollbar_gutter)
        };
        match of(self.html_element()) {
            Mode::Auto => of(Some(self.body())),
            m => m,
        }
    }

    /// Lay out the subtree at `root` into a `vp` viewport. `hide`, if given,
    /// is laid out as `display: none` - the pinned chrome `<title>` when
    /// laying out `<body>`'s scrolling content around it (ADR-0059). So is
    /// every `position: fixed` box below `root`, which joins `fixed` to be
    /// laid out on its own (ADR-0177) - unless an ancestor contains it
    /// ([`ComputedStyle::contains_fixed`]). `positioned`: `root` is such a box,
    /// placed in a `vp` containing block.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn layout_at(
        &self,
        root: NodeId,
        vp: Size,
        measure: &mut dyn TextMeasure,
        page_gutter_style: Option<&ComputedStyle>,
        hide: Option<NodeId>,
        fixed: &RefCell<Vec<NodeId>>,
        positioned: bool,
    ) -> LayoutTree {
        // the last layout's decision starts this one (ADR-0086); the page's
        // `scrollbar-gutter` is `<html>`'s, else `<body>`'s (ADR-0088)
        let page_gutter = page_gutter_style.map(|style| rwg_layout::PageGutter {
            style,
            reserved_last_time: self.page_sb > 0.5,
            reserved_h_last_time: self.page_sb_h > 0.5,
            rtl: self.page_rtl(),
            mode: self.page_scrollbar_gutter(),
        });
        let styles = &self.styles;
        let fallback = ComputedStyle::initial();
        // built on first use: most layouts hide nothing
        let hidden = std::cell::OnceCell::new();
        let hidden = || {
            hidden.get_or_init(|| ComputedStyle {
                display: rwg_css::properties::Display::None,
                ..ComputedStyle::initial()
            })
        };
        let style_of = |id: NodeId| {
            // a view's element is laid out on its own, at its window's size
            // (ADR-0188)
            if Some(id) == hide || (id != root && self.is_view_root(id)) {
                return hidden();
            }
            let s = styles.get(&id).map(|r| &**r).unwrap_or(&fallback);
            // in an ancestor that contains it (a `transform`, ...) it stays
            // in the page, positioned as an absolute box (ADR-0177)
            if s.position == rwg_css::properties::Position::Fixed
                && s.display != rwg_css::properties::Display::None
                && id != root
                && !self
                    .dom
                    .ancestors(id)
                    .any(|a| styles.get(&a).is_some_and(|a| a.contains_fixed()))
            {
                let mut f = fixed.borrow_mut();
                if !f.contains(&id) {
                    f.push(id);
                }
                return hidden();
            }
            s
        };
        // `<img>` intrinsic sizing (ADR-0042 follow-up): same per-URL decode
        // cache paint uses, so an `<img src>` already resolved for painting
        // costs nothing extra here, and a first-ever ask kicks off the same
        // load paint would have anyway.
        let natural_size_of = |url: &str| {
            self.natural_image(url)
                .map(|h| Size::new(h.0.width as f32, h.0.height as f32))
        };
        // ADR-0054: `cq*` units / `@container` resolve against the nearest
        // `container-type` ancestor's box *as of the previous* `relayout`
        // (`self.container_boxes`, updated below once this pass finishes) -
        // never this pass's own not-yet-computed sizes. Skipping the lookup
        // closure entirely (plain `layout_subtree`) when the feature isn't
        // used keeps that document's layout identical to before ADR-0054.
        if positioned {
            let containers = self
                .stylist
                .has_container_queries()
                .then_some(&self.container_boxes);
            rwg_layout::layout_positioned(
                &self.dom,
                root,
                vp,
                style_of,
                MeasureAdapter(measure, &self.label_widths),
                Some(&natural_size_of),
                |id| containers.and_then(|c| c.get(&id).copied()),
            )
        } else if self.stylist.has_container_queries() {
            let container_boxes = &self.container_boxes;
            rwg_layout::layout_subtree_with_containers(
                &self.dom,
                root,
                vp,
                style_of,
                MeasureAdapter(measure, &self.label_widths),
                page_gutter,
                Some(&natural_size_of),
                |id| container_boxes.get(&id).copied(),
            )
        } else if page_gutter.is_some()
            && self.views.is_empty()
            && !self
                .styles
                .values()
                .any(|s| s.position == rwg_css::properties::Position::Fixed)
        {
            rwg_layout::layout_subtree_cached(
                &self.dom,
                root,
                vp,
                style_of,
                MeasureAdapter(measure, &self.label_widths),
                page_gutter,
                Some(&natural_size_of),
                &mut self.layout_cache.borrow_mut(),
            )
        } else {
            rwg_layout::layout_subtree(
                &self.dom,
                root,
                vp,
                style_of,
                MeasureAdapter(measure, &self.label_widths),
                page_gutter,
                Some(&natural_size_of),
            )
        }
    }

    /// Lay out `<body>`, plus - with a custom-chrome `<title>` - that strip on
    /// its own, pinned to the top of the viewport (ADR-0059): the title is
    /// laid out first at the full viewport width (a page gutter never narrows
    /// it), then `<body>`'s remaining content (title hidden) into the
    /// viewport *below* it and shifted down by the strip's height, so the
    /// page scrollbar's overflow test, `height: 100%` and the reserved gutter
    /// all see only the area the page can actually scroll. Then each
    /// `position: fixed` box on its own, in the page's scrollport (ADR-0177),
    /// and each view at its window's size, from its origin (ADR-0188).
    /// Sets `self.pinned`, `self.unscrolled` and `self.fixed_end`.
    pub(crate) fn layout_document(
        &mut self,
        measure: &mut dyn TextMeasure,
        page_style: &ComputedStyle,
    ) -> LayoutTree {
        let fixed = RefCell::new(Vec::new());
        let mut layout = self.layout_page(measure, page_style, &fixed);
        self.unscrolled.clear();
        self.unscrolled.extend(self.pinned.map(|(t, _)| t));
        if !fixed.borrow().is_empty() {
            self.layout_fixed(measure, &mut layout, fixed);
        }
        self.fixed_end = self.unscrolled.len();
        for view in &self.views {
            layout.absorb(self.layout_view(view, measure));
            self.unscrolled.push(view.root);
        }
        layout
    }

    fn layout_view(&self, view: &crate::views::View, measure: &mut dyn TextMeasure) -> LayoutTree {
        let (root, size) = (view.root, view.size);
        // Fixed descendants in a separate window are not modelled.
        let ignored = RefCell::new(Vec::new());
        let mut tree = self.layout_at(root, size, measure, None, None, &ignored, false);
        if view.surface_frame {
            tree.fit_surface_frame(root, size);
            if self.tip == Some(root)
                && let Some(content) = self
                    .dom
                    .children(root)
                    .find(|&n| self.dom.node(n).is_element())
            {
                tree.fit_surface_frame(content, size);
            }
        }
        tree
    }

    // Only the native surface changed. Its root is excluded from page
    // flow. Nested windows have independent boxes in the same subtree.
    pub(crate) fn resize_views(&mut self, measure: &mut dyn TextMeasure, dirty: &mut Vec<NodeId>) {
        for view in self.views.iter().filter(|v| v.resized) {
            let root = view.root;
            let tree = self.layout_view(view, measure);
            self.layout
                .remove_nodes(std::iter::once(root).chain(self.dom.descendants_iter(root)));
            self.layout.absorb(tree);
            dirty.push(root);
        }
        self.finish_layout(measure);
    }

    /// Lay out the `fixed` boxes [`Self::layout_page`] hid, each on its own
    /// in the page's scrollport (ADR-0177), into `layout`; they join
    /// `self.unscrolled` in paint order.
    fn layout_fixed(
        &mut self,
        measure: &mut dyn TextMeasure,
        layout: &mut LayoutTree,
        fixed: RefCell<Vec<NodeId>>,
    ) {
        // the viewport less the title strip and the page scrollbars' room
        // (ADR-0218), the vertical one's on the left of a right-to-left page
        let top = self.pinned.map_or(0.0, |(_, h)| h);
        let left = if self.page_rtl() {
            layout.page_gutter
        } else {
            0.0
        };
        let port = Size::new(
            (self.viewport.w - layout.page_gutter).max(0.0),
            (self.viewport.h - top - layout.page_gutter_h).max(0.0),
        );
        // a fixed box inside a fixed box joins the list as its outer one is
        // laid out
        let mut i = 0;
        loop {
            let Some(f) = fixed.borrow().get(i).copied() else {
                break;
            };
            i += 1;
            let mut tree = self.layout_at(f, port, measure, None, None, &fixed, true);
            tree.translate(left, top);
            layout.absorb(tree);
        }
        let mut fixed = fixed.into_inner();
        // painted over each other by `z-index`, then document order
        let z = |f: NodeId| self.styles.get(&f).and_then(|s| s.rare().z_index);
        fixed.sort_by(|&a, &b| {
            z(a).unwrap_or(0)
                .cmp(&z(b).unwrap_or(0))
                .then_with(|| self.dom.cmp_document_order(a, b))
        });
        self.unscrolled.extend(fixed);
    }

    /// [`Self::layout_document`] without the fixed boxes: `<body>` and the
    /// title strip. The fixed boxes it hides join `fixed`.
    fn layout_page(
        &mut self,
        measure: &mut dyn TextMeasure,
        page_style: &ComputedStyle,
        fixed: &RefCell<Vec<NodeId>>,
    ) -> LayoutTree {
        let body = self.body();
        let title = self.chrome_title.filter(|t| {
            *t != body
                && self
                    .styles
                    .get(t)
                    .is_some_and(|s| s.display != rwg_css::properties::Display::None)
        });
        // The pinned strip is laid out separately. The cached body sees
        // the same hidden title on every pass until its identity changes.
        if self.pinned.map(|(id, _)| id) != title {
            self.layout_cache.get_mut().clear();
        }
        let Some(t) = title else {
            self.pinned = None;
            return self.layout_at(
                body,
                self.viewport,
                measure,
                Some(page_style),
                None,
                fixed,
                false,
            );
        };
        let mut title_tree = self.layout_at(t, self.viewport, measure, None, None, fixed, false);
        if self.chrome_top_inset > 0.0 {
            title_tree.translate(0.0, self.chrome_top_inset);
        }
        let strip = title_tree
            .get(t)
            .map(|b| b.border_box.bottom() + b.margin.bottom)
            .unwrap_or(0.0)
            .clamp(0.0, self.viewport.h);
        let below = Size::new(self.viewport.w, self.viewport.h - strip);
        let mut layout = self.layout_at(
            body,
            below,
            measure,
            Some(page_style),
            Some(t),
            fixed,
            false,
        );
        layout.translate(0.0, strip);
        layout.root_size.h += strip;
        layout.absorb(title_tree);
        self.pinned = Some((t, strip));
        layout
    }

    /// Re-run layout. If any `container-type` element's content-box size
    /// changed (or a container appeared/disappeared) as a result, sets
    /// `self.container_dirty` so the *next* `pump_once` pass redoes
    /// restyle+layout with the fresh sizes - the same bounded-convergence
    /// loop `pump_timed` already runs for a component's self-mutating
    /// `attached()` (ADR-0054). A no-op, at the cost of one cached bool
    /// check, for a document that never uses `container-type` at all.
    pub(crate) fn relayout(&mut self, measure: &mut dyn TextMeasure) {
        use crate::animation::LabelActivity;
        const LABEL_IDLE_MS: f64 = 30_000.;
        // A separate relayout request (for example an animated width) can
        // change inputs without a DOM revision or a restyle diff this turn.
        let cache = self.layout_cache.get_mut();
        let text = !self.needs_layout && cache.is_text_edit(&self.dom);
        // A cold edit cannot reuse anything. Pay for retention only on a
        // second sparse frame, or use a tree already built for resize/moves.
        let prime = text
            && !cache.has_prepared()
            && !matches!(self.animations.labels, LabelActivity::Primed(until) if self.animations.now < until);
        let incremental = !self.needs_layout && (cache.is_reorder(&self.dom) || (text && !prime));
        if !incremental
            && (self.scan_dom_dirty().1 || !self.layout_cache.get_mut().is_resize(self.viewport))
        {
            self.layout_cache.get_mut().clear();
        }
        // `layout_subtree` handles the page scrollbar itself: if the root
        // overflows the viewport height it reserves the page gutter off the
        // width and re-solves the *same* taffy tree (no rebuild), reporting the
        // reserved amount as `layout.page_gutter`.
        let page_style = self
            .styles
            .get(&self.body())
            .map(|r| (**r).clone())
            .unwrap_or_else(ComputedStyle::initial);
        crate::frame_mark!(
            "document",
            self.styles.len(),
            incremental,
            self.dom.len(),
            0
        );
        let layout = self.layout_document(&mut *measure, &page_style);
        crate::frame_mark!("document_end", 0, 0, 0, 0);
        crate::frame_mark!(
            "page",
            layout.probe.mapped,
            layout.probe.solves,
            layout.probe.cached_path,
            layout.probe.reused
        );
        crate::frame_mark!(
            "phases",
            layout.probe.prepare.as_nanos(),
            layout.probe.solve.as_nanos(),
            layout.probe.finish.as_nanos(),
            0
        );
        self.layout_cache.get_mut().finish_layout();
        self.animations.labels = if prime {
            LabelActivity::Primed(self.animations.now + LABEL_IDLE_MS)
        } else if text && self.layout_cache.get_mut().has_prepared() {
            LabelActivity::Retained(self.animations.now + LABEL_IDLE_MS)
        } else {
            LabelActivity::Cold
        };
        self.page_sb = layout.page_gutter;
        self.page_sb_h = layout.page_gutter_h;
        self.layout = layout;
        self.finish_layout(measure);
    }

    fn finish_layout(&mut self, measure: &mut dyn TextMeasure) {
        for view in &mut self.views {
            view.resized = false;
        }
        #[cfg(feature = "table")]
        {
            self.table_layout_epoch = self.table_layout_epoch.wrapping_add(1);
        }
        #[cfg(feature = "tree")]
        {
            self.tree_layout_epoch = self.tree_layout_epoch.wrapping_add(1);
        }
        // children a control places aren't in the tree (ADR-0140)
        self.relayout_placed(&mut *measure);
        *self.hit_bounds.get_mut() = None;
        // re-clamp scroll offsets to the new ranges
        #[cfg(feature = "table")]
        self.collect_table_span_rows();
        let clamped: Vec<(NodeId, Point)> = self
            .scroll
            .iter()
            .map(|(&id, &off)| (id, self.clamp_scroll(id, off)))
            .collect();
        for (id, off) in clamped {
            self.scroll.insert(id, off);
        }

        if !self.stylist.has_container_queries() {
            return;
        }
        let mut fresh: NodeMap<(f32, f32)> = Default::default();
        for (&id, cs) in &self.styles {
            if cs.rare().container_type == rwg_css::properties::ContainerType::Normal {
                continue;
            }
            if let Some(b) = self.layout.get(id) {
                fresh.insert(id, (b.content_box.w, b.content_box.h));
            }
        }
        if fresh != self.container_boxes {
            self.container_boxes = fresh;
            // Not one of `pump_once`'s end-of-pass reset flags -- see the
            // field's own doc comment for why that matters.
            self.container_dirty = true;
        }
    }
}
