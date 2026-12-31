//! Inline formatting context - lay a run of inline-level content into line
//! boxes. Each styled text run is **shaped once per inline pass**
//! ([`TextShaper::shape`], ADR-0039) into cluster advances; this module owns
//! whitespace collapse per `white-space`, greedy line breaking over those
//! advances, `text-align` and baseline alignment. Emitted fragments carry
//! glyph runs sliced from the shaped result, so glyph-run paint draws them
//! without reshaping (ADR-0040). Empty glyph runs use a string-draw fallback;
//! its renderer performs any required text layout. Later layout/measurement
//! passes can require shaping again. See
//! `../../docs/adrs/ADR-0026.md`
//! / `../../docs/adrs/ADR-0039.md`
//! / `../../docs/adrs/ADR-0040.md`
//! for the full design-space discussion.
//!
//! `run_inline` is shared by two entry points (ADR-0026 pt 3): [`measure_inline`]
//! (size only - the taffy measure-fn and intrinsic-size probes, which run many
//! times per box) and [`layout_inline`] (emits merged [`TextFragment`]s for
//! paint, once per box). `Rc<ComputedStyle>` runs, `&str`-slice wrap tokens and
//! `SmallVec` line buffers keep the hot path allocation-free.
//!
//! v1 scope: styled text runs (each a text node with its nearest element
//! ancestor's style), forced `<br>` breaks, `white-space` (`normal` / `nowrap`
//! / `pre` / `pre-wrap` / `pre-line`), greedy line breaking, `text-align`
//! (start / center / end; justify falls back to start), and rough baseline
//! alignment across mixed font sizes (ascent ~ 0.8*font-size until the text
//! backend returns real font metrics).
//!
//! Atomic inline boxes (ADR-0139) - an `inline-block` or replaced element,
//! laid out beforehand - take part in the line as one unbreakable unit of
//! their margin-box size, aligned by `vertical-align`; [`InlineLayout::atoms`]
//! reports where each landed.
//!
//! Bidi (ADR-0202): content with right-to-left text, or in a
//! right-to-left block, is split into pieces of one level
//! ([`crate::bidi`]), each shaped in its direction; lines break in
//! logical order, then each line's pieces are put in visual order and its
//! gaps follow them. An editor's layout (`layout_inline_shaped`) has no
//! bidi yet.
//!
//! Not yet: hyphenation, `::first-line` / `::first-letter`.

use std::collections::HashMap;
use std::rc::Rc;

use rwg_css::properties::{ComputedStyle, TextAlign, VerticalAlign, WhiteSpace};
use rwg_dom::NodeId;
use rwg_geom::{Rect, Size};
use smallvec::SmallVec;

use rwg_gfx::GlyphRun;

use crate::{Cluster, FontMetrics, Shaped, TextShaper};

mod ellipsis;

/// Byte offset of `part` within `whole` (both from `str::split*`, so `part`
/// slices into `whole`).
fn span_start(whole: &str, part: &str) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

/// Wrap tokens for one text run - inline for the common short run, spills to the
/// heap for long paragraphs. Sized so `measure_inline` (called many times per
/// box by taffy) does no allocation for typical content.
type Toks<'a> = SmallVec<[Tok<'a>; 16]>;
/// Tokens accumulated on the line currently being laid.
type Line<'a> = SmallVec<[Pending<'a>; 16]>;

/// One piece of inline-level content.
#[derive(Clone, Debug)]
pub enum InlineItem {
    /// a text node's text + the computed style of its nearest element ancestor,
    /// and that ancestor's `NodeId` (for hit-testing an inline `<a>` / `<span>`)
    Text {
        text: String,
        style: Rc<ComputedStyle>,
        node: Option<NodeId>,
    },
    /// a forced line break (`<br>`); its style governs the empty line's height
    Break { style: Rc<ComputedStyle> },
    /// `<wbr>` (ADR-0266): the next text may wrap here, with no space
    WordBreak,
    /// an atomic inline box (ADR-0139): an `inline-block` / replaced element
    /// (or a control's own widget), already laid out - one unbreakable unit
    Atomic {
        /// margin-box size
        size: Size,
        /// margin-box top to the box's baseline; `None` = its bottom margin
        /// edge (a replaced element, a box without a line)
        baseline: Option<f32>,
        /// the box's own style: `vertical-align`, and the `white-space` it
        /// inherits from the line
        style: Rc<ComputedStyle>,
        node: Option<NodeId>,
        /// handed back with its position ([`AtomBox::key`])
        key: u64,
    },
    /// bidi controls an element's `unicode-bidi` puts around its content
    /// (ADR-0202, [`crate::bidi::controls`]): nothing on the line, part of
    /// the paragraph its levels are resolved over
    Bidi { marks: &'static str },
    /// where an inline element's content starts or ends (ADR-0235): its
    /// margin, border and padding on that side take room on the line,
    /// glued to the content beside them, and the element gets a box on
    /// each line it's on ([`InlineLayout::boxes`])
    Edge {
        node: NodeId,
        start: bool,
        /// margin + border + padding on this inline side
        width: EdgeLen,
        /// of which the margin, outside the box
        margin: EdgeLen,
        /// a start edge: the border and padding above and below the
        /// content - the box reaches past its line, as in CSS
        block: (EdgeLen, EdgeLen),
        style: Rc<ComputedStyle>,
    },
}

/// An inline element's edge length: px, plus a fraction of the block's
/// width - its percentage padding and margins, which the block's lines
/// resolve (ADR-0235); in a block of unknown width (a min- or max-content
/// probe) the fraction counts as 0, as CSS has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeLen {
    pub px: f32,
    pub pct: f32,
}

impl EdgeLen {
    /// Its px against a block `basis` px wide.
    pub fn at(self, basis: f32) -> f32 {
        self.px + self.pct * basis
    }
}

/// An inline element's box on one line (ADR-0235): its border box,
/// relative to the block's content-box top-left, from the inline edge of
/// its content (or its own edge, on the line it starts / ends on) to the
/// other, and as tall as its font's content area plus its vertical border
/// and padding.
#[derive(Clone, Debug)]
pub struct InlineBox {
    pub node: NodeId,
    /// its style as laid out, as a [`TextFragment`]'s
    pub style: Rc<ComputedStyle>,
    pub rect: Rect,
    /// its left / right side is the element's own edge, with its border,
    /// padding and corners there (not a line's break)
    pub left: bool,
    pub right: bool,
    pub row: u32,
}

/// [`AtomBox::key`] of an [`InlineItem::Edge`] on its line, until the
/// boxes are gathered.
const EDGE_START: u64 = u64::MAX - 1;
const EDGE_END: u64 = u64::MAX - 2;

/// Where an [`InlineItem::Atomic`] landed: its margin box, relative to the
/// block's content-box top-left (as [`TextFragment::rect`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtomBox {
    pub node: Option<NodeId>,
    pub key: u64,
    pub rect: Rect,
    /// its item and row, as [`TextFragment::item`] / [`TextFragment::row`]
    pub item: u32,
    pub row: u32,
}

/// A positioned text fragment: a maximal same-style, same-node piece of one line.
#[derive(Clone, Debug)]
pub struct TextFragment {
    pub text: String,
    pub style: Rc<ComputedStyle>,
    /// position relative to the block's content-box top-left
    pub rect: Rect,
    /// the inline element this text belongs to (nearest element ancestor of the
    /// text node) - `None` only for synthetic runs with no DOM origin
    pub node: Option<NodeId>,
    /// Pre-shaped glyphs for this fragment (ADR-0040), sliced from the run's
    /// shaping result. Empty for [`crate::CrudeText`] / no glyph backend:
    /// paint uses a string-draw command instead, with any required text layout
    /// performed by its renderer.
    pub runs: Vec<GlyphRun>,
    /// run ascent in px: the glyph-run baseline is `rect.y + ascent` (a glyph
    /// run's origin is its baseline, not its top-left like `DrawCmd::Text`).
    pub ascent: f32,
    /// the [`InlineItem`] this text comes from, and the byte range of that
    /// item's text it covers (collapsed whitespace between its words
    /// included) - a caret or a hit maps through it (ADR-0141 section 3)
    pub item: u32,
    pub src: std::ops::Range<u32>,
    /// its row in [`InlineLayout::rows`]
    pub row: u32,
    /// it reads right to left (a bidi piece of an odd level, ADR-0202): its
    /// first byte is at its right edge
    pub rtl: bool,
}

/// One line box of an [`InlineLayout`]: its top and height from the
/// content-box top, its baseline, and the width of what's on it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RowBox {
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
    pub width: f32,
}

/// Result of laying inline content into a content box `avail_width` wide.
#[derive(Clone, Debug, Default)]
pub struct InlineLayout {
    /// content size: width = widest line, height = total of all line heights
    pub size: Size,
    pub fragments: Vec<TextFragment>,
    /// the atomic inline boxes, in item order (ADR-0139)
    pub atoms: Vec<AtomBox>,
    /// the last line's baseline from the content-box top - an
    /// `inline-block`'s own baseline (ADR-0139); `None` without a line
    pub last_baseline: Option<f32>,
    /// the first line's baseline from the content-box top - what a flex
    /// row's `align-items: baseline` and a container checkbox's indicator
    /// line up with (ADR-0193); `None` without a line
    pub first_baseline: Option<f32>,
    /// the line boxes, top to bottom - listed by [`layout_inline_shaped`]
    /// only (an editor's need), empty otherwise
    pub rows: Vec<RowBox>,
    /// the inline elements' boxes, one per element per line, outer before
    /// inner (ADR-0235) - from the paint pass only
    pub boxes: Vec<InlineBox>,
}

impl InlineLayout {
    /// Move every line down by `dy` px: its fragments, atomic boxes, rows
    /// and baseline (ADR-0156).
    pub fn shift_y(&mut self, dy: f32) {
        for f in &mut self.fragments {
            f.rect.y += dy;
        }
        for a in &mut self.atoms {
            a.rect.y += dy;
        }
        for r in &mut self.rows {
            r.top += dy;
        }
        for b in &mut self.boxes {
            b.rect.y += dy;
        }
        if let Some(b) = &mut self.last_baseline {
            *b += dy;
        }
        if let Some(b) = &mut self.first_baseline {
            *b += dy;
        }
    }
}

/// How a run is shifted inside its line box. `Shift(px)` is baseline-relative
/// (+ up); `Top` / `Bottom` conform the run to the final line-box edges (so they
/// can only be resolved once the box height is known).
#[derive(Clone, Copy, PartialEq, Debug)]
enum VBias {
    Shift(f32),
    Top,
    Bottom,
}

/// Resolve `vertical-align` to a [`VBias`] given the run's font metrics
/// (`fm`), font size (`fs`) and line height (`lh`).
/// `font`: the run's font's own metrics (x-height, cap height), asked for
/// only by `middle` and `cap-middle`.
fn vbias_of(
    va: VerticalAlign,
    fm: FontMetrics,
    fs: f32,
    lh: f32,
    font: impl FnOnce() -> FontMetrics,
) -> VBias {
    match va {
        VerticalAlign::Baseline => VBias::Shift(0.0),
        // rough sub/superscript offsets (real fonts carry these; DirectWrite
        // does not expose them through the metrics we read)
        VerticalAlign::Sub => VBias::Shift(-0.10 * fs),
        VerticalAlign::Super => VBias::Shift(0.30 * fs),
        VerticalAlign::Length(px) => VBias::Shift(px),
        VerticalAlign::Percent(p) => VBias::Shift(p / 100.0 * lh),
        // align the run's x-height midpoint to the line's baseline - x-height/2
        VerticalAlign::Middle => VBias::Shift((fm.descent - fm.ascent + font().x_height) * 0.5),
        // the same with the capitals' middle (ADR-0269)
        VerticalAlign::CapMiddle => {
            VBias::Shift((fm.descent - fm.ascent + font().cap_height) * 0.5)
        }
        VerticalAlign::TextTop | VerticalAlign::Top => VBias::Top,
        VerticalAlign::TextBottom | VerticalAlign::Bottom => VBias::Bottom,
    }
}

/// Line-box height contribution of an empty line (a lone `<br>` or a break at
/// the head of a line): the run style's metrics + `line-height`.
#[derive(Clone, Copy)]
struct EmptyLine {
    asc: f32,
    dsc: f32,
    lh: f32,
}

/// A wrap token: `text` (a slice of the source run), `forced_break` (`\n` /
/// `<br>`), `breaks_before` (a soft wrap opportunity precedes it), `tab`
/// (a preserved tab: as wide as the way to the next tab stop, ADR-0148).
#[derive(Clone, Copy)]
struct Tok<'a> {
    text: &'a str,
    forced_break: bool,
    breaks_before: bool,
    tab: bool,
}

/// Split a text run per its `white-space` **without allocating** (tokens are
/// slices). Also reports whether the run had collapsible whitespace at its
/// *edges* - a boundary with the neighbouring run then becomes a wrap
/// opportunity with a space (CSS inter-element whitespace).
fn tokenize(text: &str, ws: WhiteSpace) -> (Toks<'_>, bool, bool) {
    let collapses = matches!(
        ws,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    );
    let lead_ws = collapses && text.starts_with(char::is_whitespace);
    let trail_ws = collapses && text.ends_with(char::is_whitespace);
    fn brk<'a>() -> Tok<'a> {
        Tok {
            text: "",
            forced_break: true,
            breaks_before: false,
            tab: false,
        }
    }
    fn word(w: &str, bb: bool) -> Tok<'_> {
        Tok {
            text: w,
            forced_break: false,
            breaks_before: bb,
            tab: false,
        }
    }
    // `piece` with each preserved tab a token of its own (ADR-0148): no
    // wrap before a tab, one after it (where the previous token allowed
    // one, the first part keeps it)
    fn with_tabs<'a>(out: &mut Toks<'a>, piece: &'a str, bb: bool, wraps: bool) {
        let mut first = true;
        for part in piece.split_inclusive('\t') {
            let (w, tab) = match part.strip_suffix('\t') {
                Some(w) => (w, true),
                None => (part, false),
            };
            if !w.is_empty() {
                out.push(word(w, if first { bb } else { wraps }));
                first = false;
            }
            if tab {
                let at = part.len() - 1;
                out.push(Tok {
                    text: &part[at..],
                    forced_break: false,
                    breaks_before: false,
                    tab: true,
                });
                first = false;
            }
        }
    }
    let mut out: Toks<'_> = SmallVec::new();
    match ws {
        WhiteSpace::Pre => {
            for (i, ln) in text.split('\n').enumerate() {
                if i > 0 {
                    out.push(brk());
                }
                if !ln.is_empty() {
                    with_tabs(&mut out, ln, false, false);
                }
            }
        }
        WhiteSpace::PreWrap => {
            // keep spaces; each token ends with its trailing space
            for (i, ln) in text.split('\n').enumerate() {
                if i > 0 {
                    out.push(brk());
                }
                for w in ln.split_inclusive(' ').filter(|w| !w.is_empty()) {
                    with_tabs(&mut out, w, true, true);
                }
            }
        }
        WhiteSpace::PreLine => {
            for (i, ln) in text.split('\n').enumerate() {
                if i > 0 {
                    out.push(brk());
                }
                out.extend(ln.split_whitespace().map(|w| word(w, true)));
            }
        }
        WhiteSpace::Normal | WhiteSpace::Nowrap => {
            let wrap = ws == WhiteSpace::Normal;
            out.extend(text.split_whitespace().map(|w| word(w, wrap)));
        }
    }
    (out, lead_ws, trail_ws)
}

/// The shaped width of a single canonical space (`" "`) in `style`'s font -
/// what every collapsed whitespace run renders as, regardless of which
/// literal characters it actually contained (`\n`, a tab, a run of several
/// spaces, ...). Measuring the literal boundary character instead (slicing
/// it out of the run's own "shape once" pass) is wrong whenever that
/// character isn't a plain space: a real shaper commonly gives `\n` zero
/// advance, silently swallowing the inter-word space at the extremely
/// common "one tag per line" HTML boundary `text\n  <b>...` (fine with
/// [`crate::CrudeText`]'s uniform per-character width, broken with real
/// shaping - see `rwg-paint`'s inline-boundary tests). Cached per style (by
/// `Rc` pointer identity - styles are interned, ADR-0027): this runs once
/// per collapsed-whitespace *gap*, not as part of the run's own shape pass.
fn space_width(
    cache: &mut HashMap<usize, f32>,
    style: &Rc<ComputedStyle>,
    shaper: &mut dyn TextShaper,
) -> f32 {
    let key = Rc::as_ptr(style) as usize;
    *cache
        .entry(key)
        .or_insert_with(|| shaper.shape(" ", style).width)
}

mod paragraph;
pub use paragraph::ParagraphMeasures;
use paragraph::Probe;

enum InlineShape {
    Owned(Shaped),
    Shared(Rc<Shaped>),
}

impl std::ops::Deref for InlineShape {
    type Target = Shaped;

    fn deref(&self) -> &Shaped {
        match self {
            Self::Owned(s) => s,
            Self::Shared(s) => s,
        }
    }
}

impl InlineShape {
    fn into_owned(self) -> Shaped {
        match self {
            Self::Owned(s) => s,
            Self::Shared(s) => Rc::unwrap_or_clone(s),
        }
    }
}

/// A paragraph is sliced once per emitted token. Prove cluster order once
/// for the common single-font case. Unordered and fallback runs keep the
/// general filter, including its original glyph order.
struct PaintShape {
    shaped: InlineShape,
    ordered: bool,
}

impl PaintShape {
    fn new(shaped: InlineShape) -> Self {
        let ordered = matches!(&shaped.runs[..], [r] if r.glyphs.is_sorted_by_key(|g| g.cluster));
        Self { shaped, ordered }
    }

    fn ordered_glyphs(&self, start: usize, end: usize) -> &[rwg_gfx::Glyph] {
        debug_assert!(self.ordered);
        let glyphs = &self.shaped.runs[0].glyphs;
        let first = glyphs.partition_point(|g| (g.cluster as usize) < start);
        let tail = &glyphs[first..];
        &tail[..tail.partition_point(|g| (g.cluster as usize) < end)]
    }

    fn append(&self, out: &mut Vec<GlyphRun>, start: usize, end: usize) {
        if !self.ordered {
            out.extend(self.shaped.slice_runs(start, end));
            return;
        }
        let run = &self.shaped.runs[0];
        let glyphs = self.ordered_glyphs(start, end);
        if !glyphs.is_empty() {
            // The common one-token fragment needs just one run.
            if out.is_empty() {
                out.reserve_exact(1);
            }
            out.push(GlyphRun {
                face: run.face.clone(),
                em: run.em,
                glyphs: glyphs.to_vec(),
            });
        }
    }
}

/// Tokens and their collapsed spaces usually arrive in logical byte order.
/// Carry the prefix sum between them instead of summing from cluster zero
/// twice per word. Accumulate in exactly the same order as Shaped::range_width
/// so rounding cannot change a line break. A backwards probe starts afresh.
struct Advances<'a> {
    clusters: &'a [Cluster],
    next: usize,
    sum: f32,
}

impl<'a> Advances<'a> {
    fn new(shaped: &'a Shaped) -> Self {
        Self {
            clusters: &shaped.clusters,
            next: 0,
            sum: 0.,
        }
    }

    fn to(&mut self, byte: usize) -> f32 {
        if self.next > 0 && self.clusters[self.next - 1].start as usize >= byte {
            self.next = 0;
            self.sum = 0.;
        }
        while let Some(c) = self.clusters.get(self.next) {
            if c.start as usize >= byte {
                break;
            }
            self.sum += c.advance;
            self.next += 1;
        }
        self.sum
    }

    fn width(&mut self, start: usize, end: usize) -> f32 {
        let left = self.to(start);
        (self.to(end) - left).max(0.)
    }
}

/// The width of the collapsed whitespace starting at byte `from` in `text`
/// (already shaped once into `shaped`) - fast path first: when that
/// character is a plain space (`' '`, U+0020), slice its own advance
/// straight out of the existing shape, zero extra cost, correct for the
/// overwhelming common case. Any *other* whitespace character at the
/// boundary (`\n`, `\t`, `\r`, ...) always falls back to [`space_width`]'s
/// canonical-space shape (one extra `shape(" ", ..)` call, cached per
/// style) instead of trusting that character's own advance - a real
/// shaper's reported width for a bare `\n` isn't a reliable stand-in for a
/// collapsed space either way it happens to come out: some give it zero
/// (silently dropping the inter-word gap entirely if taken at face value),
/// but `DWRITE_CLUSTER_METRICS` for an `isNewline` cluster is commonly a
/// real, font-dependent *nonzero* width too - clearing the old `0.01`
/// "suspiciously zero" check and rendering a visibly oversized gap instead
/// (the "one tag per line" HTML boundary, or an indented multi-line source
/// string, both put a `\n` immediately before the boundary this function
/// measures). Only an actual `' '` character's own shaped width is ever
/// trustworthy here - every other whitespace variant means "figure out
/// what a real space would look like," never "use this one's own number."
fn boundary_space_width(
    text: &str,
    from: usize,
    advances: &mut Advances<'_>,
    cache: &mut HashMap<usize, f32>,
    style: &Rc<ComputedStyle>,
    shaper: &mut dyn TextShaper,
) -> f32 {
    let sliced = match text[from..].chars().next() {
        Some(' ') => advances.width(from, from + 1),
        _ => 0.0,
    };
    if sliced > 0.01 {
        sliced
    } else {
        space_width(cache, style, shaper)
    }
}

/// How a word too long for its line may be cut between clusters
/// (ADR-0147).
#[derive(Clone, Copy, PartialEq)]
enum Split {
    /// `word-break: break-all`: fill the line, cut there
    Always,
    /// `overflow-wrap: break-word` / `anywhere`: only a word that fits no
    /// line; move it to a fresh line first
    Overflowing,
}

/// `style`'s [`Split`], and whether min-content may cut words too
/// (`anywhere`, `break-all`) - `None` when it doesn't wrap at all.
fn split_of(style: &ComputedStyle) -> Option<(Split, bool)> {
    use rwg_css::properties::{OverflowWrap, WordBreak};
    if matches!(style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
        return None;
    }
    let i = style.inh();
    match (i.word_break, i.overflow_wrap) {
        (WordBreak::BreakAll, _) => Some((Split::Always, true)),
        (WordBreak::BreakWord, _) | (_, OverflowWrap::Anywhere) => Some((Split::Overflowing, true)),
        (_, OverflowWrap::BreakWord) => Some((Split::Overflowing, false)),
        _ => None,
    }
}

/// Where `[ts, te)` must be cut so the part before it fits `room` px: a
/// cluster boundary; `ts` when not even the first cluster fits.
fn fit_cut(shaped: &Shaped, ts: usize, te: usize, room: f32, tolerance: f32) -> usize {
    let mut acc = 0.0f32;
    for c in &shaped.clusters {
        let start = c.start as usize;
        if start < ts {
            continue;
        }
        if start >= te {
            break;
        }
        if acc + c.advance > room + tolerance {
            return start;
        }
        acc += c.advance;
    }
    te
}

/// The first cluster boundary after `ts` (at most `te`): the least a cut
/// line takes.
fn next_cluster(shaped: &Shaped, ts: usize, te: usize) -> usize {
    shaped
        .clusters
        .iter()
        .map(|c| c.start as usize)
        .find(|&s| s > ts)
        .map_or(te, |s| s.min(te))
}

struct Pending<'a> {
    text: &'a str,
    style: Rc<ComputedStyle>,
    node: Option<NodeId>,
    x: f32,
    w: f32,
    /// run font ascent / descent (px), from the text backend's real metrics
    asc: f32,
    dsc: f32,
    /// vertical shift within the line box (`vertical-align`)
    vbias: VBias,
    /// index into `run_inline`'s per-run `Shaped` list, and this token's byte
    /// span `[ts, te)` within that run's text - for slicing glyph runs on emit
    /// (ADR-0040). `run` is `usize::MAX` when glyphs aren't being collected.
    run: usize,
    ts: usize,
    te: usize,
    /// an atomic box (ADR-0139): its key; `text` is empty
    atom: Option<u64>,
    /// index of the item it comes from
    item: u32,
    /// its bidi level (ADR-0202)
    #[cfg(feature = "bidi")]
    level: u8,
}

impl Pending<'_> {
    fn rtl(&self) -> bool {
        #[cfg(feature = "bidi")]
        {
            self.level % 2 == 1
        }
        #[cfg(not(feature = "bidi"))]
        {
            false
        }
    }
}

// Paint each token's own glyphs (ADR-0040). The raw bytes between
// tokens may include newlines and indentation. Only replay the gap
// chosen by layout, on the previous painted glyph. An ordered span
// from one source run can keep a single face and glyph buffer for the
// whole fragment. Fallback fonts and unordered runs keep their slices.
fn fragment_content(
    tokens: &[Pending<'_>],
    bytes: usize,
    shape: Option<&PaintShape>,
) -> (String, Vec<GlyphRun>) {
    let first = &tokens[0];
    let mut runs = Vec::new();
    if tokens.len() == 1 {
        if let Some(s) = shape {
            s.append(&mut runs, first.ts, first.te);
        }
        return (first.text.to_owned(), runs);
    }

    let mut text = String::with_capacity(bytes + tokens.len() - 1);
    let joined = shape.filter(|s| s.ordered);
    if let Some(s) = joined {
        let run = &s.shaped.runs[0];
        let count = s.ordered_glyphs(first.ts, tokens.last().unwrap().te).len();
        runs = vec![GlyphRun {
            face: run.face.clone(),
            em: run.em,
            glyphs: Vec::with_capacity(count.min(bytes)),
        }];
    }
    let mut right = first.x;
    for t in tokens {
        let gap = t.x - right;
        if gap > 0.5 {
            text.push(' ');
            if let Some(g) = runs.last_mut().and_then(|r| r.glyphs.last_mut()) {
                g.advance += gap;
            }
        }
        text.push_str(t.text);
        if let Some(s) = joined {
            runs[0]
                .glyphs
                .extend_from_slice(s.ordered_glyphs(t.ts, t.te));
        } else if let Some(s) = shape {
            s.append(&mut runs, t.ts, t.te);
        }
        right = t.x + t.w;
    }
    if joined.is_some() && runs[0].glyphs.is_empty() {
        runs.clear();
    }
    (text, runs)
}

/// Whether `line` holds something to break after: not just start edges,
/// which go with what follows them (ADR-0235).
fn has_content(line: &Line<'_>) -> bool {
    line.iter().any(|p| p.atom != Some(EDGE_START))
}

/// The start edges at the end of `line`: before a break they move to the
/// next line with the content after them (ADR-0235).
fn take_start_edges<'a>(line: &mut Line<'a>) -> SmallVec<[Pending<'a>; 2]> {
    let mut out = SmallVec::new();
    while line.last().is_some_and(|p| p.atom == Some(EDGE_START)) {
        out.extend(line.pop());
    }
    out.reverse();
    out
}

/// Start a fresh line with `edges`; the pen after them.
fn put_start_edges<'a>(line: &mut Line<'a>, edges: SmallVec<[Pending<'a>; 2]>) -> f32 {
    let mut x = 0.0;
    for mut p in edges {
        p.x = x;
        x += p.w;
        line.push(p);
    }
    x
}

/// One inline element's box, gathered line by line (ADR-0235).
struct BoxMeta {
    node: NodeId,
    style: Rc<ComputedStyle>,
    /// the box it's in
    parent: Option<u32>,
    /// its start and end edges' items: what's between is in it
    items: (u32, u32),
    /// its font's ascent and descent, and its `vertical-align` shift
    asc: f32,
    dsc: f32,
    shift: f32,
    /// its border and padding above and below
    block: (f32, f32),
    rtl: bool,
    /// per row it's on: the x-range of what's in it
    rows: SmallVec<[(u32, f32, f32); 2]>,
}

/// The inline elements' boxes of one layout (ADR-0235). Inline for the
/// common few, as a paragraph's links or emphasis are.
#[derive(Default)]
struct BoxTrack {
    /// in their start edges' order
    metas: SmallVec<[BoxMeta; 2]>,
    open: SmallVec<[u32; 8]>,
}

impl BoxTrack {
    /// The innermost box `item` is in; an edge's, its own.
    fn of_item(&self, item: u32) -> Option<u32> {
        let at = self.metas.partition_point(|m| m.items.0 <= item);
        let mut b = at.checked_sub(1).map(|i| i as u32);
        while let Some(i) = b {
            let m = &self.metas[i as usize];
            if item <= m.items.1 {
                return Some(i);
            }
            b = m.parent;
        }
        None
    }

    /// What `item` (and every box it's in) covers on `row`.
    fn add(&mut self, item: u32, row: u32, x0: f32, x1: f32) {
        let mut b = self.of_item(item);
        while let Some(i) = b {
            let m = &mut self.metas[i as usize];
            m.extend(row, x0, x1);
            b = m.parent;
        }
    }

    /// The boxes, each line's piece of each, outer before inner; `baselines`
    /// by row.
    fn finish(self, baselines: &[f32]) -> Vec<InlineBox> {
        let mut out = Vec::new();
        for m in self.metas {
            let (Some(lo), Some(hi)) = (
                m.rows.iter().map(|r| r.0).min(),
                m.rows.iter().map(|r| r.0).max(),
            ) else {
                continue;
            };
            for &(row, x0, x1) in &m.rows {
                let Some(&baseline) = baselines.get(row as usize) else {
                    continue;
                };
                let (first, last) = (row == lo, row == hi);
                out.push(InlineBox {
                    node: m.node,
                    style: m.style.clone(),
                    rect: Rect::new(
                        x0,
                        baseline - m.shift - m.asc - m.block.0,
                        x1 - x0,
                        m.asc + m.dsc + m.block.0 + m.block.1,
                    ),
                    left: if m.rtl { last } else { first },
                    right: if m.rtl { first } else { last },
                    row,
                });
            }
        }
        out
    }
}

impl BoxMeta {
    fn extend(&mut self, row: u32, x0: f32, x1: f32) {
        match self.rows.iter_mut().rev().find(|r| r.0 == row) {
            Some(r) => {
                r.1 = r.1.min(x0);
                r.2 = r.2.max(x1);
            }
            None => self.rows.push((row, x0, x1)),
        }
    }
}

/// Line-break `items` at `avail_width` and return just the content size - no
/// fragments, no per-word `String`s. Use this for intrinsic-size / measure-fn
/// probing (taffy calls it many times per box); [`layout_inline`] is the
/// once-per-box paint pass.
pub fn measure_inline(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
) -> Size {
    measure_inline_baseline(items, avail_width, shaper, base_of(items)).0
}

/// The base direction a bare list of items has: its first item's
/// (ADR-0202). A block passes its own.
pub fn base_of(items: &[InlineItem]) -> Option<bool> {
    items
        .iter()
        .find_map(|i| match i {
            InlineItem::Text { style, .. }
            | InlineItem::Break { style }
            | InlineItem::Atomic { style, .. } => Some(Some(style.direction.is_rtl())),
            InlineItem::Bidi { .. } | InlineItem::Edge { .. } | InlineItem::WordBreak => None,
        })
        .unwrap_or(Some(false))
}

/// [`measure_inline`], also handing back the first line's baseline from the
/// content-box top (ADR-0193).
///
/// Its lines break where the paint pass's do ([`layout_inline_in_box`]):
/// with the same [`BOX_ROUNDING_SLACK`] and unrounded width (ADR-0304).
/// The two decide each line apart -
/// layout measures the block's size from this, paint lays the text out
/// again in the box it got - so with different tolerances a line between
/// them came out two lines tall here and one line painted: a block whose
/// width its container sets, its text 162.09px in 162px, had a blank
/// line under it (ADR-0230).
///
/// The other way to agree, not taken (ADR-0230): paint takes the line
/// breaks layout decided, instead of deciding again - layout keeping each
/// block's breaks (or its whole `InlineLayout`) for paint, keyed by the
/// block and its width. That's one decision, so no tolerance has to match,
/// but it holds what layout made for every block between the passes, and
/// paint's own re-layout - a box rounded narrower than its text, an
/// incremental repaint of one block - would read that store instead of the
/// text. Sharing the tolerance needs neither.
pub fn measure_inline_baseline(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
    base: Option<bool>,
) -> (Size, Option<f32>) {
    let il = run_inline(
        items,
        avail_width,
        shaper,
        false,
        BOX_ROUNDING_SLACK + WRAP_EPSILON,
        base,
        None,
    );
    (il.size, il.first_baseline)
}

/// Lay `items` into line boxes. `avail_width`: `Some(w)` wraps at `w` (`w <= 0`
/// => min-content: one word per line); `None` => single line per forced break.
pub fn layout_inline(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
) -> InlineLayout {
    run_inline(
        items,
        avail_width,
        shaper,
        true,
        WRAP_EPSILON,
        base_of(items),
        None,
    )
}

/// [`layout_inline`], also handing back each text item's shaped result
/// (`None` for a break or an atomic box), indexed like `items` - what an
/// editor needs to map carets and hits within a fragment (ADR-0141 section 3).
pub fn layout_inline_shaped(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
) -> (InlineLayout, Vec<Option<Shaped>>) {
    let mut shaped = Vec::new();
    let il = run_inline_keep(
        items,
        avail_width,
        shaper,
        true,
        WRAP_EPSILON,
        Some(&mut shaped),
        base_of(items),
        None,
        None,
    );
    (il, shaped)
}

/// Float noise tolerated before a run counts as overflowing the line.
const WRAP_EPSILON: f32 = 0.01;

/// Historical subpixel line-fit tolerance (ADR-0230). Despite its name,
/// this is not a bound on box rounding: rounding two absolute edges can
/// lose almost a pixel. Engine layout and fragment emission use the same
/// unrounded width instead of enlarging this tolerance (ADR-0304).
pub const BOX_ROUNDING_SLACK: f32 = 0.5;

/// [`layout_inline`] into a **laid-out box** of content width `box_width` -
/// using one width for both line breaking and alignment. Retains the
/// historical [`BOX_ROUNDING_SLACK`] line-fit tolerance (ADR-0230).
/// The engine's post-layout pass supplies the unrounded measured width
/// separately from the final alignment width (ADR-0304).
/// `align`: the block's `text-align` (`None`: each line's first item's).
pub fn layout_inline_in_box(
    items: &[InlineItem],
    box_width: f32,
    shaper: &mut dyn TextShaper,
    base: Option<bool>,
    align: Option<TextAlign>,
) -> InlineLayout {
    layout_inline_in_measured_box(items, box_width, box_width, shaper, base, align)
}

/// Emit the lines measured at `wrap_width`, aligning them inside the final
/// rounded `box_width`. Percentage inline edges also use the measured width.
pub(crate) fn layout_inline_in_measured_box(
    items: &[InlineItem],
    wrap_width: f32,
    box_width: f32,
    shaper: &mut dyn TextShaper,
    base: Option<bool>,
    align: Option<TextAlign>,
) -> InlineLayout {
    run_inline_keep(
        items,
        Some(wrap_width),
        shaper,
        true,
        BOX_ROUNDING_SLACK + WRAP_EPSILON,
        None,
        base,
        align,
        Some(box_width),
    )
}

fn run_inline(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
    emit: bool,
    wrap_tolerance: f32,
    base: Option<bool>,
    align: Option<TextAlign>,
) -> InlineLayout {
    run_inline_keep(
        items,
        avail_width,
        shaper,
        emit,
        wrap_tolerance,
        None,
        base,
        align,
        None,
    )
}

#[allow(clippy::too_many_arguments)] // the one engine every entry point configures
fn run_inline_keep(
    items: &[InlineItem],
    avail_width: Option<f32>,
    shaper: &mut dyn TextShaper,
    emit: bool,
    wrap_tolerance: f32,
    keep_shapes: Option<&mut Vec<Option<Shaped>>>,
    base: Option<bool>,
    align: Option<TextAlign>,
    alignment_width: Option<f32>,
) -> InlineLayout {
    // right-to-left content: pieces of one level (ADR-0202)
    let split = crate::bidi::split(items, base, shaper);
    let item_count = items.len();
    let base_rtl = split.as_ref().map_or(base.unwrap_or(false), |s| s.rtl);
    let items: &[InlineItem] = split.as_ref().map_or(items, |s| &s.items);
    let level_of = |ix: usize| split.as_ref().map_or(0, |s| s.levels[ix]);
    let forced_of = |ix: usize| split.as_ref().is_some_and(|s| s.forced[ix]);
    let wrap_at = avail_width.filter(|w| *w > 0.0);
    // what an inline element's percentage padding and margins are of
    // (ADR-0235): the block's width, none in a content-size probe
    let pct_basis = wrap_at.unwrap_or(0.0);
    let min_content = matches!(avail_width, Some(w) if w <= 0.0);

    // `text-indent` is inherited, so every run carries the block's value; read
    // it off the first item. Skipped for the min-content probe (it must report
    // the longest word, not word + indent).
    let text_indent = match items.first() {
        Some(
            InlineItem::Text { style, .. }
            | InlineItem::Break { style }
            | InlineItem::Atomic { style, .. }
            | InlineItem::Edge { style, .. },
        ) if !min_content => style.inh().text_indent,
        _ => 0.0,
    };

    let mut frags: Vec<TextFragment> = Vec::new();
    let mut atoms: Vec<AtomBox> = Vec::new();
    let mut last_baseline: Option<f32> = None;
    let mut rows: Vec<RowBox> = Vec::new();
    // rows are numbered always, listed only for an editor (an allocation
    // per inline context otherwise)
    let row_n = std::cell::Cell::new(0u32);
    let first_baseline = std::cell::Cell::new(None::<f32>);
    let keep_rows = keep_shapes.is_some();
    // inline elements' boxes (ADR-0235): gathered when painting, from the
    // rows' baselines
    let track_boxes = emit && items.iter().any(|i| matches!(i, InlineItem::Edge { .. }));
    let mut boxes = BoxTrack::default();
    let baselines = std::cell::RefCell::new(SmallVec::<[f32; 8]>::new());
    // index into `shapeds` of each text item (for `keep_shapes`)
    let mut shaped_of_item: Vec<Option<usize>> = Vec::new();
    // one shaped result per text run, kept alive so `flush` can slice glyph runs
    // for the fragments it emits (only populated when `emit`).
    let mut shapeds: Vec<PaintShape> = Vec::new();
    // canonical single-space width per style, for collapsed-whitespace gaps
    // (see `space_width`) - not the "shape once" run pass, a separate cache.
    let mut space_cache: HashMap<usize, f32> = HashMap::new();
    let mut widest_line = 0.0f32;
    let mut y = 0.0f32;

    // current line - the first line starts inset by `text-indent`; `flush`
    // resets the pen to 0 so later lines are flush.
    let mut line: Line<'_> = SmallVec::new();
    let mut pen = text_indent; // x of next token
    let mut line_empty: Option<EmptyLine> = None;

    #[cfg(feature = "bidi")]
    let bidi_on = split.is_some();
    #[cfg(not(feature = "bidi"))]
    let bidi_on = false;
    // flush the current line into `frags`, advancing `y`
    let flush = |line: &mut Line<'_>,
                 pen: &mut f32,
                 y: &mut f32,
                 widest_line: &mut f32,
                 frags: &mut Vec<TextFragment>,
                 atoms: &mut Vec<AtomBox>,
                 last_baseline: &mut Option<f32>,
                 rows: &mut Vec<RowBox>,
                 shapeds: &[PaintShape],
                 empty: &Option<EmptyLine>| {
        let line_w = *pen;
        *widest_line = widest_line.max(line_w);
        // bidi (ADR-0202): the pieces in visual order. The gap before each
        // piece (collapsed whitespace, `text-indent`) is an element of its
        // own, at the level its whitespace resolves to: between two pieces
        // the lower of theirs, before the first the paragraph's - so it
        // lands between the pieces it separates, whichever way they read.
        #[cfg(feature = "bidi")]
        if bidi_on && !line.is_empty() {
            let mut levels: SmallVec<[u8; 32]> = SmallVec::new();
            let mut gaps: SmallVec<[f32; 16]> = SmallVec::new();
            let mut prev_right = 0.0f32;
            for (i, p) in line.iter().enumerate() {
                gaps.push(p.x - prev_right);
                prev_right = p.x + p.w;
                levels.push(if i == 0 {
                    u8::from(base_rtl)
                } else {
                    line[i - 1].level.min(p.level)
                });
                levels.push(p.level);
            }
            // even elements are gaps, odd ones pieces
            let order = crate::bidi::visual_order(&levels);
            let mut x = 0.0f32;
            let mut xs: SmallVec<[f32; 16]> = SmallVec::from_elem(0.0, line.len());
            for &e in &order {
                if e % 2 == 0 {
                    x += gaps[e / 2];
                } else {
                    xs[e / 2] = x;
                    x += line[e / 2].w;
                }
            }
            let mut taken: Line<'_> = std::mem::take(line);
            let mut slots: SmallVec<[Option<Pending<'_>>; 16]> =
                taken.drain(..).map(Some).collect();
            for &e in order.iter().filter(|&&e| e % 2 == 1) {
                let mut p = slots[e / 2].take().expect("each piece once");
                p.x = xs[e / 2];
                line.push(p);
            }
        }

        // line metrics: baseline-relative runs extend ascent/descent by their
        // shift; `top` / `bottom` runs conform to the box and only guarantee it
        // is tall enough to hold the glyph.
        let (mut asc, mut dsc, mut lh) = (0.0f32, 0.0f32, 0.0f32);
        if line.is_empty() {
            if let Some(e) = empty {
                asc = e.asc;
                dsc = e.dsc;
                lh = e.lh;
            }
        } else {
            for p in line.iter() {
                // `line-height` doesn't apply to an atomic box: its margin
                // box is what the line must hold
                if p.atom.is_none() {
                    lh = lh.max(p.style.line_height_px());
                }
                match p.vbias {
                    // an atomic box moves whole: shifted down, it reaches
                    // less above the baseline (ADR-0139)
                    VBias::Shift(s) if p.atom.is_some() => {
                        asc = asc.max(p.asc + s);
                        dsc = dsc.max(p.dsc - s);
                    }
                    VBias::Shift(s) => {
                        asc = asc.max(p.asc + s.max(0.0));
                        dsc = dsc.max(p.dsc - s.min(0.0));
                    }
                    VBias::Top | VBias::Bottom => lh = lh.max(p.asc + p.dsc),
                }
            }
        }
        let line_h = lh.max(asc + dsc);
        let baseline = *y + (line_h - (asc + dsc)) * 0.5 + asc;
        *last_baseline = Some(baseline);
        if first_baseline.get().is_none() {
            first_baseline.set(Some(baseline));
        }
        let row = row_n.get();
        row_n.set(row + 1);
        if track_boxes {
            baselines.borrow_mut().push(baseline);
        }
        if keep_rows {
            rows.push(RowBox {
                top: *y,
                height: line_h,
                baseline,
                width: line_w,
            });
        }

        // horizontal align: the block's `text-align` (an atomic box's own -
        // a `<button>` centres its label - isn't its line's), `start` /
        // `end` by the paragraph's direction (ADR-0202)
        let text_align = align.or_else(|| line.first().map(|p| p.style.text_align));
        let align_shift = match (alignment_width.or(wrap_at), text_align) {
            (Some(w), Some(ta)) if w > line_w => match (ta, base_rtl) {
                (TextAlign::Center, _) => (w - line_w) * 0.5,
                (TextAlign::Right, _) | (TextAlign::End, false) | (TextAlign::Start, true) => {
                    w - line_w
                }
                _ => 0.0,
            },
            _ => 0.0,
        };

        if emit {
            // Coalesce the line's tokens into one fragment per maximal
            // same-style, same-node, same-shaped-run span (one `String` per run,
            // not per word) - an x-gap between adjacent tokens becomes a single
            // space. Breaking on `run` too keeps a fragment a single `Shaped`
            // slice (adjacent same-style text nodes split by a comment are rare
            // but real).
            let mut i = 0;
            while i < line.len() {
                if let Some(key) = line[i].atom {
                    let p = &line[i];
                    let top = match p.vbias {
                        VBias::Shift(s) => baseline - p.asc - s,
                        VBias::Top => *y,
                        VBias::Bottom => *y + line_h - (p.asc + p.dsc),
                    };
                    atoms.push(AtomBox {
                        node: p.node,
                        key,
                        rect: Rect::new(p.x + align_shift, top, p.w, p.asc + p.dsc),
                        item: p.item,
                        row,
                    });
                    i += 1;
                    continue;
                }
                let style = line[i].style.clone();
                let node = line[i].node;
                let run = line[i].run;
                let rtl = line[i].rtl();
                let item = line[i].item;
                let src_start = line[i].ts as u32;
                let x0 = line[i].x;
                let (run_asc, run_dsc) = (line[i].asc, line[i].dsc);
                let top = match line[i].vbias {
                    VBias::Shift(s) => baseline - run_asc - s,
                    VBias::Top => *y,
                    VBias::Bottom => *y + line_h - (run_asc + run_dsc),
                };
                let start = i;
                let mut bytes = line[i].text.len();
                i += 1;
                // a tab is a fragment of its own: its width is its stop's,
                // not its glyph's (ADR-0148)
                while i < line.len()
                    && line[i].atom.is_none()
                    && !line[i].rtl()
                    && !line[i - 1].rtl()
                    && line[i].run == run
                    && Rc::ptr_eq(&line[i].style, &style)
                    && line[i].node == node
                    && line[i].text != "	"
                    && line[i - 1].text != "	"
                {
                    // Do not reserve glyphs for collapsed whitespace.
                    bytes += line[i].text.len();
                    i += 1;
                }
                let tokens = &line[start..i];
                let end = &line[i - 1];
                let src_end = end.te as u32;
                let right = end.x + end.w;
                let shaped_run = shapeds.get(run).filter(|s| !s.shaped.runs.is_empty());
                let (text, runs) = fragment_content(tokens, bytes, shaped_run);
                frags.push(TextFragment {
                    text,
                    rect: Rect::new(
                        x0 + align_shift,
                        top,
                        right - x0,
                        style.line_height_px().max(style.font_size),
                    ),
                    style,
                    node,
                    runs,
                    ascent: run_asc,
                    item,
                    src: src_start..src_end,
                    row,
                    rtl,
                });
            }
            line.clear();
        } else {
            line.clear();
        }
        *y += line_h;
        *pen = 0.0;
    };

    // A run's trailing collapsed space, in px - carried to the next run so a
    // boundary like `<a>x</a> <a>y</a>` gets exactly one space, its real width
    // taken from the shaped previous run (never guessed). `prev_trailing_ws`
    // is the same fact as a bool (also a wrap opportunity).
    let mut prev_trailing_ws = false;
    let mut prev_trailing_sp = 0.0f32;
    // a start edge took that space before it: the content after it adds
    // none (ADR-0235); the wrap opportunity stays
    let mut space_taken = false;
    // a `<wbr>` before the next text: its first word may wrap (ADR-0266)
    let mut wbr = false;

    let mut pending = None;
    for (item_ix, item) in items.iter().enumerate() {
        let item_ix = item_ix as u32;
        match item {
            InlineItem::Edge {
                node,
                start,
                width,
                block,
                style,
                ..
            } => {
                let width = &width.at(pct_basis);
                if track_boxes {
                    if *start {
                        let fm = shaper.font_metrics(style);
                        let shift = match vbias_of(
                            style.rare().vertical_align,
                            fm,
                            style.font_size.max(1.0),
                            style.line_height_px(),
                            || fm,
                        ) {
                            VBias::Shift(s) => s,
                            VBias::Top | VBias::Bottom => 0.0,
                        };
                        let b = boxes.metas.len() as u32;
                        boxes.metas.push(BoxMeta {
                            node: *node,
                            style: style.clone(),
                            parent: boxes.open.last().copied(),
                            items: (item_ix, u32::MAX),
                            asc: fm.ascent,
                            dsc: fm.descent,
                            shift,
                            block: (block.0.at(pct_basis), block.1.at(pct_basis)),
                            rtl: style.direction.is_rtl(),
                            rows: SmallVec::new(),
                        });
                        boxes.open.push(b);
                    } else if let Some(b) = boxes.open.pop() {
                        boxes.metas[b as usize].items.1 = item_ix;
                    }
                }
                if *width > 0.0 {
                    // the space before an element is outside its box
                    let x = if *start && has_content(&line) && prev_trailing_ws && !space_taken {
                        space_taken = true;
                        pen + prev_trailing_sp
                    } else {
                        pen
                    };
                    line.push(Pending {
                        text: "",
                        style: style.clone(),
                        node: Some(*node),
                        x,
                        w: *width,
                        asc: 0.0,
                        dsc: 0.0,
                        vbias: VBias::Shift(0.0),
                        run: usize::MAX,
                        ts: 0,
                        te: 0,
                        atom: Some(if *start { EDGE_START } else { EDGE_END }),
                        item: item_ix,
                        #[cfg(feature = "bidi")]
                        level: level_of(item_ix as usize),
                    });
                    pen = x + width;
                }
            }
            InlineItem::Atomic {
                size,
                baseline,
                style,
                node,
                key,
            } => {
                let w = size.w.max(0.0);
                let h = size.h.max(0.0);
                let asc = baseline.unwrap_or(h).clamp(0.0, h);
                let dsc = h - asc;
                let fs = style.font_size.max(1.0);
                let vb = match style.rare().vertical_align {
                    VerticalAlign::Baseline => VBias::Shift(0.0),
                    VerticalAlign::Sub => VBias::Shift(-0.10 * fs),
                    VerticalAlign::Super => VBias::Shift(0.30 * fs),
                    VerticalAlign::Length(px) => VBias::Shift(px),
                    VerticalAlign::Percent(p) => VBias::Shift(p / 100.0 * style.line_height_px()),
                    // the box's middle on the baseline + half an x-height
                    VerticalAlign::Middle => {
                        let x_height = shaper.font_metrics(style).x_height;
                        VBias::Shift((x_height - (asc - dsc)) * 0.5)
                    }
                    // its middle on the capitals' middle (ADR-0269)
                    VerticalAlign::CapMiddle => {
                        let cap_height = shaper.font_metrics(style).cap_height;
                        VBias::Shift((cap_height - (asc - dsc)) * 0.5)
                    }
                    VerticalAlign::TextTop | VerticalAlign::Top => VBias::Top,
                    VerticalAlign::TextBottom | VerticalAlign::Bottom => VBias::Bottom,
                };
                // a box is a wrap opportunity on both sides, unless the
                // line doesn't wrap at all
                let wraps = matches!(
                    style.white_space,
                    WhiteSpace::Normal | WhiteSpace::PreWrap | WhiteSpace::PreLine
                );
                let lead = if !has_content(&line) || !prev_trailing_ws || space_taken {
                    0.0
                } else {
                    prev_trailing_sp
                };
                let overflow = wrap_at.is_some_and(|limit| pen + lead + w > limit + wrap_tolerance);
                let can_break = wraps && has_content(&line);
                let x = if (overflow && can_break) || (min_content && has_content(&line)) {
                    let carried = take_start_edges(&mut line);
                    flush(
                        &mut line,
                        &mut pen,
                        &mut y,
                        &mut widest_line,
                        &mut frags,
                        &mut atoms,
                        &mut last_baseline,
                        &mut rows,
                        &shapeds,
                        &line_empty,
                    );
                    line_empty = None;
                    put_start_edges(&mut line, carried)
                } else {
                    pen + lead
                };
                space_taken = false;
                line.push(Pending {
                    text: "",
                    style: style.clone(),
                    node: *node,
                    x,
                    w,
                    asc,
                    dsc,
                    vbias: vb,
                    run: usize::MAX,
                    ts: 0,
                    te: 0,
                    atom: Some(*key),
                    item: item_ix,
                    #[cfg(feature = "bidi")]
                    level: level_of(item_ix as usize),
                });
                pen = x + w;
                prev_trailing_ws = false;
                prev_trailing_sp = 0.0;
            }
            InlineItem::Break { style } => {
                if line.is_empty() {
                    let fm = shaper.font_metrics(style);
                    line_empty = Some(EmptyLine {
                        asc: fm.ascent,
                        dsc: fm.descent,
                        lh: style.line_height_px(),
                    });
                }
                flush(
                    &mut line,
                    &mut pen,
                    &mut y,
                    &mut widest_line,
                    &mut frags,
                    &mut atoms,
                    &mut last_baseline,
                    &mut rows,
                    &shapeds,
                    &line_empty,
                );
                line_empty = None;
                prev_trailing_ws = false;
                prev_trailing_sp = 0.0;
                space_taken = false;
            }
            // only in the paragraph `split` analysed
            InlineItem::Bidi { .. } => {}
            InlineItem::WordBreak => wbr = true,
            InlineItem::Text { text, style, node } => {
                let node = *node;
                let collapses = matches!(
                    style.white_space,
                    WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
                );
                // Shape the whole run once for this inline pass; cluster
                // advances drive token widths and whitespace collapse (ADR-0039).
                // When emitting, keep the `Shaped` in `shapeds` so `flush` can
                // slice its glyph runs (ADR-0040); `run` is that slot's index.
                let run = shapeds.len();
                if keep_shapes.is_some() {
                    shaped_of_item.resize(item_ix as usize, None);
                    shaped_of_item.push(Some(run));
                }
                let shaped_owned;
                // a bidi piece in its own direction (ADR-0202)
                let rtl_piece = level_of(item_ix as usize) % 2 == 1;
                let forced = forced_of(item_ix as usize);
                let shape = |shaper: &mut dyn TextShaper| {
                    let rtl = (cfg!(feature = "bidi") && (bidi_on || forced)).then_some(rtl_piece);
                    if let Some(s) = shaper.shared_inline_shape(text, style, rtl, forced) {
                        return InlineShape::Shared(s);
                    }
                    InlineShape::Owned(match rtl {
                        Some(r) if forced => shaper.shape_override(text, style, r),
                        Some(r) => shaper.shape_dir(text, style, r),
                        None => shaper.shape(text, style),
                    })
                };
                let shaped: &Shaped = if emit {
                    shapeds.push(PaintShape::new(shape(shaper)));
                    &shapeds.last().unwrap().shaped
                } else {
                    shaped_owned = shape(shaper);
                    // A final paragraph starting on an empty line is independent
                    // of earlier rows. Only zero-width edges may follow it.
                    // Keep the exact starting y for fractional line heights.
                    if text.len() >= 48
                        && !bidi_on
                        && !base_rtl
                        && line.is_empty()
                        && line_empty.is_none()
                        && pen == 0.0
                        && !prev_trailing_ws
                        && !wbr
                        && style.rare().vertical_align == VerticalAlign::Baseline
                        && let InlineShape::Shared(shared) = &shaped_owned
                        && paragraph::inert(&items[item_ix as usize + 1..], pct_basis)
                        && let Some(cache) = shaper.paragraph_measures()
                    {
                        let probe = Probe::new(shared, avail_width, y);
                        if let Some((size, baseline)) = cache.get(&probe) {
                            widest_line = widest_line.max(size.w);
                            y = size.h;
                            first_baseline.set(first_baseline.get().or(baseline));
                            break;
                        }
                        pending = Some((probe, widest_line, first_baseline.take()));
                        widest_line = 0.0;
                    }
                    &shaped_owned
                };
                let (toks, lead_ws, trail_ws) = tokenize(text, style.white_space);
                let fm = FontMetrics {
                    ascent: shaped.ascent,
                    descent: shaped.descent,
                    line_gap: shaped.line_gap,
                    ..crate::crude_font_metrics(style)
                };
                let lh_run = style.line_height_px();
                let vb = vbias_of(
                    style.rare().vertical_align,
                    fm,
                    style.font_size.max(1.0),
                    lh_run,
                    || shaper.font_metrics(style),
                );
                let mut advances = Advances::new(shaped);
                let mut first_tok = true;
                // byte offset in `text` just past the last placed token
                let mut prev_end = 0usize;
                // cutting a word too long for its line (ADR-0147): at the
                // line's width, or at nothing for a min-content probe
                let split = split_of(style).and_then(|(s, in_min)| {
                    wrap_at
                        .or((min_content && in_min).then_some(0.0))
                        .map(|limit| (s, limit))
                });
                for Tok {
                    text: tok,
                    forced_break,
                    breaks_before,
                    tab,
                } in toks
                {
                    if forced_break {
                        if line.is_empty() {
                            line_empty = Some(EmptyLine {
                                asc: fm.ascent,
                                dsc: fm.descent,
                                lh: lh_run,
                            });
                        }
                        flush(
                            &mut line,
                            &mut pen,
                            &mut y,
                            &mut widest_line,
                            &mut frags,
                            &mut atoms,
                            &mut last_baseline,
                            &mut rows,
                            &shapeds,
                            &line_empty,
                        );
                        line_empty = None;
                        first_tok = false;
                        continue;
                    }
                    if tok.is_empty() {
                        first_tok = false;
                        continue;
                    }
                    let is_first = first_tok;
                    first_tok = false;
                    let ts = span_start(text, tok);
                    let te = ts + tok.len();
                    // A soft wrap opportunity precedes this token? (`breaks_before`
                    // is the run's own flag; the run's first token also wraps if
                    // there was edge whitespace at the run boundary.)
                    let wrap_before = breaks_before
                        || (is_first
                            && (lead_ws
                                || prev_trailing_ws
                                || (wbr
                                    && matches!(
                                        style.white_space,
                                        WhiteSpace::Normal
                                            | WhiteSpace::PreWrap
                                            | WhiteSpace::PreLine
                                    ))));
                    // Is this token preceded by *collapsed whitespace* - i.e. do
                    // we render one space before it? The run's first token only
                    // when there was actual whitespace at the boundary (not just
                    // because every `white-space:normal` token is a wrap point -
                    // that put a spurious space after every inline `<code>` etc.);
                    // a later token of a collapsing run always follows a space.
                    let space_before = if is_first {
                        lead_ws || prev_trailing_ws
                    } else {
                        collapses
                    };
                    let mut lead =
                        if !has_content(&line) || !space_before || (is_first && space_taken) {
                            0.0
                        } else if is_first && prev_trailing_ws && !lead_ws {
                            prev_trailing_sp // the space is in the previous run
                        } else {
                            // the collapsed whitespace between prev_end..ts - the
                            // fast, zero-extra-shape path for the common case
                            // (that whitespace is a plain space, which shapes
                            // fine sliced straight out of the run); only pays for
                            // a canonical-space shape when that slice comes back
                            // suspiciously zero (a literal `\n`/`\t` boundary).
                            boundary_space_width(
                                text,
                                prev_end,
                                &mut advances,
                                &mut space_cache,
                                style,
                                shaper,
                            )
                        };

                    // a word too long for its line, cut between clusters
                    // (ADR-0147); what's left goes on as an ordinary token
                    let mut ts = ts;
                    let mut w = if tab {
                        // to the next tab stop, measured from the line's
                        // start; one closer than half a space is skipped
                        let sp = space_width(&mut space_cache, style, shaper);
                        let every = match style.inh().tab_size {
                            rwg_css::properties::TabSize::Spaces(n) => {
                                n * (sp + style.inh().letter_spacing)
                            }
                            rwg_css::properties::TabSize::Px(px) => px,
                        };
                        let at = if line.is_empty() { 0.0 } else { pen + lead };
                        if every <= 0.0 {
                            0.0
                        } else {
                            let mut stop = ((at / every).floor() + 1.0) * every;
                            if stop - at < sp * 0.5 {
                                stop += every;
                            }
                            stop - at
                        }
                    } else {
                        advances.width(ts, te)
                    };
                    if let Some((split, limit)) = split.filter(|_| !tab) {
                        loop {
                            let at = if line.is_empty() { 0.0 } else { pen + lead };
                            if at + w <= limit + wrap_tolerance {
                                break; // it fits: the common case, nothing measured again
                            }
                            // a `pre-wrap` token's trailing spaces hang:
                            // they don't have to fit
                            let vis = ts + text[ts..te].trim_end().len();
                            if vis <= ts
                                || (vis < te
                                    && at + shaped.range_width(ts, vis) <= limit + wrap_tolerance)
                            {
                                break;
                            }
                            let to_fresh_line = has_content(&line)
                                && (split == Split::Overflowing && wrap_before
                                    || fit_cut(shaped, ts, vis, limit - at, wrap_tolerance) <= ts);
                            if to_fresh_line {
                                let carried = take_start_edges(&mut line);
                                flush(
                                    &mut line,
                                    &mut pen,
                                    &mut y,
                                    &mut widest_line,
                                    &mut frags,
                                    &mut atoms,
                                    &mut last_baseline,
                                    &mut rows,
                                    &shapeds,
                                    &line_empty,
                                );
                                line_empty = None;
                                pen = put_start_edges(&mut line, carried);
                                lead = 0.0;
                                continue;
                            }
                            let mut cut = fit_cut(shaped, ts, vis, limit - at, wrap_tolerance);
                            if cut <= ts {
                                cut = next_cluster(shaped, ts, vis); // at least one
                            }
                            let wc = shaped.range_width(ts, cut);
                            line.push(Pending {
                                text: &text[ts..cut],
                                style: style.clone(),
                                node,
                                x: at,
                                w: wc,
                                asc: fm.ascent,
                                dsc: fm.descent,
                                vbias: vb,
                                run,
                                ts,
                                te: cut,
                                atom: None,
                                item: item_ix,
                                #[cfg(feature = "bidi")]
                                level: level_of(item_ix as usize),
                            });
                            pen = at + wc;
                            flush(
                                &mut line,
                                &mut pen,
                                &mut y,
                                &mut widest_line,
                                &mut frags,
                                &mut atoms,
                                &mut last_baseline,
                                &mut rows,
                                &shapeds,
                                &line_empty,
                            );
                            line_empty = None;
                            lead = 0.0;
                            ts = cut;
                            w = shaped.range_width(ts, te);
                        }
                    }
                    let tok = &text[ts..te];
                    let would = pen + lead + w;
                    let overflow = match wrap_at {
                        Some(limit) => would > limit + wrap_tolerance,
                        None => false,
                    };
                    let can_break = wrap_before && has_content(&line);

                    if (overflow && can_break) || (min_content && has_content(&line)) {
                        let carried = take_start_edges(&mut line);
                        flush(
                            &mut line,
                            &mut pen,
                            &mut y,
                            &mut widest_line,
                            &mut frags,
                            &mut atoms,
                            &mut last_baseline,
                            &mut rows,
                            &shapeds,
                            &line_empty,
                        );
                        line_empty = None;
                        let x = put_start_edges(&mut line, carried);
                        line.push(Pending {
                            text: tok,
                            style: style.clone(),
                            node,
                            x,
                            w,
                            asc: fm.ascent,
                            dsc: fm.descent,
                            vbias: vb,
                            run,
                            ts,
                            te,
                            atom: None,
                            item: item_ix,
                            #[cfg(feature = "bidi")]
                            level: level_of(item_ix as usize),
                        });
                        pen = x + w;
                    } else {
                        // During measurement the pen carries the width, and
                        // one token per run per line supplies all its vertical
                        // metrics. Bidi reordering and paint need every token.
                        if emit || bidi_on || line.last().is_none_or(|p| p.item != item_ix) {
                            line.push(Pending {
                                text: tok,
                                style: style.clone(),
                                node,
                                x: pen + lead,
                                w,
                                asc: fm.ascent,
                                dsc: fm.descent,
                                vbias: vb,
                                run,
                                ts,
                                te,
                                atom: None,
                                item: item_ix,
                                #[cfg(feature = "bidi")]
                                level: level_of(item_ix as usize),
                            });
                        }
                        pen += lead + w;
                    }
                    prev_end = te;
                    space_taken = false;
                }
                // the run's trailing collapsed space (if any) - for the
                // *next* run's first token.
                prev_trailing_ws = trail_ws;
                wbr = false;
                prev_trailing_sp = if trail_ws {
                    let from = text.trim_end_matches(char::is_whitespace).len();
                    boundary_space_width(text, from, &mut advances, &mut space_cache, style, shaper)
                } else {
                    0.0
                };
            }
        }
    }
    // trailing line
    if !line.is_empty() || line_empty.is_some() {
        flush(
            &mut line,
            &mut pen,
            &mut y,
            &mut widest_line,
            &mut frags,
            &mut atoms,
            &mut last_baseline,
            &mut rows,
            &shapeds,
            &line_empty,
        );
    }

    if let Some((probe, prefix_width, prefix_baseline)) = pending {
        let baseline = first_baseline.get();
        if let Some(cache) = shaper.paragraph_measures() {
            cache.insert(probe, Size::new(widest_line, y), baseline);
        }
        widest_line = widest_line.max(prefix_width);
        first_baseline.set(prefix_baseline.or(baseline));
    }

    // the inline elements' boxes (ADR-0235): what each covers on each line -
    // its text, its atomic boxes, its edges (its own without the margin)
    let mut inline_boxes = Vec::new();
    if track_boxes {
        let is_edge = |a: &AtomBox| a.key == EDGE_START || a.key == EDGE_END;
        for f in &frags {
            boxes.add(f.item, f.row, f.rect.x, f.rect.right());
        }
        for e in &atoms {
            if !is_edge(e) {
                boxes.add(e.item, e.row, e.rect.x, e.rect.right());
                continue;
            }
            let Some(InlineItem::Edge { margin, start, .. }) = items.get(e.item as usize) else {
                continue;
            };
            let margin = margin.at(pct_basis);
            // the margin is on the outside: a start edge's before the
            // content as the element reads, an end edge's after it
            let rtl = level_of(e.item as usize) % 2 == 1;
            let (x0, x1) = if *start != rtl {
                (e.rect.x + margin, e.rect.right())
            } else {
                (e.rect.x, e.rect.right() - margin)
            };
            if let Some(b) = boxes.of_item(e.item) {
                let m = &mut boxes.metas[b as usize];
                m.extend(e.row, x0, x1);
                let mut up = m.parent;
                while let Some(i) = up {
                    let m = &mut boxes.metas[i as usize];
                    m.extend(e.row, e.rect.x, e.rect.right());
                    up = m.parent;
                }
            }
        }
        atoms.retain(|a| !is_edge(a));
        inline_boxes = boxes.finish(&baselines.borrow());
    }

    // merge adjacent same-style fragments on the same line (fewer draw calls)
    let mut merged = if emit {
        merge_fragments(frags, &atoms)
    } else {
        Vec::new()
    };
    // a bidi piece's fragments and boxes name the item it was cut from, and
    // their bytes are that item's (ADR-0202)
    if let Some(sp) = split.as_ref().filter(|_| cfg!(feature = "bidi")) {
        for f in &mut merged {
            let (orig, off) = sp.orig[f.item as usize];
            f.item = orig;
            f.src = f.src.start + off..f.src.end + off;
        }
        for a in &mut atoms {
            a.item = sp.orig[a.item as usize].0;
        }
    }

    if let Some(keep) = keep_shapes {
        let mut slots: Vec<Option<Shaped>> = shapeds
            .into_iter()
            .map(|s| Some(s.shaped.into_owned()))
            .collect();
        let mut take = |i: usize| {
            shaped_of_item
                .get(i)
                .copied()
                .flatten()
                .and_then(|r| slots[r].take())
        };
        keep.clear();
        match split.as_ref().filter(|_| cfg!(feature = "bidi")) {
            None => keep.extend((0..items.len()).map(take)),
            // an item cut into bidi pieces: their clusters joined, in its
            // bytes and in logical order (ADR-0202) - an editor reads a
            // fragment's advances from it, from the fragment's left or
            // right edge as it reads
            Some(sp) => {
                keep.resize(item_count, None);
                for (k, &(o, off)) in sp.orig[..items.len()].iter().enumerate() {
                    let Some(p) = take(k) else { continue };
                    let slot = &mut keep[o as usize];
                    match slot {
                        // logical advances: the fragment says which edge
                        // they run from
                        None if off == 0 => {
                            *slot = Some(Shaped {
                                #[cfg(feature = "bidi")]
                                visual: None,
                                ..p
                            })
                        }
                        _ => {
                            let s = slot.get_or_insert_with(|| Shaped {
                                ascent: p.ascent,
                                descent: p.descent,
                                line_gap: p.line_gap,
                                ..Default::default()
                            });
                            s.clusters.extend(p.clusters.iter().map(|c| Cluster {
                                start: c.start + off,
                                advance: c.advance,
                            }));
                            s.width += p.width;
                            s.text_len = off + p.text_len;
                            #[cfg(feature = "bidi")]
                            {
                                s.visual = None;
                            }
                        }
                    }
                }
            }
        }
    }
    InlineLayout {
        size: Size::new(widest_line, y),
        fragments: merged,
        atoms,
        last_baseline,
        first_baseline: first_baseline.get(),
        rows,
        boxes: inline_boxes,
    }
}

/// Join fragments that sit on the same baseline row, share a style, and are
/// horizontally adjacent - into one `DrawCmd::Text` each. Glyph-bearing
/// fragments (ADR-0040) are left alone: each already is a batched draw, and
/// merging them would need synthetic spacer glyphs for the inter-run gap.
fn merge_fragments(frags: Vec<TextFragment>, atoms: &[AtomBox]) -> Vec<TextFragment> {
    let mut out: Vec<TextFragment> = Vec::with_capacity(frags.len());
    for f in frags {
        if let Some(last) = out.last_mut() {
            let same_row = (last.rect.y - f.rect.y).abs() < 0.5;
            let adjacent = f.rect.x >= last.rect.right() - 0.5;
            // an atomic box between them (ADR-0139) keeps them apart: the
            // gap is the box, not a space
            let gap = (last.rect.right() - 0.5, f.rect.x + 0.5);
            let atom_between = atoms.iter().any(|a| {
                a.rect.x >= gap.0
                    && a.rect.right() <= gap.1
                    && a.rect.y < f.rect.bottom()
                    && a.rect.bottom() > f.rect.y
            });
            let adjacent = adjacent && !atom_between;
            let same_style = Rc::ptr_eq(&last.style, &f.style) || last.style == f.style;
            // a tab's width is its stop's, not its glyph's (ADR-0148)
            let plain = last.runs.is_empty()
                && f.runs.is_empty()
                && !last.text.contains('\t')
                && !f.text.contains('\t');
            if plain
                && same_row
                && adjacent
                && same_style
                && last.node == f.node
                && last.item == f.item
                // in logical order: not two right-to-left pieces (ADR-0202)
                && f.src.start >= last.src.end
            {
                last.src.end = f.src.end;
                let gap = (f.rect.x - last.rect.right()).max(0.0);
                if gap > 0.5 {
                    last.text.push(' ');
                }
                last.text.push_str(&f.text);
                last.rect.w = f.rect.right() - last.rect.x;
                continue;
            }
        }
        out.push(f);
    }
    out
}

#[cfg(test)]
mod tests;
