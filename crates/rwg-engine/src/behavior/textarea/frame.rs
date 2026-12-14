//! `<textarea>`: the per-frame work: layout of what is on screen, scrolling, the scrollbar.

use super::*;

impl TextArea {
    // --- frame ---------------------------------------------------------------

    pub(super) fn layout_key(
        &self,
        content: Rect,
        cs: &Rc<ComputedStyle>,
        wrap: bool,
    ) -> (u32, usize, bool) {
        (content.w.to_bits(), Rc::as_ptr(cs) as usize, wrap)
    }

    /// Resolve what keys and the pointer asked for.
    pub(super) fn resolve_pending(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(p) = self.pending.take() else { return };
        self.resolve(p, ctx);
        self.snap_caret(0);
    }

    pub(super) fn resolve(&mut self, p: Pending, ctx: &mut BehaviorFrameCtx<'_>) {
        match p {
            Pending::Hit { p, mode } => {
                self.caret_hint = None;
                // (a drag past the edges scrolls in `drag_scroll`)
                let at = self.point_to_byte(p, ctx);
                match mode {
                    HitMode::Set => self.core.move_caret(at, false),
                    HitMode::Extend => self.core.move_caret(at, true),
                    HitMode::Word => {
                        let (a, b) = crate::behavior::word_bounds(&self.core.text, at);
                        self.core.select(a, b);
                    }
                    HitMode::Line => {
                        let i = self.line_of(at);
                        let (a, b) = self.line_range(i);
                        let b = if i + 1 < self.line_count() { b + 1 } else { b };
                        self.core.select(a, b);
                    }
                }
                self.goal_x = None;
            }
            Pending::Rows { rows, extend } => {
                let (line, row, x) = self.caret_place(ctx);
                let x = *self.goal_x.get_or_insert(x);
                let (line, row) = self.step_rows(line, row, rows, ctx);
                let at = self.row_point(line, row, x, ctx);
                self.core.move_caret(at, extend);
            }
            Pending::Page { down, extend } => {
                let page = (self.content.h - self.line_h).max(self.line_h);
                let (line, row, x) = self.caret_place(ctx);
                let x = *self.goal_x.get_or_insert(x);
                let v = self.view(line, ctx);
                let y = self.line_y(line) + v.il.rows.get(row).map_or(0.0, |r| r.top);
                self.scroll_by(if down { page } else { -page });
                let target = Point::new(
                    self.content.x + x - self.scroll_x,
                    self.content.y + y + v.il.rows.get(row).map_or(0.0, |r| r.height * 0.5),
                );
                let at = self.point_to_byte(target, ctx);
                self.core.move_caret(at, extend);
            }
            Pending::Across { right, extend } => self.across(right, extend, ctx),
            Pending::RowEdge { end, extend } => {
                let (line, row, _) = self.caret_place(ctx);
                let v = self.view(line, ctx);
                let (a, b) = self.line_range(line);
                let (ra, rb) = Self::row_range(&v, row, &self.core.text[a..b]);
                self.core.move_caret(a + if end { rb } else { ra }, extend);
                self.goal_x = None;
            }
        }
        self.reveal = true;
    }

    /// The caret's line, row and line-relative x: where the arrows left
    /// it, while that's still a place of its byte (ADR-0225).
    pub(super) fn caret_place(&mut self, ctx: &mut BehaviorFrameCtx<'_>) -> (usize, usize, f32) {
        let line = self.line_of(self.core.caret);
        let v = self.view(line, ctx);
        let local = self.core.caret - self.starts[line];
        if let Some((b, x)) = self.caret_hint
            && b == self.core.caret
        {
            for row in 0..v.il.rows.len() {
                if v.stops(row)
                    .iter()
                    .any(|s| s.byte == local && (s.x - x).abs() < 0.5)
                {
                    return (line, row, x);
                }
            }
        }
        let (row, x) = Self::x_of(&v, local);
        (line, row, x)
    }

    /// Left / Right (ADR-0225). In a row with text read against the
    /// textarea's direction, the way they point, a character on screen at a
    /// time, and past the row's edge on to the next row that way; else by
    /// characters in the text's order, swapped right to left (ADR-0202).
    fn across(&mut self, right: bool, extend: bool, ctx: &mut BehaviorFrameCtx<'_>) {
        let rtl = self.rtl();
        let (line, row, x) = self.caret_place(ctx);
        let v = self.view(line, ctx);
        if !(cfg!(feature = "bidi") && v.mixed(row, rtl)) {
            self.caret_hint = None;
            if right != rtl {
                self.core
                    .move_caret(self.core.next_boundary(self.core.caret), extend);
                self.snap_caret(1);
            } else {
                self.core
                    .move_caret(self.core.prev_boundary(self.core.caret), extend);
                self.snap_caret(-1);
            }
            return;
        }
        let base = self.starts[line];
        if let Some(s) = rwg_layout::visual_step(&v.stops(row), x, right) {
            self.core.move_caret(base + s.byte, extend);
            self.caret_hint = Some((base + s.byte, s.x));
            return;
        }
        // past the row's edge: the next row the arrow reads into, at its
        // start the way the textarea reads
        let forward = right != rtl;
        let (l2, r2) = self.step_rows(line, row, if forward { 1 } else { -1 }, ctx);
        if (l2, r2) == (line, row) {
            return;
        }
        let v2 = self.view(l2, ctx);
        let (a, b) = self.line_range(l2);
        let (ra, rb) = Self::row_range(&v2, r2, &self.core.text[a..b]);
        self.core
            .move_caret(a + if forward { ra } else { rb }, extend);
        self.caret_hint = None;
    }

    /// `rows` visual rows from (`line`, `row`), across lines.
    pub(super) fn step_rows(
        &mut self,
        mut line: usize,
        mut row: usize,
        rows: i32,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) -> (usize, usize) {
        for _ in 0..rows.unsigned_abs() {
            if rows < 0 {
                if row > 0 {
                    row -= 1;
                } else if line > 0 {
                    line = self.head_of(line - 1);
                    row = self.view(line, ctx).il.rows.len().saturating_sub(1);
                }
            } else {
                let n = self.view(line, ctx).il.rows.len().max(1);
                if row + 1 < n {
                    row += 1;
                } else if line + 1 < self.line_count() {
                    line = self.folds.get(&line).map_or(line + 1, |&last| last + 1);
                    line = line.min(self.line_count() - 1);
                    row = 0;
                }
            }
        }
        (line, row)
    }

    /// The byte at line-relative `x` on (`line`, `row`).
    pub(super) fn row_point(
        &mut self,
        line: usize,
        row: usize,
        x: f32,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) -> usize {
        let v = self.view(line, ctx);
        let (a, b) = self.line_range(line);
        let y = v.il.rows.get(row).map_or(0.0, |r| r.top + r.height * 0.5);
        a + Self::hit(&v, x, y, &self.core.text[a..b])
    }

    /// The byte under a document point (clamped into the text).
    pub(super) fn point_to_byte(&mut self, p: Point, ctx: &mut BehaviorFrameCtx<'_>) -> usize {
        let x = p.x - self.content.x + self.scroll_x;
        let mut y = p.y - self.content.y + self.top_off;
        let mut line = self.top;
        if y < 0.0 {
            while line > 0 && y < 0.0 {
                line = self.head_of(line - 1);
                y += self.view(line, ctx).height;
            }
            if y < 0.0 {
                return 0;
            }
        } else {
            loop {
                let h = self.view(line, ctx).height;
                let next = self.folds.get(&line).copied().unwrap_or(line) + 1;
                if y < h || next >= self.line_count() {
                    break;
                }
                y -= h;
                line = next;
            }
        }
        let v = self.view(line, ctx);
        let (a, b) = self.line_range(line);
        a + Self::hit(&v, x, y, &self.core.text[a..b])
    }

    /// Scroll so the caret's row is in view.
    pub(super) fn reveal_caret(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let (line, row, x) = self.caret_place(ctx);
        let v = self.view(line, ctx);
        let (rt, rh) =
            v.il.rows
                .get(row)
                .map_or((0.0, v.height), |r| (r.top, r.height));
        let y = self.line_y(line) + rt;
        if y < 0.0 {
            self.top = line;
            self.top_off = rt;
        } else if y + rh > self.content.h {
            // Anchor from the destination. Estimates for wrapped lines
            // above it must not push the caret outside the viewport.
            let mut off = rt + rh - self.content.h;
            self.top = line;
            while off < 0.0 && self.top > 0 {
                self.top = self.head_of(self.top - 1);
                off += self.view(self.top, ctx).height;
            }
            self.top_off = off.max(0.0);
        }
        if !self.wrap {
            let w = self.text_w.max(1.0);
            if x - self.scroll_x > w - 1.0 {
                self.scroll_x = x - (w - 1.0);
            }
            if x < self.scroll_x {
                self.scroll_x = x;
            }
        }
    }

    /// The lines on screen, the view clamped so it never shows space past
    /// the text's end while there's text above.
    pub(super) fn place_visible(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        if self.hidden(self.top) {
            self.top = self.head_of(self.top);
            self.top_off = 0.0;
        }
        for _ in 0..2 {
            self.visible.clear();
            let mut y = -self.top_off;
            let mut i = self.top;
            while i < self.line_count() && y < self.content.h {
                let h = self.view(i, ctx).height;
                self.visible.push((i, y));
                y += h;
                i = self.folds.get(&i).copied().unwrap_or(i) + 1;
            }
            let gap = self.content.h - y;
            if i >= self.line_count() && gap > 0.5 && (self.top > 0 || self.top_off > 0.0) {
                self.scroll_by(-gap);
                continue;
            }
            self.below = if i < self.line_count() {
                f32::INFINITY
            } else {
                (-gap).max(0.0)
            };
            break;
        }
        self.wide = self
            .visible
            .iter()
            .filter_map(|&(i, _)| self.views.get(&i))
            .map(|v| v.ox + v.il.size.w)
            .fold(0.0, f32::max);
    }

    /// The lines a screen reader may read beyond the view (ADR-0228):
    /// up to three screens above it and below, laid out, their tops as
    /// `visible`'s. None unless an assistive technology listens; the lines
    /// past them are read whole, without their characters' places.
    #[cfg(feature = "a11y")]
    pub(super) fn place_near(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.near.clear();
        if !self.a11y_on {
            return;
        }
        let reach = self.content.h.max(self.line_h) * 3.0;
        let mut y = -self.top_off;
        let mut i = self.top;
        while i > 0 && y > -reach {
            i = self.head_of(i - 1);
            y -= self.view(i, ctx).height;
            self.near.push((i, y));
        }
        self.near.reverse();
        if let Some(&(last, ly)) = self.visible.last() {
            let mut y = ly + self.view(last, ctx).height;
            let mut i = self.folds.get(&last).copied().unwrap_or(last) + 1;
            while i < self.line_count() && y < self.content.h + reach {
                self.near.push((i, y));
                y += self.view(i, ctx).height;
                i = self.folds.get(&i).copied().unwrap_or(i) + 1;
            }
        }
    }

    pub(super) fn caret_and_selection(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let c = self.content;
        let ox = c.x - self.scroll_x;
        self.sel_rects.clear();
        self.preedit_lines.clear();
        self.caret_rect = None;
        // composing: the caret's line shows the composition
        if let Some((line, v)) = self.composing.clone() {
            let pre = self.preedit.clone().unwrap_or_default();
            let (a, _) = self.line_range(line);
            let at = self.core.span().0 - a;
            let y = self.line_y(line);
            let (row, x) = Self::x_of(&v, at + pre.caret.min(pre.text.len()));
            if let Some(r) = v.il.rows.get(row) {
                self.caret_rect = Some(Rect::new(ox + x, c.y + y + r.top, 1.0, r.height));
            }
            self.caret = Caret::Bar;
            let end = at + pre.text.len();
            for (ri, r) in v.il.rows.iter().enumerate() {
                let x0 = Self::x_on_row(&v, ri, at);
                let x1 = Self::x_on_row(&v, ri, end);
                if x1 > x0 {
                    self.preedit_lines.push(Rect::new(
                        ox + x0,
                        c.y + y + r.top + r.height - 1.0,
                        x1 - x0,
                        1.0,
                    ));
                }
            }
            return;
        }
        let (line, row, x) = self.caret_place(ctx);
        let v = self.view(line, ctx);
        let cs = ctx.style();
        self.caret = cs.as_ref().map_or(Caret::Bar, |cs| {
            Caret::of(cs, overwrites(ctx.dom(), ctx.node))
        });
        // a block / underscore covers the next character on the row, a
        // space's width at the line's end
        let next_x = match (self.caret, &cs) {
            (Caret::Bar, _) | (_, None) => x,
            (_, Some(cs)) => {
                let at = self.core.caret;
                let nx = if at < self.core.text.len() && !self.core.text[at..].starts_with('\n') {
                    Self::x_on_row(&v, row, self.core.next_boundary(at) - self.starts[line])
                } else {
                    x
                };
                if (nx - x).abs() > 0.5 {
                    nx
                } else {
                    x + ctx.measure.shape(" ", cs).width
                }
            }
        };
        if let Some(r) = v.il.rows.get(row) {
            let y = self.line_y(line);
            self.caret_rect = Some(
                self.caret
                    .rect(ox + x, ox + next_x, c.y + y + r.top, r.height),
            );
        }
        let (sa, sb) = self.core.span();
        if sa == sb {
            return;
        }
        for &(i, y) in &self.visible.clone() {
            let (la, lb) = self.line_range(i);
            if sb < la || sa > lb {
                continue;
            }
            let v = self.view(i, ctx);
            let a = sa.max(la) - la;
            let b = sb.min(lb) - la;
            let past_end = sb > lb;
            let text = &self.core.text[la..lb];
            let last = v.il.rows.len().saturating_sub(1);
            let rtl = self.rtl();
            for (ri, r) in v.il.rows.iter().enumerate() {
                let (ra, rb) = Self::row_range(&v, ri, text);
                let (lo, hi) = (a.max(ra), b.min(rb));
                if lo > hi || (lo == hi && !(ri == last && past_end && a <= rb)) {
                    continue;
                }
                // one span per run of the row it covers: more where it
                // crosses a change of direction (ADR-0202)
                let mut spans = Self::row_spans(&v, ri, lo, hi);
                if spans.is_empty() {
                    let x = if ri == last && v.il.fragments.is_empty() {
                        0.0
                    } else {
                        Self::x_on_row(&v, ri, lo)
                    };
                    spans.push((x, x));
                }
                // the line break, or a soft wrap the selection runs on
                // past: at the row's end, the way it reads
                if (ri == last && past_end) || (ri < last && b > rb) {
                    if rtl {
                        spans[0].0 -= self.char_w * 0.5;
                    } else if let Some(s) = spans.last_mut() {
                        s.1 += self.char_w * 0.5;
                    }
                }
                for (x0, x1) in spans {
                    self.sel_rects.push(Rect::new(
                        ox + x0,
                        c.y + y + r.top,
                        (x1 - x0).max(1.0),
                        r.height,
                    ));
                }
            }
        }
    }

    pub(super) fn place_bar(&mut self, cs: &ComputedStyle) {
        self.bar = None;
        let sb = rwg_paint::ScrollbarStyle::of(cs);
        let c = self.content;
        if sb.thickness <= 0.0 || self.total_h <= c.h + 0.5 {
            return;
        }
        // on the left of a right-to-left textarea (ADR-0202), where its
        // text box starts (the gutter is on the right there)
        let x = if cs.direction.is_rtl() {
            self.frame.x
        } else {
            c.right() - sb.thickness
        };
        let track = Rect::new(x, c.y, sb.thickness, c.h);
        let h = (c.h * c.h / self.total_h).clamp(MIN_THUMB.min(c.h), c.h);
        let range = (self.total_h - c.h).max(1.0);
        let f = (self.scroll_pos() / range).clamp(0.0, 1.0);
        let thumb = Rect::new(track.x, track.y + (track.h - h) * f, track.w, h);
        self.bar = Some(Bar { track, thumb });
    }
}
