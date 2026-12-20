//! `<textarea>` - a multi-line editor (ADR-0141).
//!
//! The value is plain text, kept in the shared editing core
//! ([`TextEditCore`], ADR-0141 section 2) with `\n` between lines, plus an index of
//! where each line starts. Each line is laid out by the engine's inline
//! layout (`rwg_layout::inline`), wrapped to the content width, and only the
//! lines near the viewport and those needed for editing and navigation
//! are laid out at all: every other line has an estimated height. The view
//! is anchored at *(top line, px of it scrolled off)*, so an estimate that
//! turns out wrong above the viewport never moves what the user sees.
//!
//! The value isn't mirrored to an attribute (that would copy the whole text
//! on every keystroke): script reads `ta.value`, Rust
//! [`Document::invoke`](crate::Document::invoke)`(node, "value", ...)`.

use rwg_value::names::ident;
use std::rc::Rc;

use crate::behavior::arg_usize;

use rwg_css::ComputedStyle;
use rwg_css::properties::{TabKey, TabSize, WhiteSpace};
use rwg_dom::{NodeId, StateKind};
use rwg_geom::{Point, Rect};
use rwg_gfx::Corners;
use rwg_layout::Shaped;
use rwg_layout::inline::{InlineItem, InlineLayout, TextFragment, layout_inline_shaped};
use rwg_value::Value;

#[cfg(feature = "script")]
use crate::behavior::ScriptProperty;
use crate::behavior::{
    Behavior, BehaviorCtx, BehaviorFrameCtx, BehaviorPaintCtx, Caret, TextInputInfo, overwrites,
    toggle_overwrite,
};
use crate::events::{
    CompositionData, EditAction, Event, EventData, EventKind, InputData, InputType, MouseButton,
};
use crate::highlight::{DynHighlighter, HlState, LineStyle, Mark, MarkKind, Widget, map_pos};
use crate::text_edit::{EditKind, Replacement, TextEditCore};
use crate::{EventType, Key, NamedKey};

mod editing;
mod fold_gutter;
mod frame;
mod heights;
mod highlight;
mod layout;
mod marks;

/// A mark set on the text, its range kept in step with edits (bytes, now).
struct MarkRt {
    from: usize,
    to: usize,
    mark: Rc<Mark>,
}

/// A change in bytes and in UTF-16 units.
#[derive(Clone, Copy, Debug)]
struct Change16 {
    at: usize,
    removed: usize,
    inserted: usize,
    at16: usize,
    removed16: usize,
    inserted16: usize,
}

/// Changes kept for mapping marks set for an older version.
const HISTORY: usize = 4096;

/// A style's `line` and `run` classes.
type ClassKey = (Option<Rc<str>>, Option<Rc<str>>);

/// Lines a Rust highlighter runs past the visible ones per frame, and a
/// script batch's size (ADR-0141 section 5).
const HL_BUDGET: usize = 2000;

/// The highlighting of the lines (ADR-0141 section 5). Lines `..frontier` are
/// up to date; lines `frontier..trusted` were styled from the state
/// `frontier - 1` still ends in, so once re-highlighting reaches a line
/// ending as it did before, it can skip to `trusted`.
#[derive(Default)]
struct Highlight {
    /// which highlighter the styles come from
    source: Option<u64>,
    styles: Vec<Option<Rc<LineStyle>>>,
    ends: Vec<Option<HlState>>,
    frontier: usize,
    trusted: usize,
    /// a script batch is waiting for the pump
    #[cfg(feature = "script")]
    awaiting: bool,
}

/// The stretches of `text` between the runs' edges, each with the classes
/// of the runs over it (joined, in run order) or `None`.
fn segments(
    text: &str,
    runs: &[crate::highlight::HlRun],
    cuts: &[usize],
) -> Vec<(usize, usize, Option<String>)> {
    let len = text.len();
    let ok = |b: usize| b <= len && text.is_char_boundary(b);
    let mut edges: Vec<usize> = vec![0, len];
    edges.extend(cuts.iter().copied().filter(|&c| ok(c)));
    for r in runs {
        if ok(r.range.start) && ok(r.range.end) && r.range.start < r.range.end {
            edges.push(r.range.start);
            edges.push(r.range.end);
        }
    }
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<(usize, usize, Option<String>)> = Vec::new();
    for w in edges.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut classes: Vec<&str> = Vec::new();
        for r in runs {
            if r.range.start <= a && b <= r.range.end && ok(r.range.start) && ok(r.range.end) {
                for c in r.class.split_ascii_whitespace() {
                    if !classes.contains(&c) {
                        classes.push(c);
                    }
                }
            }
        }
        let classes = (!classes.is_empty()).then(|| classes.join(" "));
        // a widget's edge stays an edge
        match out.last_mut() {
            Some(last) if last.1 == a && last.2 == classes && !cuts.contains(&a) => last.1 = b,
            _ => out.push((a, b, classes)),
        }
    }
    out
}

/// Smallest scrollbar thumb, px.
const MIN_THUMB: f32 = 18.0;

/// One logical line, laid out at the current width and style. Its
/// fragments and rows are already moved by the `line` box's margin, border
/// and padding: line-relative coordinates throughout.
struct LineView {
    il: InlineLayout,
    /// each item's shape and its first byte in the line, for carets and hits
    shaped: Vec<Option<Shaped>>,
    item_at: smallvec::SmallVec<[usize; 4]>,
    /// the margin box's height
    height: f32,
    /// Line background, left border and run backgrounds, below selection.
    fills: smallvec::SmallVec<[(Rect, rwg_value::Color); 2]>,
    /// the left edge of the line's text (its box's border and padding)
    ox: f32,
    /// the widgets in the line; an atom's key is its index here
    widgets: Vec<WidgetBox>,
    /// the text fragments and widgets in item order, for carets and hits
    pieces: smallvec::SmallVec<[Piece; 4]>,
}

/// A widget laid out in a line (ADR-0141 section 6).
struct WidgetBox {
    /// line bytes it stands at (empty: inserted) or for (replaced)
    range: (usize, usize),
    style: Rc<ComputedStyle>,
    text: Option<std::sync::Arc<str>>,
    tip: Option<std::sync::Arc<str>>,
    /// margin-box size and baseline
    size: rwg_geom::Size,
    baseline: Option<f32>,
    /// a placed element (ADR-0140), drawn by the engine, not here
    element: Option<NodeId>,
}

/// A fragment of text or a widget: the line bytes it covers, its row and
/// its x extent.
#[derive(Clone, Copy, Debug)]
struct Piece {
    /// its inline item, for the order
    item: u32,
    a: usize,
    b: usize,
    row: usize,
    x0: f32,
    x1: f32,
    /// a text fragment's index; `None` for a widget
    frag: Option<usize>,
}

impl LineView {
    /// x of line byte `b` at piece `p`.
    fn piece_x(&self, p: &Piece, b: usize) -> f32 {
        match p.frag {
            Some(f) => self.x_in(&self.il.fragments[f], b),
            None if b <= p.a => p.x0,
            None => p.x1,
        }
    }

    /// Whether row `row` holds text read against the textarea's direction
    /// (`rtl`): there the arrows move by what's on screen (ADR-0225).
    fn mixed(&self, row: usize, rtl: bool) -> bool {
        self.pieces
            .iter()
            .filter(|p| p.row == row)
            .filter_map(|p| p.frag)
            .any(|f| self.il.fragments[f].rtl != rtl)
    }

    /// The caret's stops in row `row` (ADR-0225): both edges of each of
    /// its clusters and widgets, line bytes, line-relative x.
    fn stops(&self, row: usize) -> Vec<rwg_layout::CaretStop> {
        let mut out = Vec::new();
        let mut edge = |x0: f32, b0: usize, x1: f32, b1: usize| {
            let ((lx, lb), (rx, rb)) = if x0 <= x1 {
                ((x0, b0), (x1, b1))
            } else {
                ((x1, b1), (x0, b0))
            };
            out.push(rwg_layout::CaretStop {
                x: lx,
                byte: lb,
                right_edge: false,
            });
            out.push(rwg_layout::CaretStop {
                x: rx,
                byte: rb,
                right_edge: true,
            });
        };
        for p in self.pieces.iter().filter(|p| p.row == row) {
            let Some(fi) = p.frag else {
                edge(p.x0, p.a, p.x1, p.b);
                continue;
            };
            let f = &self.il.fragments[fi];
            let (fa, fb) = self.src(f);
            let at = self.item_at.get(f.item as usize).copied().unwrap_or(0);
            let mut bounds: smallvec::SmallVec<[usize; 16]> = self
                .shaped
                .get(f.item as usize)
                .and_then(Option::as_ref)
                .map(|s| {
                    s.clusters
                        .iter()
                        .map(|c| at + c.start as usize)
                        .filter(|&b| fa <= b && b < fb)
                        .collect()
                })
                .unwrap_or_default();
            if bounds.first() != Some(&fa) {
                bounds.insert(0, fa);
            }
            bounds.push(fb);
            for w in bounds.windows(2) {
                edge(self.x_in(f, w[0]), w[0], self.x_in(f, w[1]), w[1]);
            }
        }
        out
    }

    /// The line byte nearest x within piece `p`: a widget's nearer edge.
    fn piece_byte(&self, p: &Piece, x: f32) -> usize {
        match p.frag {
            Some(f) => self.byte_in(&self.il.fragments[f], x),
            None if x < (p.x0 + p.x1) * 0.5 => p.a,
            None => p.b,
        }
    }

    /// A fragment's byte range in the line.
    fn src(&self, f: &TextFragment) -> (usize, usize) {
        let at = self.item_at.get(f.item as usize).copied().unwrap_or(0);
        (at + f.src.start as usize, at + f.src.end as usize)
    }

    /// x of line byte `b` within fragment `f` (clamped into it): its
    /// advance from the fragment's start, which is its right edge when it
    /// reads right to left (ADR-0202).
    fn x_in(&self, f: &TextFragment, b: usize) -> f32 {
        let (fa, fb) = self.src(f);
        let b = b.clamp(fa, fb);
        // the fragment's own end: a tab's is its stop, not its glyph's
        // advance (ADR-0148)
        if b == fb && fb > fa {
            return if f.rtl { f.rect.x } else { f.rect.right() };
        }
        let at = self.item_at.get(f.item as usize).copied().unwrap_or(0);
        let dx = self
            .shaped
            .get(f.item as usize)
            .and_then(Option::as_ref)
            .map_or(0.0, |s| s.caret_x(b - at) - s.caret_x(fa - at));
        if f.rtl {
            f.rect.right() - dx
        } else {
            f.rect.x + dx
        }
    }

    /// The line byte nearest x within fragment `f`.
    fn byte_in(&self, f: &TextFragment, x: f32) -> usize {
        let (fa, fb) = self.src(f);
        if &*f.text == "	" {
            // a tab: its nearer edge (ADR-0148)
            return if x < f.rect.x + f.rect.w * 0.5 {
                fa
            } else {
                fb
            };
        }
        let at = self.item_at.get(f.item as usize).copied().unwrap_or(0);
        // the advance from the fragment's start: its right edge, reading
        // right to left
        let d = if f.rtl {
            f.rect.right() - x
        } else {
            x - f.rect.x
        };
        self.shaped
            .get(f.item as usize)
            .and_then(Option::as_ref)
            .map_or(fa, |s| at + s.cluster_at_x(d + s.caret_x(fa - at)))
            .clamp(fa, fb)
    }

    fn text_x(&self) -> f32 {
        self.ox
    }
}

/// Where the text goes in the content box `frame`: beside the gutter (`gw`
/// wide), which is on the right of a right-to-left textarea (ADR-0202).
fn text_box(frame: Rect, gw: f32, rtl: bool) -> Rect {
    let x = if rtl { frame.x } else { frame.x + gw };
    Rect::new(x, frame.y, (frame.w - gw).max(1.0), frame.h)
}

/// The runs of a line's decoration, if any.
fn h_runs(hl: Option<&LineStyle>) -> Vec<crate::highlight::HlRun> {
    hl.map(|h| h.runs.clone()).unwrap_or_default()
}

/// px of a computed length (absolute after the cascade), 0 otherwise.
/// A gutter's right border width and right margin: the border closes the
/// gutter, the margin is the gap between it and the text (the textarea's
/// own background shows there).
fn gutter_edges(g: &ComputedStyle) -> (f32, f32) {
    // the side towards the text: its inline end, the left in a
    // right-to-left textarea (ADR-0204)
    let (style, width, margin) = if g.direction.is_rtl() {
        (g.border_style.left, g.border_width.left, g.margin.left)
    } else {
        (g.border_style.right, g.border_width.right, g.margin.right)
    };
    let br = if style == rwg_css::properties::BorderStyle::None {
        0.0
    } else {
        width
    };
    (br, px(margin).max(0.0))
}

/// The colour of the gutter's border towards the text.
fn gutter_border_color(g: &ComputedStyle) -> rwg_value::Color {
    if g.direction.is_rtl() {
        g.border_color.left
    } else {
        g.border_color.right
    }
}

fn px(l: rwg_css::values::LengthValue) -> f32 {
    match l {
        rwg_css::values::LengthValue::Dip(v) => v,
        _ => 0.0,
    }
}

/// What `on_frame` has to resolve against laid-out lines.
#[derive(Clone, Copy, Debug)]
enum Pending {
    /// a pointer press or drag at a document point
    Hit { p: Point, mode: HitMode },
    /// Up / Down by `rows` visual rows
    Rows { rows: i32, extend: bool },
    /// PageUp / PageDown
    Page { down: bool, extend: bool },
    /// Home / End of the visual row
    RowEdge { end: bool, extend: bool },
    /// Left / Right: the way they point (ADR-0225)
    Across { right: bool, extend: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HitMode {
    Set,
    Extend,
    Word,
    Line,
}

/// The vertical scrollbar, document coordinates.
#[derive(Clone, Copy, Debug, Default)]
struct Bar {
    track: Rect,
    thumb: Rect,
}

#[derive(Default)]
pub(crate) struct TextArea {
    core: TextEditCore,
    /// byte offset of each line's start; `starts[0] == 0`
    starts: Vec<usize>,
    /// Only keep a working set of layouts. The dense height index takes
    /// the old pointer slot per line on 64-bit platforms (ADR-0333).
    views: std::collections::HashMap<usize, Rc<LineView>>,
    heights: heights::Heights,
    resets_seen: u64,
    /// what the cached layouts depend on: width, style, wrapping
    key: Option<(u32, usize, bool)>,
    /// the run style (white-space set for `wrap`)
    style: Option<Rc<ComputedStyle>>,
    wrap: bool,
    /// one row's height and a typical advance, for estimates
    line_h: f32,
    char_w: f32,
    /// the view: the top line and how much of it is scrolled off
    top: usize,
    top_off: f32,
    scroll_x: f32,
    // --- interaction ---
    focused: bool,
    dragging: bool,
    /// the user edited the text since the last `change`: blur fires one
    /// (ADR-0157)
    pending_change: bool,
    /// where a selecting drag's pointer last was, and the frame time it
    /// last scrolled at: held past an edge, it keeps scrolling (ADR-0149)
    drag_at: Option<Point>,
    drag_tick: Option<f64>,
    /// a scrollbar thumb drag: the grab point's offset into the thumb
    bar_grab: Option<f32>,
    pending: Option<Pending>,
    /// the x Up / Down keep (content px)
    goal_x: Option<f32>,
    /// the lines a screen reader may read past the view, laid out, and
    /// their tops (as `visible`'s): while one listens (ADR-0228)
    #[cfg(feature = "a11y")]
    near: Vec<(usize, f32)>,
    /// `near` is kept: an assistive technology asked for the tree
    #[cfg(feature = "a11y")]
    a11y_on: bool,
    #[cfg(feature = "a11y")]
    field_revision: u64,
    /// where the arrows left the caret in mixed text (ADR-0225): its byte
    /// and its x in the line. Where the direction changes a byte has two
    /// places; this says which, while the caret is at that byte.
    caret_hint: Option<(usize, f32)>,
    /// bring the caret into view on the next frame
    reveal: bool,
    preedit: Option<CompositionData>,
    geom_dirty: bool,
    // --- frame geometry ---
    /// content box, document coordinates
    content: Rect,
    /// the width the text wraps at
    text_w: f32,
    /// the lines on screen: (line, top relative to the content box)
    visible: Vec<(usize, f32)>,
    /// px of text below the view (infinite while lines past the view
    /// aren't laid out) and the widest line on screen, as of the last
    /// frame: how far the wheel can scroll before it goes to the page
    below: f32,
    wide: f32,
    /// the caret's line laid out with the composition in it, while composing
    composing: Option<(usize, Rc<LineView>)>,
    caret_rect: Option<Rect>,
    /// the caret's shape the rect was made for (ADR-0143)
    caret: Caret,
    sel_rects: Vec<Rect>,
    preedit_lines: Vec<Rect>,
    bar: Option<Bar>,
    total_h: f32,
    // --- highlighting (ADR-0141 section 5) ---
    hl: Highlight,
    /// a script highlighter is set; bumped generation per setting
    #[cfg(feature = "script")]
    script_hl: bool,
    #[cfg(feature = "script")]
    script_gen: u64,
    // --- marks (ADR-0141 section 7) ---
    /// the layers, in the order they were first set
    layers: Vec<(Rc<str>, Vec<MarkRt>)>,
    /// bumped by every change to the text: what `version` reports
    seq: u64,
    /// the recent changes, by the `seq` they made, for mapping an older
    /// version's positions
    history: std::collections::VecDeque<(u64, Change16)>,
    /// each line's start in UTF-16 units, for script's positions
    starts16: Vec<usize>,
    /// the elements the marks show, placed in the text (ADR-0140)
    adopted: Vec<NodeId>,
    /// folds: first line -> last line (the lines after the first hidden)
    folds: std::collections::BTreeMap<usize, usize>,
    // --- the gutter (ADR-0141 section 4): `textarea gutter` ---
    /// the full content box; `content` is the text's part of it
    frame: Rect,
    gutter: Option<(Rc<ComputedStyle>, f32)>,
    markers_dirty: bool,
    fold_gutter: Option<Box<fold_gutter::FoldGutter>>,
    /// the `::selection` style: what paints the selection (ADR-0194)
    selection: Option<Rc<ComputedStyle>>,
    /// each visible line's number and where it's drawn
    gutter_nums: Vec<(Point, String)>,
    /// styles per (`line` classes, `run` classes), for the current key
    class_styles: std::collections::HashMap<ClassKey, Rc<ComputedStyle>>,
}

use marks::{paint_widget, script_marks};

impl Behavior for TextArea {
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::KeyDown
                    | EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::Wheel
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
        // the value: a `value` attribute a host set, else the element's text
        let text = ctx
            .dom()
            .get_attribute(node, ident::VALUE)
            .map(str::to_string)
            .unwrap_or_else(|| ctx.dom().text_content(node))
            .replace("\r\n", "\n");
        self.core.log_changes();
        self.core.reset(text);
        self.core.move_caret(0, false);
        // focused before we attached (a host's `set_focus` before the first
        // pump): no `focus` event will come
        self.focused = ctx.dom().has_state(node, StateKind::Focus);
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
        // a host's `set_attribute(node, "value", ...)` replaces the text
        if name == ident::VALUE {
            self.core
                .reset(new.unwrap_or_default().replace("\r\n", "\n"));
            self.mark_dirty(node, ctx);
        }
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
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
                    self.reveal = true;
                    self.mark_dirty(node, ctx);
                }
            }
            Some(EventKind::MouseDown) => self.on_mouse_down(node, event, ctx),
            Some(EventKind::MouseMove) => self.on_mouse_move(node, event, ctx),
            Some(EventKind::MouseUp) => {
                self.release_fold(node, event, ctx);
                if self.dragging || self.bar_grab.is_some() {
                    ctx.post(move |doc| {
                        doc.release_pointer_capture(node);
                    });
                }
                self.dragging = false;
                self.drag_at = None;
                self.bar_grab = None;
            }
            Some(EventKind::Wheel) => {
                let Some(w) = event.wheel() else { return };
                // only as far as there's text: at an edge the wheel isn't
                // cancelled and scrolls the page instead
                let moved = if w.mouse.mods.shift && !self.wrap {
                    let before = self.scroll_x;
                    let end = (self.wide - self.text_w + 1.0).max(before);
                    self.scroll_x = (before + w.delta_y + w.delta_x).clamp(0.0, end);
                    before != self.scroll_x
                } else {
                    let dy = w.delta_y.min(self.below);
                    // the next frame recounts it; until then, wheel steps
                    // before it still stop at the end
                    self.below -= dy;
                    self.scroll_by(dy)
                };
                if moved {
                    event.prevent_default();
                    self.mark_dirty(node, ctx);
                }
            }
            Some(EventKind::Focus) => {
                self.focused = true;
                self.mark_dirty(node, ctx);
            }
            Some(EventKind::Blur) => {
                crate::behavior::fire_change(&mut self.pending_change, node, ctx);
                self.focused = false;
                self.dragging = false;
                self.pending = None;
                self.preedit = None;
                self.mark_dirty(node, ctx);
            }
            _ => {}
        }
    }

    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let (Some(frame), Some(cs)) = (ctx.content_box(), ctx.style()) else {
            return;
        };
        self.drag_scroll(ctx);
        if self.core.caret != self.core.anchor {
            crate::behavior::edit::refresh_selection(&mut self.selection, ctx);
        }
        // Both native and script markers affect the width available to text.
        self.sync_lines();
        for (layer, version, marks) in ctx.d.mark_ops.remove(&ctx.node).unwrap_or_default() {
            if let Err(e) = self.set_layer(&layer, version, marks, false) {
                ctx.d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Warn,
                    "engine.textarea",
                    format!("marks `{layer}`: {e}"),
                ));
            }
        }
        self.index_markers();
        // the gutter (`textarea gutter`, off unless an author shows it)
        let gutter = ctx
            .virtual_style(ident::GUTTER, &[])
            .filter(|g| g.display != rwg_css::properties::Display::None)
            .map(|g| {
                let digits = (self.line_count().max(1).ilog10() + 1).max(2) as usize;
                let w = ctx.measure.shape(&"0".repeat(digits), &g).width;
                let (br, mr) = gutter_edges(&g);
                let mut gw = px(g.padding.left) + w + px(g.padding.right) + br + mr;
                if let Some(folds) = &mut self.fold_gutter {
                    self.geom_dirty |= folds.resolve(ctx);
                    gw += folds.width;
                }
                (g, gw.min(frame.w * 0.5))
            });
        let gw = gutter.as_ref().map_or(0.0, |(_, w)| *w);
        self.gutter = gutter;
        self.frame = frame;
        let content = text_box(frame, gw, cs.direction.is_rtl());
        let wrap = !ctx
            .dom()
            .get_attribute(ctx.node, ident::WRAP)
            .is_some_and(|w| w.eq_ignore_ascii_case(ident::OFF));
        let bar_w = rwg_paint::ScrollbarStyle::of(&cs).thickness.max(0.0);
        // a right-to-left textarea's bar is on its left (ADR-0202): the
        // text starts after it
        let rtl = cs.direction.is_rtl();
        let content = if rtl && self.bar.is_some() {
            Rect::new(
                content.x + bar_w,
                content.y,
                (content.w - bar_w).max(1.0),
                content.h,
            )
        } else {
            content
        };
        let key = self.layout_key(content, &cs, wrap);
        let resized = ctx.d.placed_resized.remove(&ctx.node);
        #[cfg(feature = "script")]
        let hl_answer = ctx.d.hl_answers.contains_key(&ctx.node);
        #[cfg(not(feature = "script"))]
        let hl_answer = false;
        let hl_news = resized
            || hl_answer
            || ctx.d.highlighters.get(&ctx.node).map(|(g, _)| g * 2)
                != self.hl.source.filter(|s| s % 2 == 0);
        if self.focused && Caret::of(&cs, overwrites(ctx.dom(), ctx.node)) != self.caret {
            self.geom_dirty = true;
        }
        #[cfg(feature = "a11y")]
        let a11y_changed = ctx.accessibility_wanted() != self.a11y_on;
        #[cfg(not(feature = "a11y"))]
        let a11y_changed = false;
        if !self.geom_dirty
            && !hl_news
            && self.pending.is_none()
            && self.key == Some(key)
            && self.content == content
            && !a11y_changed
        {
            return;
        }
        #[cfg(feature = "a11y")]
        if a11y_changed {
            self.a11y_on = ctx.accessibility_wanted();
            // the update that carries the lines goes after a repaint
            ctx.request_paint_subtree();
        }
        self.geom_dirty = false;
        self.content = content;
        if self.key != Some(key) {
            self.key = Some(key);
            self.wrap = wrap;
            let mut run = (*cs).clone();
            run.white_space = if wrap {
                WhiteSpace::PreWrap
            } else {
                WhiteSpace::Pre
            };
            self.line_h = cs.line_height_px().max(1.0);
            self.char_w = ctx.measure.shape("0", &run).width.max(1.0);
            self.style = Some(Rc::new(run));
            self.class_styles.clear();
            self.reset_layouts();
        }
        // the text wraps short of the scrollbar, when there is one (on the
        // right; on the left the text box starts after it already)
        let want_w = if self.bar.is_some() && !rtl {
            content.w - bar_w
        } else {
            content.w
        };
        if (want_w - self.text_w).abs() > 0.01 {
            self.text_w = want_w;
            self.reset_layouts();
        }

        self.adopt_elements(ctx);
        self.refresh_folds();
        self.highlight(ctx);
        self.ensure_heights();
        self.resolve_pending(ctx);
        self.composing = None;
        if let Some(pre) = self.preedit.clone() {
            let line = self.line_of(self.core.caret);
            let (a, b) = self.line_range(line);
            let (sa, sb) = self.core.span();
            let (sa, sb) = (sa.max(a) - a, sb.min(b).max(sa) - a);
            let text = &self.core.text[a..b];
            let spliced = format!("{}{}{}", &text[..sa], pre.text, &text[sb.min(text.len())..]);
            let class = self
                .hl
                .styles
                .get(line)
                .cloned()
                .flatten()
                .and_then(|s| s.class.clone());
            let st = LineStyle {
                class,
                ..LineStyle::default()
            };
            let v = Rc::new(self.lay_out(&spliced, Some(&st), ctx));
            self.composing = Some((line, v));
        }
        if std::mem::take(&mut self.reveal) {
            self.reveal_caret(ctx);
        }
        self.place_visible(ctx);
        if self.place_elements(ctx) {
            // an element changed size: its lines again
            self.place_visible(ctx);
            self.place_elements(ctx);
        }
        #[cfg(feature = "a11y")]
        self.place_near(ctx);
        self.total_h = self.heights.prefix(self.line_count()) as f32;
        self.number_lines(ctx);
        let had_bar = self.bar.is_some();
        self.place_bar(&cs);
        if had_bar != self.bar.is_some() {
            // the wrap width changes with the bar: lay out again next frame
            self.geom_dirty = true;
            ctx.request_paint_subtree();
        }
        self.caret_and_selection(ctx);
        self.trim_layouts();
        #[cfg(feature = "a11y")]
        if self.a11y_on {
            self.field_revision = crate::a11y::next_revision();
        }
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let frame = ctx.content_box;
        if frame.w <= 0.0 || frame.h <= 0.0 {
            return;
        }
        let gw = self.gutter.as_ref().map_or(0.0, |(_, w)| *w);
        let cs = ctx.style;
        let rtl = cs.direction.is_rtl();
        let c = text_box(frame, gw, rtl);
        ctx.canvas.push_clip_rect(frame, Corners::uniform(0.0));
        if let Some((g, gw)) = &self.gutter {
            let (br, mr) = gutter_edges(g);
            // the gutter's own box ends before its margin; in a
            // right-to-left textarea it's on the right, its border and
            // margin towards the text (ADR-0202)
            let bw = gw - mr;
            let (x, border_x) = if rtl {
                let x = frame.right() - bw;
                (x, x)
            } else {
                (frame.x, frame.x + bw - br)
            };
            if g.background_color.a > 0 {
                ctx.canvas
                    .fill_rect(Rect::new(x, frame.y, bw, frame.h), g.background_color);
            }
            if br > 0.0 {
                ctx.canvas.fill_rect(
                    Rect::new(border_x, frame.y, br, frame.h),
                    gutter_border_color(g),
                );
            }
            for (p, num) in &self.gutter_nums {
                ctx.canvas
                    .draw_text(*p, &rwg_paint::text_run(g, num, None, 0));
            }
            if let Some(folds) = &self.fold_gutter {
                folds.paint(ctx);
            }
        }
        ctx.canvas.push_clip_rect(c, Corners::uniform(0.0));
        for &(i, y) in &self.visible {
            let v = match &self.composing {
                Some((line, v)) if *line == i => Some(v),
                _ => self.views.get(&i),
            };
            for (r, color) in v.into_iter().flat_map(|v| &v.fills) {
                ctx.canvas.fill_rect(
                    r.translate(Point::new(c.x - self.scroll_x, c.y + y)),
                    *color,
                );
            }
        }
        if self.focused {
            let fill = crate::behavior::edit::selection_fill(&self.selection);
            for r in &self.sel_rects {
                ctx.canvas.fill_rect(*r, fill);
            }
        }
        for &(i, y) in &self.visible {
            let v = match &self.composing {
                Some((line, v)) if *line == i => Some(v),
                _ => self.views.get(&i),
            };
            if let Some(v) = v {
                rwg_paint::emit_inline(
                    ctx.canvas,
                    &v.il,
                    Rect::new(c.x - self.scroll_x, c.y + y, self.text_w, v.height),
                );
                for a in &v.il.atoms {
                    if let Some(w) = v
                        .widgets
                        .get(a.key as usize)
                        .filter(|w| w.element.is_none())
                    {
                        paint_widget(
                            ctx.canvas,
                            w,
                            a.rect.translate(Point::new(c.x - self.scroll_x, c.y + y)),
                        );
                    }
                }
            }
        }
        if self.core.text.is_empty()
            && self.preedit.is_none()
            && let Some(ph) = ctx.dom.get_attribute(ctx.node, ident::PLACEHOLDER)
        {
            let mut run = rwg_paint::text_run(cs, ph, None, 0);
            run.color = cs.color.with_alpha((cs.color.a as f32 * 0.55) as u8);
            ctx.canvas.draw_text(Point::new(c.x, c.y), &run);
        }
        for r in &self.preedit_lines {
            ctx.canvas.fill_rect(*r, cs.color);
        }
        if self.focused
            && ctx.caret_on
            && let Some(r) = self.caret_rect
        {
            ctx.canvas.fill_rect(r, self.caret.color(cs));
            // a block: the characters under it in its foreground (ADR-0146)
            let line = self.line_of(self.core.caret);
            if let Some(fg) = self.caret.foreground(cs)
                && let Some(&(_, y)) = self.visible.iter().find(|(i, _)| *i == line)
                && let Some(v) = self.views.get(&line)
            {
                ctx.canvas.push_clip_rect(r, Corners::uniform(0.0));
                rwg_paint::emit_inline_text(
                    ctx.canvas,
                    &v.il,
                    Rect::new(c.x - self.scroll_x, c.y + y, self.text_w, v.height),
                    fg,
                );
                ctx.canvas.pop_clip();
            }
        }
        if let Some(bar) = self.bar {
            let sb = rwg_paint::ScrollbarStyle::of(cs);
            if sb.track_color.a > 0 {
                ctx.canvas.fill_rect(bar.track, sb.track_color);
            }
            let th = bar.thumb.inflate(rwg_geom::Edges::all(-2.0));
            let r = (th.w.min(th.h) * 0.5).max(0.0);
            ctx.canvas
                .fill_round_rect(th, Corners::uniform(r), sb.thumb_color);
        }
        ctx.canvas.pop_clip();
        ctx.canvas.pop_clip();
    }

    fn tooltip_at(&self, _node: NodeId, p: Point) -> Option<crate::behavior::TooltipHit> {
        let c = self.content;
        if !c.contains(p) {
            return None;
        }
        let &(i, y) = self.visible.iter().rev().find(|&&(_, y)| p.y >= c.y + y)?;
        let v = self.views.get(&i)?;
        let (a, b) = self.line_range(i);
        let (lx, ly) = (p.x - c.x + self.scroll_x, p.y - c.y - y);
        for at in &v.il.atoms {
            if at.rect.contains(Point::new(lx, ly))
                && let Some(tip) = v.widgets.get(at.key as usize).and_then(|w| w.tip.clone())
            {
                return Some(crate::behavior::TooltipHit {
                    text: tip.to_string(),
                    region: at.rect.translate(Point::new(c.x - self.scroll_x, c.y + y)),
                });
            }
        }
        let f =
            v.il.fragments
                .iter()
                .find(|f| f.rect.contains(Point::new(lx, ly)))?;
        let at = v.byte_in(f, lx);
        let style = self.decor(i)?;
        let run = style
            .runs
            .iter()
            .rev()
            .find(|r| r.tip.is_some() && r.range.start <= at && at < r.range.end)?;
        let _ = (a, b);
        Some(crate::behavior::TooltipHit {
            text: run.tip.as_deref().unwrap_or_default().to_string(),
            region: f.rect.translate(Point::new(c.x - self.scroll_x, c.y + y)),
        })
    }

    fn cursor_at(&self, _node: NodeId, p: Point) -> Option<crate::CursorIcon> {
        if self.fold_hit(p).is_some() {
            return Some(crate::CursorIcon::Pointer);
        }
        self.bar
            .filter(|b| b.track.contains(p))
            .map(|_| crate::CursorIcon::Default)
    }

    fn edit(&mut self, node: NodeId, action: EditAction, ctx: &mut BehaviorCtx<'_>) -> bool {
        if ctx.dom().is_disabled(node) {
            return false;
        }
        let input_type = match action {
            EditAction::Copy => {
                let sel = self.core.selected();
                return !sel.is_empty() && ctx.clipboard().set_text(sel).is_ok();
            }
            EditAction::Input(t) => t,
        };
        if Self::read_only(node, ctx) {
            return false;
        }
        if let InputType::FormatIndent | InputType::FormatOutdent = input_type {
            let (edits, sel) = self.indent_edits(input_type == InputType::FormatOutdent);
            let changed = self.core.replace_each(&edits, sel);
            if changed {
                self.sync_lines();
                self.commit(
                    node,
                    InputData {
                        input_type,
                        data: None,
                    },
                    ctx,
                );
            }
            return changed;
        }
        let kind = if input_type == InputType::DeleteByCut {
            EditKind::Other
        } else {
            EditKind::Deleting
        };
        // Backspace after a replaced range, Delete before one: all of it
        if self.core.caret == self.core.anchor {
            let c = self.core.caret;
            for (a, b) in self.replaced_on(self.line_of(c)) {
                let back = matches!(
                    input_type,
                    InputType::DeleteContentBackward | InputType::DeleteWordBackward
                );
                if (back && c == b) || (!back && c == a) {
                    self.core.select(a, b);
                }
            }
        }
        let core = &mut self.core;
        let changed = match input_type {
            InputType::HistoryUndo => core.undo(),
            InputType::HistoryRedo => core.redo(),
            InputType::DeleteContentBackward | InputType::DeleteByCut => core.backspace(kind),
            InputType::DeleteContentForward => core.delete_forward(kind),
            InputType::DeleteWordBackward => core.delete_to(core.prev_word(core.caret), kind),
            InputType::DeleteWordForward => core.delete_to(core.next_word(core.caret), kind),
            _ => false,
        };
        if changed {
            self.sync_lines();
            self.commit(
                node,
                InputData {
                    input_type,
                    data: None,
                },
                ctx,
            );
        }
        changed
    }

    fn text_input(&self, node: NodeId, dom: &rwg_dom::Dom) -> Option<TextInputInfo> {
        if dom.get_attribute(node, ident::READONLY).is_some() || dom.is_disabled(node) {
            return None;
        }
        Some(TextInputInfo {
            caret: self.caret_rect,
            password: false,
        })
    }

    #[cfg(feature = "a11y")]
    fn field_text_revision(&self) -> Option<u64> {
        (self.a11y_on && !self.geom_dirty).then_some(self.field_revision)
    }

    fn primary_selection(&self, node: NodeId, dom: &rwg_dom::Dom) -> Option<&str> {
        let selected = self.core.selected();
        (!selected.is_empty()
            && !dom.is_disabled(node)
            && dom.input_kind(node) != Some(rwg_dom::InputKind::Password))
        .then_some(selected)
    }

    /// The text and the selection; the boxes and rows of the lines in
    /// view (ADR-0210, ADR-0212).
    #[cfg(feature = "a11y")]
    fn field_text(&self, _: NodeId, _: &rwg_dom::Dom) -> Option<crate::FieldText> {
        let (boxes, rows, directions) = self.text_boxes();
        Some(crate::FieldText {
            text: self.core.text.clone(),
            anchor: self.core.anchor,
            caret: self.core.caret,
            rtl: self.rtl(),
            boxes,
            rows,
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
            crate::behavior::edit::char_floor(&self.core.text, anchor),
            crate::behavior::edit::char_floor(&self.core.text, caret),
        );
        self.core.select(a, c);
        self.reveal = true;
        self.goal_x = None;
        self.mark_dirty(node, ctx);
        true
    }

    /// The value and the selection (ADR-0141 section 9), offsets in UTF-16 units as
    /// script counts them: `value` / `setValue(s)`, `selectionStart` /
    /// `selectionEnd` / `selectionDirection`, `setSelectionRange(a, b)`,
    /// `select()`, `setRangeText(text[, a, b])`.
    fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        let r = match method {
            ident::VALUE => Value::string(&self.core.text),
            "setValue" => {
                let s = args.first().map(|v| v.to_string()).unwrap_or_default();
                self.core.reset(s.replace("\r\n", "\n"));
                // a value set from script isn't reported with `change`
                self.pending_change = false;
                self.sync_lines();
                Value::Undefined
            }
            "selectionStart" => Value::Float(self.utf16_at(self.core.span().0) as f64),
            "selectionEnd" => Value::Float(self.utf16_at(self.core.span().1) as f64),
            "selectionDirection" => Value::string(if self.core.caret < self.core.anchor {
                "backward"
            } else {
                "forward"
            }),
            "setSelectionRange" => {
                let a = self.byte_at_utf16(arg_usize(args, 0).unwrap_or(0));
                let b = self.byte_at_utf16(arg_usize(args, 1).unwrap_or(0)).max(a);
                let backward = args.get(2).is_some_and(|d| d.to_string() == "backward");
                if backward {
                    self.core.select(b, a);
                } else {
                    self.core.select(a, b);
                }
                self.reveal = true;
                Value::Undefined
            }
            ident::SELECT => {
                self.core.select(0, self.core.text.len());
                Value::Undefined
            }
            // the text's version, for marks computed against it (section 7)
            "version" => Value::Float(self.seq as f64),
            "setMarks" => {
                let layer = args.first().map(|v| v.to_string()).unwrap_or_default();
                let version = args.get(1).and_then(Value::as_f64).map(|f| f as u64);
                let marks = script_marks(args.get(2));
                if let Err(e) = self.set_layer(&layer, version, Some(marks), true) {
                    return Some(Err(e));
                }
                Value::Undefined
            }
            "clearMarks" => {
                let layer = args.first().map(|v| v.to_string()).unwrap_or_default();
                let _ = self.set_layer(&layer, None, None, true);
                Value::Undefined
            }
            // `ta.highlighter = fn` / `null` (ADR-0141 section 5): the function
            // itself stays in script
            #[cfg(feature = "script")]
            "setScriptHighlighter" => {
                self.script_hl = args.first().is_some_and(|v| v.as_bool().unwrap_or(false));
                self.script_gen += 1;
                Value::Undefined
            }
            "setRangeText" => {
                let text = args.first().map(|v| v.to_string()).unwrap_or_default();
                let (sa, sb) = self.core.span();
                let a = arg_usize(args, 1).map_or(sa, |u| self.byte_at_utf16(u));
                let b = arg_usize(args, 2)
                    .map_or(sb, |u| self.byte_at_utf16(u))
                    .max(a);
                self.core.select(a, b);
                self.core
                    .insert(&text.replace("\r\n", "\n"), EditKind::Other);
                self.sync_lines();
                Value::Undefined
            }
            _ => return None,
        };
        // Pure value/selection queries, including an assistive technology
        // reading the field, must not invalidate their own geometry.
        if !matches!(
            method,
            ident::VALUE | "selectionStart" | "selectionEnd" | "selectionDirection" | "version"
        ) {
            self.mark_dirty(node, ctx);
        }
        Some(Ok(r))
    }

    #[cfg(feature = "script")]
    fn script_methods(&self) -> &'static [&'static str] {
        &[
            "setSelectionRange",
            ident::SELECT,
            "setRangeText",
            "setMarks",
            "clearMarks",
        ]
    }

    /// `value`, the selection in UTF-16 units and the text's `version`
    /// (ADR-0166): the same answers as `invoke`'s methods of those names.
    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[
            ScriptProperty::read_write(ident::VALUE),
            ScriptProperty::read_write("selectionStart"),
            ScriptProperty::read_write("selectionEnd"),
            ScriptProperty::read_only("selectionDirection"),
            ScriptProperty::read_only("version"),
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
            ident::VALUE | "selectionStart" | "selectionEnd" | "selectionDirection" | "version" => {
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
        let (a, b) = (self.utf16_at(a) as f64, self.utf16_at(b) as f64);
        let v = value.as_f64().unwrap_or(0.0).max(0.0);
        let (method, args) = match name {
            ident::VALUE => ("setValue", vec![value.clone()]),
            // as browsers do: the other end follows when it would cross
            "selectionStart" => (
                "setSelectionRange",
                vec![Value::Float(v), Value::Float(v.max(b))],
            ),
            "selectionEnd" => (
                "setSelectionRange",
                vec![Value::Float(a.min(v)), Value::Float(v)],
            ),
            _ => return None,
        };
        Some(self.invoke(node, method, &args, ctx)?.map(|_| ()))
    }
}

#[cfg(test)]
mod tests;
