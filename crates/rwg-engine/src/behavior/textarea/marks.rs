//! `<textarea>`: placed elements (ADR-0140) and marks (ADR-0141 section 7).

use super::*;
use rwg_value::names::ident;

impl TextArea {
    // --- placed elements (ADR-0140) ---------------------------------------------

    /// Adopt the elements the marks show; release (and remove) the ones no
    /// mark shows any more.
    pub(super) fn adopt_elements(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let wanted: Vec<NodeId> = self
            .layers
            .iter()
            .flat_map(|(_, ms)| ms.iter())
            .filter_map(|m| match &m.mark.kind {
                MarkKind::Insert(w) | MarkKind::Replace(w) => w.element,
                MarkKind::Style | MarkKind::FoldMarker { .. } => None,
            })
            .collect();
        if wanted.is_empty() && self.adopted.is_empty() {
            return;
        }
        for el in std::mem::take(&mut self.adopted) {
            if !wanted.contains(&el) {
                ctx.release_placed(el, true);
            }
        }
        for &el in &wanted {
            ctx.adopt_placed(el);
        }
        self.adopted = wanted;
    }

    /// Put the elements of the lines on screen where their lines put them,
    /// hide the others. Whether one's size changed from its line's layout.
    pub(super) fn place_elements(&mut self, ctx: &mut BehaviorFrameCtx<'_>) -> bool {
        if self.adopted.is_empty() {
            return false;
        }
        let mut shown: Vec<NodeId> = Vec::new();
        let mut resized = false;
        for &(i, y) in &self.visible.clone() {
            let Some(v) = self.views.get(&i).cloned() else {
                continue;
            };
            for a in &v.il.atoms {
                let Some(el) = v.widgets.get(a.key as usize).and_then(|w| w.element) else {
                    continue;
                };
                let now = ctx.placed_size(el).map(|(s, _)| s);
                if now.is_some_and(|s| s != v.widgets[a.key as usize].size) {
                    self.views.remove(&i);
                    resized = true;
                    continue;
                }
                // Placed children use the whole frame as their origin, while
                // inline layout starts after the gutter (and any left bar).
                let x = self.content.x - self.frame.x + a.rect.x - self.scroll_x;
                ctx.place(el, Some(Point::new(x, y + a.rect.y)));
                shown.push(el);
            }
        }
        for &el in &self.adopted {
            if !shown.contains(&el) {
                ctx.place(el, None);
            }
        }
        resized
    }

    // --- marks (ADR-0141 section 7) --------------------------------------------------

    /// What line `i` shows: its highlighting with the marks over it.
    pub(super) fn decor(&self, i: usize) -> Option<LineStyle> {
        let hl = self.hl.styles.get(i).cloned().flatten();
        if self.layers.is_empty() {
            return hl.map(|h| (*h).clone());
        }
        let (ls, le) = self.line_range(i);
        let mut out = hl.map(|h| (*h).clone()).unwrap_or_default();
        if let Some(&last) = self.folds.get(&i)
            && let Some(tail) = self.hl.styles.get(last).cloned().flatten()
        {
            let shift = self.starts[last] - ls;
            out.runs
                .extend(tail.runs.iter().map(|r| crate::highlight::HlRun {
                    range: r.range.start + shift..r.range.end + shift,
                    ..r.clone()
                }));
        }
        let mut any = false;
        for (_, marks) in &self.layers {
            for m in marks {
                let (from, to) = (m.from, m.to);
                match &m.mark.kind {
                    MarkKind::FoldMarker { .. } => {}
                    MarkKind::Style => {
                        if from < to && from <= le && to >= ls && m.mark.class.is_some() {
                            let (a, b) = (from.max(ls) - ls, to.min(le) - ls);
                            if a < b {
                                out.runs.push(crate::highlight::HlRun {
                                    range: a..b,
                                    class: m.mark.class.clone().unwrap_or_else(|| "".into()),
                                    tip: m.mark.tip.clone(),
                                });
                                any = true;
                            }
                        }
                    }
                    MarkKind::Insert(w) => {
                        if ls <= from && from <= le {
                            out.widgets.push(((from - ls)..(from - ls), w.clone()));
                            any = true;
                        }
                    }
                    MarkKind::Replace(w) => {
                        // one line for now: folding spans lines (stage 7)
                        if ls <= from && to <= le && from < to {
                            out.widgets.push(((from - ls)..(to - ls), w.clone()));
                            any = true;
                        }
                    }
                }
            }
        }
        (any || out != LineStyle::default()).then_some(out)
    }

    /// The replaced ranges (absolute bytes) on line `i`.
    pub(super) fn replaced_on(&self, i: usize) -> Vec<(usize, usize)> {
        let (ls, _) = self.line_range(i);
        self.decor(i)
            .map(|d| {
                d.widgets
                    .iter()
                    .filter(|(r, _)| r.start < r.end)
                    .map(|(r, _)| (ls + r.start, ls + r.end))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Keep the caret out of a replaced range: to its far side in the
    /// direction it moved (`dir` < 0: its start), the nearer side for 0.
    pub(super) fn snap_caret(&mut self, dir: i32) {
        let c = self.core.caret;
        for (a, b) in self.replaced_on(self.line_of(c)) {
            if a < c && c < b {
                let to = match dir {
                    d if d < 0 => a,
                    d if d > 0 => b,
                    _ if c - a <= b - c => a,
                    _ => b,
                };
                let extend = self.core.anchor != self.core.caret;
                self.core.move_caret(to, extend);
            }
        }
    }

    /// Set (`marks: Some`) or clear a layer. Positions are bytes, or UTF-16
    /// units from script, of the text at `version` (`None`: now), mapped
    /// through the edits since.
    pub(super) fn set_layer(
        &mut self,
        layer: &str,
        version: Option<u64>,
        marks: Option<Vec<Mark>>,
        utf16: bool,
    ) -> Result<(), String> {
        let Some(marks) = marks else {
            self.layers.retain(|(n, _)| &**n != layer);
            self.markers_dirty = true;
            self.invalidate_views();
            return Ok(());
        };
        let v = version.unwrap_or(self.seq);
        let oldest = self.history.front().map_or(self.seq, |h| h.0 - 1);
        if v > self.seq || v < oldest {
            return Err(format!(
                "version {v} is not one the text can map from ({oldest}..={})",
                self.seq
            ));
        }
        let len = self.core.text.len();
        let mut rt = Vec::with_capacity(marks.len());
        for m in marks {
            let point = matches!(m.kind, MarkKind::Insert(_) | MarkKind::FoldMarker { .. });
            let (mut a, mut b) = (m.range.start, m.range.end.max(m.range.start));
            for (_, ch) in self.history.iter().filter(|h| h.0 > v) {
                let (at, rem, ins) = if utf16 {
                    (ch.at16, ch.removed16, ch.inserted16)
                } else {
                    (ch.at, ch.removed, ch.inserted)
                };
                a = map_pos(a, at, rem, ins, point || !m.inclusive.0);
                b = map_pos(b, at, rem, ins, point || m.inclusive.1);
            }
            if utf16 {
                a = self.byte_of_utf16(a);
                b = self.byte_of_utf16(b);
            }
            let (a, b) = (self.floor_char(a.min(len)), self.floor_char(b.min(len)));
            if !point && a >= b && m.range.start < m.range.end {
                continue; // its text is gone
            }
            rt.push(MarkRt {
                from: a,
                to: b.max(a),
                mark: Rc::new(m),
            });
        }
        match self.layers.iter_mut().find(|(n, _)| &**n == layer) {
            Some((_, l)) => *l = rt,
            None => self.layers.push((Rc::from(layer), rt)),
        }
        self.markers_dirty = true;
        self.invalidate_views();
        Ok(())
    }

    pub(super) fn invalidate_views(&mut self) {
        self.reset_layouts();
        self.geom_dirty = true;
    }

    pub(super) fn floor_char(&self, mut b: usize) -> usize {
        while !self.core.text.is_char_boundary(b) {
            b -= 1;
        }
        b
    }

    /// Byte offset of UTF-16 offset `u` (clamped), through the line index.
    pub(super) fn byte_of_utf16(&self, u: usize) -> usize {
        let i = self.starts16.partition_point(|&s| s <= u).saturating_sub(1);
        let (a, b) = self.lline_range(i);
        a + crate::highlight::byte_of_utf16(&self.core.text[a..b], u - self.starts16[i])
    }
}

/// Draw a widget: its background, border and text, in its margin box `m`.
pub(super) fn paint_widget(canvas: &mut dyn rwg_gfx::Canvas, w: &WidgetBox, m: Rect) {
    let st = &w.style;
    let bb = Rect::new(
        m.x + px(st.margin.left),
        m.y + px(st.margin.top),
        m.w - px(st.margin.left) - px(st.margin.right),
        m.h - px(st.margin.top) - px(st.margin.bottom),
    );
    let corners = rwg_paint::corners_of(st, bb);
    if st.background_color.a > 0 {
        canvas.fill_round_rect(bb, corners, st.background_color);
    }
    let spec = rwg_paint::border_spec(st);
    if !spec.is_empty() {
        canvas.stroke_border(bb, corners, &spec);
    }
    if let Some(t) = &w.text {
        let content = bb.deflate(spec.widths).deflate(rwg_geom::Edges {
            top: px(st.padding.top),
            right: px(st.padding.right),
            bottom: px(st.padding.bottom),
            left: px(st.padding.left),
        });
        let y = content.y + (content.h - st.line_height_px()) * 0.5;
        canvas.draw_text(
            Point::new(content.x, y),
            &rwg_paint::text_run(st, t, None, 0),
        );
    }
}

/// Marks from script (`ta.setMarks`): `{ from, to, class, tip }` styles,
/// `{ at, widget }` inserts, `{ from, to, widget }` replaces; a widget
/// `{ class, text, tip }`; `inclusive: [start, end]`. UTF-16 offsets.
pub(super) fn script_marks(v: Option<&Value>) -> Vec<Mark> {
    let Some(Value::Array(list)) = v else {
        return Vec::new();
    };
    let field = |m: &Value, k: &str| -> Option<Value> {
        match m {
            Value::Map(kv) => kv
                .iter()
                .find(|(key, _)| key.as_str() == Some(k))
                .map(|(_, v)| v.clone()),
            _ => None,
        }
    };
    let text = |v: Option<Value>| match v {
        Some(Value::String(s)) => Some(std::sync::Arc::<str>::from(&*s)),
        _ => None,
    };
    let num = |v: Option<Value>| v.and_then(|v| v.as_f64()).map(|f| f.max(0.0) as usize);
    list.iter()
        .filter_map(|m| {
            // an element (the prelude turns a JSX vnode into one) comes as
            // its node id
            let widget = field(m, "widget").map(|w| Widget {
                class: text(field(&w, ident::CLASS)).unwrap_or_else(|| "".into()),
                text: text(field(&w, ident::TEXT)),
                tip: text(field(&w, "tip")),
                element: num(field(&w, ident::NID)).map(|n| rwg_dom::node_from_key(n as u64)),
            });
            let inclusive = match field(m, "inclusive") {
                Some(Value::Array(b)) => (
                    b.first().and_then(Value::as_bool).unwrap_or(false),
                    b.get(1).and_then(Value::as_bool).unwrap_or(false),
                ),
                _ => (false, false),
            };
            let mut mark = match (num(field(m, "at")), widget) {
                (Some(at), Some(w)) => Mark::insert(at, w),
                (Some(at), None) => Mark::fold_marker(at, field(m, "folded")?.as_bool()?),
                (_, w) => {
                    let (a, b) = (num(field(m, ident::FROM))?, num(field(m, "to"))?);
                    match w {
                        Some(w) => Mark::replace(a..b, w),
                        None => Mark::style(a..b, text(field(m, ident::CLASS))?),
                    }
                }
            };
            mark.tip = text(field(m, "tip"));
            mark.inclusive = inclusive;
            Some(mark)
        })
        .collect()
}
