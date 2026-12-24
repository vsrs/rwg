//! `<textarea>`: editing: keys, typing, the clipboard, undo.

use super::*;
use rwg_value::names::ident;

impl TextArea {
    /// It reads right to left (ADR-0202): the arrows swap.
    pub(super) fn rtl(&self) -> bool {
        self.style.as_ref().is_some_and(|s| s.direction.is_rtl())
    }

    // --- editing -------------------------------------------------------------

    pub(super) fn mark_dirty(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        self.geom_dirty = true;
        ctx.request_paint_subtree(node);
    }

    /// The text changed: repaint, keep the caret in view, fire `input`;
    /// `change` waits for blur (ADR-0157). Nothing is written to an
    /// attribute.
    pub(super) fn commit(&mut self, node: NodeId, input: InputData, ctx: &mut BehaviorCtx<'_>) {
        self.reveal = true;
        self.goal_x = None;
        self.pending_change = true;
        self.mark_dirty(node, ctx);
        ctx.post(move |doc| {
            doc.dispatch_event(
                Event::new(EventKind::Input, node)
                    .with_data(EventData::Input(input))
                    .not_cancelable(),
            );
        });
    }

    pub(super) fn read_only(node: NodeId, ctx: &BehaviorCtx<'_>) -> bool {
        ctx.dom().get_attribute(node, ident::READONLY).is_some()
    }

    pub(super) fn max_len(node: NodeId, ctx: &BehaviorCtx<'_>) -> Option<usize> {
        ctx.dom()
            .get_attribute(node, ident::MAXLENGTH)
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&m| m > 0)
    }

    pub(super) fn can(&self, input_type: InputType) -> bool {
        let (a, b) = self.core.span();
        match input_type {
            InputType::DeleteContentBackward | InputType::DeleteWordBackward => {
                a != b || self.core.caret > 0
            }
            InputType::DeleteContentForward | InputType::DeleteWordForward => {
                a != b || self.core.caret < self.core.text.len()
            }
            InputType::HistoryUndo => self.core.can_undo(),
            InputType::HistoryRedo => self.core.can_redo(),
            InputType::FormatIndent | InputType::FormatOutdent => !self
                .indent_edits(input_type == InputType::FormatOutdent)
                .0
                .is_empty(),
            _ => false,
        }
    }

    /// The logical lines Tab / Shift+Tab work on (ADR-0158): every line
    /// the selection touches, but one it only reaches the start of.
    pub(super) fn selected_lines(&self) -> (usize, usize) {
        let (a, b) = self.core.span();
        let first = self.lline_of(a);
        let mut last = self.lline_of(b);
        if last > first && self.lline_range(last).0 == b {
            last -= 1;
        }
        (first, last)
    }

    /// `tab-size` in spaces; a length, in the field's typical advance.
    fn tab_spaces(&self) -> usize {
        match self.style.as_ref().map(|s| s.inh().tab_size) {
            Some(TabSize::Spaces(n)) => n.round().max(1.0) as usize,
            Some(TabSize::Px(w)) => (w / self.char_w.max(1.0)).round().max(1.0) as usize,
            None => 8,
        }
    }

    /// `tab-key: spaces` (ADR-0158): Tab types spaces, not a tab.
    fn tabs_as_spaces(&self) -> bool {
        self.style
            .as_ref()
            .is_some_and(|s| s.inh().tab_key == TabKey::Spaces)
    }

    /// What Tab types at the selection's start: a tab, or with
    /// `tab-key: spaces` the spaces up to the next tab stop, the columns
    /// counted in characters (a tab reaching its stop).
    pub(super) fn tab_text(&self) -> String {
        if !self.tabs_as_spaces() {
            return "\t".to_string();
        }
        let n = self.tab_spaces();
        let a = self.core.span().0;
        let start = self.lline_range(self.lline_of(a)).0;
        let col = self.core.text[start..a]
            .chars()
            .fold(0, |c, ch| if ch == '\t' { (c / n + 1) * n } else { c + 1 });
        " ".repeat(n - col % n)
    }

    /// The edits indenting the selected lines (a tab, or `tab-size`
    /// spaces, before each but an empty one) or outdenting them (a leading
    /// tab off, else up to `tab-size` spaces), and the selection after
    /// them: it moves with its text, a start at a line's start staying
    /// there.
    pub(super) fn indent_edits(&self, outdent: bool) -> (Vec<Replacement>, (usize, usize)) {
        let (first, last) = self.selected_lines();
        let spaces = self.tab_spaces();
        let unit = if self.tabs_as_spaces() {
            " ".repeat(spaces)
        } else {
            "\t".to_string()
        };
        let mut edits = Vec::new();
        for i in first..=last {
            let (a, b) = self.lline_range(i);
            let line = &self.core.text[a..b];
            if outdent {
                let n = if line.starts_with('\t') {
                    1
                } else {
                    line.bytes().take(spaces).take_while(|&c| c == b' ').count()
                };
                if n > 0 {
                    edits.push((a, a + n, String::new()));
                }
            } else if a < b {
                edits.push((a, a, unit.clone()));
            }
        }
        let lo = self.core.anchor.min(self.core.caret);
        let moved = |p: usize| {
            let mut q = p;
            for (a, b, s) in &edits {
                let (a, b) = (*a, *b);
                if p > b || (p == b && (a != b || p != lo)) {
                    q = q + s.len() - (b - a);
                } else if p > a {
                    q -= p - a;
                }
            }
            q
        };
        let sel = (moved(self.core.anchor), moved(self.core.caret));
        (edits, sel)
    }

    pub(super) fn request(&self, node: NodeId, input_type: InputType, ctx: &mut BehaviorCtx<'_>) {
        if self.can(input_type) {
            ctx.post_default_action(move |doc| doc.edit_input(node, input_type));
        }
    }

    pub(super) fn on_text(
        &mut self,
        node: NodeId,
        text: &str,
        input_type: InputType,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        let was_composing = self.preedit.take().is_some();
        if Self::read_only(node, ctx) {
            self.mark_dirty(node, ctx);
            return;
        }
        // line breaks as `\n`; other control characters but a tab dropped
        let mut text: String = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
            .collect();
        // typed keys replace the next characters in overwrite mode, never a
        // fold or other replaced range; Enter, an IME's commit and a paste
        // insert (ADR-0143)
        let (oa, ob) = self.core.overwrite_span(&text);
        let over = !was_composing
            && input_type == InputType::InsertText
            && !text.contains('\n')
            && overwrites(ctx.dom(), node)
            && !self
                .replaced_on(self.line_of(oa))
                .iter()
                .any(|&(a, b)| a < ob.max(oa + 1) && oa < b);
        if let Some(m) = Self::max_len(node, ctx) {
            let replaced = if over {
                self.core.text[oa..ob].chars().count()
            } else {
                self.core.selected().chars().count()
            };
            let kept = self.core.text.chars().count() - replaced;
            let room = m.saturating_sub(kept);
            if let Some((cut, _)) = text.char_indices().nth(room) {
                text.truncate(cut);
            }
        }
        if text.is_empty() {
            self.mark_dirty(node, ctx);
            return;
        }
        // a line break ends the typing run and is a step of its own
        // (ADR-0158): undo takes back the last line typed, then the break
        let typed = input_type == InputType::InsertText;
        let kind = if was_composing || !typed {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        if over {
            self.core.overwrite(&text, kind);
        } else {
            self.core.insert(&text, kind);
        }
        self.sync_lines();
        self.commit(
            node,
            InputData {
                input_type,
                data: Some(text),
            },
            ctx,
        );
    }

    pub(super) fn on_key(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let Some(k) = event.key() else { return };
        // the key as this platform's editors read it (ADR-0243)
        let (key, mods) = ctx.key_bindings().edit_chord(&k.key, k.code, k.mods);
        let k = &crate::events::KeyData {
            key,
            mods,
            code: k.code,
            repeat: k.repeat,
        };
        let extend = k.mods.shift;
        let ro = Self::read_only(node, ctx);
        let shortcut = (k.mods.ctrl && !k.mods.alt) || k.mods.meta;
        let key = k.key.clone();
        if shortcut {
            match &key {
                _ if k.shortcut('a') => self.core.select(0, self.core.text.len()),
                _ if k.shortcut('z') && !ro => {
                    let t = if extend {
                        InputType::HistoryRedo
                    } else {
                        InputType::HistoryUndo
                    };
                    self.request(node, t, ctx);
                    return;
                }
                _ if k.shortcut('y') && !ro => {
                    self.request(node, InputType::HistoryRedo, ctx);
                    return;
                }
                // swapped in a right-to-left textarea (ADR-0202)
                Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                    let to = if key.is(NamedKey::ArrowRight) != self.rtl() {
                        self.core.next_word(self.core.caret)
                    } else {
                        self.core.prev_word(self.core.caret)
                    };
                    self.core.move_caret(to, extend)
                }
                Key::Named(NamedKey::Home) => self.core.move_caret(0, extend),
                Key::Named(NamedKey::End) => self.core.move_caret(self.core.text.len(), extend),
                Key::Named(NamedKey::Backspace) if !ro => {
                    self.request(node, InputType::DeleteWordBackward, ctx);
                    return;
                }
                Key::Named(NamedKey::Delete) if !ro => {
                    self.request(node, InputType::DeleteWordForward, ctx);
                    return;
                }
                _ if k.shortcut('c') || key.is(NamedKey::Insert) => {
                    ctx.post_default_action(move |doc| doc.clipboard_action(node, EventKind::Copy));
                    return;
                }
                _ if k.shortcut('x') && !ro => {
                    ctx.post_default_action(move |doc| doc.clipboard_action(node, EventKind::Cut));
                    return;
                }
                _ if k.shortcut('v') && !ro => {
                    ctx.post_default_action(move |doc| {
                        doc.clipboard_action(node, EventKind::Paste)
                    });
                    return;
                }
                _ => return,
            }
            self.goal_x = None;
            self.reveal = true;
            event.prevent_default();
            self.mark_dirty(node, ctx);
            return;
        }
        if k.mods.shift && !k.mods.alt && (key.is(NamedKey::Delete) || key.is(NamedKey::Insert)) {
            if !ro {
                let ty = if key.is(NamedKey::Delete) {
                    EventKind::Cut
                } else {
                    EventKind::Paste
                };
                ctx.post_default_action(move |doc| doc.clipboard_action(node, ty));
            }
            return;
        }
        let mut keep_goal = false;
        match key.named() {
            Some(NamedKey::Enter) if !ro && !k.mods.alt => {
                ctx.post_default_action(move |doc| {
                    doc.insert_text(node, "\n", InputType::InsertLineBreak)
                });
                // not cancelled here: a cancelled `keydown` drops it
                return;
            }
            // `tab-key: insert | spaces` (ADR-0158): Tab types a tab (or
            // spaces), or indents the lines a selection spans; Shift+Tab
            // outdents. Neither moves focus (Ctrl+Tab doesn't get here:
            // it's the page's)
            Some(NamedKey::Tab)
                if !ro
                    && !k.mods.alt
                    && ctx
                        .style(node)
                        .is_some_and(|s| s.inh().tab_key != TabKey::Focus) =>
            {
                // the focus move is the keydown's default: cancelled here;
                // the edit still goes through `beforeinput`
                let shift = k.mods.shift;
                event.prevent_default();
                let (first, last) = self.selected_lines();
                let ty = if shift {
                    InputType::FormatOutdent
                } else if first != last {
                    InputType::FormatIndent
                } else {
                    let text = self.tab_text();
                    ctx.post(move |doc| {
                        doc.insert_text(node, &text, InputType::InsertText);
                    });
                    return;
                };
                if self.can(ty) {
                    ctx.post(move |doc| doc.edit_input(node, ty));
                }
                return;
            }
            Some(NamedKey::Backspace) if !ro => {
                self.request(node, InputType::DeleteContentBackward, ctx);
                return;
            }
            Some(NamedKey::Delete) if !ro => {
                self.request(node, InputType::DeleteContentForward, ctx);
                return;
            }
            Some(NamedKey::Backspace | NamedKey::Delete | NamedKey::Enter) => {}
            // the way they point in mixed text (ADR-0225), else swapped in
            // a right-to-left textarea (ADR-0202): resolved in the frame,
            // which has the rows
            Some(n @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                self.pending = Some(Pending::Across {
                    right: n == NamedKey::ArrowRight,
                    extend,
                });
            }
            Some(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                let rows = if key.is(NamedKey::ArrowUp) { -1 } else { 1 };
                self.pending = Some(Pending::Rows { rows, extend });
                keep_goal = true;
            }
            Some(NamedKey::PageUp | NamedKey::PageDown) => {
                self.pending = Some(Pending::Page {
                    down: key.is(NamedKey::PageDown),
                    extend,
                });
                keep_goal = true;
            }
            Some(NamedKey::Home | NamedKey::End) => {
                self.pending = Some(Pending::RowEdge {
                    end: key.is(NamedKey::End),
                    extend,
                })
            }
            // overwrite mode, the field's `:overwrite` state (ADR-0143)
            Some(NamedKey::Insert) if !ro && !k.mods.alt => {
                toggle_overwrite(node, ctx);
                keep_goal = true;
            }
            _ => return,
        }
        if !keep_goal {
            self.goal_x = None;
        }
        self.reveal = true;
        event.prevent_default();
        self.mark_dirty(node, ctx);
    }

    pub(super) fn on_mouse_down(
        &mut self,
        node: NodeId,
        event: &mut Event,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        let Some(m) = event.mouse() else { return };
        // a click on an element placed in the text is the element's
        if event.target != node {
            return;
        }
        if m.button != MouseButton::Left {
            return;
        }
        let p = ctx.document_point(node, m.pos);
        let hit = self.fold_hit(p);
        if let Some(folds) = &mut self.fold_gutter {
            folds.pressed = hit;
        }
        if hit.is_some() {
            event.prevent_default();
            return;
        }
        if let Some(bar) = self.bar.filter(|b| b.track.contains(p)) {
            event.prevent_default();
            if bar.thumb.contains(p) {
                self.bar_grab = Some(p.y - bar.thumb.y);
                ctx.post(move |doc| {
                    doc.set_pointer_capture(node);
                });
            } else {
                let page = (self.content.h - self.line_h).max(self.line_h);
                self.scroll_by(if p.y < bar.thumb.y { -page } else { page });
            }
            self.mark_dirty(node, ctx);
            return;
        }
        let mode = match m.detail {
            d if d >= 3 => HitMode::Line,
            2 => HitMode::Word,
            _ if m.mods.shift => HitMode::Extend,
            _ => HitMode::Set,
        };
        self.dragging = matches!(mode, HitMode::Set | HitMode::Extend);
        self.drag_at = self.dragging.then_some(p);
        self.drag_tick = None;
        if self.dragging {
            ctx.post(move |doc| {
                doc.set_pointer_capture(node);
            });
        }
        self.pending = Some(Pending::Hit { p, mode });
        self.core.break_run();
        self.mark_dirty(node, ctx);
    }

    pub(super) fn on_mouse_move(
        &mut self,
        node: NodeId,
        event: &mut Event,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        let Some(m) = event.mouse() else { return };
        let p = ctx.document_point(node, m.pos);
        if m.buttons & crate::events::buttons::LEFT == 0 {
            self.dragging = false;
            self.drag_at = None;
            self.bar_grab = None;
            return;
        }
        if let (Some(grab), Some(bar)) = (self.bar_grab, self.bar) {
            let span = (bar.track.h - bar.thumb.h).max(1.0);
            let f = ((p.y - grab - bar.track.y) / span).clamp(0.0, 1.0);
            let range = (self.total_h - self.content.h).max(0.0);
            self.scroll_to(f * range);
            self.mark_dirty(node, ctx);
            return;
        }
        if self.dragging {
            self.drag_at = Some(p);
            self.pending = Some(Pending::Hit {
                p,
                mode: HitMode::Extend,
            });
            self.mark_dirty(node, ctx);
        }
    }

    /// A selecting drag held past an edge scrolls on its own, faster the
    /// farther out, and the selection follows (ADR-0149): every frame,
    /// asking for the next one.
    pub(super) fn drag_scroll(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(p) = self.drag_at.filter(|_| self.dragging) else {
            self.drag_tick = None;
            return;
        };
        let c = self.content;
        let past = |v: f32, lo: f32, hi: f32| {
            if v < lo {
                v - lo
            } else if v > hi {
                v - hi
            } else {
                0.0
            }
        };
        let dy = past(p.y, c.y, c.bottom());
        let dx = if self.wrap {
            0.0
        } else {
            past(p.x, c.x, c.right())
        };
        if dx == 0.0 && dy == 0.0 {
            self.drag_tick = None;
            return;
        }
        let now = ctx.now();
        let dt = self.drag_tick.map_or(0.0, |t| (now - t).clamp(0.0, 100.0)) as f32;
        self.drag_tick = Some(now);
        // px a second: a slow start, up to ~1.8k px/s at 150 px out
        let step = |d: f32| d.signum() * (40.0 + 12.0 * d.abs().min(150.0)) * dt / 1000.0;
        if dy != 0.0 {
            self.scroll_by(step(dy));
        }
        if dx != 0.0 {
            self.scroll_x = (self.scroll_x + step(dx)).max(0.0);
        }
        if self.pending.is_none() {
            self.pending = Some(Pending::Hit {
                p,
                mode: HitMode::Extend,
            });
        }
        self.geom_dirty = true;
        ctx.request_frame();
    }

    // Script may read the selection synchronously from an input listener
    // before sync_lines has consumed that edit.
    fn indexed(&self) -> bool {
        !self.starts16.is_empty()
            && self.resets_seen == self.core.resets()
            && !self.core.has_changes()
    }

    pub(super) fn utf16_at(&self, b: usize) -> usize {
        if !self.indexed() {
            return self.core.utf16_at(b);
        }
        let b = b.min(self.core.text.len());
        let i = self.lline_of(b);
        self.starts16[i] + self.core.text[self.starts[i]..b].encode_utf16().count()
    }

    pub(super) fn byte_at_utf16(&self, u: usize) -> usize {
        if self.indexed() {
            self.byte_of_utf16(u)
        } else {
            self.core.byte_at_utf16(u)
        }
    }
}
