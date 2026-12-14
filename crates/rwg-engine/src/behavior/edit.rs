//! The `edit` behavior: the one-line text field (`<input>`) and the
//! caret, selection and clipboard it shares with `textarea` (ADR-0038).

use super::*;
use rwg_value::names::ident;
#[cfg(feature = "a11y")]
use unicode_segmentation::UnicodeSegmentation;

/// `<input>` (text-like types) - a single-line text editor (ADR-0038).
///
/// Owns the edit buffer + caret; mirrors the buffer into the `value` attribute
/// on every change and fires `input` then `change` live, not only on commit.
/// Character input rides the `keydown` event
/// (`KeyData::key` is already the layout-correct character); no `WM_CHAR` / IME
/// path yet. Renders itself via [`Behavior::paint`]; caret / selection / scroll
/// geometry is measured once per pump in [`Behavior::on_frame`] (the only place
/// a control can reach a `TextMeasure`) and cached for paint to replay.
#[derive(Default)]
pub(crate) struct Edit {
    /// the edit buffer, kept in sync with the `value` attribute, with its
    /// caret, selection and undo (ADR-0141 section 2)
    core: TextEditCore,
    /// set while we write our *own* buffer back to `value`, so the resulting
    /// `attribute_changed` isn't mistaken for an outside edit.
    echo: bool,
    /// a left-button drag started in this field is selecting text
    dragging: bool,
    /// the field's `::selection` style: what paints the selection (ADR-0194)
    selection: Option<Rc<ComputedStyle>>,
    /// the user edited the value since the last `change`: the next commit
    /// (blur, Enter) fires one (ADR-0157)
    pending_change: bool,
    /// where the drag's pointer last was (document x), and the frame time
    /// it last scrolled at: held past an edge, it keeps scrolling
    /// (ADR-0149)
    drag_x: Option<f32>,
    drag_tick: Option<f64>,
    /// a pending pointer caret placement `(anchor_x, caret_x, mode)` in
    /// document px, recorded on `mousedown` / drag; `on_frame` resolves it
    /// against measured text.
    pending_hit: Option<(Option<f32>, f32, EditHitMode)>,
    /// the cached geometry is stale - `on_frame` should recompute it. Set on
    /// any edit / caret move; cleared once `on_frame` has run.
    geom_dirty: bool,
    /// `on_frame` has shaped the shown text at least once (so `paint` may use
    /// `shaped`). Independent of focus - every edit field is measured.
    shaped_once: bool,
    /// the content width and style the geometry was measured for: a
    /// change of either (a resized field, a new font size) measures again
    measured: Option<(f32, Rc<ComputedStyle>)>,
    // --- pixel geometry, computed by `on_frame`, replayed by `paint` ---
    /// this field is focused and should draw its caret / selection
    showing: bool,
    /// horizontal text scroll (px >= 0) that keeps the caret visible
    scroll_x: f32,
    /// caret rect, document coords (`Some` while `showing`)
    caret_rect: Option<Rect>,
    /// the caret's shape the rect was made for (ADR-0143)
    caret: Caret,
    /// selection highlight rects, document coords: one, or more where it
    /// crosses a change of direction (ADR-0202)
    sel_rects: Vec<Rect>,
    /// the field reads right to left: its `direction`, or for `dir=auto`
    /// its value's first strong letter (ADR-0202)
    rtl: bool,
    /// how far the text starts in from the content box's left: a
    /// right-to-left value shorter than the field is against its right
    align_x: f32,
    /// the same for the placeholder, which an empty right-to-left field
    /// shows against its right (ADR-0204)
    placeholder_x: f32,
    /// the shown text as `on_frame`'s one shaping pass left it: its glyph
    /// runs, which `paint` draws (ADR-0040: colour emoji, complex scripts -
    /// empty until shaped, or for the placeholder), its ascent (their
    /// baseline offset), and its clusters, where a screen reader finds the
    /// characters (ADR-0210)
    shaped: rwg_layout::Shaped,
    /// the line the text is on, document coordinates, from where it starts
    /// unscrolled
    text_line: Rect,
    /// where the arrows left the caret in mixed text (ADR-0225): its byte
    /// and its x on the shaped line. Where the direction changes a byte has
    /// two places; this says which, while the caret is at that byte and
    /// it's still one of them. A click forgets it.
    caret_hint: Option<(usize, f32)>,
    /// an IME composition in progress (ADR-0083): shown at the selection,
    /// not part of `text` until committed
    preedit: Option<crate::events::CompositionData>,
    /// what `paint` draws while composing: `text` with the preedit in place
    display: Option<String>,
    /// preedit underlines, document x ranges; `true` = the clause being
    /// converted (drawn thicker)
    preedit_lines: Vec<(f32, f32, bool)>,
}

/// A field reads right to left: by its `direction`, or for `dir=auto`
/// (`unicode-bidi: plaintext`) by its value's first strong letter
/// (ADR-0202).
fn field_rtl(cs: &ComputedStyle, value: &str) -> bool {
    #[cfg(feature = "bidi")]
    if cs.rare().unicode_bidi == rwg_css::properties::UnicodeBidi::Plaintext {
        return rwg_layout::bidi::first_strong(value).unwrap_or(cs.direction.is_rtl());
    }
    #[cfg(not(feature = "bidi"))]
    let _ = value;
    cs.direction.is_rtl()
}

/// How far in from the left a field's text (`text_w` wide) starts in a
/// field `cw` wide: by its `text-align` in the field's direction, as in
/// browsers (ADR-0276) - `start`, the default, at the right of a
/// right-to-left one - with the caret's pixel kept at the end. Text wider
/// than the field starts at its left; the scroll keeps the caret in view.
fn align_x(rtl: bool, align: rwg_css::properties::TextAlign, text_w: f32, cw: f32) -> f32 {
    use rwg_css::properties::TextAlign;
    let room = (cw - 1.0 - text_w).max(0.0);
    match align {
        TextAlign::Center => room / 2.0,
        TextAlign::Right => room,
        TextAlign::Left => 0.0,
        TextAlign::End if !rtl => room,
        TextAlign::Start | TextAlign::Justify if rtl => room,
        _ => 0.0,
    }
}

/// The caret's x at byte `b` of `shaped`: at the very start or end of the
/// text, the line's edge the way the field reads - the end of a
/// right-to-left field is its left even when a number ends it (ADR-0202).
fn edge_caret(shaped: &rwg_layout::Shaped, b: usize, rtl: bool) -> f32 {
    if b == 0 {
        if rtl { shaped.width } else { 0.0 }
    } else if b >= shaped.text_len as usize {
        if rtl { 0.0 } else { shaped.width }
    } else {
        shaped.caret_x(b)
    }
}

/// The caret's x at byte `b` of `shaped`: where the arrows left it, if
/// that's still a place of `b` (ADR-0225), else [`edge_caret`]'s.
fn caret_at(shaped: &rwg_layout::Shaped, b: usize, rtl: bool, hint: Option<(usize, f32)>) -> f32 {
    if let Some((hb, x)) = hint
        && hb == b
        && !shaped.visual().is_empty()
        && shaped
            .caret_stops()
            .iter()
            .any(|s| s.byte == b && (s.x - x).abs() < 0.5)
    {
        return x;
    }
    edge_caret(shaped, b, rtl)
}

/// Muted colour for placeholder text.
fn placeholder_color(base: rwg_value::Color) -> rwg_value::Color {
    base.with_alpha((base.a as f32 * 0.55) as u8)
}

/// An element whose behavior draws a blinking text caret while focused:
/// a text-like `<input>` and a `<textarea>`.
pub(crate) fn has_text_caret(dom: &Dom, id: NodeId) -> bool {
    is_text_input(dom, id)
        || dom
            .node(id)
            .as_element()
            .is_some_and(|el| el.name.eq_ignore_ascii_case(ident::TEXTAREA))
}

/// The caret a text field draws (ADR-0143): `caret-shape`, with `auto` a
/// bar, or a block while the field overwrites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Caret {
    #[default]
    Bar,
    Block,
    Underscore,
}

impl Caret {
    /// `cs`'s caret for a field that `overwrites` or not.
    pub(crate) fn of(cs: &ComputedStyle, overwrites: bool) -> Caret {
        use rwg_css::properties::CaretShape;
        match cs.inh().caret_shape {
            CaretShape::Auto if overwrites => Caret::Block,
            CaretShape::Auto | CaretShape::Bar => Caret::Bar,
            CaretShape::Block => Caret::Block,
            CaretShape::Underscore => Caret::Underscore,
        }
    }

    /// The caret at `x` on a row from `top`, `h` high; `next` is the x the
    /// next character ends at (a block and an underscore cover it).
    pub(crate) fn rect(self, x: f32, next: f32, top: f32, h: f32) -> Rect {
        let (x0, w) = (x.min(next), (next - x).abs().max(1.0));
        match self {
            Caret::Bar => Rect::new(x, top, 1.0, h),
            Caret::Block => Rect::new(x0, top, w, h),
            Caret::Underscore => {
                let t = 2.0f32.min(h);
                Rect::new(x0, top + h - t, w, t)
            }
        }
    }

    /// Its colour: `caret-color`, else `color`.
    pub(crate) fn color(self, cs: &ComputedStyle) -> rwg_value::Color {
        cs.inh().caret_color.unwrap_or(cs.color)
    }

    /// For a block, how to draw the characters it covers (ADR-0146): a
    /// text colour -> the colour inside the block. `caret-foreground`, or
    /// for `auto` the field's background - black or white, whichever
    /// stands out on the caret, when that is transparent - mixed with the
    /// text's own colour by the caret's alpha, so a block that fades out
    /// (a `@keyframes` blink) gives the character back as it was. `None`
    /// for a bar or an underscore, which cover nothing, and for a block
    /// that isn't there.
    pub(crate) fn foreground(
        self,
        cs: &ComputedStyle,
    ) -> Option<impl Fn(rwg_value::Color) -> rwg_value::Color> {
        let caret = self.color(cs);
        if self != Caret::Block || caret.a == 0 {
            return None;
        }
        let fg = cs.inh().caret_foreground.unwrap_or_else(|| {
            if cs.background_color.a > 0 {
                cs.background_color.with_alpha(255)
            } else {
                contrast_on(caret)
            }
        });
        let a = caret.a as f32 / 255.0;
        Some(move |text: rwg_value::Color| crate::animation::mix(text, fg, a))
    }
}

/// Black or white, whichever stands out more on `c`.
fn contrast_on(c: rwg_value::Color) -> rwg_value::Color {
    let luma = 0.2126 * c.r as f32 + 0.7152 * c.g as f32 + 0.0722 * c.b as f32;
    if luma > 140.0 {
        rwg_value::Color::rgb(0, 0, 0)
    } else {
        rwg_value::Color::rgb(0xff, 0xff, 0xff)
    }
}

/// How long a caret styled `cs` stays on, then off, in ms (ADR-0144):
/// its `caret-blink-time`, or the system's (`system`); `None` when it
/// doesn't blink - `caret-animation: manual`, a time of zero, or a
/// system caret that doesn't blink.
pub(crate) fn caret_blink_ms(cs: &ComputedStyle, system: Option<f32>) -> Option<f32> {
    let i = cs.inh();
    if i.caret_animation == rwg_css::properties::CaretAnimation::Manual {
        return None;
    }
    i.caret_blink_time.or(system).filter(|&ms| ms > 0.0)
}

/// Whether `node` types over its text (`:overwrite`, ADR-0143).
pub(crate) fn overwrites(dom: &Dom, node: NodeId) -> bool {
    dom.has_state(node, StateKind::Overwrite)
}

/// Insert: switch `node` between inserting and overwriting.
pub(crate) fn toggle_overwrite(node: NodeId, ctx: &mut BehaviorCtx<'_>) {
    let on = !overwrites(ctx.dom(), node);
    ctx.set_state(node, StateKind::Overwrite, on);
}

/// Re-read the control's `::selection` style into `held`; repaint this frame
/// if it changed - the element's own style may not have (ADR-0194). Asked
/// only while there is a selection: typing doesn't pay for it.
pub(crate) fn refresh_selection(
    held: &mut Option<Rc<ComputedStyle>>,
    ctx: &mut BehaviorFrameCtx<'_>,
) {
    let now = ctx.pseudo_style(ident::SELECTION);
    let same = match (&now, &*held) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if !same {
        *held = now;
        ctx.request_paint_subtree();
    }
}

/// What a selection is filled with: `::selection`'s `background-color`.
pub(crate) fn selection_fill(selection: &Option<Rc<ComputedStyle>>) -> rwg_value::Color {
    selection
        .as_ref()
        .map_or(rwg_value::Color::TRANSPARENT, |s| s.background_color)
}

/// `<input>` with a text-like `type` (or none) - the elements `edit` attaches
/// to and the ones that render a `value`.
pub(crate) fn is_text_input(dom: &Dom, id: NodeId) -> bool {
    dom.input_kind(id).is_some_and(InputKind::is_text)
}

impl Edit {
    /// Ctrl+Z (`redo == false`) / Ctrl+Y, Ctrl+Shift+Z. Whether there was a
    /// step to go to.
    fn undo_redo(&mut self, redo: bool, node: NodeId, ctx: &mut BehaviorCtx<'_>) -> bool {
        let done = if redo {
            self.core.redo()
        } else {
            self.core.undo()
        };
        if !done {
            return false;
        }
        let input_type = if redo {
            InputType::HistoryRedo
        } else {
            InputType::HistoryUndo
        };
        self.commit(
            node,
            InputData {
                input_type,
                data: None,
            },
            ctx,
        );
        true
    }

    /// Whether `input_type` (a deletion, an undo / redo) would change
    /// anything now - no `beforeinput` for a Backspace at the start.
    fn can(&self, input_type: InputType) -> bool {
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
            _ => false,
        }
    }

    /// Ask for `input_type` (ADR-0091): once the `keydown` is through and
    /// wasn't cancelled, the document fires `beforeinput` and, unless that's
    /// cancelled, calls back [`Behavior::edit`].
    fn request(&self, node: NodeId, input_type: InputType, ctx: &mut BehaviorCtx<'_>) {
        if self.can(input_type) {
            ctx.post_default_action(move |doc| doc.edit_input(node, input_type));
        }
    }

    /// Ask for a copy / cut / paste - the `copy` / `cut` / `paste` event
    /// first (ADR-0091).
    fn request_clipboard(node: NodeId, ty: EventKind, ctx: &mut BehaviorCtx<'_>) {
        ctx.post_default_action(move |doc| doc.clipboard_action(node, ty));
    }
    /// Ask for an incremental repaint of the field (caret moved / edited);
    /// `on_frame` will refresh the pixel geometry first.
    fn mark_dirty(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        self.geom_dirty = true;
        ctx.request_paint_subtree(node);
    }
    /// Write the buffer back to `value`, repaint, and fire `input` (with
    /// what the edit was, ADR-0091) + `change`.
    fn commit(&mut self, node: NodeId, input: InputData, ctx: &mut BehaviorCtx<'_>) {
        self.echo = true;
        ctx.set_attribute(node, ident::VALUE, &self.core.text);
        self.echo = false;
        self.mark_dirty(node, ctx);
        self.pending_change = true;
        ctx.post(move |doc| {
            doc.dispatch_event(
                Event::new(EventKind::Input, node)
                    .with_data(EventData::Input(input))
                    .not_cancelable(),
            );
        });
    }
}

/// Fire `change` for a text field whose value the user edited since the
/// last one (`pending`), and clear that (ADR-0157): on blur, and for an
/// `<input>` on Enter, as browsers commit a value.
pub(crate) fn fire_change(pending: &mut bool, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
    if std::mem::take(pending) {
        ctx.post(move |doc| {
            doc.dispatch_event(Event::new(EventKind::Change, node).not_cancelable());
        });
    }
}

impl Behavior for Edit {
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::KeyDown
                    | EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::Focus
                    | EventKind::Blur
                    | EventKind::TextInput
                    | EventKind::CompositionStart
                    | EventKind::CompositionUpdate
                    | EventKind::CompositionEnd
            )
        )
    }

    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let text = ctx
            .dom()
            .get_attribute(node, ident::VALUE)
            .unwrap_or_default()
            .to_string();
        self.core.reset(text);
        // focused before we attached (a host's `set_focus` before the first
        // pump): no `focus` event will come
        self.showing = ctx.dom().has_state(node, StateKind::Focus);
        self.mark_dirty(node, ctx);
    }

    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        _old: Option<&str>,
        new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        // `element.value = ...` from script (or any outside `set_attribute`)
        // lands here - adopt it and park the caret at the end. Our own
        // write-back is flagged, so it's a no-op.
        if name == ident::VALUE && !self.echo {
            // a value set from outside isn't an edit to undo, or to report
            // with `change`
            self.core.reset(new.unwrap_or_default().to_string());
            self.pending_change = false;
            self.mark_dirty(node, ctx);
        }
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        // a disabled field ignores every input.
        if ctx.dom().is_disabled(node) {
            return;
        }
        match event.kind() {
            Some(EventKind::KeyDown) => self.on_key(node, event, ctx),
            Some(EventKind::TextInput) => {
                if let Some(InputData {
                    input_type,
                    data: Some(text),
                }) = event.input().cloned()
                {
                    self.on_text(node, &text, input_type, ctx);
                }
            }
            Some(
                EventKind::CompositionStart
                | EventKind::CompositionUpdate
                | EventKind::CompositionEnd,
            ) => {
                if !Self::read_only(node, ctx) {
                    self.preedit = match event.kind() {
                        Some(EventKind::CompositionEnd) => None,
                        _ => Some(event.composition().cloned().unwrap_or_default()),
                    };
                    self.mark_dirty(node, ctx);
                }
            }
            Some(EventKind::MouseDown) => self.on_mouse_down(node, event, ctx),
            Some(EventKind::MouseMove) => self.on_mouse_move(node, event, ctx),
            Some(EventKind::MouseUp) => {
                if self.dragging {
                    ctx.post(move |doc| {
                        doc.release_pointer_capture(node);
                    });
                }
                self.dragging = false;
                self.drag_x = None;
            }
            Some(EventKind::Focus) => {
                self.showing = true;
                self.mark_dirty(node, ctx);
            }
            Some(EventKind::Blur) => {
                fire_change(&mut self.pending_change, node, ctx);
                // stop drawing the caret / selection; drop any in-flight gesture
                self.showing = false;
                self.dragging = false;
                self.pending_hit = None;
                self.preedit = None;
                self.caret_rect = None;
                self.sel_rects.clear();
                self.mark_dirty(node, ctx);
            }
            _ => {}
        }
    }

    /// Once per pump, for the focused field: resolve a pending pointer hit and
    /// (re)compute the caret / selection / scroll geometry with the measurer.
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.drag_scroll(ctx);
        if self.core.caret != self.core.anchor {
            refresh_selection(&mut self.selection, ctx);
        }
        if self.showing
            && let Some(cs) = ctx.style()
            && Caret::of(&cs, overwrites(ctx.dom(), ctx.node)) != self.caret
        {
            self.geom_dirty = true;
        }
        if let (Some(c), Some(cs)) = (ctx.content_box(), ctx.style())
            && self
                .measured
                .as_ref()
                .is_none_or(|(w, s)| *w != c.w || !Rc::ptr_eq(s, &cs))
        {
            self.measured = Some((c.w, cs));
            self.geom_dirty = true;
        }
        if self.shaped_once && !self.geom_dirty && self.pending_hit.is_none() {
            return; // steady state - nothing to remeasure
        }
        self.geom_dirty = false;
        self.shaped_once = true;
        let (Some(content), Some(cs)) = (ctx.content_box(), ctx.style()) else {
            self.caret_rect = None;
            self.sel_rects.clear();
            return;
        };
        let is_pw = ctx.dom().input_kind(ctx.node) == Some(InputKind::Password);

        // composing (never in a password field - no IME there): lay out the
        // value with the in-progress text at the selection, which it
        // replaces visually; the caret is the composition's
        if !is_pw && let Some(pre) = self.preedit.take() {
            self.pending_hit = None; // a click mid-composition just keeps it
            self.frame_with_preedit(&pre, content, &cs, ctx);
            self.preedit = Some(pre);
            return;
        }
        self.display = None;
        self.preedit_lines.clear();

        // the text borrowed, not copied (ST-20): only fields other than
        // `core.text` change below
        let value = self.core.text.as_str();
        let masked = is_pw.then(|| "\u{2022}".repeat(value.chars().count()));
        let shown: &str = masked.as_deref().unwrap_or(value);
        let bullet = "\u{2022}".len();
        let to_shown = |b: usize| -> usize {
            if masked.is_none() {
                b.min(shown.len())
            } else {
                value[..b.min(value.len())].chars().count() * bullet
            }
        };

        // Shape the shown text **once** (ADR-0039) - cluster advances are the
        // single source of truth for the caret x and pointer hit-testing, and
        // the glyph runs are cached for `paint` (ADR-0040 - colour emoji).
        // In the field's direction, with bidi geometry for right-to-left
        // text (ADR-0202).
        self.rtl = field_rtl(&cs, shown);
        let shaped = if self.rtl || cfg!(feature = "bidi") && rwg_layout::bidi::needs_bidi(shown) {
            ctx.measure.shape_dir(shown, &cs, self.rtl)
        } else {
            ctx.measure.shape(shown, &cs)
        };
        let cw = content.w.max(1.0);
        self.align_x = align_x(self.rtl, cs.text_align, shaped.width, cw);
        let ax = self.align_x;
        self.placeholder_x = 0.0;
        if value.is_empty()
            && let Some(ph) = ctx
                .dom()
                .get_attribute(ctx.node, ident::PLACEHOLDER)
                .map(str::to_string)
        {
            let w = ctx.measure.shape(&ph, &cs).width;
            self.placeholder_x = align_x(self.rtl, cs.text_align, w, cw);
        }
        // byte offset in `shown` -> byte offset in `value` (differ only for a
        // password field: N chars <-> N x the bullet's bytes)
        let from_shown = |sb: usize| -> usize {
            if masked.is_none() {
                sb.min(value.len())
            } else {
                let ci = sb / bullet;
                value.char_indices().nth(ci).map_or(value.len(), |(b, _)| b)
            }
        };

        // resolve a pending pointer hit: doc-x -> nearest cluster boundary ->
        // byte offset in `value`, then apply the click mode.
        if let Some((anchor_x, caret_x, mode)) = self.pending_hit.take() {
            let sx0 = self.scroll_x;
            let resolve =
                |doc_x: f32| from_shown(shaped.cluster_at_x(doc_x - content.x - ax + sx0));
            let caret_b = resolve(caret_x);
            match mode {
                EditHitMode::Set => {
                    self.core.caret = caret_b;
                    self.core.anchor = anchor_x.map_or(caret_b, resolve);
                }
                EditHitMode::Extend => {
                    self.core.caret = caret_b;
                    if let Some(ax) = anchor_x {
                        self.core.anchor = resolve(ax);
                    }
                }
                EditHitMode::Word => {
                    let (a, b) = word_bounds(value, caret_b);
                    self.core.anchor = a;
                    self.core.caret = b;
                }
                EditHitMode::All => {
                    self.core.anchor = 0;
                    self.core.caret = value.len();
                }
            }
        }

        let caret_x = ax
            + caret_at(
                &shaped,
                to_shown(self.core.caret),
                self.rtl,
                self.caret_hint,
            );
        let (a, b) = (
            self.core.caret.min(self.core.anchor),
            self.core.caret.max(self.core.anchor),
        );
        let spans = shaped.range_spans(to_shown(a), to_shown(b));
        let text_w = shaped.width;

        // keep the caret inside the content box - while focused: an
        // unfocused field shows its start (`paint` draws it at this
        // scroll), its right end when it reads right to left, and a press
        // has to land where it was seen
        let max_sx = (text_w - cw + 1.0).max(0.0);
        let mut sx = if self.showing {
            self.scroll_x.clamp(0.0, max_sx)
        } else if self.rtl {
            max_sx
        } else {
            0.0
        };
        if self.showing && caret_x - sx > cw - 1.0 {
            sx = caret_x - (cw - 1.0);
        }
        if self.showing && caret_x - sx < 0.0 {
            sx = caret_x;
        }
        self.scroll_x = sx.clamp(0.0, max_sx);

        // caret / selection span the line box, centred on the content box -
        // matching `Edit::paint`'s text placement.
        let bar_h = cs.line_height_px().min(content.h).max(1.0);
        let y = content.y + (content.h - bar_h) * 0.5;
        // a block / underscore covers the next character, a space's width
        // at the end
        self.caret = Caret::of(&cs, overwrites(ctx.dom(), ctx.node));
        let next_x = match self.caret {
            Caret::Bar => caret_x,
            _ if self.core.caret < value.len() => {
                ax + shaped.caret_x(to_shown(self.core.next_boundary(self.core.caret)))
            }
            // past the end: a space's width on the way the field reads
            _ if self.rtl => caret_x - ctx.measure.shape(" ", &cs).width,
            _ => caret_x + ctx.measure.shape(" ", &cs).width,
        };
        self.caret_rect = Some(
            self.caret
                .rect(content.x + caret_x, content.x + next_x, y, bar_h),
        );
        self.sel_rects = spans
            .iter()
            .filter(|(x0, x1)| x1 > x0)
            .map(|&(x0, x1)| Rect::new(content.x + ax + x0, y, x1 - x0, bar_h))
            .collect();
        self.text_line = Rect::new(content.x + ax, y, text_w, bar_h);
        self.shaped = shaped;
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        if !is_text_input(ctx.dom, ctx.node) {
            return;
        }
        let content = ctx.content_box;
        if content.w <= 0.0 || content.h <= 0.0 {
            return;
        }
        let cs = ctx.style;
        // `on_frame` keeps an unfocused field at its start (ADR-0202)
        let sx = if self.showing || self.rtl {
            self.scroll_x
        } else {
            0.0
        };
        let shift = rwg_geom::Point::new(-sx, 0.0);

        ctx.canvas
            .push_clip_rect(content, rwg_gfx::Corners::uniform(0.0));

        if self.showing {
            for sel in &self.sel_rects {
                ctx.canvas
                    .fill_rect(sel.translate(shift), selection_fill(&self.selection));
            }
        }
        // where the text starts: against the right, reading right to left
        let tx = content.x + self.align_x - sx;

        let is_pw = ctx.dom.input_kind(ctx.node) == Some(InputKind::Password);
        let masked;
        let (text, color, tx) = if let Some(d) = &self.display {
            (d.as_str(), cs.color, tx)
        } else if !self.core.text.is_empty() {
            if is_pw {
                masked = "\u{2022}".repeat(self.core.text.chars().count());
                (masked.as_str(), cs.color, tx)
            } else {
                (self.core.text.as_str(), cs.color, tx)
            }
        } else {
            (
                ctx.dom
                    .get_attribute(ctx.node, ident::PLACEHOLDER)
                    .unwrap_or(""),
                placeholder_color(cs.color),
                content.x + self.placeholder_x,
            )
        };
        if !text.is_empty() {
            let y = content.y + (content.h - cs.line_height_px()) * 0.5;
            // `shaped.runs` cover exactly `text` (both the masked value or
            // both the raw value - never the placeholder, which leaves them
            // empty).
            if !self.shaped.runs.is_empty() {
                ctx.canvas.draw_glyphs(
                    rwg_geom::Point::new(tx, y + self.shaped.ascent),
                    &self.shaped.runs,
                    color,
                );
            } else {
                let mut run = rwg_paint::text_run(cs, text, None, 0);
                run.color = color;
                ctx.canvas.draw_text(rwg_geom::Point::new(tx, y), &run);
            }
        }

        // the composition's underline - thicker under the clause being
        // converted
        if let Some(c) = self.caret_rect {
            for &(x0, x1, target) in &self.preedit_lines {
                let h = if target { 2.0 } else { 1.0 };
                ctx.canvas.fill_rect(
                    Rect::new(x0 - sx, c.y + c.h - h, (x1 - x0).max(1.0), h),
                    cs.color,
                );
            }
        }

        if self.showing
            && ctx.caret_on
            && let Some(c) = self.caret_rect
        {
            let r = c.translate(shift);
            ctx.canvas.fill_rect(r, self.caret.color(cs));
            // a block: the characters under it in its foreground (ADR-0146)
            if let Some(fg) = self.caret.foreground(cs)
                && self.display.is_none()
                && !self.core.text.is_empty()
            {
                let y = content.y + (content.h - cs.line_height_px()) * 0.5;
                ctx.canvas.push_clip_rect(r, rwg_gfx::Corners::uniform(0.0));
                if !self.shaped.runs.is_empty() {
                    ctx.canvas.draw_glyphs(
                        rwg_geom::Point::new(tx, y + self.shaped.ascent),
                        &self.shaped.runs,
                        fg(cs.color),
                    );
                } else {
                    let mut run = rwg_paint::text_run(cs, text, None, 0);
                    run.color = fg(cs.color);
                    ctx.canvas.draw_text(rwg_geom::Point::new(tx, y), &run);
                }
                ctx.canvas.pop_clip();
            }
        }

        ctx.canvas.pop_clip();
    }

    fn edit(&mut self, node: NodeId, action: EditAction, ctx: &mut BehaviorCtx<'_>) -> bool {
        if ctx.dom().is_disabled(node) {
            return false;
        }
        let input_type = match action {
            EditAction::Copy => return self.copy(node, ctx),
            EditAction::Input(t) => t,
        };
        if Self::read_only(node, ctx) {
            return false;
        }
        // a cut is a step of its own; deletions merge
        let kind = if input_type == InputType::DeleteByCut {
            EditKind::Other
        } else {
            EditKind::Deleting
        };
        let core = &mut self.core;
        let changed = match input_type {
            InputType::HistoryUndo => return self.undo_redo(false, node, ctx),
            InputType::HistoryRedo => return self.undo_redo(true, node, ctx),
            InputType::DeleteContentBackward | InputType::DeleteByCut => core.backspace(kind),
            InputType::DeleteContentForward => core.delete_forward(kind),
            InputType::DeleteWordBackward => core.delete_to(core.prev_word(core.caret), kind),
            InputType::DeleteWordForward => core.delete_to(core.next_word(core.caret), kind),
            // insertions arrive as `textinput`
            _ => false,
        };
        if changed {
            let input = InputData {
                input_type,
                data: None,
            };
            self.commit(node, input, ctx);
        }
        changed
    }

    /// The selection and an edit at it from script (ADR-0275), as a
    /// `<textarea>` has them and browsers give an `<input>`: offsets in
    /// UTF-16 units; `setSelectionRange(a, b[, "backward"])`, `select()`,
    /// `setRangeText(text[, a, b])` - one undoable edit, written to `value`,
    /// no `input` event (as in browsers), line breaks dropped.
    fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        let core = &mut self.core;
        let r = match method {
            "selectionStart" => Value::Float(core.utf16_at(core.span().0) as f64),
            "selectionEnd" => Value::Float(core.utf16_at(core.span().1) as f64),
            "selectionDirection" => Value::string(if core.caret < core.anchor {
                "backward"
            } else {
                "forward"
            }),
            "setSelectionRange" => {
                let a = core.byte_at_utf16(arg_usize(args, 0).unwrap_or(0));
                let b = core.byte_at_utf16(arg_usize(args, 1).unwrap_or(0)).max(a);
                if args.get(2).is_some_and(|d| d.to_string() == "backward") {
                    core.select(b, a);
                } else {
                    core.select(a, b);
                }
                Value::Undefined
            }
            ident::SELECT => {
                core.select(0, core.text.len());
                Value::Undefined
            }
            "setRangeText" => {
                let text: String = args
                    .first()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| *c != '\r' && *c != '\n')
                    .collect();
                let (sa, sb) = core.span();
                let a = arg_usize(args, 1).map_or(sa, |u| core.byte_at_utf16(u));
                let b = arg_usize(args, 2)
                    .map_or(sb, |u| core.byte_at_utf16(u))
                    .max(a);
                core.select(a, b);
                core.insert(&text, EditKind::Other);
                self.echo = true;
                ctx.set_attribute(node, ident::VALUE, &self.core.text);
                self.echo = false;
                Value::Undefined
            }
            _ => return None,
        };
        self.mark_dirty(node, ctx);
        Some(Ok(r))
    }

    #[cfg(feature = "script")]
    fn script_methods(&self) -> &'static [&'static str] {
        &["setSelectionRange", ident::SELECT, "setRangeText"]
    }

    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[
            ScriptProperty::read_write("selectionStart"),
            ScriptProperty::read_write("selectionEnd"),
            ScriptProperty::read_only("selectionDirection"),
        ];
        PROPS
    }

    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        match name {
            "selectionStart" | "selectionEnd" | "selectionDirection" => {
                self.invoke(node, name, &[], ctx)?.ok()
            }
            _ => None,
        }
    }

    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        let (a, b) = self.core.span();
        let (a, b) = (self.core.utf16_at(a) as f64, self.core.utf16_at(b) as f64);
        let v = value.as_f64().unwrap_or(0.0).max(0.0);
        // as browsers do: the other end follows when it would cross
        let range = match name {
            "selectionStart" => [v, v.max(b)],
            "selectionEnd" => [a.min(v), v],
            _ => return None,
        };
        let args = range.map(Value::Float);
        Some(
            self.invoke(node, "setSelectionRange", &args, ctx)?
                .map(|_| ()),
        )
    }

    fn text_input(&self, node: NodeId, dom: &Dom) -> Option<TextInputInfo> {
        if !is_text_input(dom, node)
            || dom.get_attribute(node, ident::READONLY).is_some()
            || dom.is_disabled(node)
        {
            return None;
        }
        Some(TextInputInfo {
            caret: self
                .caret_rect
                .map(|c| c.translate(rwg_geom::Point::new(-self.scroll_x, 0.0))),
            password: dom.input_kind(node) == Some(InputKind::Password),
        })
    }

    #[cfg(feature = "a11y")]
    fn field_text(&self, node: NodeId, dom: &Dom) -> Option<FieldText> {
        if !is_text_input(dom, node) || dom.input_kind(node) == Some(InputKind::Password) {
            return None;
        }
        let text = self.core.text.clone();
        // each character's box, from the clusters shaped - not while a
        // composition shows other text
        let mut boxes = Vec::new();
        let mut directions: Vec<(usize, usize, bool)> = Vec::new();
        if self.shaped_once && self.display.is_none() && self.shaped.text_len as usize == text.len()
        {
            // its clusters' directions, runs of one merged (ADR-0228)
            let clusters = &self.shaped.clusters;
            for (i, c) in clusters.iter().enumerate() {
                let end = clusters.get(i + 1).map_or(text.len(), |n| n.start as usize);
                let rtl = self.shaped.visual().get(i).is_some_and(|v| v.rtl);
                match directions.last_mut() {
                    Some(last) if last.2 == rtl && last.1 == c.start as usize => last.1 = end,
                    _ => directions.push((c.start as usize, end, rtl)),
                }
            }
            let line = self.text_line;
            let x0 = line.x - self.scroll_x;
            // a character covers its clusters where they're drawn (their
            // visual places across a change of direction)
            let clusters = &self.shaped.clusters;
            let visual = self.shaped.visual();
            let mut left = 0.0;
            let mut at = 0;
            for (b, g) in text.grapheme_indices(true) {
                let (mut l, mut r) = (f32::INFINITY, f32::NEG_INFINITY);
                while let Some(c) = clusters
                    .get(at)
                    .filter(|c| (c.start as usize) < b + g.len())
                {
                    let cl = visual.get(at).map_or(left, |v| v.left);
                    l = l.min(cl);
                    r = r.max(cl + c.advance);
                    left += c.advance;
                    at += 1;
                }
                if l > r {
                    // inside a cluster that began before it (a ligature)
                    let x = self.shaped.caret_x(b);
                    (l, r) = (x, x);
                }
                boxes.push((b, Rect::new(x0 + l, line.y, r - l, line.h)));
            }
        }
        Some(FieldText {
            text,
            anchor: self.core.anchor,
            caret: self.core.caret,
            rtl: self.rtl,
            boxes,
            rows: Vec::new(),
            directions,
        })
    }

    #[cfg(feature = "a11y")]
    fn select_text(
        &mut self,
        node: NodeId,
        anchor: usize,
        caret: usize,
        ctx: &mut BehaviorCtx<'_>,
    ) -> bool {
        let (a, c) = (
            char_floor(&self.core.text, anchor),
            char_floor(&self.core.text, caret),
        );
        self.core.select(a, c);
        self.mark_dirty(node, ctx);
        true
    }
}

/// `b`, or the char boundary before it, within `s`.
#[cfg(feature = "a11y")]
pub(crate) fn char_floor(s: &str, b: usize) -> usize {
    let mut b = b.min(s.len());
    while !s.is_char_boundary(b) {
        b -= 1;
    }
    b
}

impl Edit {
    /// Entered text (`textinput`, ADR-0083): replace the selection with it -
    /// control characters dropped (a single-line field), cut to the room
    /// `maxlength` leaves. Ends any composition (this is its result).
    fn on_text(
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
        let mut text: String = text.chars().filter(|c| !c.is_control()).collect();
        // typed keys replace the next characters in overwrite mode; an
        // IME's commit and a paste insert (ADR-0143)
        let over =
            !was_composing && input_type == InputType::InsertText && overwrites(ctx.dom(), node);
        if let Some(m) = Self::max_len(node, ctx) {
            let (a, b) = if over {
                self.core.overwrite_span(&text)
            } else {
                self.core.span()
            };
            let kept = self.core.text.chars().count() - self.core.text[a..b].chars().count();
            let room = m.saturating_sub(kept);
            if let Some((cut, _)) = text.char_indices().nth(room) {
                text.truncate(cut);
            }
        }
        if text.is_empty() {
            self.mark_dirty(node, ctx);
            return;
        }
        // an IME's commit and a paste are steps of their own; typed
        // characters merge
        let kind = if was_composing || input_type != InputType::InsertText {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        if over {
            self.core.overwrite(&text, kind);
        } else {
            self.core.insert(&text, kind);
        }
        let input = InputData {
            input_type,
            data: Some(text),
        };
        self.commit(node, input, ctx);
    }

    /// `on_frame` while composing: shape the value with the preedit spliced
    /// in at the selection, place the caret inside it, and record its
    /// underline ranges.
    fn frame_with_preedit(
        &mut self,
        pre: &crate::events::CompositionData,
        content: Rect,
        cs: &ComputedStyle,
        ctx: &mut BehaviorFrameCtx<'_>,
    ) {
        let (a, b) = self.core.span();
        let mut shown = String::with_capacity(self.core.text.len() + pre.text.len());
        shown.push_str(&self.core.text[..a]);
        shown.push_str(&pre.text);
        shown.push_str(&self.core.text[b..]);
        self.rtl = field_rtl(cs, &shown);
        let shaped = if self.rtl || cfg!(feature = "bidi") && rwg_layout::bidi::needs_bidi(&shown) {
            ctx.measure.shape_dir(&shown, cs, self.rtl)
        } else {
            ctx.measure.shape(&shown, cs)
        };
        let cw = content.w.max(1.0);
        self.align_x = align_x(self.rtl, cs.text_align, shaped.width, cw);
        let ax = self.align_x;
        let at = |i: usize| ax + shaped.caret_x((a + i.min(pre.text.len())).min(shown.len()));
        let caret_x = at(pre.caret);

        let max_sx = (shaped.width - cw + 1.0).max(0.0);
        let mut sx = self.scroll_x.clamp(0.0, max_sx);
        if caret_x - sx > cw - 1.0 {
            sx = caret_x - (cw - 1.0);
        }
        if caret_x - sx < 0.0 {
            sx = caret_x;
        }
        self.scroll_x = sx.clamp(0.0, max_sx);

        let bar_h = cs.line_height_px().min(content.h).max(1.0);
        let y = content.y + (content.h - bar_h) * 0.5;
        self.caret_rect = Some(Rect::new(content.x + caret_x, y, 1.0, bar_h));
        self.caret = Caret::Bar;
        self.sel_rects.clear();
        self.preedit_lines.clear();
        if !pre.text.is_empty() {
            self.preedit_lines
                .push((content.x + at(0), content.x + at(pre.text.len()), false));
            if let Some((t0, t1)) = pre.target.filter(|(t0, t1)| t0 < t1) {
                self.preedit_lines
                    .push((content.x + at(t0), content.x + at(t1), true));
            }
        }
        self.shaped = shaped;
        self.display = Some(shown);
    }

    /// `readonly` - caret / selection / navigation still work, mutation doesn't.
    fn read_only(node: NodeId, ctx: &BehaviorCtx<'_>) -> bool {
        ctx.dom().get_attribute(node, ident::READONLY).is_some()
    }
    /// `maxlength` in characters, if set and positive.
    fn max_len(node: NodeId, ctx: &BehaviorCtx<'_>) -> Option<usize> {
        ctx.dom()
            .get_attribute(node, ident::MAXLENGTH)
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&m| m > 0)
    }
    /// `type=password`: its text never leaves the field (no copy / cut).
    fn is_password(node: NodeId, ctx: &BehaviorCtx<'_>) -> bool {
        ctx.dom().input_kind(node) == Some(InputKind::Password)
    }
    /// Put the selection on the clipboard. Nothing to copy from a collapsed
    /// selection or a password field.
    fn copy(&self, node: NodeId, ctx: &mut BehaviorCtx<'_>) -> bool {
        let sel = self.core.selected();
        if sel.is_empty() || Self::is_password(node, ctx) {
            return false;
        }
        ctx.clipboard().set_text(sel).is_ok()
    }
    /// A copy / cut / paste key (ADR-0081, ADR-0091): the document fires
    /// `copy` / `cut` / `paste` and carries it out - a paste's text goes in
    /// as entered text, through `beforeinput` (a filter may refuse it,
    /// ADR-0085) to `textinput`, where line breaks are dropped (a
    /// single-line field) and `maxlength` cuts it, as for anything typed. A
    /// password's text never leaves the field, so it has no copy or cut -
    /// not even a `copy` event a listener could fill; a read-only field has
    /// no cut or paste.
    fn on_clipboard_key(&self, node: NodeId, ty: EventKind, ctx: &mut BehaviorCtx<'_>) {
        let allowed = match ty {
            EventKind::Copy => !Self::is_password(node, ctx),
            EventKind::Cut => !Self::is_password(node, ctx) && !Self::read_only(node, ctx),
            _ => !Self::read_only(node, ctx),
        };
        if allowed {
            Self::request_clipboard(node, ty, ctx);
        }
    }

    fn on_key(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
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
        // AltGr (Ctrl+Alt) is a text modifier on some layouts; a plain Ctrl /
        // the OS key is a shortcut.
        let shortcut = (k.mods.ctrl && !k.mods.alt) || k.mods.meta;
        let key = k.key.clone();

        if shortcut {
            match &key {
                _ if k.shortcut('a') => self.core.select(0, self.core.text.len()),
                // undo / redo (ADR-0084) and the word deletions go through
                // `beforeinput` once the `keydown` is through (ADR-0091) -
                // so the `keydown` isn't cancelled here: a listener's
                // cancel is what stops them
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
                Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                    let to = if key.is(NamedKey::ArrowRight) != self.rtl {
                        self.core.next_word(self.core.caret)
                    } else {
                        self.core.prev_word(self.core.caret)
                    };
                    self.core.move_caret(to, extend)
                }
                Key::Named(NamedKey::Backspace) if !ro => {
                    self.request(node, InputType::DeleteWordBackward, ctx);
                    return;
                }
                Key::Named(NamedKey::Delete) if !ro => {
                    self.request(node, InputType::DeleteWordForward, ctx);
                    return;
                }
                // clipboard (ADR-0081): Ctrl+C / Ctrl+Insert, Ctrl+X, Ctrl+V
                _ if k.shortcut('c') || key.is(NamedKey::Insert) => {
                    self.on_clipboard_key(node, EventKind::Copy, ctx);
                    return;
                }
                _ if k.shortcut('x') => {
                    self.on_clipboard_key(node, EventKind::Cut, ctx);
                    return;
                }
                _ if k.shortcut('v') => {
                    self.on_clipboard_key(node, EventKind::Paste, ctx);
                    return;
                }
                // anything else isn't ours - don't swallow it
                _ => return,
            }
            event.prevent_default();
            self.mark_dirty(node, ctx);
            return;
        }

        // Enter commits the value (ADR-0157); the key isn't consumed, so a
        // listener can still act on it (a form's default action, say)
        if key.is(NamedKey::Enter) && !k.mods.alt {
            fire_change(&mut self.pending_change, node, ctx);
            return;
        }

        // the Windows clipboard keys: Shift+Delete cuts, Shift+Insert pastes
        if k.mods.shift && !k.mods.alt && (key.is(NamedKey::Delete) || key.is(NamedKey::Insert)) {
            let ty = if key.is(NamedKey::Delete) {
                EventKind::Cut
            } else {
                EventKind::Paste
            };
            self.on_clipboard_key(node, ty, ctx);
            return;
        }

        match key.named() {
            Some(NamedKey::Backspace) if !ro => {
                self.request(node, InputType::DeleteContentBackward, ctx);
                return;
            }
            Some(NamedKey::Delete) if !ro => {
                self.request(node, InputType::DeleteContentForward, ctx);
                return;
            }
            Some(NamedKey::Backspace | NamedKey::Delete) => {} // readonly: consume, don't mutate
            // swapped in a right-to-left field (ADR-0202): there the right
            // arrow goes back towards the start
            // in mixed text they move the way they point, a character at a
            // time on screen (ADR-0225)
            Some(n @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                let right = n == NamedKey::ArrowRight;
                if let Some(stops) = self.visual_stops() {
                    let x = caret_at(&self.shaped, self.core.caret, self.rtl, self.caret_hint);
                    // at the line's edge it stays
                    if let Some(s) = rwg_layout::visual_step(&stops, x, right) {
                        self.core.move_caret(s.byte, extend);
                        self.caret_hint = Some((s.byte, s.x));
                    }
                } else {
                    let to = if right != self.rtl {
                        self.core.next_boundary(self.core.caret)
                    } else {
                        self.core.prev_boundary(self.core.caret)
                    };
                    self.core.move_caret(to, extend);
                    self.caret_hint = None;
                }
            }
            Some(NamedKey::Home) => self.core.move_caret(0, extend),
            Some(NamedKey::End) => self.core.move_caret(self.core.text.len(), extend),
            // overwrite mode, the field's `:overwrite` state (ADR-0143)
            Some(NamedKey::Insert) if !ro && !k.mods.alt => toggle_overwrite(node, ctx),
            // Tab (focus), Enter (form submit / newline), Escape - not ours.
            // A printable key types through `textinput` (ADR-0083), which
            // `Document::key_down` - or the host's own text channel - sends;
            // a named key we don't handle or a dead key ("Dead") isn't ours
            // either (PageUp / Down should still scroll).
            _ => return,
        }
        // we handled it: stop the page from also scrolling on the arrows.
        event.prevent_default();
        self.mark_dirty(node, ctx);
    }

    /// The caret's stops on the shown line while it's mixed text - its
    /// directions differ - and is the value as typed: not masked, no
    /// composition (ADR-0225). `None` otherwise: the arrows move by
    /// characters in the text's order.
    fn visual_stops(&self) -> Option<Vec<rwg_layout::CaretStop>> {
        (cfg!(feature = "bidi")
            && !self.shaped.visual().is_empty()
            && self.display.is_none()
            && self.shaped.text_len as usize == self.core.text.len())
        .then(|| self.shaped.caret_stops())
    }

    fn on_mouse_down(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        self.caret_hint = None;
        let Some(m) = event.mouse() else { return };
        if m.button != crate::events::MouseButton::Left {
            return;
        }
        let x = m.pos.x;
        // don't `preventDefault` - the click still needs to focus the field.
        let (anchor_x, mode) = if m.detail >= 3 {
            self.dragging = false;
            (None, EditHitMode::All)
        } else if m.detail == 2 {
            self.dragging = false;
            (None, EditHitMode::Word)
        } else if m.mods.shift {
            // extend the current selection; a following drag keeps that anchor.
            self.dragging = true;
            (None, EditHitMode::Extend)
        } else {
            // fresh click: caret + anchor at the point; a drag selects from here.
            self.dragging = true;
            (Some(x), EditHitMode::Set)
        };
        self.drag_x = self.dragging.then_some(x);
        self.drag_tick = None;
        if self.dragging {
            // the drag goes on past the field's edges: its moves are ours
            ctx.post(move |doc| {
                doc.set_pointer_capture(node);
            });
        }
        self.pending_hit = Some((anchor_x, x, mode));
        self.core.break_run();
        self.mark_dirty(node, ctx);
    }

    fn on_mouse_move(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if !self.dragging {
            return;
        }
        let Some(m) = event.mouse() else { return };
        if m.buttons & crate::events::buttons::LEFT == 0 {
            self.dragging = false;
            self.drag_x = None;
            return;
        }
        // the anchor was placed by the press: only the caret moves (an
        // anchor re-read from its x would drift as the text scrolls) -
        // unless that press isn't resolved yet
        let anchor = self.pending_hit.and_then(|(a, ..)| a);
        self.pending_hit = Some((anchor, m.pos.x, EditHitMode::Extend));
        self.drag_x = Some(m.pos.x);
        self.mark_dirty(node, ctx);
    }

    /// A selecting drag held past the left or right edge scrolls on its
    /// own, faster the farther out, and the selection follows (ADR-0149).
    fn drag_scroll(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(x) = self.drag_x.filter(|_| self.dragging) else {
            self.drag_tick = None;
            return;
        };
        let Some(content) = ctx.content_box() else {
            return;
        };
        let d = if x < content.x {
            x - content.x
        } else if x > content.right() {
            x - content.right()
        } else {
            0.0
        };
        if d == 0.0 {
            self.drag_tick = None;
            return;
        }
        let now = ctx.now();
        let dt = self.drag_tick.map_or(0.0, |t| (now - t).clamp(0.0, 100.0)) as f32;
        self.drag_tick = Some(now);
        let step = d.signum() * (40.0 + 12.0 * d.abs().min(150.0)) * dt / 1000.0;
        // `on_frame` clamps it to the text
        self.scroll_x = (self.scroll_x + step).max(0.0);
        if self.pending_hit.is_none() {
            let edge = if d < 0.0 { content.x } else { content.right() };
            self.pending_hit = Some((None, edge, EditHitMode::Extend));
        }
        self.geom_dirty = true;
        ctx.request_frame();
    }
}

/// The word range (byte offsets) of `s` containing / touching `i` - used by
/// the pump to resolve a double-click into a selection.
///
/// Whitespace-delimited, which is already grapheme-safe (a word never starts or
/// ends mid-grapheme). TODO: swap to `unicode_segmentation`'s UAX-29 word
/// boundaries - punctuation / CJK / script runs - now that the crate is a dep;
/// `prev_word` / `next_word` (Ctrl+Arrow) likewise. Sentence boundaries are
/// there too if a control ever needs them.
pub(crate) fn word_bounds(s: &str, i: usize) -> (usize, usize) {
    let i = i.min(s.len());
    let start = s[..i]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| !c.is_whitespace())
        .last()
        .map_or(i, |(j, _)| j);
    let end = s[i..]
        .char_indices()
        .find(|&(_, c)| c.is_whitespace())
        .map_or(s.len(), |(j, _)| i + j);
    (start, end)
}

#[cfg(test)]
mod tests;
