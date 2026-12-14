//! `<textarea>`: highlighting (ADR-0141 section 5).

use super::*;

impl TextArea {
    // --- highlighting --------------------------------------------------------

    /// Bring the highlighting up to the visible lines and on in the
    /// background (ADR-0141 section 5): a Rust highlighter runs here, a script one
    /// gets a batch for the pump and its answer next pass.
    pub(super) fn highlight(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let rust: Option<(u64, Rc<dyn DynHighlighter>)> =
            ctx.d.highlighters.get(&ctx.node).cloned();
        #[cfg(feature = "script")]
        let source = match (&rust, self.script_hl) {
            (Some((g, _)), _) => Some(g * 2),
            (None, true) => Some(self.script_gen * 2 + 1),
            _ => None,
        };
        #[cfg(not(feature = "script"))]
        let source = rust.as_ref().map(|(g, _)| g * 2);
        #[cfg(feature = "script")]
        let answers = ctx.d.hl_answers.remove(&ctx.node).unwrap_or_default();
        if source != self.hl.source {
            self.hl.styles.fill(None);
            self.reset_layouts();
            self.hl.ends.iter_mut().for_each(|e| *e = None);
            self.hl.frontier = 0;
            self.hl.trusted = 0;
            #[cfg(feature = "script")]
            {
                self.hl.awaiting = false;
            }
            self.hl.source = source;
            let n = if source.is_some() {
                self.line_count()
            } else {
                0
            };
            self.hl.styles.resize(n, None);
            self.hl.ends.resize(n, None);
        }
        let n = self.line_count();
        if source.is_none() || self.hl.frontier >= n {
            return;
        }
        // through the screen's lines, then a budget more
        let rows = (self.content.h / self.line_h.max(1.0)).ceil() as usize + 2;
        let need = (self.top + rows).min(n);
        let goal = need.max(self.hl.frontier + HL_BUDGET).min(n);
        match rust {
            Some((_, h)) => {
                while self.hl.frontier < goal {
                    let i = self.hl.frontier;
                    let state = match i {
                        0 => h.start(),
                        _ => self.hl.ends[i - 1].clone().unwrap_or_else(|| h.start()),
                    };
                    let (a, b) = self.lline_range(i);
                    let mut style = LineStyle::default();
                    let end = h.line(&self.core.text[a..b], &state, &mut style);
                    self.apply_line(i, style, end);
                }
            }
            #[cfg(not(feature = "script"))]
            None => {}
            #[cfg(feature = "script")]
            None => {
                for a in answers {
                    if a.generation != self.script_gen || a.first_line != self.hl.frontier {
                        continue;
                    }
                    for (style, end) in a.lines {
                        let i = self.hl.frontier;
                        if i >= n {
                            break;
                        }
                        self.apply_line(i, style, HlState::Script(end));
                    }
                    self.hl.awaiting = false;
                }
                if !self.hl.awaiting && self.hl.frontier < n {
                    let first = self.hl.frontier;
                    let state = match first {
                        0 => Rc::from("null"),
                        _ => match &self.hl.ends[first - 1] {
                            Some(HlState::Script(s)) => s.clone(),
                            _ => Rc::from("null"),
                        },
                    };
                    let texts = (first..(first + HL_BUDGET).min(n))
                        .map(|i| {
                            let (a, b) = self.lline_range(i);
                            self.core.text[a..b].to_string()
                        })
                        .collect();
                    ctx.d.hl_batches.push(crate::highlight::ScriptBatch {
                        node: ctx.node,
                        generation: self.script_gen,
                        first_line: first,
                        state,
                        texts,
                    });
                    self.hl.awaiting = true;
                }
            }
        }
        if self.hl.frontier < n {
            // more to do: another frame
            self.geom_dirty = true;
            ctx.request_paint_subtree();
        }
    }

    /// Line `i` is now styled `style` and ends in `end`.
    pub(super) fn apply_line(&mut self, i: usize, style: LineStyle, end: HlState) {
        if self.hl.styles[i].as_deref() != Some(&style) {
            self.hl.styles[i] = Some(Rc::new(style));
            self.forget_line(i);
        }
        let old = self.hl.ends[i].replace(end);
        let same_end = old.is_some() && old == self.hl.ends[i];
        self.hl.frontier = i + 1;
        if same_end {
            // the text below starts as it did: what was styled still holds
            let hl = &mut self.hl;
            while hl.frontier < hl.trusted
                && hl.styles[hl.frontier].is_some()
                && hl.ends[hl.frontier].is_some()
            {
                hl.frontier += 1;
            }
        } else if old.is_some() {
            // the state below changed: what follows is suspect
            self.hl.trusted = self.hl.frontier;
        }
        self.hl.trusted = self.hl.trusted.max(self.hl.frontier);
    }
}
