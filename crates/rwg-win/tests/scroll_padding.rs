//! Real DirectWrite + Direct2D coverage of padded scroll frames (ADR-0298).
#![cfg(windows)]

use rwg_engine::Document;
use rwg_geom::Size;

struct RejectWarnings;
impl rwg_engine::DiagnosticSink for RejectWarnings {
    fn emit(&self, diagnostic: &rwg_engine::Diagnostic) {
        assert!(
            diagnostic.level < rwg_engine::DiagnosticLevel::Warn,
            "{diagnostic:?}"
        );
    }
}

#[test]
fn padded_scrollbars_have_real_thumb_pixels_at_every_scale() {
    let size = Size::new(680.0, 1000.0);
    let mut doc = Document::new();
    doc.diagnostics().set_sink(RejectWarnings);
    doc.set_viewport(size);
    doc.load_html(include_str!("fixtures/scroll-padding.html"));
    let mut text = rwg_text::default_engine();
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    let minimal = doc.query("#v").unwrap();
    assert_eq!(doc.scroll_by(minimal, 0.0, 100000.0).y, 8.0);
    doc.scroll_to(minimal, 0.0, 0.0, false);
    doc.pump(text.as_mut());
    assert!(doc.scrollbar_geom(doc.query("#fit").unwrap()).is_none());
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let shot = rwg_win::snapshot(&doc, size, scale).unwrap();
        let overlay = doc.scrollbar_geom(doc.query("#overlay").unwrap()).unwrap();
        for (thumb, vertical) in [(overlay.v_thumb, true), (overlay.h_thumb, false)] {
            assert!(!thumb.is_empty());
            let x = if vertical {
                thumb.right() - 1.0
            } else {
                thumb.center().x
            };
            let y = if vertical {
                thumb.center().y
            } else {
                thumb.bottom() - 1.0
            };
            let at = ((((y * scale) as u32) * shot.width + (x * scale) as u32) * 4) as usize;
            assert!(
                shot.rgba[at] < 220 && shot.rgba[at + 1] < 220 && shot.rgba[at + 2] < 220,
                "overlay pill missing at {scale}"
            );
        }
        for selector in ["#v", "#h", "#both", "#asym", "#rtl", "#stable"] {
            let g = doc.scrollbar_geom(doc.query(selector).unwrap()).unwrap();
            for (track, thumb) in [(g.v_track, g.v_thumb), (g.h_track, g.h_thumb)] {
                if track.is_empty() {
                    continue;
                }
                assert!(!thumb.is_empty(), "{selector}");
                let p = thumb.center();
                let x = (p.x * scale).floor() as u32;
                let y = (p.y * scale).floor() as u32;
                let at = ((y * shot.width + x) * 4) as usize;
                assert_eq!(
                    &shot.rgba[at..at + 4],
                    &[192, 32, 64, 255],
                    "{selector} thumb missing at {scale}"
                );
            }
        }
        let fit = doc.box_of(doc.query("#fit").unwrap()).unwrap();
        let x = ((fit.right() - 10.0) * scale) as u32;
        let y = ((fit.y + 100.0) * scale) as u32;
        let at = ((y * shot.width + x) * 4) as usize;
        assert_eq!(
            &shot.rgba[at..at + 4],
            &[255; 4],
            "no-overflow box must not paint a track"
        );
    }
}
