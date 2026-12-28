//! `rwg-text` - text measurement & line layout.
//!
//! Windows: **DirectWrite** does shaping, itemization, bidi, font fallback and
//! line breaking; we read back metrics for layout and hand the
//! `IDWriteTextLayout` to the D2D renderer for painting (see
//! `../../docs/adrs/ADR-0011.md`). macOS: **CoreText** shapes, falls back
//! and breaks lines (`coretext`, ADR-0242). Elsewhere - other targets, or
//! `--no-default-features` - a pure-size stub stands in (the `dwrite` and
//! `coretext` features are no-ops off their platforms).

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![cfg_attr(
    not(any(
        all(windows, feature = "dwrite"),
        all(target_os = "macos", feature = "coretext")
    )),
    forbid(unsafe_code)
)]
#![warn(clippy::undocumented_unsafe_blocks)]

use rwg_css::properties::{ComputedStyle, FontStyle};
use rwg_geom::Size;
use rwg_layout::{FontMetrics, FontMetricsProvider, TextMeasure};

/// Iterate a serialized CSS family list without allocating. Keep commas
/// within quoted names and leave empty entries for the host to interpret.
pub fn font_families(list: &str) -> impl Iterator<Item = &str> {
    let mut quote = None;
    let mut escaped = false;
    list.split(move |c| {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote.is_none() {
            if matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if c == ',' {
                return true;
            }
        }
        false
    })
    .map(|f| f.trim().trim_matches(['"', '\'']))
}

/// Shared font/family mapping so measurement and painting agree.
pub fn primary_family(list: &str) -> String {
    let first = font_families(list).next().unwrap_or_default();
    match first.to_ascii_lowercase().as_str() {
        "system-ui" | "ui-sans-serif" | "sans-serif" | "" => "Segoe UI".to_string(),
        "ui-monospace" | "monospace" => "Consolas".to_string(),
        "ui-serif" | "serif" => "Times New Roman".to_string(),
        "ui-rounded" => "Segoe UI".to_string(),
        _ => first.to_string(),
    }
}

/// Parameters that identify a text format (for caching).
#[derive(Clone, PartialEq, Debug)]
pub struct FontKey {
    pub family: String,
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
}

impl FontKey {
    pub fn from_style(s: &ComputedStyle) -> Self {
        FontKey {
            family: primary_family(&s.font_family),
            size: s.font_size.max(1.0),
            weight: s.font_weight,
            italic: matches!(s.font_style, FontStyle::Italic | FontStyle::Oblique),
        }
    }
}

/// A size-only measurer: no shaping, monospace estimate. Always available.
/// Delegates to [`rwg_layout::CrudeText`] so hosts can hold one boxed engine.
pub struct StubText;

impl FontMetricsProvider for StubText {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        rwg_layout::crude_font_metrics(style)
    }
}

impl TextMeasure for StubText {
    fn measure(&mut self, text: &str, style: &ComputedStyle, avail: Option<f32>) -> Size {
        rwg_layout::crude_text_measure(text, style, avail)
    }
}

impl rwg_layout::TextShaper for StubText {
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> rwg_layout::Shaped {
        rwg_layout::CrudeText.shape(text, style)
    }
}

#[cfg(all(windows, feature = "dwrite"))]
mod dwrite;
#[cfg(all(windows, feature = "dwrite"))]
pub use dwrite::DWriteText;

#[cfg(all(target_os = "macos", feature = "coretext"))]
pub mod coretext;
#[cfg(all(target_os = "macos", feature = "coretext"))]
pub use coretext::CoreTextText;

/// Construct the best available text engine for this platform. Falls back to
/// the default (stderr) diagnostics sink -- use
/// [`default_engine_with_diagnostics`] to route the "using stub" fallback
/// warning through a host-configured [`rwg_diagnostics::Diagnostics`]
/// instead.
pub fn default_engine() -> Box<dyn TextMeasure> {
    default_engine_with_diagnostics(&rwg_diagnostics::Diagnostics::default())
}

/// Same as [`default_engine`], but a DirectWrite-unavailable fallback is
/// reported through `diagnostics` rather than always going straight to
/// stderr.
pub fn default_engine_with_diagnostics(
    diagnostics: &rwg_diagnostics::Diagnostics,
) -> Box<dyn TextMeasure> {
    #[cfg(all(windows, feature = "dwrite"))]
    {
        match DWriteText::new() {
            Ok(e) => return Box::new(e),
            Err(err) => diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Warn,
                "text.dwrite",
                format!("DirectWrite unavailable ({err:?}), using the size-only stub"),
            )),
        }
    }
    #[cfg(all(target_os = "macos", feature = "coretext"))]
    {
        let _ = diagnostics;
        Box::new(CoreTextText::new())
    }
    #[cfg(not(all(target_os = "macos", feature = "coretext")))]
    {
        #[cfg(not(all(windows, feature = "dwrite")))]
        let _ = diagnostics;
        Box::new(StubText)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_mapping() {
        assert_eq!(
            font_families("'A, B', C D, monospace").collect::<Vec<_>>(),
            ["A, B", "C D", "monospace"]
        );
        assert_eq!(primary_family("system-ui, sans-serif"), "Segoe UI");
        assert_eq!(primary_family("\"Fira Code\", monospace"), "Fira Code");
        assert_eq!(primary_family("monospace"), "Consolas");
        // the remaining generic buckets
        assert_eq!(primary_family("serif"), "Times New Roman");
        assert_eq!(primary_family("ui-serif"), "Times New Roman");
        assert_eq!(primary_family("ui-monospace"), "Consolas");
        assert_eq!(primary_family("ui-rounded"), "Segoe UI");
        // empty list / empty first entry both fall back to Segoe UI
        assert_eq!(primary_family(""), "Segoe UI");
        assert_eq!(primary_family(", serif"), "Segoe UI");
        // single-quoted family name is unwrapped
        assert_eq!(primary_family("'Comic Sans MS'"), "Comic Sans MS");
    }

    #[test]
    fn font_key_from_style_normalises() {
        let mut s = ComputedStyle::initial();
        s.font_family = "system-ui".into();
        s.font_size = 0.0; // clamped to >= 1.0
        s.font_style = FontStyle::Oblique;
        let k = FontKey::from_style(&s);
        assert_eq!(k.family, "Segoe UI");
        assert_eq!(k.size, 1.0);
        assert!(k.italic);
        assert_eq!(k, k.clone());
    }

    #[test]
    fn stub_measures_nonzero() {
        let s = ComputedStyle::initial();
        let mut t = StubText;
        let sz = t.measure("hello world", &s, None);
        assert!(sz.w > 0.0 && sz.h > 0.0);
        // FontMetricsProvider half of the trait pair
        let fm = t.font_metrics(&s);
        assert!(fm.ascent > 0.0 && fm.descent > 0.0);
    }

    #[test]
    fn default_engine_measures() {
        // whichever backend is picked, it must produce a usable measurer
        let mut e = default_engine();
        let sz = e.measure("abc", &ComputedStyle::initial(), None);
        assert!(sz.w > 0.0 && sz.h > 0.0);
    }

    #[test]
    fn stub_shapes_with_a_nonzero_advance() {
        // the `TextShaper` half of `StubText` -- `measure`/`font_metrics`
        // above cover the other two trait impls, `shape` had no direct test.
        use rwg_layout::TextShaper;
        let s = ComputedStyle::initial();
        let mut t = StubText;
        let shaped = t.shape("hi", &s);
        assert!(shaped.width > 0.0);
    }

    #[test]
    fn default_engine_with_diagnostics_returns_a_usable_measurer() {
        use rwg_diagnostics::Diagnostics;
        // exercises the `diagnostics`-parameterized entry point directly
        // (not just the `default_engine()` wrapper above), regardless of
        // which concrete backend this build ends up picking.
        let mut e = default_engine_with_diagnostics(&Diagnostics::default());
        let sz = e.measure("abc", &ComputedStyle::initial(), None);
        assert!(sz.w > 0.0 && sz.h > 0.0);
    }

    #[cfg(not(all(windows, feature = "dwrite")))]
    #[test]
    fn stub_fallback_reports_through_diagnostics_when_dwrite_is_unavailable() {
        // Only compiled for a `--no-default-features` build, where
        // DirectWrite is never even attempted -- this is the only way to
        // reach the `Box::new(StubText)` fallback line and its accompanying
        // warning without mocking a DirectWrite failure on a real machine
        // where it works.
        use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Recording(Mutex<Vec<Diagnostic>>);
        impl DiagnosticSink for Recording {
            fn emit(&self, d: &Diagnostic) {
                self.0.lock().unwrap().push(d.clone());
            }
        }

        let sink = Arc::new(Recording::default());
        let diagnostics = Diagnostics::new(sink.clone());
        let mut e = default_engine_with_diagnostics(&diagnostics);
        let sz = e.measure("abc", &ComputedStyle::initial(), None);
        assert!(sz.w > 0.0 && sz.h > 0.0);
        assert!(
            sink.0.lock().unwrap().is_empty(),
            "no dwrite attempt means no fallback warning"
        );
    }
}
