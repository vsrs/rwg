#![cfg(target_os = "linux")]
//! Shared HarfBuzz layout and FreeType glyph rasterization for an rwg document.
use rwg_css::properties::{ComputedStyle, FontStyle};
use rwg_geom::Size;
use rwg_gfx::{FontFace, Glyph, GlyphRun, TextRun};
use rwg_gl::{Bitmap, Fonts};
use rwg_layout::{
    Cluster, CrudeText, FontMetrics, FontMetricsProvider, Shaped, TextCacheKey, TextMeasure,
    TextShaper,
};
use std::ffi::{CString, c_char, c_void};
use std::ptr::NonNull;
use std::sync::Arc;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Item {
    id: u32,
    cluster: u32,
    advance: i32,
    dx: i32,
    dy: i32,
}
unsafe extern "C" {
    fn rw_add_fonts(dir: *const c_char);
    fn rw_script(cp: u32) -> u32;
    fn rw_has(f: *mut c_void, cp: u32) -> i32;
    fn rw_open(
        family: *const c_char,
        path: *const c_char,
        weight: i32,
        italic: i32,
        cp: u32,
    ) -> *mut c_void;
    fn rw_close(f: *mut c_void);
    fn rw_metrics(f: *mut c_void, out: *mut f32);
    fn rw_shape(f: *mut c_void, px: i32, text: *const u8, len: i32, rtl: i32) -> u32;
    fn rw_items(f: *mut c_void, items: *mut Item, count: u32);
    fn rw_bitmap(f: *mut c_void, px: i32, id: u32, out: *mut i32) -> *const u8;
}

struct Face {
    family: String,
    weight: u16,
    italic: bool,
    // Zero for a primary face. Fontconfig returns a best match even when
    // no font covers the requested code point. Remember that result too.
    requested: u32,
    ptr: NonNull<c_void>,
    metrics: [f32; 5],
}
impl Drop for Face {
    fn drop(&mut self) {
        // SAFETY: the last shared handle owns the native face.
        unsafe { rw_close(self.ptr.as_ptr()) }
    }
}
fn face(handle: &FontFace) -> &Face {
    handle.0.downcast_ref::<Face>().expect("Linux font face")
}
fn size64(px: f32) -> i32 {
    (px * 64.).round().clamp(1., 65536.) as i32
}

#[derive(Default)]
pub struct Text {
    faces: Vec<FontFace>,
    items: Vec<Item>,
    key: TextCacheKey,
}
impl Text {
    fn resolve(&mut self, family: &str, weight: u16, italic: bool) -> FontFace {
        self.lookup(family, weight, italic, 0)
    }
    fn lookup(&mut self, family: &str, weight: u16, italic: bool, cp: u32) -> FontFace {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            if let Some(dir) = std::env::var_os("RWG_FONT_DIR")
                .and_then(|d| CString::new(d.as_encoded_bytes()).ok())
            {
                // SAFETY: Fontconfig reads the valid path during this call.
                unsafe { rw_add_fonts(dir.as_ptr()) }
            }
        });
        if let Some(font) = self.faces.iter().find(|font| {
            let entry = face(font);
            entry.family == family
                && entry.weight == weight
                && entry.italic == italic
                && (entry.requested == cp || (cp != 0 && has(font, cp)))
        }) {
            return font.clone();
        }
        // Build the Fontconfig list only on a cache miss. Never interpret
        // CSS family names as Fontconfig pattern syntax.
        let mut names = Vec::new();
        let mut families = rwg_text::font_families(family)
            .filter(|s| !s.is_empty() && !s.contains('\0'))
            .peekable();
        let name = families.peek().copied().unwrap_or("");
        for item in families {
            let item = match item {
                "ui-monospace" => "monospace",
                "ui-serif" => "serif",
                "ui-sans-serif" | "ui-rounded" => "sans-serif",
                other => other,
            };
            names.extend_from_slice(item.as_bytes());
            names.push(0);
        }
        names.push(0);
        let path = std::env::var_os("RWG_GL_SEGOE_DIR")
            .filter(|p| {
                cp == 0
                    && !p.is_empty()
                    && !italic
                    && matches!(name, "Segoe UI" | "system-ui" | "sans-serif" | "")
            })
            .and_then(|dir| {
                let p = std::path::PathBuf::from(dir).join(if weight >= 700 {
                    "segoeuib.ttf"
                } else if weight >= 600 {
                    "seguisb.ttf"
                } else {
                    "segoeui.ttf"
                });
                CString::new(p.as_os_str().as_encoded_bytes()).ok()
            });
        // SAFETY: both strings live through the call. The face is confined to this thread.
        let ptr = NonNull::new(unsafe {
            rw_open(
                names.as_ptr().cast(),
                path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
                weight as _,
                italic as _,
                cp,
            )
        })
        .expect("install a scalable Linux font or check RWG_GL_SEGOE_DIR");
        let mut metrics = [0.; 5];
        // SAFETY: writable five-element output and live face.
        unsafe { rw_metrics(ptr.as_ptr(), metrics.as_mut_ptr()) }
        // rwg-gfx uses Arc<dyn Any> for UI-thread-only native font handles.
        #[allow(clippy::arc_with_non_send_sync)]
        let f = FontFace(Arc::new(Face {
            ptr,
            metrics,
            family: family.to_owned(),
            weight,
            italic,
            requested: cp,
        }));
        if self.faces.len() >= 64 {
            self.faces.remove(0);
        }
        self.faces.push(f.clone());
        f
    }
    fn styled(&mut self, s: &ComputedStyle) -> FontFace {
        self.resolve(
            &s.font_family,
            s.font_weight,
            matches!(s.font_style, FontStyle::Italic | FontStyle::Oblique),
        )
    }
    fn runs(
        &mut self,
        text: &str,
        handle: FontFace,
        em: f32,
        spacing: f32,
        rtl: bool,
    ) -> Vec<GlyphRun> {
        use unicode_segmentation::UnicodeSegmentation;
        if text.is_ascii() {
            return vec![self.run(text, handle, em, spacing, rtl)];
        }
        // Keep combining marks, flags and ZWJ sequences with their base.
        // Neighbouring clusters in the same face must be shaped together.
        let mut segments: Vec<(usize, FontFace)> = Vec::new();
        let primary = face(&handle);
        let mut script = 0;
        for (start, g) in text.grapheme_indices(true) {
            let ch = g.chars().next().unwrap();
            let first = ch as u32;
            // Preserve the original bytes and cluster offsets for HarfBuzz.
            // Layout controls need no glyph, just as on the ASCII fast path.
            let selected = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
                handle.clone()
            } else if (0x1f000..=0x1faff).contains(&first) || g.contains('\u{fe0f}') {
                self.lookup("Noto Color Emoji", 400, false, first)
            } else if !has(&handle, first) {
                self.lookup(&primary.family, primary.weight, primary.italic, first)
            } else {
                handle.clone()
            };
            // HarfBuzz guesses a single script per buffer. Split even
            // when two scripts share the same face. Common punctuation
            // stays with the current run. Direction comes from layout.
            // SAFETY: HarfBuzz reads only this Unicode scalar.
            let current = unsafe { rw_script(first) };
            if segments.last().is_none_or(|(_, f)| *f != selected)
                || (current != 0 && script != 0 && script != current)
            {
                segments.push((start, selected));
                script = current;
            } else if current != 0 {
                script = current;
            }
        }
        let mut runs = Vec::with_capacity(segments.len());
        for (i, (start, f)) in segments.iter().enumerate() {
            let end = segments.get(i + 1).map_or(text.len(), |s| s.0);
            let mut run = self.run(&text[*start..end], f.clone(), em, spacing, rtl);
            for g in &mut run.glyphs {
                g.cluster += *start as u32
            }
            runs.push(run)
        }
        if rtl {
            runs.reverse()
        }
        runs
    }
    fn run(&mut self, text: &str, handle: FontFace, em: f32, spacing: f32, rtl: bool) -> GlyphRun {
        let f = face(&handle).ptr.as_ptr();
        // SAFETY: the buffer receives exactly the count returned by the same
        // face. No intervening operations can change its shaping buffer.
        unsafe {
            let count = rw_shape(
                f,
                size64(em),
                text.as_ptr(),
                i32::try_from(text.len()).expect("text length"),
                rtl as _,
            );
            self.items.resize(count as usize, Item::default());
            rw_items(f, self.items.as_mut_ptr(), count);
        }
        let glyphs = self
            .items
            .iter()
            .enumerate()
            .map(|(i, g)| Glyph {
                id: g.id as u16,
                cluster: g.cluster,
                dx: g.dx as f32 / 64.,
                dy: g.dy as f32 / 64.,
                advance: g.advance as f32 / 64.
                    + if self.items.get(i + 1).is_none_or(|n| n.cluster != g.cluster) {
                        spacing
                    } else {
                        0.
                    },
            })
            .collect();
        GlyphRun {
            face: handle,
            em,
            glyphs,
        }
    }
}
impl FontMetricsProvider for Text {
    fn font_metrics(&mut self, s: &ComputedStyle) -> FontMetrics {
        let [ascent, descent, line_gap, x_height, cap_height] =
            face(&self.styled(s)).metrics.map(|x| x * s.font_size);
        FontMetrics {
            ascent,
            descent,
            line_gap,
            x_height,
            cap_height,
        }
    }
}
impl TextShaper for Text {
    fn cache_shaping(&self) -> bool {
        true
    }
    fn shape(&mut self, text: &str, s: &ComputedStyle) -> Shaped {
        self.shape_dir(text, s, false)
    }
    fn shape_dir(&mut self, text: &str, s: &ComputedStyle, rtl: bool) -> Shaped {
        let handle = self.styled(s);
        let runs = self.runs(text, handle, s.font_size, s.inh().letter_spacing, rtl);
        let m = self.font_metrics(s);
        let mut shaped = CrudeText.shape("", s);
        shaped.text_len = text.len() as u32;
        shaped.ascent = m.ascent;
        shaped.descent = m.descent;
        shaped.line_gap = m.line_gap;
        for g in runs.iter().flat_map(|run| &run.glyphs) {
            if let Some(c) = shaped.clusters.last_mut().filter(|c| c.start == g.cluster) {
                c.advance += g.advance
            } else {
                shaped.clusters.push(Cluster {
                    start: g.cluster,
                    advance: g.advance,
                })
            }
        }
        if rtl {
            shaped.clusters.reverse()
        }
        shaped.width = runs.iter().map(GlyphRun::width).sum();
        if !text.is_empty() {
            shaped.runs = runs
        }
        shaped
    }
}
impl TextMeasure for Text {
    fn layout_cache_key(&self) -> Option<u64> {
        Some(self.key.get())
    }
    fn measure(&mut self, text: &str, s: &ComputedStyle, avail: Option<f32>) -> Size {
        let mut w = 0f32;
        let mut lines = 0;
        for part in text.split('\n') {
            let shaped = self.shape(part, s);
            let mut line = 0.;
            lines += 1;
            for cluster in shaped.clusters {
                if line > 0. && avail.is_some_and(|a| line + cluster.advance > a) {
                    lines += 1;
                    line = 0.;
                }
                line += cluster.advance;
                w = w.max(line);
            }
        }
        Size::new(w, lines as f32 * s.line_height_px())
    }
}
impl Fonts for Text {
    fn shape_run(&mut self, r: &TextRun) -> (f32, Vec<GlyphRun>) {
        let f = self.resolve(&r.font_family, r.font_weight, r.italic);
        (
            face(&f).metrics[0] * r.font_size,
            self.runs(&r.text, f, r.font_size, r.letter_spacing, false),
        )
    }
    fn rasterize(&mut self, handle: &FontFace, id: u16, px: f32) -> Result<Bitmap, String> {
        let mut info = [0; 7];
        // SAFETY: the bitmap is borrowed until the next FreeType call. Copy
        // its rows immediately, respecting pitch and ignoring padding.
        unsafe {
            let p = rw_bitmap(
                face(handle).ptr.as_ptr(),
                size64(px),
                id.into(),
                info.as_mut_ptr(),
            );
            if p.is_null() {
                return Err(format!("cannot rasterize glyph {id}"));
            }
            let [left, top, w, h, pitch, channels, ppem64] = info;
            let mut data = Vec::with_capacity((w * h * channels) as usize);
            for row in 0..h {
                data.extend_from_slice(std::slice::from_raw_parts(
                    p.add((row * pitch) as usize),
                    (w * channels) as usize,
                ));
            }
            if channels == 4 {
                for p in data.as_chunks_mut::<4>().0 {
                    p.swap(0, 2)
                }
            }
            Ok(Bitmap {
                color: channels == 4,
                ratio: size64(px) as f32 / ppem64 as f32,
                left,
                top,
                w,
                h,
                data,
            })
        }
    }
}

fn has(f: &FontFace, cp: u32) -> bool {
    // SAFETY: a retained font handle keeps the FT face alive.
    unsafe { rw_has(face(f).ptr.as_ptr(), cp) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaping_tracks_size_across_labels_and_bitmap_requests() {
        let mut text = Text::default();
        let mut s = ComputedStyle::initial();
        s.font_size = 13.25;
        let label = "AV office 132";
        let small = text.shape(label, &s);
        let run = &small.runs[0];
        let id = run.glyphs[0].id;
        let bitmap = text.rasterize(&run.face, id, 29.).unwrap();
        assert_eq!(text.shape(label, &s), small);
        text.shape("ffi 123", &s);
        assert_eq!(text.shape(label, &s), small);
        s.font_size = 22.;
        let large = text.shape(label, &s);
        assert!(large.width > small.width);
        assert_eq!(text.shape(label, &s), large);
        // A bitmap request restores the small FT size while HarfBuzz
        // still describes the large one.
        text.rasterize(&run.face, id, 13.25).unwrap();
        s.font_size = 13.25;
        assert_eq!(text.shape(label, &s), small);
        assert_eq!(
            text.rasterize(&run.face, id, 29.).unwrap().data,
            bitmap.data
        );
    }

    #[test]
    fn missing_family_falls_through_and_mixed_scripts_keep_byte_offsets() {
        let mut t = Text::default();
        let mut s = ComputedStyle::initial();
        s.font_family = "'Missing, rwg Test', monospace".into();
        let sh = t.shape("iW", &s);
        assert!((sh.clusters[0].advance - sh.clusters[1].advance).abs() < 0.01);
        let mixed = t.shape("Ab\u{430}\u{431}c", &s);
        assert_eq!(mixed.runs.len(), 3);
        assert_eq!(
            mixed.clusters.iter().map(|g| g.start).collect::<Vec<_>>(),
            [0, 1, 2, 4, 6]
        );
        let rtl = t.shape_dir("Ab\u{430}\u{431}c", &s, true);
        assert_eq!(
            rtl.clusters.iter().map(|g| g.start).collect::<Vec<_>>(),
            [0, 1, 2, 4, 6]
        );
    }

    #[test]
    fn line_breaks_in_mixed_text_do_not_evict_fonts() {
        let mut t = Text::default();
        let s = ComputedStyle::initial();
        let primary = t.styled(&s);
        let text = "a\n\t\r\n\u{2028}b\u{2029}c";
        for _ in 0..80 {
            let shaped = t.shape(text, &s);
            assert_eq!(shaped.runs.len(), 1);
            assert_eq!(shaped.runs[0].face, primary);
            assert_eq!(
                shaped.clusters.last().unwrap().start as usize,
                text.len() - 1
            );
        }
        assert_eq!(t.faces.len(), 1);
    }

    #[test]
    fn fallback_miss_is_cached_and_does_not_replace_primary() {
        let mut t = Text::default();
        let fallback = t.lookup("sans-serif", 400, false, 0x10ffff);
        let primary = t.resolve("sans-serif", 400, false);
        assert_ne!(fallback, primary);
        for _ in 0..80 {
            assert_eq!(t.lookup("sans-serif", 400, false, 0x10ffff), fallback);
            assert_eq!(t.resolve("sans-serif", 400, false), primary);
        }
        assert_eq!(t.faces.len(), 2);
    }

    #[test]
    #[ignore = "requires Noto Color Emoji"]
    fn family_emoji() {
        let mut t = Text::default();
        let sh = t.shape("A👨‍👩‍👧‍👦Z", &ComputedStyle::initial());
        assert_eq!(sh.clusters.len(), 3);
        let run = &sh.runs[1];
        assert_eq!(run.glyphs.len(), 1);
        assert!(run.width() > 5. && run.width() < 40.);
        let bmp = t.rasterize(&run.face, run.glyphs[0].id, 16.).unwrap();
        // Noto draws some family symbols in grayscale. The flag has two colors.
        assert!(bmp.color && bmp.data.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
        let flag = t.shape("🇺🇦", &ComputedStyle::initial());
        let run = &flag.runs[0];
        assert_eq!(run.glyphs.len(), 1);
        let bmp = t.rasterize(&run.face, run.glyphs[0].id, 16.).unwrap();
        assert!(bmp.color && bmp.data.as_chunks::<4>().0.iter().any(|p| p[0] != p[1]));
    }
    #[test]
    fn unicode_clusters_and_glyphs() {
        let mut t = Text::default();
        let s = ComputedStyle::initial();
        for (text, rtl) in [
            ("Привет, мир!", false),
            ("office e\u{301}", false),
            ("שלום", true),
        ] {
            let sh = t.shape_dir(text, &s, rtl);
            assert!(sh.clusters.windows(2).all(|p| p[0].start < p[1].start));
            assert!(
                sh.clusters
                    .iter()
                    .all(|c| text.is_char_boundary(c.start as usize))
            );
            assert!((sh.clusters.iter().map(|c| c.advance).sum::<f32>() - sh.width).abs() < 0.01);
            let run = &sh.runs[0];
            assert!(run.glyphs.iter().all(|g| g.id != 0));
            assert!(
                !t.rasterize(&run.face, run.glyphs[0].id, 16.)
                    .unwrap()
                    .data
                    .is_empty()
            );
        }
    }
}
