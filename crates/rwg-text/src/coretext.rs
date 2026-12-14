//! CoreText-backed text engine (macOS, `feature = "coretext"`, ADR-0242):
//! shaping, font fallback and line breaking are CoreText's; rwg reads back
//! cluster advances and glyph runs, as from DirectWrite (ADR-0039,
//! ADR-0040).
//!
//! * **Fonts** - a CSS family list resolves to a `CTFont` ([`font_for`]),
//!   cached by family / size / weight / slant. The renderer (`rwg-mac`)
//!   takes the same function, so a run is drawn in the font it was
//!   measured in.
//! * **Shaping** - one `CTLine` per run. Its glyph runs (`CTRun`) become
//!   [`GlyphRun`]s, the font of each (a fallback font included) the run's
//!   [`FontFace`]; clusters are the text's grapheme clusters, each as wide
//!   as the glyphs that came from it (a ligature's glyph counts for the
//!   cluster it starts).
//! * **Measuring** - a `CTTypesetter` breaks the text at the width given;
//!   the width is the widest line's, its trailing whitespace left out.
//! * **Bidi** - CoreText orders right-to-left runs; the resolved levels
//!   (`bidi_levels`), which CoreText doesn't expose, are UAX #9's by the
//!   `unicode-bidi` crate (ADR-0261).

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFIndex, CFNumber, CFRange, CFRetained, CFString, CFType,
    CGFloat, CGPoint, CGSize,
};
use objc2_core_graphics::CGGlyph;
#[cfg(feature = "bidi")]
use objc2_core_text::CTRunStatus;
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontSymbolicTraits, CTFontUIFontType, CTLine, CTParagraphStyle,
    CTParagraphStyleSetting, CTParagraphStyleSpecifier, CTRun, CTTypesetter, CTWritingDirection,
    kCTFontAttributeName, kCTFontFamilyNameAttribute, kCTFontSymbolicTrait, kCTFontTraitsAttribute,
    kCTFontWeightTrait, kCTFontWidthTrait, kCTKernAttributeName, kCTParagraphStyleAttributeName,
};
use rwg_css::properties::{ComputedStyle, FontStyle};
use rwg_geom::Size;
use rwg_gfx::{FontFace, Glyph, GlyphRun};
use rwg_layout::{Cluster, FontMetrics, FontMetricsProvider, Shaped, TextMeasure, TextShaper};
use unicode_segmentation::UnicodeSegmentation;

/// The first installed family of the CSS list `families`, at `size` px,
/// in the face CSS picks for `weight` and `italic` (CSS Fonts 4, section
/// 5.2; ADR-0260): the system font (any font of a `.` family, variable)
/// at that weight exactly; another family's nearest face - for 400-500
/// up to 500 first, below 400 the lighter ones first, above 500 the
/// heavier ones first - of normal width if it has one. `system-ui`,
/// `sans-serif`, `-apple-system` and a list with nothing installed take
/// the system UI font; `monospace` the user's fixed-pitch one.
pub fn font_for(families: &str, size: f64, weight: u16, italic: bool) -> CFRetained<CTFont> {
    let font = families
        .split(',')
        .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\''))
        .filter(|f| !f.is_empty())
        .find_map(|f| family(f, size))
        .unwrap_or_else(|| ui_font(CTFontUIFontType::System, size));
    if weight == 400 && !italic {
        return font;
    }
    // SAFETY: a live font
    let name = unsafe { font.family_name() }.to_string();
    let face = if name.starts_with('.') {
        Some(with_weight(&font, size, weight))
    } else {
        face_of(&name, size, weight, italic)
    };
    let font = face.unwrap_or(font);
    // SAFETY: a live font
    let has = unsafe { font.symbolic_traits() };
    let mut traits = CTFontSymbolicTraits::empty();
    if weight >= 600 && !has.contains(CTFontSymbolicTraits::TraitBold) && face_less(&name) {
        traits |= CTFontSymbolicTraits::TraitBold;
    }
    if italic && !has.contains(CTFontSymbolicTraits::TraitItalic) {
        traits |= CTFontSymbolicTraits::TraitItalic;
    }
    if traits.is_empty() {
        return font;
    }
    // SAFETY: a live font, a null matrix
    unsafe { font.copy_with_symbolic_traits(size, std::ptr::null(), traits, traits) }
        .unwrap_or(font)
}

/// A family CoreText lists no faces of (so no weight was picked): bold
/// is asked for by trait, as before ADR-0260.
fn face_less(family: &str) -> bool {
    faces(family).is_empty()
}

/// CoreText's weight trait (-1 .. 1) for a CSS weight, as AppKit's
/// `NSFontWeight` constants place them; between two, on the line.
const WEIGHTS: [(f64, f64); 9] = [
    (100.0, -0.8),
    (200.0, -0.6),
    (300.0, -0.4),
    (400.0, 0.0),
    (500.0, 0.23),
    (600.0, 0.3),
    (700.0, 0.4),
    (800.0, 0.56),
    (900.0, 0.62),
];

fn trait_of(css: u16) -> f64 {
    let w = (css as f64).clamp(100.0, 900.0);
    let i = WEIGHTS
        .iter()
        .position(|&(c, _)| c >= w)
        .unwrap_or(8)
        .max(1);
    let ((c0, t0), (c1, t1)) = (WEIGHTS[i - 1], WEIGHTS[i]);
    t0 + (t1 - t0) * (w - c0) / (c1 - c0)
}

fn css_of(t: f64) -> f64 {
    let t = t.clamp(-0.8, 0.62);
    let i = WEIGHTS
        .iter()
        .position(|&(_, x)| x >= t)
        .unwrap_or(8)
        .max(1);
    let ((c0, t0), (c1, t1)) = (WEIGHTS[i - 1], WEIGHTS[i]);
    c0 + (c1 - c0) * (t - t0) / (t1 - t0)
}

/// The system font (variable) at `weight`.
fn with_weight(font: &CTFont, size: f64, weight: u16) -> CFRetained<CTFont> {
    let w = CFNumber::new_f64(trait_of(weight));
    // SAFETY: CoreText's trait keys, a number for the weight
    let traits =
        unsafe { CFDictionary::from_slices(&[kCTFontWeightTrait], &[w.as_ref() as &CFType]) };
    // SAFETY: the traits key, a dictionary for it
    let attrs = unsafe {
        CFDictionary::from_slices(&[kCTFontTraitsAttribute], &[traits.as_ref() as &CFType])
    };
    // SAFETY: a live dictionary
    let desc = unsafe { CTFontDescriptor::with_attributes(attrs.as_opaque()) };
    // SAFETY: a live font and descriptor, a null matrix
    unsafe { font.copy_with_attributes(size, std::ptr::null(), Some(&desc)) }
}

/// One face of a family: its descriptor, CSS weight, width trait and
/// whether it's italic.
struct Face {
    desc: CFRetained<CTFontDescriptor>,
    weight: f64,
    width: f64,
    italic: bool,
}

/// The faces CoreText lists for `family`.
fn faces(family: &str) -> Vec<Face> {
    let name = CFString::from_str(family);
    // SAFETY: the family-name key, a string for it
    let attrs = unsafe {
        CFDictionary::from_slices(&[kCTFontFamilyNameAttribute], &[name.as_ref() as &CFType])
    };
    // SAFETY: a live dictionary
    let desc = unsafe { CTFontDescriptor::with_attributes(attrs.as_opaque()) };
    // SAFETY: a live descriptor, no mandatory attributes
    let Some(all) = (unsafe { desc.matching_font_descriptors(None) }) else {
        return Vec::new();
    };
    let number = |d: &CFDictionary, key: &CFString| -> Option<f64> {
        // SAFETY: a key of the traits dictionary; its values are numbers
        let v = unsafe { d.value((key as *const CFString).cast()) };
        // SAFETY: non-null, a CFNumber
        (!v.is_null())
            .then(|| unsafe { &*v.cast::<CFNumber>() }.as_f64())
            .flatten()
    };
    (0..all.len())
        .filter_map(|i| {
            // SAFETY: an index of the array; its values are descriptors
            let d = unsafe { all.value_at_index(i as CFIndex) }.cast::<CTFontDescriptor>();
            // SAFETY: non-null, a descriptor the array holds
            let d: CFRetained<CTFontDescriptor> =
                unsafe { CFRetained::retain(NonNull::new(d as *mut _)?) };
            // SAFETY: the traits attribute, a dictionary
            let t = unsafe { d.attribute(kCTFontTraitsAttribute) }?
                .downcast::<CFDictionary>()
                .ok()?;
            // SAFETY: constants CoreText exports
            let keys = unsafe { (kCTFontSymbolicTrait, kCTFontWeightTrait, kCTFontWidthTrait) };
            let symbolic = number(&t, keys.0).unwrap_or(0.0) as u32;
            Some(Face {
                weight: css_of(number(&t, keys.1).unwrap_or(0.0)),
                width: number(&t, keys.2).unwrap_or(0.0),
                italic: symbolic & CTFontSymbolicTraits::TraitItalic.0 != 0,
                desc: d,
            })
        })
        .collect()
}

/// The face of `family` CSS's font matching picks for `weight` and
/// `italic`: the slant first, then the width nearest normal, then the
/// weight (CSS Fonts 4, section 5.2).
fn face_of(family: &str, size: f64, weight: u16, italic: bool) -> Option<CFRetained<CTFont>> {
    let mut faces = faces(family);
    if faces.iter().any(|f| f.italic == italic) {
        faces.retain(|f| f.italic == italic);
    }
    let width = faces
        .iter()
        .map(|f| f.width.abs())
        .fold(f64::INFINITY, f64::min);
    faces.retain(|f| f.width.abs() <= width + 1e-6);
    let i = pick_weight(faces.iter().map(|f| f.weight), weight as f64)?;
    // SAFETY: a live descriptor, a null matrix
    Some(unsafe { CTFont::with_font_descriptor(&faces[i].desc, size, std::ptr::null()) })
}

/// Which of `weights` CSS picks for `want`: for 400 to 500, those from
/// `want` up to 500 (nearest first), then lighter, then heavier; below
/// 400, lighter (or equal) first, then heavier; above 500, heavier (or
/// equal) first, then lighter.
fn pick_weight(weights: impl Iterator<Item = f64>, want: f64) -> Option<usize> {
    let rank = |w: f64| -> (u8, f64) {
        let d = (w - want).abs();
        if (400.0..=500.0).contains(&want) {
            if w >= want && w <= 500.0 {
                (0, d)
            } else if w < want {
                (1, d)
            } else {
                (2, d)
            }
        } else if want < 400.0 {
            if w <= want { (0, d) } else { (1, d) }
        } else if w >= want {
            (0, d)
        } else {
            (1, d)
        }
    };
    weights
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            rank(*a)
                .partial_cmp(&rank(*b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

/// One CSS family, if it's a generic one or installed.
fn family(name: &str, size: f64) -> Option<CFRetained<CTFont>> {
    match name.to_ascii_lowercase().as_str() {
        "system-ui" | "sans-serif" | "-apple-system" | "ui-sans-serif" | "ui-rounded" => {
            Some(ui_font(CTFontUIFontType::System, size))
        }
        "monospace" | "ui-monospace" => Some(ui_font(CTFontUIFontType::UserFixedPitch, size)),
        "serif" | "ui-serif" => family("Times New Roman", size),
        _ => {
            let n = CFString::from_str(name);
            // SAFETY: a live string, a null matrix
            let font = unsafe { CTFont::with_name(&n, size, std::ptr::null()) };
            // CoreText substitutes a family it doesn't have: only a match
            // counts, so the list goes on to the next one
            // SAFETY: a live font
            let got = unsafe { font.family_name() }.to_string();
            got.eq_ignore_ascii_case(name).then_some(font)
        }
    }
}

fn ui_font(kind: CTFontUIFontType, size: f64) -> CFRetained<CTFont> {
    // SAFETY: a UI font type and no language
    unsafe { CTFont::new_ui_font_for_language(kind, size, None) }.unwrap_or_else(|| {
        let n = CFString::from_static_str("Helvetica");
        // SAFETY: a live string, a null matrix
        unsafe { CTFont::with_name(&n, size, std::ptr::null()) }
    })
}

/// What picks a font: the family list, size, weight and slant.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FontKey {
    families: Arc<str>,
    size_bits: u32,
    weight: u16,
    italic: bool,
}

impl FontKey {
    fn of(style: &ComputedStyle) -> Self {
        FontKey {
            families: Arc::from(&*style.font_family),
            size_bits: style.font_size.max(1.0).to_bits(),
            weight: style.font_weight,
            italic: matches!(style.font_style, FontStyle::Italic | FontStyle::Oblique),
        }
    }
}

/// A CoreText text engine. Lives on the UI thread with the rest of the
/// engine.
#[derive(Default)]
pub struct CoreTextText {
    layout_cache_key: rwg_layout::TextCacheKey,
    fonts: HashMap<FontKey, CFRetained<CTFont>>,
    metrics: HashMap<FontKey, FontMetrics>,
    /// runs shaped already: a relayout (an animated width, every frame)
    /// shapes the same text again (ADR-0250)
    shaped: HashMap<ShapeKey, Shaped>,
}

/// What a shaped run depends on: its font, letter-spacing, direction,
/// override, and the text.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ShapeKey {
    font: FontKey,
    spacing_bits: u32,
    rtl: bool,
    force: bool,
    text: Box<str>,
}

/// Shaped runs kept, at most; all dropped past it.
const SHAPED_MAX: usize = 4096;

impl CoreTextText {
    pub fn new() -> Self {
        Self::default()
    }

    fn font(&mut self, style: &ComputedStyle) -> CFRetained<CTFont> {
        let key = FontKey::of(style);
        if let Some(f) = self.fonts.get(&key) {
            return f.clone();
        }
        let f = font_for(
            &style.font_family,
            style.font_size.max(1.0) as f64,
            style.font_weight,
            matches!(style.font_style, FontStyle::Italic | FontStyle::Oblique),
        );
        if self.fonts.len() >= 256 {
            self.fonts.clear();
        }
        self.fonts.insert(key, f.clone());
        f
    }

    /// `text` in `style`'s font as an attributed string: letter-spacing as
    /// kerning, a right-to-left paragraph when `rtl`.
    fn attributed(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        rtl: bool,
    ) -> Option<CFRetained<CFAttributedString>> {
        let font = self.font(style);
        let s = CFString::from_str(text);
        let spacing = style.inh().letter_spacing;
        let kern = CFNumber::new_cgfloat(spacing as CGFloat);
        let direction = CTWritingDirection::RightToLeft;
        let setting = CTParagraphStyleSetting {
            spec: CTParagraphStyleSpecifier::BaseWritingDirection,
            valueSize: std::mem::size_of::<CTWritingDirection>(),
            value: NonNull::from(&direction).cast::<c_void>(),
        };
        // SAFETY: one setting whose value lives for the call
        let paragraph = unsafe { CTParagraphStyle::new(&setting, 1) };
        // SAFETY: CoreText's attribute names; values of the types they take
        let attrs = unsafe {
            let mut keys: Vec<&CFString> = vec![kCTFontAttributeName];
            let mut values: Vec<&CFType> = vec![font.as_ref()];
            if spacing != 0.0 {
                keys.push(kCTKernAttributeName);
                values.push(kern.as_ref());
            }
            if rtl {
                keys.push(kCTParagraphStyleAttributeName);
                values.push(paragraph.as_ref());
            }
            CFDictionary::from_slices(&keys, &values)
        };
        // SAFETY: a live string and dictionary
        unsafe { CFAttributedString::new(None, Some(&s), Some(attrs.as_opaque())) }
    }

    fn metrics_impl(&mut self, style: &ComputedStyle) -> FontMetrics {
        let font = self.font(style);
        // SAFETY: plain queries on a live font
        let (ascent, descent, leading, x, cap) = unsafe {
            (
                font.ascent(),
                font.descent(),
                font.leading(),
                font.x_height(),
                font.cap_height(),
            )
        };
        let crude = rwg_layout::crude_font_metrics(style);
        let pos = |v: f64, or: f32| if v > 0.0 { v as f32 } else { or };
        // the leading folds into the descent, as DirectWrite's line height
        // does on Windows: line-box maths reads ascent + descent
        FontMetrics {
            ascent: pos(ascent, crude.ascent),
            descent: (descent + leading.max(0.0)).max(0.0) as f32,
            line_gap: 0.0,
            x_height: pos(x, crude.x_height),
            cap_height: pos(cap, crude.cap_height),
        }
    }

    /// Shape one styled run (ADR-0039): one unwrapped line. `force` reads
    /// every character in the run's direction (`unicode-bidi:
    /// bidi-override`): the text goes between LRO / RLO and PDF, whose own
    /// clusters are left out. A run shaped before comes from the cache.
    fn shape_impl(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        rtl: bool,
        force: bool,
    ) -> Option<Shaped> {
        let key = ShapeKey {
            font: FontKey::of(style),
            spacing_bits: style.inh().letter_spacing.to_bits(),
            rtl,
            force,
            text: text.into(),
        };
        if let Some(s) = self.shaped.get(&key) {
            return Some(s.clone());
        }
        let s = self.shape_uncached(text, style, rtl, force)?;
        if self.shaped.len() >= SHAPED_MAX {
            self.shaped.clear();
        }
        self.shaped.insert(key, s.clone());
        Some(s)
    }

    fn shape_uncached(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        rtl: bool,
        force: bool,
    ) -> Option<Shaped> {
        let fm = self.font_metrics(style);
        let mut shaped = Shaped {
            text_len: text.len() as u32,
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            ..Default::default()
        };
        if text.is_empty() {
            return Some(shaped);
        }
        // the shaped string, and where `text` starts in it (UTF-16 units)
        let (full, pre) = if force {
            let (open, close) = if rtl {
                ('\u{202E}', '\u{202C}')
            } else {
                ('\u{202D}', '\u{202C}')
            };
            (format!("{open}{text}{close}"), 1usize)
        } else {
            (text.to_string(), 0)
        };
        let attributed = self.attributed(&full, style, rtl)?;
        // SAFETY: a live attributed string
        let line = unsafe { CTLine::with_attributed_string(&attributed) };

        // UTF-16 unit of `text` -> its byte, and the grapheme clusters
        let units: Vec<u32> = utf16_to_bytes(text);
        let starts: Vec<usize> = text.grapheme_indices(true).map(|(b, _)| b).collect();
        // the cluster a byte is in
        let cluster_of = |byte: u32| -> usize {
            match starts.binary_search(&(byte as usize)) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            }
        };
        let mut advance = vec![0.0f32; starts.len()];
        // each cluster's leftmost glyph and its direction, for bidi
        #[cfg(feature = "bidi")]
        let mut left = vec![f32::INFINITY; starts.len()];
        #[cfg(feature = "bidi")]
        let mut is_rtl = vec![false; starts.len()];

        // SAFETY: a live line; its runs are `CTRun`s
        let runs = unsafe { line.glyph_runs() };
        let mut out: Vec<(f64, GlyphRun)> = Vec::new();
        for i in 0..runs.count() {
            // SAFETY: an index below the count; the array holds `CTRun`s
            // and outlives the borrow
            let run: &CTRun = unsafe { &*(runs.value_at_index(i) as *const CTRun) };
            // SAFETY: plain queries on a live run, into buffers of its
            // glyph count
            let (n, glyphs, at, adv, idx, font) = unsafe {
                let n = run.glyph_count().max(0) as usize;
                let mut glyphs = vec![0 as CGGlyph; n];
                let mut at = vec![CGPoint::new(0.0, 0.0); n];
                let mut adv = vec![CGSize::new(0.0, 0.0); n];
                let mut idx = vec![0 as CFIndex; n];
                if n > 0 {
                    let all = CFRange::new(0, 0);
                    run.glyphs(all, NonNull::new_unchecked(glyphs.as_mut_ptr()));
                    run.positions(all, NonNull::new_unchecked(at.as_mut_ptr()));
                    run.advances(all, NonNull::new_unchecked(adv.as_mut_ptr()));
                    run.string_indices(all, NonNull::new_unchecked(idx.as_mut_ptr()));
                }
                let key: &CFString = kCTFontAttributeName;
                let f = run
                    .attributes()
                    .value(key as *const CFString as *const c_void)
                    as *const CTFont;
                let font = (!f.is_null())
                    .then(|| CFRetained::retain(NonNull::new_unchecked(f as *mut CTFont)));
                (n, glyphs, at, adv, idx, font)
            };
            #[cfg(feature = "bidi")]
            // SAFETY: a live run; this queries its direction.
            let run_rtl = unsafe { run.status() }.contains(CTRunStatus::RightToLeft);
            let mut glyph_list = Vec::with_capacity(n);
            // left to right, as a glyph run is drawn: a right-to-left run's
            // glyphs may come in reading order
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by(|&a, &b| at[a].x.total_cmp(&at[b].x));
            let mut pen = order.first().map_or(0.0, |&g| at[g].x);
            let start_x = pen;
            for g in order {
                let unit = (idx[g].max(0) as usize).checked_sub(pre);
                // a control's own glyph (the override marks): skipped
                let Some(byte) = unit.and_then(|u| units.get(u).copied()) else {
                    pen += adv[g].width;
                    continue;
                };
                let c = cluster_of(byte);
                let a = adv[g].width as f32;
                advance[c] += a;
                #[cfg(feature = "bidi")]
                {
                    left[c] = left[c].min(at[g].x as f32);
                    is_rtl[c] = run_rtl;
                }
                glyph_list.push(Glyph {
                    id: glyphs[g],
                    advance: a,
                    dx: (at[g].x - pen) as f32,
                    // up, as the run's own y is
                    dy: at[g].y as f32,
                    cluster: starts[c] as u32,
                });
                pen += adv[g].width;
            }
            if let Some(font) = font
                && !glyph_list.is_empty()
            {
                // SAFETY: a live font
                let em = unsafe { font.size() } as f32;
                // `FontFace` is an `Arc` for cheap clones on the UI thread,
                // never sent to another; a `CTFont` is immutable anyway
                #[allow(clippy::arc_with_non_send_sync)]
                let face = FontFace(Arc::new(font));
                out.push((
                    start_x,
                    GlyphRun {
                        face,
                        em,
                        glyphs: glyph_list,
                    },
                ));
            }
        }
        // glyph runs left to right, wherever CoreText listed them
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        shaped.runs = out.into_iter().map(|(_, r)| r).collect();
        shaped.clusters = starts
            .iter()
            .zip(&advance)
            .map(|(&s, &a)| Cluster {
                start: s as u32,
                advance: a.max(0.0),
            })
            .collect();
        shaped.width = shaped.clusters.iter().map(|c| c.advance).sum();
        // where each cluster is drawn, for bidi text (ADR-0202 stage 3)
        #[cfg(feature = "bidi")]
        if is_rtl.iter().any(|&r| r) {
            let min = left
                .iter()
                .copied()
                .filter(|v| v.is_finite())
                .fold(f32::INFINITY, f32::min);
            let mut pen = 0.0;
            let visual: Vec<rwg_layout::VisualCluster> = left
                .iter()
                .zip(&is_rtl)
                .zip(&advance)
                .map(|((&l, &r), &a)| {
                    // a cluster with no glyph of its own sits where the
                    // previous one ended
                    let x = if l.is_finite() { l - min } else { pen };
                    pen = x + a;
                    rwg_layout::VisualCluster { left: x, rtl: r }
                })
                .collect();
            shaped.visual = rwg_layout::VisualMap::boxed(visual);
        }
        Some(shaped)
    }

    /// The width of `text` on one line, its trailing whitespace left out.
    fn line_width(&mut self, text: &str, style: &ComputedStyle) -> f32 {
        let Some(a) = self.attributed(text, style, false) else {
            return 0.0;
        };
        // SAFETY: a live attributed string and line
        unsafe {
            let line = CTLine::with_attributed_string(&a);
            let w = line.typographic_bounds(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            (w - line.trailing_whitespace_width()).max(0.0) as f32
        }
    }

    fn measure_impl(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        let line_h = style.line_height_px();
        // min-content: the widest unbroken word
        if matches!(avail, Some(v) if v <= 0.0) {
            let widest = text
                .split_whitespace()
                .map(|w| self.line_width(w, style))
                .fold(0.0f32, f32::max);
            return Size::new(widest, line_h);
        }
        let Some(width) = avail else {
            return Size::new(self.line_width(text, style), line_h);
        };
        let Some(a) = self.attributed(text, style, false) else {
            return rwg_layout::crude_text_measure(text, style, avail);
        };
        // SAFETY: a live attributed string; the typesetter's lines are
        // asked for inside its length
        unsafe {
            let ts = CTTypesetter::with_attributed_string(&a);
            let len = a.length();
            let (mut start, mut lines, mut widest) = (0 as CFIndex, 0u32, 0.0f64);
            while start < len {
                let n = ts.suggest_line_break(start, width as f64).max(1);
                let line = ts.line(CFRange::new(start, n));
                let w = line.typographic_bounds(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) - line.trailing_whitespace_width();
                widest = widest.max(w);
                lines += 1;
                start += n;
            }
            Size::new(widest.max(0.0) as f32, line_h * lines.max(1) as f32)
        }
    }
}

/// UTF-16 offset -> UTF-8 byte offset, for every code unit of `text` (a
/// surrogate pair's two units both map to the scalar's start).
fn utf16_to_bytes(text: &str) -> Vec<u32> {
    let mut out = Vec::with_capacity(text.len());
    for (b, ch) in text.char_indices() {
        for _ in 0..ch.len_utf16() {
            out.push(b as u32);
        }
    }
    out
}

impl FontMetricsProvider for CoreTextText {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        let key = FontKey::of(style);
        if let Some(&m) = self.metrics.get(&key) {
            return m;
        }
        let m = self.metrics_impl(style);
        if self.metrics.len() >= 256 {
            self.metrics.clear();
        }
        self.metrics.insert(key, m);
        m
    }
}

impl TextShaper for CoreTextText {
    fn cache_shaping(&self) -> bool {
        true
    }
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        self.shape_impl(text, style, false, false)
            .unwrap_or_else(|| rwg_layout::CrudeText.shape(text, style))
    }
    #[cfg(feature = "bidi")]
    fn shape_dir(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shape_impl(text, style, rtl, false)
            .unwrap_or_else(|| rwg_layout::CrudeText.shape(text, style))
    }
    #[cfg(feature = "bidi")]
    fn shape_override(&mut self, text: &str, style: &ComputedStyle, rtl: bool) -> Shaped {
        self.shape_impl(text, style, rtl, true)
            .unwrap_or_else(|| rwg_layout::CrudeText.shape(text, style))
    }
    /// UAX #9 by the `unicode-bidi` crate: CoreText orders runs but tells
    /// no levels (ADR-0261). Isolates don't get here, as with DirectWrite:
    /// `rwg_layout::bidi::levels_isolated` resolves them.
    #[cfg(feature = "bidi")]
    fn bidi_levels(&mut self, text: &str, rtl: Option<bool>) -> Vec<u8> {
        let rtl = rtl
            .or_else(|| rwg_layout::bidi::first_strong(text))
            .unwrap_or(false);
        let base = if rtl {
            unicode_bidi::Level::rtl()
        } else {
            unicode_bidi::Level::ltr()
        };
        unicode_bidi::BidiInfo::new(text, Some(base))
            .levels
            .iter()
            .map(|l| l.number())
            .collect()
    }
}

impl TextMeasure for CoreTextText {
    fn layout_cache_key(&self) -> Option<u64> {
        Some(self.layout_cache_key.get())
    }
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        let line_h = style.line_height_px();
        if text.is_empty() {
            return Size::new(0.0, line_h);
        }
        // hard breaks first (`white-space: pre*`)
        if text.contains('\n') {
            let (mut w, mut h) = (0.0f32, 0.0f32);
            for seg in text.split('\n') {
                let s = self.measure(seg, style, avail);
                w = w.max(s.w);
                h += s.h;
            }
            return Size::new(w, h);
        }
        if text.trim().is_empty() {
            // whitespace only: its real advance, which a line's width leaves
            // out as trailing
            let w = self.shape(text, style).width;
            return Size::new(w, line_h);
        }
        self.measure_impl(text, style, avail)
    }
}

#[cfg(test)]
mod tests;
