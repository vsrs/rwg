//! Text measurement and shaping as layout sees it: vertical font
//! metrics, shaped runs and the crude fallback engine (ADR-0039, ADR-0040).

use super::*;
use std::rc::Rc;

/// Vertical font metrics in px for a computed style's font. Kept separate from
/// [`TextMeasure`] (run sizing) but declared as its **supertrait**, so every
/// text engine also answers metric queries and no `rwg-layout` / `rwg-engine`
/// call site needs a second parameter - a `&mut dyn TextMeasure` can call
/// [`FontMetricsProvider::font_metrics`] directly. The real implementation is
/// DirectWrite (`rwg-text`); [`crude_font_metrics`] is the fallback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    /// baseline -> ascender top
    pub ascent: f32,
    /// baseline -> descender bottom
    pub descent: f32,
    /// extra leading the font asks for between lines
    pub line_gap: f32,
    /// baseline -> top of the lowercase letters (`x`) (ADR-0193)
    pub x_height: f32,
    /// baseline -> top of the capitals (`H`) (ADR-0193)
    pub cap_height: f32,
}

impl FontMetrics {
    /// natural line-box height = `ascent + descent + line_gap`
    pub fn line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

/// Vertical metrics of a style's font. See [`FontMetrics`].
pub trait FontMetricsProvider {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics;
}

/// Crude vertical metrics: `0.8` / `0.2` of `font-size`, no extra leading - the
/// ratios `rwg-layout::inline` baked in before real metrics existed; an
/// x-height of 0.5em and a cap height of 0.7em.
pub fn crude_font_metrics(style: &ComputedStyle) -> FontMetrics {
    let fs = style.font_size.max(1.0);
    FontMetrics {
        ascent: fs * 0.8,
        descent: fs * 0.2,
        line_gap: 0.0,
        x_height: fs * 0.5,
        cap_height: fs * 0.7,
    }
}

/// Size-only text hook: run text + style + optional inline width -> the run's
/// size. Used by the few callers that only want a `Size` (taffy replaced-box
/// probes, `<textarea>` auto-height). Real inline layout uses [`TextShaper`]
/// (ADR-0039) - shape once, read cluster advances - so `TextMeasure` requires
/// it as a supertrait.
pub trait TextMeasure: FontMetricsProvider + TextShaper {
    /// Stable identity of deterministic metrics across layout passes. Return
    /// None for stateful backends. Change the token when fonts/metrics change;
    /// a different backend instance must not reuse another instance's token.
    fn layout_cache_key(&self) -> Option<u64> {
        None
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail_width: Option<f32>) -> Size;
    /// The width of `text` on one line: a control's label (a `<select>`'s
    /// options). Asked on every layout of the control, so a host may
    /// remember it: the same label in the same font measures the same.
    fn label_width(&mut self, text: &str, style: &ComputedStyle) -> f32 {
        self.measure(text, style, None).w
    }
}

/// A unique text-backend generation for retained layout. Replacing this value
/// invalidates previously measured runs without relying on pointer addresses.
#[derive(Debug)]
pub struct TextCacheKey(u64);

impl Default for TextCacheKey {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl TextCacheKey {
    pub fn get(&self) -> u64 {
        self.0
    }
}

// --- shape-once text (ADR-0039) -----------------------------------------------

/// One shaped grapheme cluster: `start` is its byte offset in the shaped text,
/// `advance` its pen advance in px. Whitespace clusters carry their **real**
/// advance (no trimming) - that is the point of shaping once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cluster {
    pub start: u32,
    pub advance: f32,
}

/// The shaped form of one styled text run, laid out as a single unwrapped line.
/// Line breaking, whitespace collapsing and bidi are **not** here - they are the
/// caller's job (`rwg_layout::inline`). This is the single source of truth for
/// positioning, painting and caret geometry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shaped {
    pub clusters: Vec<Cluster>,
    /// Pre-shaped glyph runs for painting (ADR-0040): one per font-fallback /
    /// bidi segment emitted by the text backend (usually one). **Empty**
    /// for [`CrudeText`] / no glyph backend: paint uses its string-draw
    /// fallback, leaving any required text layout to the renderer.
    /// Glyph `cluster` fields are byte offsets in the shaped text.
    pub runs: Vec<rwg_gfx::GlyphRun>,
    /// byte length of the shaped text (so the last cluster's end is known)
    pub text_len: u32,
    /// sum of every cluster advance (px)
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    /// Where each cluster is drawn, when the text isn't all left to right
    /// (ADR-0202 stage 3): one per [`clusters`](Self::clusters) entry. Empty
    /// for left-to-right text, whose clusters sit in logical order - the
    /// common case, which the caret geometry below takes without it. Behind
    /// one thin pointer: every shaped run carries the field.
    #[cfg(feature = "bidi")]
    pub visual: Option<Box<VisualMap>>,
}

/// [`Shaped::visual`]'s table.
#[derive(Clone, Debug, PartialEq)]
#[cfg(feature = "bidi")]
pub struct VisualMap {
    pub clusters: Vec<VisualCluster>,
}

#[cfg(feature = "bidi")]
impl VisualMap {
    /// `clusters` as a [`Shaped::visual`]: `None` when empty.
    pub fn boxed(clusters: Vec<VisualCluster>) -> Option<Box<VisualMap>> {
        (!clusters.is_empty()).then(|| Box::new(VisualMap { clusters }))
    }
}

/// A cluster's place on the line: its left edge, and whether it reads
/// right to left (its logical start is then its right edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualCluster {
    pub left: f32,
    pub rtl: bool,
}

/// Where a caret may stand on a line: an edge of a cluster, the byte it
/// stands for there, and whether it's the cluster's right edge (ADR-0225).
/// Where the direction changes, one x has two bytes (the clusters either
/// side end differently) and one byte two x's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretStop {
    pub x: f32,
    pub byte: usize,
    pub right_edge: bool,
}

/// The stop the left or right arrow takes the caret to from `x`: past one
/// cluster, the nearest stop that way; where two stand at one x, the edge
/// of the cluster just passed. `None` at the line's edge.
pub fn visual_step(stops: &[CaretStop], x: f32, right: bool) -> Option<CaretStop> {
    const EPS: f32 = 0.5;
    let mut best: Option<CaretStop> = None;
    for &s in stops {
        let ahead = if right { s.x > x + EPS } else { s.x < x - EPS };
        if !ahead {
            continue;
        }
        best = Some(match best {
            None => s,
            Some(b) if (s.x - b.x).abs() <= EPS => {
                // the passed cluster's edge: its right one going right
                if s.right_edge == right && b.right_edge != right {
                    s
                } else {
                    b
                }
            }
            Some(b) if (right && s.x < b.x) || (!right && s.x > b.x) => s,
            Some(b) => b,
        });
    }
    best
}

impl Shaped {
    /// [`visual`](Self::visual)'s clusters; empty for left-to-right text.
    pub fn visual(&self) -> &[VisualCluster] {
        #[cfg(feature = "bidi")]
        {
            self.visual.as_deref().map_or(&[], |v| &v.clusters)
        }
        #[cfg(not(feature = "bidi"))]
        {
            &[]
        }
    }

    /// The byte where cluster `i` ends: the next one's start, or the end.
    fn cluster_end(&self, i: usize) -> usize {
        self.clusters.get(i + 1).map_or(self.text_len, |n| n.start) as usize
    }

    /// [`visual`](Self::visual) from per-cluster levels: the clusters in
    /// UAX #9 L2 order, laid end to end (a crude shaper's, or a backend
    /// without its own positions).
    #[cfg(feature = "bidi")]
    pub fn set_visual_from_levels(&mut self, levels: &[u8]) {
        if levels.iter().all(|&l| l == 0) {
            self.visual = None;
            return;
        }
        let order = crate::bidi::visual_order(levels);
        let mut visual = vec![
            VisualCluster {
                left: 0.0,
                rtl: false
            };
            self.clusters.len()
        ];
        let mut x = 0.0;
        for i in order {
            visual[i] = VisualCluster {
                left: x,
                rtl: levels[i] % 2 == 1,
            };
            x += self.clusters[i].advance;
        }
        self.visual = VisualMap::boxed(visual);
    }

    /// The visual x spans covering bytes `[a, b)`, left to right, touching
    /// ones merged: one span for left-to-right text, more where a range
    /// crosses a change of direction - what a selection highlights.
    pub fn range_spans(&self, a: usize, b: usize) -> smallvec::SmallVec<[(f32, f32); 2]> {
        let mut out: smallvec::SmallVec<[(f32, f32); 2]> = smallvec::SmallVec::new();
        if b <= a {
            return out;
        }
        if self.visual().is_empty() {
            out.push((self.caret_x(a), self.caret_x(b)));
            return out;
        }
        #[cfg(feature = "bidi")]
        {
            let mut spans: smallvec::SmallVec<[(f32, f32); 8]> = self
                .clusters
                .iter()
                .zip(self.visual())
                .filter(|(c, _)| (c.start as usize) >= a && (c.start as usize) < b)
                .map(|(c, v)| (v.left, v.left + c.advance))
                .collect();
            spans.sort_by(|p, q| p.0.total_cmp(&q.0));
            for s in spans {
                match out.last_mut() {
                    Some(l) if s.0 <= l.1 + 0.5 => l.1 = l.1.max(s.1),
                    _ => out.push(s),
                }
            }
        }
        out
    }

    /// The caret's stops on this line (ADR-0225): both edges of every
    /// cluster, where it's drawn.
    pub fn caret_stops(&self) -> Vec<CaretStop> {
        let vis = self.visual();
        let mut out = Vec::with_capacity(self.clusters.len() * 2);
        let mut pen = 0.0;
        for (i, c) in self.clusters.iter().enumerate() {
            let (start, end) = (c.start as usize, self.cluster_end(i));
            let (left, rtl) = vis.get(i).map_or((pen, false), |v| (v.left, v.rtl));
            pen += c.advance;
            let (at_left, at_right) = if rtl { (end, start) } else { (start, end) };
            out.push(CaretStop {
                x: left,
                byte: at_left,
                right_edge: false,
            });
            out.push(CaretStop {
                x: left + c.advance,
                byte: at_right,
                right_edge: true,
            });
        }
        out
    }

    /// natural line-box height = `ascent + descent + line_gap`
    pub fn line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }

    /// Pen x of the caret slot at byte offset `b` - the sum of the advances of
    /// every cluster that starts before `b`. `b` past the end clamps to
    /// [`width`](Self::width).
    pub fn caret_x(&self, b: usize) -> f32 {
        #[cfg(feature = "bidi")]
        if let Some(vis) = &self.visual {
            let vis = &vis.clusters;
            // bidi: the leading edge of the cluster that starts at `b` (its
            // right, reading right to left), or the trailing edge of the
            // last one at the end
            let n = self.clusters.len();
            return match self.clusters.iter().position(|c| c.start as usize >= b) {
                Some(i) => {
                    let v = vis[i];
                    if v.rtl {
                        v.left + self.clusters[i].advance
                    } else {
                        v.left
                    }
                }
                None if n > 0 => {
                    let v = vis[n - 1];
                    if v.rtl {
                        v.left
                    } else {
                        v.left + self.clusters[n - 1].advance
                    }
                }
                None => 0.0,
            };
        }
        self.advance_to(b)
    }

    /// Byte offset of the cluster boundary nearest pen x `x` (mid-cluster
    /// snapping via the accumulated pen position). For hit-testing a click.
    pub fn cluster_at_x(&self, x: f32) -> usize {
        #[cfg(feature = "bidi")]
        if self.visual.is_some() {
            // bidi: the nearest cluster edge, and the byte it stands for -
            // a right-to-left cluster's left edge is its end
            let mut best = (f32::INFINITY, 0usize);
            for (i, (c, v)) in self.clusters.iter().zip(self.visual()).enumerate() {
                let (start, end) = (c.start as usize, self.cluster_end(i));
                let (at_left, at_right) = if v.rtl { (end, start) } else { (start, end) };
                for (ex, byte) in [(v.left, at_left), (v.left + c.advance, at_right)] {
                    let d = (x - ex).abs();
                    if d < best.0 {
                        best = (d, byte);
                    }
                }
            }
            return best.1;
        }
        let mut acc = 0.0f32;
        // candidate 0: the run start
        let mut best = (x.abs(), 0usize);
        for (i, c) in self.clusters.iter().enumerate() {
            acc += c.advance;
            let end = self.clusters.get(i + 1).map_or(self.text_len, |n| n.start) as usize;
            let d = (x - acc).abs();
            if d < best.0 {
                best = (d, end);
            }
        }
        best.1
    }

    /// Advance width of bytes `[a..b)` (each snapped to the enclosing cluster
    /// boundary): `caret_x(b) - caret_x(a)`.
    pub fn range_width(&self, a: usize, b: usize) -> f32 {
        (self.advance_to(b) - self.advance_to(a)).max(0.0)
    }

    /// The advances of the clusters before byte `b`, in logical order -
    /// widths, whichever way the text reads (ADR-0202).
    fn advance_to(&self, b: usize) -> f32 {
        let b = b as u32;
        self.clusters
            .iter()
            .take_while(|c| c.start < b)
            .map(|c| c.advance)
            .sum()
    }

    /// The glyph runs covering source bytes `[start, end)` - the paint slice for
    /// one coalesced [`inline::TextFragment`]. A glyph is kept when its
    /// `cluster` (source grapheme byte offset) is in the half-open range;
    /// interior collapsed-space glyphs come along for free. Empty runs are
    /// dropped. Assumes LTR (glyph clusters non-decreasing) - bidi is later.
    pub fn slice_runs(&self, start: usize, end: usize) -> Vec<rwg_gfx::GlyphRun> {
        let (start, end) = (start as u32, end as u32);
        self.runs
            .iter()
            .filter_map(|r| {
                let glyphs: Vec<rwg_gfx::Glyph> = r
                    .glyphs
                    .iter()
                    .copied()
                    .filter(|g| g.cluster >= start && g.cluster < end)
                    .collect();
                (!glyphs.is_empty()).then(|| rwg_gfx::GlyphRun {
                    face: r.face.clone(),
                    em: r.em,
                    glyphs,
                })
            })
            .collect()
    }
}

/// Shape a styled run of text into cluster advances (ADR-0039) - the platform
/// boundary. `rwg-text` gives the DirectWrite implementation; [`CrudeText`] is
/// the portable fallback + test double. **No** wrapping / whitespace collapse /
/// bidi here; that is `rwg_layout::inline`'s job.
pub trait TextShaper: FontMetricsProvider {
    /// Whether shaping is deterministic for fixed text, style and direction
    /// during one layout pass. Opt in to pass-local memoization for expensive
    /// native shapers; stateful custom backends keep their original calls.
    fn cache_shaping(&self) -> bool {
        false
    }

    /// Pass-local measurements keyed by the identity of a shared shape.
    #[doc(hidden)]
    fn paragraph_measures(&mut self) -> Option<&mut inline::ParagraphMeasures> {
        None
    }

    /// Optional shared result for an inline item with an immutable style.
    /// Returning None keeps the ordinary shape/shape_dir/shape_override path.
    /// The direction is absent for ordinary shaping.
    #[doc(hidden)]
    fn shared_inline_shape(
        &mut self,
        _text: &str,
        _style: &Rc<ComputedStyle>,
        _rtl: Option<bool>,
        _force: bool,
    ) -> Option<Rc<Shaped>> {
        None
    }

    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped;

    /// `shape` read in a direction: right to left when
    /// `rtl` (ADR-0202) - a piece of one bidi level. Glyph runs come back in
    /// visual order, left to right; clusters stay in logical order. The
    /// default ignores the direction.
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        let _ = rtl;
        self.shape(text, style)
    }

    /// `shape_dir` with every character read in that
    /// direction, whatever its own - a piece under `unicode-bidi:
    /// bidi-override` (ADR-0202). The default is `shape_dir`.
    fn shape_override(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shape_dir(text, style, rtl)
    }

    /// The UAX #9 resolved level of every byte of `text`, one paragraph
    /// whose base direction is `rtl` (`None`: its first strong letter's) -
    /// ADR-0202. With `bidi`, the default is [`crate::bidi::crude_levels`];
    /// without it the default returns no levels and retains no bidi algorithm.
    fn bidi_levels(&mut self, text: &str, rtl: Option<bool>) -> Vec<u8> {
        #[cfg(feature = "bidi")]
        {
            crate::bidi::crude_levels(text, rtl)
        }
        #[cfg(not(feature = "bidi"))]
        {
            let _ = (text, rtl);
            Vec::new()
        }
    }
}

// Keep the style alive while its address is a key. The pass already
// interns the styles of inline items. A hit borrows the text and shares
// the result, including all cluster and glyph storage.
struct InlineShapes {
    _style: Rc<ComputedStyle>,
    runs: std::collections::HashMap<String, Rc<Shaped>>,
}

/// Share native shaping across the intrinsic probes and final line layout of
/// one layout pass. Interned inline styles use a retained Rc as identity.
/// Other callers use a fingerprint and full equality, including
/// custom backend inputs. The cache is bounded and dies with the pass, so a
/// different backend, font environment or page can never reuse stale glyphs.
pub(crate) struct PassText<'a> {
    inner: &'a mut dyn TextMeasure,
    entries: std::collections::HashMap<(String, u64, u8), (ComputedStyle, Shaped)>,
    inline: std::collections::HashMap<(*const ComputedStyle, u8), InlineShapes>,
    inline_len: usize,
    paragraphs: inline::ParagraphMeasures,
}

impl<'a> PassText<'a> {
    pub(crate) fn new(inner: &'a mut dyn TextMeasure) -> Self {
        Self {
            inner,
            entries: Default::default(),
            inline: Default::default(),
            inline_len: 0,
            paragraphs: Default::default(),
        }
    }

    fn shaped(&mut self, text: &str, style: &ComputedStyle, mode: u8) -> Shaped {
        // Avoid retaining arbitrarily large paragraphs in this optimization.
        if !self.inner.cache_shaping() || text.len() > 1024 {
            return self.uncached(text, style, mode);
        }
        let key = (text.to_owned(), style.fingerprint(), mode);
        if let Some((old, shaped)) = self.entries.get(&key)
            && old == style
        {
            return shaped.clone();
        }
        let shaped = self.uncached(text, style, mode);
        self.make_room();
        self.entries.insert(key, (style.clone(), shaped.clone()));
        shaped
    }

    fn make_room(&mut self) {
        if self.entries.len() + self.inline_len >= 8192 {
            self.entries.clear();
            self.inline.clear();
            self.inline_len = 0;
        }
    }

    fn uncached(&mut self, text: &str, style: &ComputedStyle, mode: u8) -> Shaped {
        match mode {
            0 => self.inner.shape(text, style),
            1 | 2 => self.inner.shape_dir(text, style, mode == 2),
            _ => self.inner.shape_override(text, style, mode == 4),
        }
    }
}

impl FontMetricsProvider for PassText<'_> {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        self.inner.font_metrics(style)
    }
}

impl TextShaper for PassText<'_> {
    fn paragraph_measures(&mut self) -> Option<&mut inline::ParagraphMeasures> {
        Some(&mut self.paragraphs)
    }

    fn shared_inline_shape(
        &mut self,
        text: &str,
        style: &Rc<ComputedStyle>,
        rtl: Option<bool>,
        force: bool,
    ) -> Option<Rc<Shaped>> {
        if !self.inner.cache_shaping() || text.len() > 1024 {
            return None;
        }
        let mode = rtl.map_or(0, |r| (if force { 3 } else { 1 }) + u8::from(r));
        let key = (Rc::as_ptr(style), mode);
        if let Some(shape) = self.inline.get(&key).and_then(|g| g.runs.get(text)) {
            return Some(shape.clone());
        }
        self.make_room();
        let shape = Rc::new(self.uncached(text, style, mode));
        self.inline
            .entry(key)
            .or_insert_with(|| InlineShapes {
                _style: style.clone(),
                runs: Default::default(),
            })
            .runs
            .insert(text.to_owned(), shape.clone());
        self.inline_len += 1;
        Some(shape)
    }
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        self.shaped(text, style, 0)
    }
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shaped(text, style, 1 + u8::from(rtl))
    }
    fn shape_override(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shaped(text, style, 3 + u8::from(rtl))
    }
    #[cfg(feature = "bidi")]
    fn bidi_levels(&mut self, text: &str, rtl: Option<bool>) -> Vec<u8> {
        self.inner.bidi_levels(text, rtl)
    }
}

impl TextMeasure for PassText<'_> {
    fn layout_cache_key(&self) -> Option<u64> {
        self.inner.layout_cache_key()
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, width: Option<f32>) -> Size {
        self.inner.measure(text, style, width)
    }
    fn label_width(&mut self, text: &str, style: &ComputedStyle) -> f32 {
        self.inner.label_width(text, style)
    }
}

/// Deterministic portable shaper: one cluster per `char`, `0.52*font_size`
/// advance each (`+ letter-spacing`, whitespace the same). It is both the test
/// double (tests assert exact pixels) and the fallback when no platform
/// backend is compiled.
#[derive(Clone, Copy, Debug, Default)]
pub struct CrudeText;

impl FontMetricsProvider for CrudeText {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        crude_font_metrics(style)
    }
}

impl TextShaper for CrudeText {
    #[cfg(feature = "bidi")]
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        let mut s = self.shape(text, style);
        if rtl || crate::bidi::needs_bidi(text) {
            let levels = crate::bidi::crude_levels(text, Some(rtl));
            let per: Vec<u8> = s
                .clusters
                .iter()
                .map(|c| levels[c.start as usize])
                .collect();
            s.set_visual_from_levels(&per);
        }
        s
    }
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        let adv = style.font_size.max(1.0) * 0.52 + style.inh().letter_spacing.max(0.0);
        let mut clusters = Vec::with_capacity(text.len());
        for (i, _) in text.char_indices() {
            clusters.push(Cluster {
                start: i as u32,
                advance: adv,
            });
        }
        let fm = crude_font_metrics(style);
        Shaped {
            width: adv * clusters.len() as f32,
            text_len: text.len() as u32,
            clusters,
            runs: Vec::new(), // no real glyphs - paint re-shapes the string
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            #[cfg(feature = "bidi")]
            visual: None,
        }
    }
}

impl TextMeasure for CrudeText {
    fn layout_cache_key(&self) -> Option<u64> {
        Some(0)
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        crude_text_measure(text, style, avail)
    }
}

/// Monospace-ish estimate: `0.52*font_size` per char, greedy wrap at
/// `avail_width`, hard breaks on `'\n'` (for `white-space: pre*`). Good enough
/// for headless tests and first pixels.
pub fn crude_text_measure(text: &str, style: &ComputedStyle, avail_width: Option<f32>) -> Size {
    // hard breaks first
    if text.contains('\n') {
        let mut w = 0.0f32;
        let mut h = 0.0f32;
        for seg in text.split('\n') {
            let s = crude_text_measure(seg, style, avail_width);
            w = w.max(s.w);
            h += s.h;
        }
        return Size::new(w, h.max(style.line_height_px()));
    }
    let fs = style.font_size.max(1.0);
    let char_w = fs * 0.52 + style.inh().letter_spacing.max(0.0);
    let line_h = style.line_height_px();
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        // whitespace-only run: still has advance width (one `char_w` per space)
        let w = if text.is_empty() {
            0.0
        } else {
            text.chars().count() as f32 * char_w
        };
        return Size::new(w, line_h);
    }
    // Every char (spaces included) advances by `char_w`. For text the inline
    // layout has already whitespace-collapsed this equals the old
    // "words + one gap each" sum; for raw text (a text `<input>`'s value -
    // `white-space: pre`) it also counts leading / trailing / repeated
    // spaces, which caret positioning needs.
    let full_w: f32 = text.chars().count() as f32 * char_w;
    match avail_width {
        // max-content: everything on one line
        None => Size::new(full_w, line_h),
        // fits on one line
        Some(avail) if full_w <= avail => Size::new(full_w, line_h),
        // wrap greedily. `avail <= 0` (min-content query) puts each word on its
        // own line, so `widest` == the longest word.
        Some(avail) => {
            let mut lines = 1u32;
            let mut cur = 0.0f32;
            let mut widest = 0.0f32;
            for w in &words {
                let ww = w.chars().count() as f32 * char_w;
                let add = if cur == 0.0 { ww } else { ww + char_w };
                if cur + add > avail && cur > 0.0 {
                    widest = widest.max(cur);
                    lines += 1;
                    cur = ww;
                } else {
                    cur += add;
                }
            }
            widest = widest.max(cur);
            Size::new(widest, line_h * lines as f32)
        }
    }
}

#[cfg(test)]
mod pass_tests {
    use super::*;

    struct Counting(usize);
    impl FontMetricsProvider for Counting {
        fn font_metrics(&mut self, s: &ComputedStyle) -> FontMetrics {
            crude_font_metrics(s)
        }
    }
    impl TextShaper for Counting {
        fn cache_shaping(&self) -> bool {
            true
        }
        fn shape(&mut self, t: &str, s: &ComputedStyle) -> Shaped {
            self.0 += 1;
            CrudeText.shape(t, s)
        }
    }
    impl TextMeasure for Counting {
        fn measure(&mut self, t: &str, s: &ComputedStyle, w: Option<f32>) -> Size {
            crude_text_measure(t, s, w)
        }
    }

    #[test]
    fn inline_shapes_are_shared_only_within_one_pass_and_direction() {
        let mut backend = Counting(0);
        let mut style = Rc::new(ComputedStyle::initial());
        let mut pass = PassText::new(&mut backend);
        let first = pass
            .shared_inline_shape("label", &style, None, false)
            .unwrap();
        let same = pass
            .shared_inline_shape("label", &style, None, false)
            .unwrap();
        assert!(Rc::ptr_eq(&first, &same));
        for rtl in [false, true] {
            let normal = pass
                .shared_inline_shape("label", &style, Some(rtl), false)
                .unwrap();
            let forced = pass
                .shared_inline_shape("label", &style, Some(rtl), true)
                .unwrap();
            assert!(!Rc::ptr_eq(&first, &normal));
            assert!(!Rc::ptr_eq(&normal, &forced));
        }
        // The cache keeps the old allocation alive even when this is
        // the client's only reference to the original style.
        Rc::make_mut(&mut style).font_size *= 2.;
        let big = pass
            .shared_inline_shape("label", &style, None, false)
            .unwrap();
        assert_eq!(big.width, first.width * 2.);
        assert!(
            pass.shared_inline_shape(&"x".repeat(1025), &style, None, false)
                .is_none()
        );
        drop(pass);
        assert_eq!(backend.0, 6);
        assert_eq!(Rc::strong_count(&big), 1);
        assert_eq!(Rc::strong_count(&style), 1);
        let mut crude = CrudeText;
        let mut uncached = PassText::new(&mut crude);
        assert!(
            uncached
                .shared_inline_shape("label", &style, None, false)
                .is_none()
        );
    }

    #[test]
    fn repeated_paragraphs_preserve_prefix_and_fractional_wrap_geometry() {
        use inline::{InlineItem, measure_inline_baseline};
        let mut backend = Counting(0);
        let mut pass = PassText::new(&mut backend);
        let mut style = ComputedStyle::initial();
        style.font_size = 13.37;
        let style = Rc::new(style);
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let body = InlineItem::Text {
            text: text.into(),
            style: style.clone(),
            node: None,
        };
        let shared = pass.shared_inline_shape(text, &style, None, false).unwrap();
        let base = Some(false);
        let natural =
            measure_inline_baseline(std::slice::from_ref(&body), None, &mut CrudeText, base)
                .0
                .w;
        let mut large = (*style).clone();
        large.font_size = 20.25;
        let large = Rc::new(large);
        let mut dom = rwg_dom::Dom::new();
        for width in [
            None,
            Some(0.),
            Some(89.25),
            Some(natural - 0.52),
            Some(natural - 0.50),
        ] {
            for (heading, font) in [
                ("", &style),
                ("a long unbroken heading", &style),
                ("abc", &style),
                ("x", &large),
            ] {
                let mut items = Vec::new();
                if !heading.is_empty() {
                    items.push(InlineItem::Text {
                        text: heading.into(),
                        style: font.clone(),
                        node: None,
                    });
                    items.push(InlineItem::Break {
                        style: font.clone(),
                    });
                }
                let node = dom.create_element("span");
                items.push(body.clone());
                let expected = measure_inline_baseline(&items, width, &mut CrudeText, base);
                assert_eq!(
                    measure_inline_baseline(&items, width, &mut pass, base),
                    expected
                );
                assert!(Rc::weak_count(&shared) > 0);
                for px in [0., 25.] {
                    let mut edged = items.clone();
                    edged.push(InlineItem::Edge {
                        node,
                        start: false,
                        width: inline::EdgeLen { px, pct: 0. },
                        margin: Default::default(),
                        block: Default::default(),
                        style: style.clone(),
                    });
                    assert_eq!(
                        measure_inline_baseline(&edged, width, &mut pass, base),
                        measure_inline_baseline(&edged, width, &mut CrudeText, base)
                    );
                }
            }
        }
        drop(pass);
        assert_eq!(Rc::weak_count(&shared), 0);
    }

    #[test]
    fn measured_long_runs_match_emitted_lines_with_mixed_styles() {
        use inline::{InlineItem, layout_inline_in_box, measure_inline_baseline};
        let mut backend = Counting(0);
        let mut pass = PassText::new(&mut backend);
        let mut style = ComputedStyle::initial();
        style.font_size = 12.35;
        let mut other = style.clone();
        other.font_size = 23.75;
        other.white_space = rwg_css::properties::WhiteSpace::PreWrap;
        let text = "long text with  spaces and\ttabs and\nmultiple words in a line";
        let run = |style| InlineItem::Text {
            text: text.into(),
            style: Rc::new(style),
            node: None,
        };
        let items = [run(style), run(other)];
        for base in [Some(false), Some(true)] {
            for width in [52.25, 117.75, 1200.] {
                for input in [&items[..1], &items[1..], &items[..]] {
                    let paint = layout_inline_in_box(input, width, &mut CrudeText, base, None);
                    for _ in 0..2 {
                        assert_eq!(
                            measure_inline_baseline(input, Some(width), &mut pass, base),
                            (paint.size, paint.first_baseline)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn editor_output_is_independent_of_cached_measurement_and_paint() {
        let items = [inline::InlineItem::Text {
            text: "Office  123".into(),
            style: Rc::new(ComputedStyle::initial()),
            node: None,
        }];
        let mut backend = Counting(0);
        let mut pass = PassText::new(&mut backend);
        let width = Some(58.);
        let measured = inline::measure_inline(&items, width, &mut pass);
        let (paint, mut shapes) = inline::layout_inline_shaped(&items, width, &mut pass);
        assert_eq!(measured, paint.size);
        shapes[0].as_mut().unwrap().clusters.clear();
        let (again, fresh) = inline::layout_inline_shaped(&items, width, &mut pass);
        let (control, expected) = inline::layout_inline_shaped(&items, width, &mut CrudeText);
        assert_eq!(again.size, control.size);
        assert_eq!(fresh, expected);
        assert_eq!(backend.0, 1);
    }

    #[test]
    fn inline_and_owned_shapes_share_the_entry_limit() {
        let mut backend = Counting(0);
        let style = Rc::new(ComputedStyle::initial());
        let mut pass = PassText::new(&mut backend);
        let held = pass
            .shared_inline_shape("text", &style, None, false)
            .unwrap();
        pass.shape(" ", &style);
        for i in 0..8190 {
            pass.shared_inline_shape(&i.to_string(), &style, None, false)
                .unwrap();
        }
        assert_eq!(Rc::strong_count(&held), 2);
        pass.shared_inline_shape("last", &style, None, false)
            .unwrap();
        assert_eq!(Rc::strong_count(&held), 1);
        assert!(pass.entries.is_empty());
        assert_eq!(pass.inline_len, 1);
        assert_eq!(*held, CrudeText.shape("text", &style));
    }

    #[test]
    fn shaping_cache_respects_style_direction_and_pass_lifetime() {
        let mut backend = Counting(0);
        let mut style = ComputedStyle::initial();
        {
            let mut cached = PassText::new(&mut backend);
            let first = cached.shape("hello", &style);
            assert_eq!(first, cached.shape("hello", &style));
            cached.shape_dir("hello", &style, false);
            cached.shape_dir("hello", &style, true);
            cached.shape_override("hello", &style, true);
            style.font_size += 1.0;
            assert_ne!(first.width, cached.shape("hello", &style).width);
            assert_eq!(
                cached.inner.font_metrics(&style),
                crude_font_metrics(&style)
            );
        }
        assert_eq!(backend.0, 5);
        PassText::new(&mut backend).shape("hello", &style);
        assert_eq!(backend.0, 6);
    }
}
