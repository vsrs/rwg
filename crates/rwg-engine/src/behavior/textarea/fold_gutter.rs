//! Fold controls share the gutter's first-row geometry. The application
//! knows the ranges and receives requests, including on read-only views (ADR-0365).
use super::*;
use rwg_css::content::{ContentItem, parse_content};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Marker {
    at: usize,
    folded: bool,
}

struct Glyph {
    style: Rc<ComputedStyle>,
    text: String,
    advance: f32,
}

#[derive(Default)]
pub(super) struct FoldGutter {
    // Sorted by logical line and then byte offset. Scrolling only looks
    // up visible lines; edits and mark updates rebuild the index.
    markers: Vec<(usize, Marker)>,
    glyphs: [Option<Glyph>; 2],
    pub(super) width: f32,
    pub(super) buttons: Vec<(Rect, Marker)>,
    pub(super) pressed: Option<Marker>,
}

impl FoldGutter {
    /// Reserve the wider of the two states so a toggle never moves the text.
    pub(super) fn resolve(&mut self, ctx: &mut BehaviorFrameCtx<'_>) -> bool {
        let mut changed = false;
        self.width = 0.0;
        for (slot, (class, fallback)) in self
            .glyphs
            .iter_mut()
            .zip([(ident::EXPANDED, "-"), (ident::COLLAPSED, "+")])
        {
            let Some(style) =
                ctx.virtual_style_in(Some((ident::GUTTER, &[])), ident::EXPANDER, &[class])
            else {
                changed |= slot.take().is_some();
                continue;
            };
            if slot.as_ref().is_none_or(|g| !Rc::ptr_eq(&g.style, &style)) {
                let text = style
                    .raw_get(ident::CONTENT)
                    .and_then(parse_content)
                    .and_then(|items| match items.into_iter().next()? {
                        ContentItem::Text(s) => Some(s),
                        _ => None,
                    })
                    .unwrap_or_else(|| fallback.to_owned());
                let advance = ctx.measure.shape(&text, &style).width;
                *slot = Some(Glyph {
                    style,
                    text,
                    advance,
                });
                changed = true;
            }
            if let Some(glyph) = slot {
                self.width = self
                    .width
                    .max(px(glyph.style.width).max(16.0).max(glyph.advance + 4.0));
            }
        }
        changed
    }

    pub(super) fn place(&mut self, line: usize, rect: Rect) {
        let i = self.markers.partition_point(|&(n, _)| n < line);
        if let Some(&(n, marker)) = self.markers.get(i)
            && n == line
        {
            self.buttons.push((rect, marker));
        }
    }

    pub(super) fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        for &(rect, marker) in &self.buttons {
            let Some(glyph) = &self.glyphs[usize::from(marker.folded)] else {
                continue;
            };
            let style = &glyph.style;
            if style.background_color.a > 0 {
                ctx.canvas.fill_rect(rect, style.background_color);
            }
            let point = Point::new(
                rect.x + (rect.w - glyph.advance) * 0.5,
                rect.y + (rect.h - style.line_height_px()) * 0.5,
            );
            ctx.canvas
                .draw_text(point, &rwg_paint::text_run(style, &glyph.text, None, 0));
        }
    }
}

impl TextArea {
    pub(super) fn index_markers(&mut self) {
        if !std::mem::take(&mut self.markers_dirty) {
            return;
        }
        let mut gutter = self.fold_gutter.take();
        if let Some(g) = &mut gutter {
            g.markers.clear();
            g.pressed = None;
        }
        for m in self.layers.iter().flat_map(|(_, marks)| marks) {
            if let MarkKind::FoldMarker { folded } = m.mark.kind {
                let marker = Marker { at: m.from, folded };
                gutter
                    .get_or_insert_with(Default::default)
                    .markers
                    .push((self.lline_of(m.from), marker));
            }
        }
        if let Some(mut g) = gutter.filter(|g| !g.markers.is_empty()) {
            g.markers.sort_by_key(|&(line, m)| (line, m.at));
            self.fold_gutter = Some(g);
        }
    }

    pub(super) fn fold_width(&self, gutter_width: f32) -> f32 {
        self.fold_gutter
            .as_ref()
            .map_or(0.0, |g| g.width.min(gutter_width))
    }

    pub(super) fn fold_hit(&self, p: Point) -> Option<Marker> {
        let gutter = self.fold_gutter.as_ref()?;
        if self.gutter.is_none() || !self.frame.contains(p) {
            return None;
        }
        gutter
            .buttons
            .iter()
            .find(|(rect, _)| rect.contains(p))
            .map(|&(_, m)| m)
    }

    pub(super) fn release_fold(
        &mut self,
        node: NodeId,
        event: &mut Event,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        let Some(marker) = self.fold_gutter.as_mut().and_then(|g| g.pressed.take()) else {
            return;
        };
        let Some(m) = event.mouse() else { return };
        if m.button != MouseButton::Left
            || self.fold_hit(ctx.document_point(node, m.pos)) != Some(marker)
        {
            return;
        }
        event.prevent_default();
        let at = self.utf16_at(marker.at);
        let folded = !marker.folded;
        ctx.post(move |doc| {
            let detail = format!(r#"{{"at":{at},"folded":{folded}}}"#);
            doc.dispatch_event(
                Event::new(EventType::parse("foldtoggle"), node)
                    .with_data(EventData::Custom(detail))
                    .not_cancelable(),
            );
        });
    }
}
