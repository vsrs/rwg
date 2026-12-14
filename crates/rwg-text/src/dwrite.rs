//! DirectWrite-backed text engine (`feature = "dwrite"`): shaping, itemization,
//! bidi, font fallback and UAX #14 line breaking are DirectWrite's; rwg reads
//! back metrics for layout and hands an `IDWriteTextLayout` to the D2D renderer
//! to paint (ADR-0011). This is the only place `rwg-text` allows `unsafe`.
//!
//! * **Format cache** - `IDWriteTextFormat` keyed by the immutable run
//!   properties (family / size / weight / style); the mutable per-paragraph
//!   bits (`RunParams`: wrap width, alignment, line height via `SetLineSpacing`,
//!   letter-spacing via `IDWriteTextLayout1::SetCharacterSpacing`, underline /
//!   strikethrough) are applied to the layout, not the format.
//! * `layout_width` honours letter-spacing so measurement and paint agree.
//!
//! With `--no-default-features` a monospace-estimate stub takes over for other
//! platforms and headless tests (`../lib.rs`).

use std::collections::HashMap;

use rwg_css::properties::ComputedStyle;
use rwg_geom::Size;
use rwg_gfx::{FontFace, Glyph, GlyphRun, TextRun};
use rwg_layout::{Cluster, FontMetrics, FontMetricsProvider, Shaped, TextMeasure, TextShaper};

use windows::Win32::Graphics::DirectWrite::DWRITE_READING_DIRECTION_RIGHT_TO_LEFT;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_CLUSTER_METRICS, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_METRICS,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION, DWRITE_LINE_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_MATRIX, DWRITE_MEASURING_MODE, DWRITE_STRIKETHROUGH,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_JUSTIFIED, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_UNDERLINE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontFace, IDWriteInlineObject, IDWritePixelSnapping_Impl, IDWriteTextFormat,
    IDWriteTextLayout, IDWriteTextLayout1, IDWriteTextRenderer, IDWriteTextRenderer_Impl,
};
// bidi analysis (ADR-0203)
#[cfg(feature = "bidi")]
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_BREAKPOINT, DWRITE_READING_DIRECTION,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_SCRIPT_ANALYSIS, IDWriteNumberSubstitution,
    IDWriteTextAnalysisSink, IDWriteTextAnalysisSink_Impl, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Impl, IDWriteTextAnalyzer,
};
#[cfg(feature = "bidi")]
use windows::core::OutRef;
use windows::core::{BOOL, ComObject, IUnknown, Interface, PCWSTR, Ref, Result, implement};

use crate::{FontKey, primary_family};

fn wide0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn key_hash(k: &FontKey) -> u64 {
    let mut h = 1469598103934665603u64;
    for b in k.family.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h ^= k.size.to_bits() as u64;
    h = h.wrapping_mul(1099511628211);
    h ^= k.weight as u64;
    h = h.wrapping_mul(1099511628211);
    h ^= k.italic as u64;
    h.wrapping_mul(1099511628211)
}

/// Per-paragraph text parameters that DirectWrite applies to the
/// **`IDWriteTextLayout`** (not the cached, immutable `IDWriteTextFormat`).
/// Measuring and painting build the same params from the same source so the box
/// and the glyphs can't diverge.
#[derive(Clone, Copy, Default)]
struct RunParams {
    wrap: bool,
    /// 0=start 1=center 2=end 3=justify (paint's `TextAlign` order)
    align: u8,
    /// uniform line box height in px; `None` = the font's natural leading
    line_height: Option<f32>,
    /// CSS `letter-spacing` in px (extra advance after each glyph)
    letter_spacing: f32,
    underline: bool,
    strikethrough: bool,
    /// read right to left (a bidi piece of an odd level, ADR-0202)
    rtl: bool,
}

impl RunParams {
    fn from_run(r: &TextRun) -> Self {
        RunParams {
            wrap: r.wrap_width.is_some(),
            align: r.align,
            line_height: (r.line_height > 0.0).then_some(r.line_height),
            letter_spacing: r.letter_spacing,
            underline: r.underline,
            strikethrough: r.line_through,
            // a paint run's paragraph is left to right; DirectWrite still
            // orders its bidi runs
            rtl: false,
        }
    }
    /// For metrics: alignment and decorations don't move width/height.
    fn from_style(style: &ComputedStyle, wrap: bool) -> Self {
        RunParams {
            wrap,
            align: 0,
            line_height: Some(style.line_height_px()),
            letter_spacing: style.inh().letter_spacing,
            ..Default::default()
        }
    }
}

/// A DirectWrite text engine. Not `Send`/`Sync` (COM apartment-bound); lives on
/// the UI thread with the rest of the engine.
pub struct DWriteText {
    layout_cache_key: rwg_layout::TextCacheKey,
    factory: IDWriteFactory,
    /// immutable `FontKey` -> `IDWriteTextFormat` (family/size/weight/style only);
    /// never mutated after creation.
    formats: HashMap<u64, IDWriteTextFormat>,
    /// `FontKey` -> its vertical metrics: asked for by every shaped run
    metrics: HashMap<u64, FontMetrics>,
    /// for bidi (ADR-0202), made when first needed
    #[cfg(feature = "bidi")]
    analyzer: Option<IDWriteTextAnalyzer>,
}

impl DWriteText {
    pub fn new() -> Result<Self> {
        // SAFETY: plain factory constructor; no arguments to uphold
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Ok(DWriteText {
            layout_cache_key: Default::default(),
            factory,
            formats: HashMap::new(),
            metrics: HashMap::new(),
            #[cfg(feature = "bidi")]
            analyzer: None,
        })
    }

    /// The underlying factory (for hosts that also render text).
    pub fn factory(&self) -> &IDWriteFactory {
        &self.factory
    }

    fn format(&mut self, key: &FontKey) -> Result<IDWriteTextFormat> {
        let h = key_hash(key);
        if let Some(f) = self.formats.get(&h) {
            return Ok(f.clone());
        }
        let fam = wide0(&primary_family(&key.family));
        let locale = wide0("en-us");
        // SAFETY: `fam` / `locale` are NUL-terminated UTF-16 buffers that outlive the call;
        // DirectWrite copies them
        let fmt = unsafe {
            self.factory.CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT(key.weight as i32),
                if key.italic {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    DWRITE_FONT_STYLE_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                key.size,
                PCWSTR(locale.as_ptr()),
            )?
        };
        self.formats.insert(h, fmt.clone());
        Ok(fmt)
    }

    /// Create a text layout and apply all per-paragraph params **to the
    /// layout** (never to the shared format).
    fn make_layout(
        &self,
        fmt: &IDWriteTextFormat,
        s: &[u16],
        p: &RunParams,
        max_w: f32,
        max_h: f32,
    ) -> Result<IDWriteTextLayout> {
        // SAFETY: `s` and `fmt` are live for the call; the returned layout owns its own copy of
        // the text
        unsafe {
            let layout = self
                .factory
                .CreateTextLayout(s, fmt, max_w.max(0.0), max_h.max(0.0))?;
            let _ = layout.SetWordWrapping(if p.wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = layout.SetTextAlignment(match p.align {
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
                3 => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            });
            if let Some(lh) = p.line_height {
                // uniform leading; baseline ~0.8*lh ~ typical ascent ratio
                let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, lh * 0.8);
            }
            let full = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: s.len() as u32,
            };
            if p.letter_spacing.abs() > 0.01
                && let Ok(l1) = layout.cast::<IDWriteTextLayout1>()
            {
                // CSS letter-spacing = extra advance *after* each glyph
                let _ = l1.SetCharacterSpacing(0.0, p.letter_spacing, 0.0, full);
            }
            if p.underline {
                let _ = layout.SetUnderline(true, full);
            }
            if p.strikethrough {
                let _ = layout.SetStrikethrough(true, full);
            }
            if p.rtl {
                let _ = layout.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT);
            }
            Ok(layout)
        }
    }

    /// Build a laid-out paragraph ready to paint with
    /// `ID2D1RenderTarget::DrawTextLayout`.
    pub fn layout_run(
        &mut self,
        run: &TextRun,
        max_w: f32,
        max_h: f32,
    ) -> Result<IDWriteTextLayout> {
        let key = FontKey {
            family: primary_family(&run.font_family),
            size: run.font_size.max(1.0),
            weight: run.font_weight,
            italic: run.italic,
        };
        let fmt = self.format(&key)?;
        let s: Vec<u16> = run.text.encode_utf16().collect();
        self.make_layout(&fmt, &s, &RunParams::from_run(run), max_w, max_h)
    }

    fn measure_impl(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        let key = FontKey::from_style(style);
        let Ok(fmt) = self.format(&key) else {
            return rwg_layout::crude_text_measure(text, style, avail);
        };
        let line_h = style.line_height_px();

        // min-content query: the widest *unbroken word*. DirectWrite's WRAP mode
        // does emergency char-breaking at tiny widths, so compute it directly.
        if matches!(avail, Some(v) if v <= 0.0) {
            let wp = RunParams::from_style(style, false);
            let widest = text
                .split_whitespace()
                .map(|w| self.layout_width(&fmt, w, &wp))
                .fold(0.0f32, f32::max);
            return Size::new(widest, line_h);
        }

        let layout_w = avail.filter(|v| *v > 0.0).unwrap_or(1.0e6);
        let p = RunParams::from_style(style, avail.is_some());
        let s: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) = self.make_layout(&fmt, &s, &p, layout_w, 1.0e6) else {
            return rwg_layout::crude_text_measure(text, style, avail);
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` is a live, writable metrics struct
        if unsafe { layout.GetMetrics(&mut m) }.is_err() {
            return rwg_layout::crude_text_measure(text, style, avail);
        }
        Size::new(m.width.max(0.0), m.height.max(line_h))
    }

    /// The font's natural vertical metrics (px). Built with **bare**
    /// `RunParams` - no `SetLineSpacing` - so DirectWrite reports the font's own
    /// line metrics via `GetLineMetrics` rather than our uniform override.
    fn metrics_impl(&mut self, style: &ComputedStyle) -> Option<FontMetrics> {
        let key = FontKey::from_style(style);
        let fmt = self.format(&key).ok()?;
        let p = RunParams {
            wrap: false,
            ..Default::default()
        };
        let s: Vec<u16> = "Mg".encode_utf16().collect();
        let layout = self.make_layout(&fmt, &s, &p, 1.0e6, 1.0e6).ok()?;
        let mut lm = [DWRITE_LINE_METRICS::default()];
        let mut count = 0u32;
        // SAFETY: `lm` / `count` are live, writable; the slice length bounds what DirectWrite
        // writes
        unsafe { layout.GetLineMetrics(Some(&mut lm), &mut count) }.ok()?;
        if count == 0 {
            return None;
        }
        let m = lm[0];
        // the x-height and cap height of the face the text was set in, a
        // fallback face included (ADR-0193)
        let crude = rwg_layout::crude_font_metrics(style);
        let (x_height, cap_height) = shape_glyphs(&layout, "Mg", 0, s.len())
            .first()
            .and_then(|run| {
                let face = run.face.0.downcast_ref::<IDWriteFontFace>()?;
                let mut fm = DWRITE_FONT_METRICS::default();
                // SAFETY: `fm` is a live, writable metrics struct
                unsafe { face.GetMetrics(&mut fm) };
                let px = run.em / f32::from(fm.designUnitsPerEm.max(1));
                Some((f32::from(fm.xHeight) * px, f32::from(fm.capHeight) * px))
            })
            .filter(|&(x, c)| x > 0.0 && c > 0.0)
            .unwrap_or((crude.x_height, crude.cap_height));
        // DEFAULT spacing folds the font's line gap into `height`; keep it in
        // `descent` (the line-box maths only reads ascent + descent).
        Some(FontMetrics {
            ascent: m.baseline.max(0.0),
            descent: (m.height - m.baseline).max(0.0),
            line_gap: 0.0,
            x_height,
            cap_height,
        })
    }

    /// Width of `s` laid out on a single line, honouring letter-spacing.
    fn layout_width(&self, fmt: &IDWriteTextFormat, s: &str, params: &RunParams) -> f32 {
        let mut p = *params;
        p.wrap = false;
        let u: Vec<u16> = s.encode_utf16().collect();
        let Ok(layout) = self.make_layout(fmt, &u, &p, 1.0e6, 1.0e6) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` is a live, writable metrics struct
        if unsafe { layout.GetMetrics(&mut m) }.is_err() {
            return 0.0;
        }
        m.width.max(0.0)
    }
}

impl DWriteText {
    /// Shape one styled run into cluster advances (ADR-0039). Unwrapped single
    /// line; `GetClusterMetrics` reports every cluster's real advance including
    /// edge whitespace. Cluster lengths come back in UTF-16 units - walked
    /// alongside the source `char`s to recover UTF-8 byte offsets.
    fn shape_impl(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        rtl: bool,
        force: bool,
    ) -> Option<Shaped> {
        let fm = self.font_metrics(style);
        if text.is_empty() {
            return Some(Shaped {
                text_len: 0,
                ascent: fm.ascent,
                descent: fm.descent,
                line_gap: fm.line_gap,
                ..Default::default()
            });
        }
        let key = FontKey::from_style(style);
        let fmt = self.format(&key).ok()?;
        // an override (ADR-0202): the text between LRO / RLO and PDF, whose
        // own clusters are left out below
        let pre = usize::from(force);
        let mut u: Vec<u16> = Vec::with_capacity(text.len() + 2);
        if force {
            u.push(if rtl { 0x202E } else { 0x202D });
        }
        u.extend(text.encode_utf16());
        let text_units = u.len() - pre;
        if force {
            u.push(0x202C);
        }
        let layout = self
            .make_layout(
                &fmt,
                &u,
                &RunParams {
                    rtl,
                    ..RunParams::from_style(style, false)
                },
                1.0e6,
                1.0e6,
            )
            .ok()?;

        let mut count = 0u32;
        // sizing call - returns E_NOT_SUFFICIENT_BUFFER but fills `count`
        // SAFETY: sizing call: no buffer, only the live `count` out-parameter is written
        unsafe {
            let _ = layout.GetClusterMetrics(None, &mut count);
        }
        let mut cm = vec![DWRITE_CLUSTER_METRICS::default(); count.max(1) as usize];
        if count > 0 {
            // SAFETY: `cm` holds `count` elements (sized by the call above) and its length bounds
            // the write
            unsafe { layout.GetClusterMetrics(Some(&mut cm), &mut count) }.ok()?;
        }

        let mut clusters = Vec::with_capacity(count as usize);
        let mut width = 0.0f32;
        let mut byte = 0usize;
        let mut chars = text.chars();
        let mut pos = 0usize;
        // each kept cluster's first unit in the layout, for its visual place
        #[cfg(feature = "bidi")]
        let mut unit_of: Vec<u32> = Vec::with_capacity(count as usize);
        for m in &cm[..count as usize] {
            // the text's units of this cluster: none for a control's own
            let (a, b) = (pos, pos + m.length as usize);
            pos = b;
            let units = b.min(pre + text_units).saturating_sub(a.max(pre));
            if units == 0 {
                continue;
            }
            #[cfg(feature = "bidi")]
            unit_of.push(a.max(pre) as u32);
            clusters.push(Cluster {
                start: byte as u32,
                advance: m.width.max(0.0),
            });
            width += m.width.max(0.0);
            let mut u16_left = units;
            while u16_left > 0 {
                match chars.next() {
                    Some(ch) => {
                        byte += ch.len_utf8();
                        u16_left = u16_left.saturating_sub(ch.len_utf16());
                    }
                    None => break,
                }
            }
        }
        // where each cluster is drawn, for bidi text (ADR-0202 stage 3):
        // DirectWrite's hit test knows; left-to-right text needs none
        #[cfg(feature = "bidi")]
        let mut visual = Vec::new();
        #[cfg(feature = "bidi")]
        if rtl || rwg_layout::bidi::needs_bidi(text) {
            for &unit in &unit_of {
                let (mut x, mut y) = (0.0f32, 0.0f32);
                let mut hit = DWRITE_HIT_TEST_METRICS::default();
                // SAFETY: plain query on the live layout into locals
                if unsafe { layout.HitTestTextPosition(unit, false, &mut x, &mut y, &mut hit) }
                    .is_err()
                {
                    visual.clear();
                    break;
                }
                visual.push(rwg_layout::VisualCluster {
                    left: hit.left,
                    rtl: hit.bidiLevel % 2 == 1,
                });
            }
            // from the line's own left: a right-to-left layout is aligned
            // to the far end of its (huge) width
            let min = visual.iter().map(|v| v.left).fold(f32::INFINITY, f32::min);
            for v in &mut visual {
                v.left -= min;
            }
            if visual.iter().all(|v| !v.rtl) {
                visual.clear();
            }
        }
        // Another dependent can enable layout/bidi without text/bidi. Fill
        // that optional field from Default when this backend did not build it.
        #[allow(clippy::needless_update)]
        let shaped = Shaped {
            clusters,
            #[cfg(feature = "bidi")]
            visual: rwg_layout::VisualMap::boxed(visual),
            runs: shape_glyphs(&layout, text, pre, u.len()),
            text_len: text.len() as u32,
            width,
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            ..Default::default()
        };
        Some(shaped)
    }
}

/// UTF-16 offset -> UTF-8 byte offset, for every code unit of `text` (plus a
/// final entry for the end). A surrogate pair's two units both map to the
/// scalar's start byte - a glyph's cluster points at its grapheme start.
fn utf16_to_bytes(text: &str, u16_len: usize) -> Vec<u32> {
    let mut map = Vec::with_capacity(u16_len + 1);
    let mut b = 0u32;
    for ch in text.chars() {
        for _ in 0..ch.len_utf16() {
            map.push(b);
        }
        b += ch.len_utf8() as u32;
    }
    map.push(b);
    map
}

/// Walk an `IDWriteTextLayout` with a capturing renderer and return its glyph
/// runs (ADR-0040) - one per font-fallback / bidi segment. Empty on any COM
/// failure; the caller then paints from the string.
fn shape_glyphs(
    layout: &IDWriteTextLayout,
    text: &str,
    pre: usize,
    u16_len: usize,
) -> Vec<GlyphRun> {
    // `pre` leading units (an override's control) map to the text's start
    let mut map = vec![0u32; pre];
    map.extend(utf16_to_bytes(text, u16_len - pre));
    let sink = ComObject::new(GlyphSink {
        u16_to_b: map,
        runs: std::cell::RefCell::new(Vec::new()),
    });
    let renderer: IDWriteTextRenderer = sink.to_interface();
    // SAFETY: `renderer` wraps `sink`, which outlives this synchronous call; DirectWrite calls
    // back into it only during `Draw`
    if unsafe { layout.Draw(None, &renderer, 0.0, 0.0) }.is_err() {
        return Vec::new();
    }
    // in visual order: DirectWrite draws a line's runs in logical order,
    // each at its own place (ADR-0202)
    let mut runs = sink.get().runs.take();
    if cfg!(feature = "bidi") {
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    runs.into_iter().map(|r| r.1).collect()
}

/// A minimal `IDWriteTextRenderer` that records the glyph runs `Draw` emits and
/// draws nothing. Decoration callbacks are no-ops - `rwg-paint` draws
/// underline / strikethrough as rectangles.
#[implement(IDWriteTextRenderer)]
struct GlyphSink {
    /// UTF-16 offset -> UTF-8 byte (len `u16_len + 1`)
    u16_to_b: Vec<u32>,
    /// each run with its left edge
    runs: std::cell::RefCell<Vec<(f32, GlyphRun)>>,
}

impl IDWritePixelSnapping_Impl for GlyphSink_Impl {
    fn IsPixelSnappingDisabled(&self, _ctx: *const core::ffi::c_void) -> Result<BOOL> {
        Ok(BOOL(1)) // fractional positions - advances must match layout
    }
    fn GetCurrentTransform(
        &self,
        _ctx: *const core::ffi::c_void,
        transform: *mut DWRITE_MATRIX,
    ) -> Result<()> {
        if !transform.is_null() {
            // SAFETY: DirectWrite passes a writable DWRITE_MATRIX (checked non-null above)
            unsafe {
                *transform = DWRITE_MATRIX {
                    m11: 1.0,
                    m22: 1.0,
                    ..Default::default()
                }
            };
        }
        Ok(())
    }
    fn GetPixelsPerDip(&self, _ctx: *const core::ffi::c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for GlyphSink_Impl {
    fn DrawGlyphRun(
        &self,
        _ctx: *const core::ffi::c_void,
        baseline_x: f32,
        _baseline_y: f32,
        _mode: DWRITE_MEASURING_MODE,
        glyph_run: *const DWRITE_GLYPH_RUN,
        desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`, `glyph_run` is
        // null or points to a valid DWRITE_GLYPH_RUN for the duration of the call
        let gr = match unsafe { glyph_run.as_ref() } {
            Some(g) => g,
            None => return Ok(()),
        };
        let n = gr.glyphCount as usize;
        let Some(face) = gr.fontFace.as_ref().cloned() else {
            return Ok(());
        };
        if n == 0 {
            return Ok(());
        }
        // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`, `glyphIndices`
        // points to `glyphCount` indices
        let indices = unsafe { std::slice::from_raw_parts(gr.glyphIndices, n) };
        // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`,
        // `glyphAdvances` points to `glyphCount` advances
        let advances = unsafe { std::slice::from_raw_parts(gr.glyphAdvances, n) };
        let offsets = if gr.glyphOffsets.is_null() {
            &[][..]
        } else {
            // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`, a non-null
            // `glyphOffsets` points to `glyphCount` offsets
            unsafe { std::slice::from_raw_parts(gr.glyphOffsets, n) }
        };

        // invert the cluster map: glyph index -> its first source code unit
        // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`, `desc` is null
        // or points to a valid DWRITE_GLYPH_RUN_DESCRIPTION for the duration of the call
        let (cmap, text_pos): (&[u16], u32) = match unsafe { desc.as_ref() } {
            Some(d) if !d.clusterMap.is_null() => (
                // SAFETY: DirectWrite's IDWriteTextRenderer contract: during `DrawGlyphRun`, a
                // non-null `clusterMap` holds `stringLength` entries
                unsafe { std::slice::from_raw_parts(d.clusterMap, d.stringLength as usize) },
                d.textPosition,
            ),
            Some(d) => (&[], d.textPosition),
            None => (&[], 0),
        };
        let mut glyph_ti = vec![u32::MAX; n];
        for (ti, &g) in cmap.iter().enumerate() {
            let g = g as usize;
            if g < n && glyph_ti[g] == u32::MAX {
                glyph_ti[g] = ti as u32;
            }
        }
        let last_byte = self.u16_to_b.last().copied().unwrap_or(0);
        let byte_of = |g: usize| -> u32 {
            let ti = if cmap.is_empty() {
                g as u32
            } else {
                glyph_ti.get(g).copied().unwrap_or(u32::MAX)
            };
            let u16_off = if ti == u32::MAX {
                text_pos
            } else {
                text_pos + ti
            };
            self.u16_to_b
                .get(u16_off as usize)
                .copied()
                .unwrap_or(last_byte)
        };

        let mut glyphs: Vec<Glyph> = (0..n)
            .map(|i| Glyph {
                id: indices[i],
                advance: advances[i],
                dx: offsets.get(i).map_or(0.0, |o| o.advanceOffset),
                dy: offsets.get(i).map_or(0.0, |o| o.ascenderOffset),
                cluster: byte_of(i),
            })
            .collect();
        // a right-to-left run comes in logical order, drawn leftwards; kept
        // in visual order, left to right, as every run is drawn (ADR-0202):
        // its offsets along the advance flip too
        // its left edge: a right-to-left run starts at its right
        let mut left = baseline_x;
        if cfg!(feature = "bidi") && gr.bidiLevel % 2 == 1 {
            glyphs.reverse();
            for g in &mut glyphs {
                g.dx = -g.dx;
            }
            left -= advances.iter().sum::<f32>();
        }
        self.runs.borrow_mut().push((
            left,
            GlyphRun {
                face: FontFace(std::sync::Arc::new(face)),
                em: gr.fontEmSize,
                glyphs,
            },
        ));
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _u: *const DWRITE_UNDERLINE,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _s: *const DWRITE_STRIKETHROUGH,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _ctx: *const core::ffi::c_void,
        _x: f32,
        _y: f32,
        _obj: Ref<'_, IDWriteInlineObject>,
        _sideways: BOOL,
        _rtl: BOOL,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}

impl FontMetricsProvider for DWriteText {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        let key = key_hash(&FontKey::from_style(style));
        if let Some(&fm) = self.metrics.get(&key) {
            return fm;
        }
        let fm = self
            .metrics_impl(style)
            .unwrap_or_else(|| rwg_layout::crude_font_metrics(style));
        self.metrics.insert(key, fm);
        fm
    }
}

impl TextShaper for DWriteText {
    fn cache_shaping(&self) -> bool {
        true
    }
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        self.shape_impl(text, style, false, false)
            .unwrap_or_else(|| {
                let mut c = rwg_layout::CrudeText;
                c.shape(text, style)
            })
    }
    #[cfg(feature = "bidi")]
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shape_impl(text, style, rtl, false).unwrap_or_else(|| {
            let mut c = rwg_layout::CrudeText;
            c.shape(text, style)
        })
    }
    #[cfg(feature = "bidi")]
    fn shape_override(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shape_impl(text, style, rtl, true).unwrap_or_else(|| {
            let mut c = rwg_layout::CrudeText;
            c.shape(text, style)
        })
    }
    #[cfg(feature = "bidi")]
    fn bidi_levels(&mut self, text: &str, rtl: Option<bool>) -> Vec<u8> {
        self.analyze_bidi(text, rtl)
            .unwrap_or_else(|| rwg_layout::bidi::crude_levels(text, rtl))
    }
}

#[cfg(feature = "bidi")]
impl DWriteText {
    /// UAX #9 by DirectWrite (`IDWriteTextAnalyzer::AnalyzeBidi`, ADR-0202):
    /// the resolved level of every byte of `text`.
    fn analyze_bidi(&mut self, text: &str, rtl: Option<bool>) -> Option<Vec<u8>> {
        let rtl = rtl
            .or_else(|| rwg_layout::bidi::first_strong(text))
            .unwrap_or(false);
        let analyzer = match &self.analyzer {
            Some(a) => a.clone(),
            None => {
                // SAFETY: plain factory call
                let a = unsafe { self.factory.CreateTextAnalyzer() }.ok()?;
                self.analyzer = Some(a.clone());
                a
            }
        };
        // isolates never get here: `rwg_layout::bidi::levels_isolated`
        // resolves them (the analyzer reads them as neutrals)
        let units: Vec<u16> = text.encode_utf16().collect();
        let n = units.len();
        let job = ComObject::new(BidiJob {
            text: units,
            locale: wide0("en-us"),
            rtl,
            levels: std::cell::RefCell::new(vec![u8::from(rtl); n]),
        });
        let source: IDWriteTextAnalysisSource = job.to_interface();
        let sink: IDWriteTextAnalysisSink = job.to_interface();
        // SAFETY: `source` / `sink` wrap `job`, which outlives this
        // synchronous call; DirectWrite reads the text it points at only
        // during it
        unsafe { analyzer.AnalyzeBidi(&source, 0, n as u32, &sink) }.ok()?;
        let units = job.levels.borrow();
        let mut out = Vec::with_capacity(text.len());
        let mut u = 0usize;
        for ch in text.chars() {
            let l = units.get(u).copied().unwrap_or(u8::from(rtl));
            out.extend(std::iter::repeat_n(l, ch.len_utf8()));
            u += ch.len_utf16();
        }
        Some(out)
    }
}

/// One paragraph handed to `AnalyzeBidi`: its text, and the levels the
/// analyzer resolves for each UTF-16 unit.
#[cfg(feature = "bidi")]
#[implement(IDWriteTextAnalysisSource, IDWriteTextAnalysisSink)]
struct BidiJob {
    text: Vec<u16>,
    /// NUL-terminated
    locale: Vec<u16>,
    rtl: bool,
    levels: std::cell::RefCell<Vec<u8>>,
}

#[cfg(feature = "bidi")]
impl IDWriteTextAnalysisSource_Impl for BidiJob_Impl {
    fn GetTextAtPosition(&self, pos: u32, text: *mut *mut u16, len: *mut u32) -> Result<()> {
        let pos = pos as usize;
        // SAFETY: DirectWrite passes writable out-pointers; the text they
        // point into lives in `self` for the analysis
        unsafe {
            if pos < self.text.len() {
                *text = self.text.as_ptr().add(pos).cast_mut();
                *len = (self.text.len() - pos) as u32;
            } else {
                *text = std::ptr::null_mut();
                *len = 0;
            }
        }
        Ok(())
    }
    fn GetTextBeforePosition(&self, pos: u32, text: *mut *mut u16, len: *mut u32) -> Result<()> {
        let pos = pos as usize;
        // SAFETY: as above
        unsafe {
            if pos > 0 && pos <= self.text.len() {
                *text = self.text.as_ptr().cast_mut();
                *len = pos as u32;
            } else {
                *text = std::ptr::null_mut();
                *len = 0;
            }
        }
        Ok(())
    }
    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        if self.rtl {
            DWRITE_READING_DIRECTION_RIGHT_TO_LEFT
        } else {
            DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
        }
    }
    fn GetLocaleName(&self, pos: u32, len: *mut u32, name: *mut *mut u16) -> Result<()> {
        // SAFETY: as above; the locale lives in `self`
        unsafe {
            *len = (self.text.len() as u32).saturating_sub(pos);
            *name = self.locale.as_ptr().cast_mut();
        }
        Ok(())
    }
    fn GetNumberSubstitution(
        &self,
        pos: u32,
        len: *mut u32,
        sub: OutRef<IDWriteNumberSubstitution>,
    ) -> Result<()> {
        // SAFETY: as above
        unsafe {
            *len = (self.text.len() as u32).saturating_sub(pos);
        }
        sub.write(None)
    }
}

#[cfg(feature = "bidi")]
impl IDWriteTextAnalysisSink_Impl for BidiJob_Impl {
    fn SetScriptAnalysis(
        &self,
        _pos: u32,
        _len: u32,
        _analysis: *const DWRITE_SCRIPT_ANALYSIS,
    ) -> Result<()> {
        Ok(())
    }
    fn SetLineBreakpoints(
        &self,
        _pos: u32,
        _len: u32,
        _breaks: *const DWRITE_LINE_BREAKPOINT,
    ) -> Result<()> {
        Ok(())
    }
    fn SetBidiLevel(&self, pos: u32, len: u32, _explicit: u8, resolved: u8) -> Result<()> {
        let mut levels = self.levels.borrow_mut();
        let end = (pos + len) as usize;
        if let Some(slot) = levels.get_mut(pos as usize..end.min(self.text.len())) {
            slot.fill(resolved);
        }
        Ok(())
    }
    fn SetNumberSubstitution(
        &self,
        _pos: u32,
        _len: u32,
        _sub: Ref<'_, IDWriteNumberSubstitution>,
    ) -> Result<()> {
        Ok(())
    }
}

impl TextMeasure for DWriteText {
    fn layout_cache_key(&self) -> Option<u64> {
        Some(self.layout_cache_key.get())
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        if text.is_empty() {
            return Size::new(0.0, style.line_height_px());
        }
        if text.trim().is_empty() {
            // `DWRITE_TEXT_METRICS::width` excludes *edge* whitespace, so a
            // whitespace-only run measures 0. Recover its real advance by
            // padding with a non-space glyph on each side and subtracting:
            // `("x" + ws + "x") - ("x" + "x")`. (The crude fallback used to
            // guess ~0.5 em here, which - since a run's fragment is re-shaped
            // whole at paint - left a visible gap before the *next* run.)
            let pad = self.measure_impl("x", style, None).w;
            let padded = format!("x{text}x");
            let with = self.measure_impl(&padded, style, None).w;
            let line_h = style.line_height_px();
            let w = (with - 2.0 * pad).max(0.0);
            return Size::new(
                if w > 0.0 {
                    w
                } else {
                    rwg_layout::crude_text_measure(text, style, avail).w
                },
                line_h,
            );
        }
        self.measure_impl(text, style, avail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwrite_measures_text() {
        let Ok(mut e) = DWriteText::new() else {
            eprintln!("DirectWrite not available; skipping");
            return;
        };
        let s = ComputedStyle::initial();
        let one = e.measure("hello", &s, None);
        let long = e.measure("hello hello hello hello", &s, None);
        assert!(long.w > one.w);
        assert!(one.h >= s.font_size);

        // wrapping reduces width, increases height
        let wrapped = e.measure(
            "the quick brown fox jumps over the lazy dog",
            &s,
            Some(60.0),
        );
        assert!(wrapped.w <= 61.0);
        assert!(wrapped.h > one.h);

        // min-content query (avail 0): ~= longest word, not the whole string,
        // not zero.
        let full = e.measure("short longestwordhere x", &s, None).w;
        let mc = e.measure("short longestwordhere x", &s, Some(0.0)).w;
        let longest_word = e.measure("longestwordhere", &s, None).w;
        assert!(mc > 1.0, "min-content collapsed to zero");
        assert!(mc < full, "min-content == full width");
        assert!((mc - longest_word).abs() < longest_word * 0.25);
    }

    #[test]
    fn font_metrics_are_plausible() {
        let Ok(mut e) = DWriteText::new() else {
            return;
        };
        let mut s = ComputedStyle::initial();
        s.font_size = 32.0;
        let fm = e.font_metrics(&s);
        assert!(fm.ascent > 0.0 && fm.descent > 0.0, "{fm:?}");
        assert!(fm.ascent > fm.descent, "ascent should dominate: {fm:?}");
        // a 32px font's line box is well within this range
        assert!(fm.line_height() > 20.0 && fm.line_height() < 80.0, "{fm:?}");
        // the face's own x-height and cap height, below the ascent
        assert!(0.0 < fm.x_height && fm.x_height < fm.cap_height, "{fm:?}");
        assert!(fm.cap_height < fm.ascent, "{fm:?}");
        // scales with font-size
        s.font_size = 16.0;
        assert!(e.font_metrics(&s).ascent < fm.ascent);
    }

    #[test]
    fn letter_spacing_widens_the_run() {
        let Ok(mut e) = DWriteText::new() else {
            return;
        };
        let mut s = ComputedStyle::initial();
        let base = e.measure("iiiiiiiiii", &s, None).w;
        s.inh_mut().letter_spacing = 5.0;
        let spaced = e.measure("iiiiiiiiii", &s, None).w;
        // 10 glyphs x 5px trailing ~ +50px (allow slack for the final glyph)
        assert!(
            spaced > base + 35.0,
            "letter-spacing not applied: {base} -> {spaced}"
        );
        // and min-content (per-word width) picks it up too
        s.inh_mut().letter_spacing = 0.0;
        let mc0 = e.measure("iiiiiiiiii word", &s, Some(0.0)).w;
        s.inh_mut().letter_spacing = 5.0;
        let mc1 = e.measure("iiiiiiiiii word", &s, Some(0.0)).w;
        assert!(mc1 > mc0 + 20.0, "letter-spacing missing from min-content");
    }

    #[test]
    fn line_height_scales_multiline_height() {
        let Ok(mut e) = DWriteText::new() else {
            return;
        };
        let text = "the quick brown fox jumps over the lazy dog again";
        let mut s = ComputedStyle::initial();
        s.font_size = 14.0;
        s.line_height =
            rwg_css::properties::LineHeight::Length(rwg_css::values::LengthValue::Dip(16.0));
        let h16 = e.measure(text, &s, Some(70.0)).h;
        s.line_height =
            rwg_css::properties::LineHeight::Length(rwg_css::values::LengthValue::Dip(32.0));
        let h32 = e.measure(text, &s, Some(70.0)).h;
        // same wrap (same width) -> same line count -> height scales with leading
        assert!(
            h32 > h16 * 1.7,
            "line-height not applied to metrics: {h16} -> {h32}"
        );
    }

    /// ADR-0202: DirectWrite's UAX #9 levels, per byte; a right-to-left
    /// piece's glyphs in visual order (its last character leftmost), its
    /// clusters still logical.
    #[cfg(feature = "bidi")]
    #[test]
    fn bidi_levels_and_right_to_left_glyphs() {
        let Ok(mut t) = DWriteText::new() else {
            eprintln!("DirectWrite not available; skipping");
            return;
        };
        let text = "ab \u{05D0}\u{05D1} 12";
        let lv = t.bidi_levels(text, Some(false));
        let per_char: Vec<u8> = text.char_indices().map(|(b, _)| lv[b]).collect();
        // a number after a Hebrew letter stays in its run (UAX #9 W7, I1)
        assert_eq!(per_char, [0, 0, 0, 1, 1, 1, 2, 2]);
        let rtl = t.bidi_levels("\u{05D0}\u{05D1} 12.", Some(true));
        assert_eq!(rtl[0], 1);
        assert_eq!(*rtl.last().unwrap(), 1, "a trailing period takes the base");
        assert!(rtl.contains(&2), "the number reads left to right");

        let s = ComputedStyle::initial();
        let hebrew = "\u{05D0}\u{05D1}\u{05D2}";
        let shaped = t.shape_dir(hebrew, &s, true);
        assert_eq!(shaped.clusters.len(), 3);
        assert!(shaped.clusters.windows(2).all(|w| w[0].start < w[1].start));
        let clusters: Vec<u32> = shaped
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter().map(|g| g.cluster))
            .collect();
        assert_eq!(clusters, [4, 2, 0], "visual order");
    }

    #[test]
    fn shape_captures_glyph_runs_that_sum_to_the_shaped_width() {
        let Ok(mut e) = DWriteText::new() else {
            eprintln!("DirectWrite not available; skipping");
            return;
        };
        let s = ComputedStyle::initial();
        let sh = e.shape("Hello world", &s);
        assert!(!sh.runs.is_empty(), "a real backend emits glyph runs");

        let glyphs: usize = sh.runs.iter().map(|r| r.glyphs.len()).sum();
        assert!(glyphs >= 9, "one glyph per Latin letter, got {glyphs}");

        let gw: f32 = sh
            .runs
            .iter()
            .flat_map(|r| &r.glyphs)
            .map(|g| g.advance)
            .sum();
        assert!(
            (gw - sh.width).abs() < 1.0,
            "glyph advances {gw} ~ shaped width {}",
            sh.width
        );

        // every glyph's cluster is a char boundary of the source string, in range
        for g in sh.runs.iter().flat_map(|r| &r.glyphs) {
            let c = g.cluster as usize;
            assert!(c < 11 && "Hello world".is_char_boundary(c), "cluster {c}");
        }
        // em size is the style's font size
        assert!((sh.runs[0].em - s.font_size).abs() < 0.01);
    }

    #[test]
    fn shape_of_an_emoji_falls_back_to_a_colour_font_run() {
        let Ok(mut e) = DWriteText::new() else {
            return;
        };
        let s = ComputedStyle::initial();
        let sh = e.shape("a\u{1F600}b", &s); // a 😀 b
        assert!(!sh.runs.is_empty());
        // the 'a' / 'b' run and the emoji run may use different faces
        let faces = sh.runs.len();
        let glyphs: usize = sh.runs.iter().map(|r| r.glyphs.len()).sum();
        assert!(
            glyphs >= 3,
            "a, emoji, b -> at least 3 glyphs, got {glyphs}"
        );
        assert!(faces >= 1);
        // a glyph anchored at the emoji's byte offset (1) exists
        assert!(
            sh.runs
                .iter()
                .flat_map(|r| &r.glyphs)
                .any(|g| g.cluster == 1),
            "a glyph maps to the emoji at byte 1"
        );
    }

    #[test]
    fn decorated_run_lays_out() {
        let Ok(mut e) = DWriteText::new() else {
            return;
        };
        let run = TextRun {
            text: "underlined".into(),
            font_family: "Segoe UI".into(),
            font_size: 16.0,
            font_weight: 400,
            italic: false,
            color: rwg_value::Color::BLACK,
            letter_spacing: 1.5,
            wrap_width: None,
            align: 0,
            line_height: 20.0,
            underline: true,
            line_through: true,
        };
        assert!(e.layout_run(&run, 200.0, 40.0).is_ok());
    }
}
