//! `<textarea>`: lines, their layout, carets and hits in a laid-out line, the gutter.

use super::*;
use rwg_value::names::ident;

impl TextArea {
    // --- lines ---------------------------------------------------------------

    pub(super) fn line_count(&self) -> usize {
        self.starts.len().max(1)
    }

    /// The logical line holding byte `b`.
    pub(super) fn lline_of(&self, b: usize) -> usize {
        self.starts.partition_point(|&s| s <= b).saturating_sub(1)
    }

    /// Logical line `i`'s byte range, without its line break.
    pub(super) fn lline_range(&self, i: usize) -> (usize, usize) {
        let a = self.starts.get(i).copied().unwrap_or(self.core.text.len());
        let b = self
            .starts
            .get(i + 1)
            .map_or(self.core.text.len(), |&s| s - 1);
        (a, b)
    }

    /// The visual line holding byte `b`: its logical line, or the first
    /// line of the fold hiding it (ADR-0141 section 7).
    pub(super) fn line_of(&self, b: usize) -> usize {
        self.head_of(self.lline_of(b))
    }

    /// Visual line `i`'s byte range: a fold's first line runs on to the end
    /// of its last.
    pub(super) fn line_range(&self, i: usize) -> (usize, usize) {
        let (a, b) = self.lline_range(i);
        match self.folds.get(&i) {
            Some(&last) => (a, self.lline_range(last).1),
            None => (a, b),
        }
    }

    /// The fold's first line for a line it hides, else `i` itself.
    pub(super) fn head_of(&self, i: usize) -> usize {
        match self.folds.range(..=i).next_back() {
            Some((&h, &last)) if i <= last => h,
            _ => i,
        }
    }

    /// Whether a fold hides line `i`.
    pub(super) fn hidden(&self, i: usize) -> bool {
        self.head_of(i) != i
    }

    /// The folds the marks make: a replace mark from one line into a later
    /// one shows its widget on its first line, which runs on with the rest
    /// of the last; the lines between are hidden. Overlapping folds join.
    pub(super) fn refresh_folds(&mut self) {
        let mut spans: Vec<(usize, usize)> = self
            .layers
            .iter()
            .flat_map(|(_, ms)| ms.iter())
            .filter(|m| matches!(m.mark.kind, MarkKind::Replace(_)))
            .map(|m| (self.lline_of(m.from), self.lline_of(m.to)))
            .filter(|(a, b)| b > a)
            .collect();
        spans.sort_unstable();
        let mut folds = std::collections::BTreeMap::new();
        let mut cur: Option<(usize, usize)> = None;
        for (a, b) in spans {
            cur = match cur {
                Some((h, l)) if a <= l => Some((h, l.max(b))),
                Some((h, l)) => {
                    folds.insert(h, l);
                    Some((a, b))
                }
                None => Some((a, b)),
            };
        }
        if let Some((h, l)) = cur {
            folds.insert(h, l);
        }
        if folds != self.folds {
            self.folds = folds;
            self.invalidate_views();
        }
    }

    pub(super) fn rebuild_lines(&mut self) {
        self.starts.clear();
        self.starts.push(0);
        self.starts
            .extend(self.core.text.match_indices('\n').map(|(i, _)| i + 1));
        self.starts16.clear();
        self.starts16.reserve(self.starts.len());
        // ASCII lines are as long in UTF-16 units as in bytes
        let mut u = 0;
        for (i, &a) in self.starts.iter().enumerate() {
            self.starts16.push(u);
            let b = self
                .starts
                .get(i + 1)
                .copied()
                .unwrap_or(self.core.text.len());
            let line = &self.core.text[a..b];
            u += if line.is_ascii() {
                line.len()
            } else {
                line.encode_utf16().count()
            };
        }
        // a new text: nothing to map marks from
        self.layers.clear();
        self.fold_gutter = None;
        self.history.clear();
        self.seq += 1;
        self.reset_layouts();
        // per-line highlighting only with a highlighter
        if self.hl.source.is_some() {
            self.hl.styles = vec![None; self.starts.len()];
            self.hl.ends = vec![None; self.starts.len()];
        }
        self.hl.frontier = 0;
        self.hl.trusted = 0;
        self.top = 0;
        self.top_off = 0.0;
        self.scroll_x = 0.0;
    }

    /// Bring the line index and the cached layouts up to date with the
    /// core's changes since the last frame.
    pub(super) fn sync_lines(&mut self) {
        if self.core.resets() != self.resets_seen || self.starts.is_empty() {
            self.resets_seen = self.core.resets();
            self.core.take_changes();
            self.rebuild_lines();
            return;
        }
        for ch in self.core.take_changes() {
            self.markers_dirty = true;
            let l0 = self.lline_of(ch.at);
            let l1 = self.lline_of(ch.at + ch.removed);
            // the text itself may have moved on since (a step's later
            // replacements): the change says what it was
            let at16 = self.starts16[l0] + ch.col16;
            let delta = ch.inserted as isize - ch.removed as isize;
            let delta16 = ch.inserted16 as isize - ch.removed16 as isize;
            for s in &mut self.starts[l1 + 1..] {
                *s = (*s as isize + delta) as usize;
            }
            for s in &mut self.starts16[l1 + 1..] {
                *s = (*s as isize + delta16) as usize;
            }
            let fresh: Vec<usize> = ch.breaks.iter().map(|b| ch.at + b + 1).collect();
            let fresh16: Vec<usize> = ch.breaks16.iter().map(|b| at16 + b + 1).collect();
            let k = fresh.len();
            self.starts.splice(l0 + 1..=l1, fresh);
            self.starts16.splice(l0 + 1..=l1, fresh16);
            // marks move with the text; one whose text is gone goes too
            for (_, marks) in &mut self.layers {
                marks.retain_mut(|m| {
                    let point = matches!(
                        m.mark.kind,
                        MarkKind::Insert(_) | MarkKind::FoldMarker { .. }
                    );
                    let had = m.from < m.to;
                    m.from = map_pos(
                        m.from,
                        ch.at,
                        ch.removed,
                        ch.inserted,
                        point || !m.mark.inclusive.0,
                    );
                    m.to = map_pos(
                        m.to,
                        ch.at,
                        ch.removed,
                        ch.inserted,
                        point || m.mark.inclusive.1,
                    )
                    .max(m.from);
                    point || !had || m.from < m.to
                });
            }
            self.seq += 1;
            self.history.push_back((
                self.seq,
                Change16 {
                    at: ch.at,
                    removed: ch.removed,
                    inserted: ch.inserted,
                    at16,
                    removed16: ch.removed16,
                    inserted16: ch.inserted16,
                },
            ));
            if self.history.len() > HISTORY {
                self.history.pop_front();
            }
            if l0 == l1 && k == 0 {
                self.forget_line(l0);
            } else {
                // Insertion/deletion already shifts the dense line starts.
                // Discard the bounded layout cache rather than rekey it.
                self.reset_layouts();
            }
            let hl = &mut self.hl;
            if !hl.styles.is_empty() {
                hl.styles.splice(
                    l0..=l1.min(hl.styles.len().saturating_sub(1)),
                    std::iter::repeat_n(None, k + 1),
                );
                // the replaced lines' end state stays with the last new line:
                // ending there as before, the text below needs nothing
                let old_end = hl.ends.get_mut(l1).and_then(Option::take);
                hl.ends.splice(
                    l0..=l1.min(hl.ends.len().saturating_sub(1)),
                    std::iter::repeat_n(None, k + 1),
                );
                if let Some(e) = hl.ends.get_mut(l0 + k) {
                    *e = old_end;
                }
                hl.frontier = hl.frontier.min(l0);
                hl.trusted = if hl.trusted > l1 {
                    hl.trusted + k - (l1 - l0)
                } else {
                    hl.trusted.min(l0)
                };
            }
            if self.top > l1 {
                self.top = self.top + k - (l1 - l0);
            } else if self.top > l0 {
                self.top = l0;
                self.top_off = 0.0;
            }
        }
        self.top = self.top.min(self.line_count() - 1);
    }

    // --- layout --------------------------------------------------------------

    /// Line `i` laid out (cached), with its highlighting.
    pub(super) fn view(&mut self, i: usize, ctx: &mut BehaviorFrameCtx<'_>) -> Rc<LineView> {
        if let Some(v) = self.views.get(&i).cloned() {
            return v;
        }
        if self.hidden(i) {
            let v = Rc::new(LineView {
                il: InlineLayout::default(),
                shaped: Vec::new(),
                item_at: smallvec::SmallVec::new(),
                height: 0.0,
                fills: smallvec::SmallVec::new(),
                ox: 0.0,
                widgets: Vec::new(),
                pieces: smallvec::SmallVec::new(),
            });
            return v;
        }
        let (a, b) = self.line_range(i);
        let style = self.decor(i);
        let text = self.core.text[a..b].to_string();
        let v = Rc::new(self.lay_out(&text, style.as_ref(), ctx));
        self.heights.set(i, v.height);
        self.views.insert(i, v.clone());
        v
    }

    /// The style for `line` / `run` classes (cached per frame key): the
    /// textarea's own for neither, a virtual element's otherwise, with the
    /// textarea's wrapping (ADR-0141 section 4).
    pub(super) fn style_for(
        &mut self,
        line: Option<&str>,
        run: Option<&str>,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) -> Rc<ComputedStyle> {
        let base = self
            .style
            .clone()
            .unwrap_or_else(|| Rc::new(ComputedStyle::initial()));
        if line.is_none() && run.is_none() {
            return base;
        }
        let key = (line.map(Rc::<str>::from), run.map(Rc::<str>::from));
        if let Some(s) = self.class_styles.get(&key) {
            return s.clone();
        }
        let lc: Vec<&str> = line.map_or(Vec::new(), |c| c.split_ascii_whitespace().collect());
        let rc: Vec<&str> = run.map_or(Vec::new(), |c| c.split_ascii_whitespace().collect());
        let got = match (line, run) {
            (Some(_), None) => ctx.virtual_style(ident::LINE, &lc),
            (None, Some(_)) => ctx.virtual_style(ident::RUN, &rc),
            _ => ctx.virtual_style_in(Some((ident::LINE, &lc)), ident::RUN, &rc),
        };
        let style = match got {
            Some(cs) => {
                let mut cs = (*cs).clone();
                cs.white_space = base.white_space;
                Rc::new(cs)
            }
            None => base,
        };
        self.class_styles.insert(key, style.clone());
        style
    }

    pub(super) fn lay_out(
        &mut self,
        text: &str,
        hl: Option<&LineStyle>,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) -> LineView {
        let line_class = hl.and_then(|h| h.class.clone());
        let line_style = self.style_for(line_class.as_deref(), None, ctx);
        let mut items = Vec::new();
        let mut item_at = smallvec::SmallVec::new();
        let mut widgets: Vec<WidgetBox> = Vec::new();
        if let Some(h) = hl.filter(|h| !h.widgets.is_empty()) {
            let mut ws: Vec<&(std::ops::Range<usize>, Widget)> = h.widgets.iter().collect();
            ws.sort_by_key(|(r, _)| (r.start, r.end));
            for (r, w) in ws {
                let b = self.widget_box(line_class.as_deref(), r.start, r.end.max(r.start), w, ctx);
                widgets.push(b);
            }
        }
        if !widgets.is_empty() {
            let cuts: Vec<usize> = widgets
                .iter()
                .flat_map(|w| [w.range.0, w.range.1])
                .collect();
            let mut next_w = 0;
            let emit_widgets = |at: usize,
                                items: &mut Vec<InlineItem>,
                                item_at: &mut smallvec::SmallVec<[usize; 4]>,
                                next_w: &mut usize| {
                while let Some(w) = widgets.get(*next_w).filter(|w| w.range.0 <= at) {
                    items.push(InlineItem::Atomic {
                        size: w.size,
                        baseline: w.baseline,
                        style: w.style.clone(),
                        node: None,
                        key: *next_w as u64,
                    });
                    item_at.push(w.range.0);
                    *next_w += 1;
                }
            };
            for (a, b, classes) in segments(text, &h_runs(hl), &cuts) {
                emit_widgets(a, &mut items, &mut item_at, &mut next_w);
                if widgets
                    .iter()
                    .any(|w| w.range.0 <= a && b <= w.range.1 && w.range.0 < w.range.1)
                {
                    continue; // shown as its widget
                }
                let style = match &classes {
                    Some(c) => self.style_for(line_class.as_deref(), Some(c), ctx),
                    None => line_style.clone(),
                };
                items.push(InlineItem::Text {
                    text: text[a..b].to_string(),
                    style,
                    node: Some(ctx.node),
                });
                item_at.push(a);
            }
            emit_widgets(text.len(), &mut items, &mut item_at, &mut next_w);
        } else if text.is_empty() {
            items.push(InlineItem::Break {
                style: line_style.clone(),
            });
            item_at.push(0);
        } else if hl.is_none_or(|h| h.runs.is_empty() && h.widgets.is_empty()) {
            // no runs: the line in one piece
            items.push(InlineItem::Text {
                text: text.to_string(),
                style: line_style.clone(),
                node: Some(ctx.node),
            });
            item_at.push(0);
        } else {
            for (a, b, classes) in segments(text, &h_runs(hl), &[]) {
                let style = match &classes {
                    Some(c) => self.style_for(line_class.as_deref(), Some(c), ctx),
                    None => line_style.clone(),
                };
                items.push(InlineItem::Text {
                    text: text[a..b].to_string(),
                    style,
                    node: Some(ctx.node),
                });
                item_at.push(a);
            }
        }
        // the `line` box: margins, border, padding, background
        let boxed = line_class.is_some();
        let (mt, mb) = (px(line_style.margin.top), px(line_style.margin.bottom));
        let (pt, pb) = (px(line_style.padding.top), px(line_style.padding.bottom));
        let (pl, pr) = (px(line_style.padding.left), px(line_style.padding.right));
        let bl = if boxed && line_style.border_style.left != rwg_css::properties::BorderStyle::None
        {
            line_style.border_width.left
        } else {
            0.0
        };
        let (ox, oy) = if boxed {
            (bl + pl, mt + pt)
        } else {
            (0.0, 0.0)
        };
        let inner_w = if boxed {
            self.text_w - ox - pr
        } else {
            self.text_w
        };
        let width = self.wrap.then_some(inner_w.max(1.0));
        let (mut il, shaped) = layout_inline_shaped(&items, width, ctx.measure);
        if ox != 0.0 || oy != 0.0 {
            for f in &mut il.fragments {
                f.rect = f.rect.translate(Point::new(ox, oy));
            }
            for a in &mut il.atoms {
                a.rect = a.rect.translate(Point::new(ox, oy));
            }
            for r in &mut il.rows {
                r.top += oy;
                r.baseline += oy;
            }
        }
        let inner_h = il.size.h.max(self.line_h);
        let mut fills = smallvec::SmallVec::new();
        let height = if boxed {
            let box_h = pt + inner_h + pb;
            if line_style.background_color.a > 0 {
                fills.push((
                    Rect::new(0.0, mt, self.text_w, box_h),
                    line_style.background_color,
                ));
            }
            if bl > 0.0 {
                fills.push((Rect::new(0.0, mt, bl, box_h), line_style.border_color.left));
            }
            mt + box_h + mb
        } else {
            inner_h
        };
        // carets and hits walk the fragments and widgets in item order
        let mut pieces: smallvec::SmallVec<[Piece; 4]> = smallvec::SmallVec::new();
        for (fi, f) in il.fragments.iter().enumerate() {
            // Unmarked text shares the line style, whose background is
            // already painted. A run can have one fragment per wrapped row.
            if !Rc::ptr_eq(&f.style, &line_style) && f.style.background_color.a > 0 {
                fills.push((f.rect, f.style.background_color));
            }
            let at = item_at.get(f.item as usize).copied().unwrap_or(0);
            pieces.push(Piece {
                item: f.item,
                a: at + f.src.start as usize,
                b: at + f.src.end as usize,
                row: f.row as usize,
                x0: f.rect.x,
                x1: f.rect.right(),
                frag: Some(fi),
            });
        }
        for a in &il.atoms {
            let w = &widgets[a.key as usize];
            pieces.push(Piece {
                item: a.item,
                a: w.range.0,
                b: w.range.1,
                row: a.row as usize,
                x0: a.rect.x,
                x1: a.rect.right(),
                frag: None,
            });
        }
        // in logical order: bidi puts fragments in visual order (ADR-0202)
        if !pieces.is_sorted_by_key(|p| (p.item, p.a)) {
            pieces.sort_unstable_by_key(|p| (p.item, p.a));
        }
        LineView {
            il,
            shaped,
            item_at,
            height,
            fills,
            ox,
            widgets,
            pieces,
        }
    }

    /// A widget's box: `textarea inline.<class>` (inside the line's `line`
    /// when it has classes), sized by its `width` / `height` or its text.
    pub(super) fn widget_box(
        &mut self,
        line: Option<&str>,
        a: usize,
        b: usize,
        w: &Widget,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) -> WidgetBox {
        if let Some(el) = w.element {
            let (size, baseline) = ctx.placed_size(el).unwrap_or_default();
            return WidgetBox {
                range: (a, b),
                style: self
                    .style
                    .clone()
                    .unwrap_or_else(|| Rc::new(ComputedStyle::initial())),
                text: None,
                tip: w.tip.clone(),
                size,
                baseline,
                element: Some(el),
            };
        }
        let cls: Vec<&str> = w.class.split_ascii_whitespace().collect();
        let lc: Vec<&str> = line.map_or(Vec::new(), |c| c.split_ascii_whitespace().collect());
        let got = match line {
            Some(_) => ctx.virtual_style_in(Some((ident::LINE, &lc)), ident::INLINE, &cls),
            None => ctx.virtual_style(ident::INLINE, &cls),
        };
        let style = got.unwrap_or_else(|| {
            self.style
                .clone()
                .unwrap_or_else(|| Rc::new(ComputedStyle::initial()))
        });
        let bw = |st: rwg_css::properties::BorderStyle, w: f32| {
            if st == rwg_css::properties::BorderStyle::None
                || st == rwg_css::properties::BorderStyle::Hidden
            {
                0.0
            } else {
                w
            }
        };
        let (bt, br, bb, bl) = (
            bw(style.border_style.top, style.border_width.top),
            bw(style.border_style.right, style.border_width.right),
            bw(style.border_style.bottom, style.border_width.bottom),
            bw(style.border_style.left, style.border_width.left),
        );
        let (mt, mr, mb, ml) = (
            px(style.margin.top),
            px(style.margin.right),
            px(style.margin.bottom),
            px(style.margin.left),
        );
        let (pt, pr, pb, pl) = (
            px(style.padding.top),
            px(style.padding.right),
            px(style.padding.bottom),
            px(style.padding.left),
        );
        let (tw, asc, dsc) = match &w.text {
            Some(t) => {
                let sh = ctx.measure.shape(t, &style);
                (sh.width, sh.ascent, sh.descent)
            }
            None => (0.0, 0.0, 0.0),
        };
        let set = |l: rwg_css::values::LengthValue| match l {
            rwg_css::values::LengthValue::Dip(v) => Some(v),
            _ => None,
        };
        let cw = set(style.width).unwrap_or(tw);
        let ch = set(style.height).unwrap_or(if w.text.is_some() {
            style.line_height_px().max(asc + dsc)
        } else {
            style.font_size
        });
        let size = rwg_geom::Size::new(
            ml + bl + pl + cw + pr + br + mr,
            mt + bt + pt + ch + pb + bb + mb,
        );
        let baseline = w
            .text
            .as_ref()
            .map(|_| mt + bt + pt + (ch - (asc + dsc)) * 0.5 + asc);
        WidgetBox {
            range: (a, b),
            style,
            text: w.text.clone(),
            tip: w.tip.clone(),
            size,
            baseline,
            element: None,
        }
    }

    pub(super) fn reset_layouts(&mut self) {
        self.views.clear();
        self.heights.clear();
    }

    pub(super) fn forget_line(&mut self, i: usize) {
        self.views.remove(&i);
        if !self.heights.is_empty() {
            self.heights.set(i, self.estimate(i));
        }
    }

    pub(super) fn ensure_heights(&mut self) {
        if self.heights.is_empty() {
            let mut index = std::mem::take(&mut self.heights);
            index.build((0..self.line_count()).map(|i| self.estimate(i)));
            self.heights = index;
        }
    }

    pub(super) fn trim_layouts(&mut self) {
        // Keep nearby rows for smooth wheel reversals. Reclaim in batches,
        // keeping all visible rows and the exact accessibility overscan.
        #[cfg(feature = "a11y")]
        let near = self.near.len();
        #[cfg(not(feature = "a11y"))]
        let near = 0;
        let n = self.visible.len() + near;
        if self.views.len() <= (n * 3).max(64) {
            return;
        }
        let caret = self.line_of(self.core.caret);
        self.views.retain(|&line, _| {
            if line == caret
                || self
                    .visible
                    .binary_search_by_key(&line, |&(i, _)| i)
                    .is_ok()
            {
                return true;
            }
            #[cfg(feature = "a11y")]
            if self.near.binary_search_by_key(&line, |&(i, _)| i).is_ok() {
                return true;
            }
            false
        });
    }

    /// The estimate remains in the index until this line is laid out.
    fn estimate(&self, i: usize) -> f32 {
        if self.hidden(i) {
            return 0.0;
        }
        let (a, b) = self.line_range(i);
        if !self.wrap || b <= a {
            return self.line_h;
        }
        let w = (b - a) as f32 * self.char_w;
        self.line_h * (w / self.text_w.max(1.0)).ceil().max(1.0)
    }

    /// Scroll the view by `dy` px (down when positive), over laid-out or
    /// estimated heights. Whether it moved.
    pub(super) fn scroll_by(&mut self, dy: f32) -> bool {
        let before = (self.top, self.top_off);
        let target = self.heights.prefix(self.top) + f64::from(self.top_off) + f64::from(dy);
        (self.top, self.top_off) = self.heights.locate(target);
        before != (self.top, self.top_off)
    }

    pub(super) fn scroll_pos(&self) -> f32 {
        self.heights.prefix(self.top) as f32 + self.top_off
    }

    pub(super) fn scroll_to(&mut self, pos: f32) {
        (self.top, self.top_off) = self.heights.locate(f64::from(pos));
    }

    /// Distance from the viewport anchor, without shaping intervening lines.
    pub(super) fn line_y(&self, i: usize) -> f32 {
        (self.heights.prefix(i) - self.heights.prefix(self.top)) as f32 - self.top_off
    }

    // --- carets and hits in a laid-out line -----------------------------------

    /// The row and x (line-relative) of local byte `b`. A widget inserted
    /// at `b` comes before the caret there; a replaced range's ends are its
    /// widget's edges.
    pub(super) fn x_of(v: &LineView, b: usize) -> (usize, f32) {
        let ps = &v.pieces;
        let p = ps
            .iter()
            .find(|p| p.a <= b && b < p.b)
            .or_else(|| ps.iter().rev().find(|p| p.b == b && p.a < p.b))
            .or_else(|| ps.iter().rev().find(|p| p.b <= b))
            .or_else(|| ps.first());
        let Some(p) = p else {
            return (0, v.text_x());
        };
        (p.row, v.piece_x(p, b))
    }

    /// The boxes of the characters in the lines laid out - in view, and
    /// near it while a screen reader listens (ADR-0228) - by byte, where
    /// their wrapped rows start (ADR-0212), document coordinates, and
    /// their pieces' directions: from the layouts the last frame made. A
    /// fold shows its first line.
    #[allow(clippy::type_complexity)]
    #[cfg(feature = "a11y")]
    pub(super) fn text_boxes(&self) -> (Vec<(usize, Rect)>, Vec<usize>, Vec<(usize, usize, bool)>) {
        use unicode_segmentation::UnicodeSegmentation;
        let c = self.content;
        let ox = c.x - self.scroll_x;
        let mut boxes = Vec::new();
        let mut rows = Vec::new();
        let mut directions: Vec<(usize, usize, bool)> = Vec::new();
        let mut lines: Vec<(usize, f32)> = self.visible.iter().chain(&self.near).copied().collect();
        lines.sort_unstable_by_key(|&(i, _)| i);
        lines.dedup_by_key(|&mut (i, _)| i);
        for &(i, y) in &lines {
            let Some(v) = self.views.get(&i) else {
                continue;
            };
            let (la, lb) = self.lline_range(i);
            let Some(text) = self.core.text.get(la..lb) else {
                continue;
            };
            // its pieces' directions, in the text's order
            let mut pieces: smallvec::SmallVec<[(usize, usize, bool); 4]> = v
                .pieces
                .iter()
                .filter_map(|p| Some((la + p.a, la + p.b, v.il.fragments[p.frag?].rtl)))
                .filter(|(a, b, _)| a < b)
                .collect();
            pieces.sort_unstable_by_key(|p| p.0);
            for p in pieces {
                match directions.last_mut() {
                    Some(last) if last.2 == p.2 && last.1 == p.0 => last.1 = p.1,
                    _ => directions.push(p),
                }
            }
            let n = v.il.rows.len();
            for (ri, r) in v.il.rows.iter().enumerate() {
                let ra = Self::row_range(v, ri, text).0;
                // up to the next row: a wrapped row's trailing space too
                let rb = if ri + 1 < n {
                    Self::row_range(v, ri + 1, text).0
                } else {
                    text.len()
                };
                if ri > 0 {
                    rows.push(la + ra);
                }
                let top = c.y + y + r.top;
                for (o, g) in text.get(ra..rb).unwrap_or("").grapheme_indices(true) {
                    let b = ra + o;
                    // both edges in the piece the character is in: its end
                    // may be where another piece starts, far off across a
                    // change of direction
                    let (x0, x1) =
                        match v.pieces.iter().find(|p| p.row == ri && p.a <= b && b < p.b) {
                            Some(p) => (v.piece_x(p, b), v.piece_x(p, b + g.len())),
                            None => {
                                let x = Self::x_on_row(v, ri, b);
                                (x, x)
                            }
                        };
                    let w = (x1 - x0).abs();
                    boxes.push((la + b, Rect::new(ox + x0.min(x1), top, w, r.height)));
                }
                // the line's `\n`, where the line ends
                if ri + 1 == n && self.core.text[lb..].starts_with('\n') {
                    let x = Self::x_on_row(v, ri, text.len());
                    boxes.push((lb, Rect::new(ox + x, top, 0.0, r.height)));
                }
            }
        }
        (boxes, rows, directions)
    }

    /// x of local byte `b` on row `r` (`b` clamped into the row).
    pub(super) fn x_on_row(v: &LineView, r: usize, b: usize) -> f32 {
        let mut ps = v.pieces.iter().filter(|p| p.row == r);
        let Some(first) = ps.next() else {
            return v.text_x();
        };
        let p = std::iter::once(first)
            .chain(ps)
            .rfind(|p| p.a <= b)
            .unwrap_or(first);
        v.piece_x(p, b)
    }

    /// The x spans, left to right, that local bytes `[lo, hi)` cover on
    /// row `r`: each piece's share, touching ones merged - one for
    /// left-to-right text, more across a change of direction (ADR-0202).
    pub(super) fn row_spans(
        v: &LineView,
        r: usize,
        lo: usize,
        hi: usize,
    ) -> smallvec::SmallVec<[(f32, f32); 2]> {
        let mut spans: smallvec::SmallVec<[(f32, f32); 4]> = v
            .pieces
            .iter()
            .filter(|p| p.row == r && p.a < hi && lo < p.b)
            .map(|p| {
                let (x0, x1) = (v.piece_x(p, lo.max(p.a)), v.piece_x(p, hi.min(p.b)));
                (x0.min(x1), x0.max(x1))
            })
            .collect();
        spans.sort_by(|p, q| p.0.total_cmp(&q.0));
        let mut out: smallvec::SmallVec<[(f32, f32); 2]> = smallvec::SmallVec::new();
        for s in spans {
            match out.last_mut() {
                Some(l) if s.0 <= l.1 + 0.5 => l.1 = l.1.max(s.1),
                _ => out.push(s),
            }
        }
        out
    }

    /// Row `r`'s byte range in its line; the end excludes a soft-wrapped
    /// row's trailing space.
    pub(super) fn row_range(v: &LineView, r: usize, text: &str) -> (usize, usize) {
        let mut a = usize::MAX;
        let mut b = 0;
        for p in v.pieces.iter().filter(|p| p.row == r) {
            a = a.min(p.a);
            b = b.max(p.b);
        }
        if a == usize::MAX {
            return (0, 0);
        }
        if r + 1 < v.il.rows.len() && b <= text.len() && text[..b].ends_with(' ') {
            b -= 1;
        }
        (a, b)
    }

    /// The local byte nearest line-relative point (`x`, `y`).
    pub(super) fn hit(v: &LineView, x: f32, y: f32, text: &str) -> usize {
        let rows = &v.il.rows;
        if rows.is_empty() || v.pieces.is_empty() {
            return 0;
        }
        let r = rows
            .iter()
            .position(|row| y < row.top + row.height)
            .unwrap_or(rows.len() - 1);
        let (ra, rb) = Self::row_range(v, r, text);
        // left to right, the way `x` runs (bidi reorders a row)
        let mut in_row: Vec<&Piece> = v.pieces.iter().filter(|p| p.row == r).collect();
        in_row.sort_by(|p, q| p.x0.total_cmp(&q.x0));
        let Some(&p) = in_row.iter().find(|p| x < p.x1).or(in_row.last()) else {
            return ra;
        };
        v.piece_byte(p, x).clamp(ra, rb)
    }

    // --- the gutter ------------------------------------------------------------

    /// The visible lines' numbers, right-aligned in the gutter on each
    /// line's first row: a fold's first line shows its own number.
    pub(super) fn number_lines(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.gutter_nums.clear();
        if let Some(folds) = &mut self.fold_gutter {
            folds.buttons.clear();
        }
        let Some((g, gw)) = self.gutter.clone() else {
            return;
        };
        let (br, mr) = gutter_edges(&g);
        let width = self.fold_width(gw);
        let right = self.frame.x + gw - mr - br - width - px(g.padding.right);
        // a right-to-left textarea's gutter is on the right, its numbers
        // against the text (ADR-0202)
        let rtl = self.rtl();
        let left = self.frame.right() - gw + mr + br + width + px(g.padding.right);
        for &(i, y) in &self.visible.clone() {
            if self.hidden(i) {
                continue;
            }
            let Some(v) = self.views.get(&i).cloned() else {
                continue;
            };
            let Some(row) = v.il.rows.first() else {
                continue;
            };
            let num = (i + 1).to_string();
            let w = ctx.measure.shape(&num, &g).width;
            let ty = self.content.y + y + row.top + (row.height - g.line_height_px()) * 0.5;
            let x = if rtl { left } else { right - w };
            self.gutter_nums.push((Point::new(x, ty), num));
            if let Some(folds) = &mut self.fold_gutter {
                let x = if rtl {
                    self.frame.right() - gw + mr + br
                } else {
                    self.frame.x + gw - mr - br - width
                };
                let y = self.content.y + y + row.top;
                folds.place(i, Rect::new(x, y, width, row.height));
            }
        }
    }
}
