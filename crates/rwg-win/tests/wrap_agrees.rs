//! Layout and paint break a line the same way (ADR-0230), with the
//! DirectWrite measurer the window uses: text a fraction of a pixel wider
//! than a box whose width is set stays one line in both - not two lines
//! tall with one painted, a blank line under it.

// the Windows host's DirectWrite measurer (ADR-0237)
#![cfg(windows)]

use rwg_engine::Document;
use rwg_geom::Size;
use rwg_layout::TextMeasure;

const ROUNDING_PAGE: &str = include_str!("fixtures/inline-rounding.html");

fn painted_baselines(doc: &Document) -> Vec<f32> {
    let mut lines: Vec<_> = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            rwg_gfx::DrawCmd::Glyphs { origin, .. } => Some(origin.y),
            _ => None,
        })
        .collect();
    lines.sort_by(f32::total_cmp);
    lines.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    lines
}

#[test]
fn fractional_flex_labels_keep_one_directwrite_line_across_resizes() {
    let mut text = rwg_text::DWriteText::new().expect("real DirectWrite coverage");
    let mut saw_large_loss = false;
    for wrapped in [false, true] {
        for inset in [24.0, 24.25, 24.5, 24.75] {
            let page = if wrapped {
                ROUNDING_PAGE
                    .replace("</span>Discover", "</span><span id=label>Discover")
                    .replace("types...</button>", "types...</span></button>")
            } else {
                ROUNDING_PAGE.to_owned()
            };
            let mut doc = Document::new();
            doc.load_html(&format!(
                "{page}<style>body{{padding-left:{inset}px}} \
                .parent{{width:calc(100vw - 120px)}}</style>"
            ));
            for width in [520.0, 521.25, 519.5, 480.0, 520.0] {
                doc.set_viewport(Size::new(width, 200.0));
                doc.pump(&mut text);
                let button = doc.query("#button").unwrap();
                let label = if wrapped {
                    doc.query("#label").unwrap()
                } else {
                    doc.dom()
                        .children(button)
                        .find(|&n| matches!(doc.dom().node(n).kind, rwg_dom::NodeKind::Text(_)))
                        .unwrap()
                };
                let cb = doc.box_of(label).unwrap();
                let measured = text.measure(
                    "Discover file types...",
                    &doc.computed_style(button).unwrap(),
                    None,
                );
                saw_large_loss |= measured.w - cb.w > 0.5;
                let lines = painted_baselines(&doc);
                let button = doc.box_of(button).unwrap();
                assert_eq!(button.h, 36.0);
                assert_eq!(cb.h, 21.0);
                assert_eq!(
                    lines.len(),
                    1,
                    "wrapped={wrapped}, inset={inset}, width={width}, cb={cb:?}, lines={lines:?}"
                );
                assert!(lines[0] < button.bottom());
            }
        }
    }
    assert!(
        saw_large_loss,
        "exercise a width losing more than half a pixel"
    );
}

#[test]
fn truly_narrow_fractional_labels_keep_two_directwrite_lines() {
    let mut text = rwg_text::DWriteText::new().expect("real DirectWrite coverage");
    let mut doc = Document::new();
    doc.set_viewport(Size::new(520.0, 200.0));
    doc.load_html(ROUNDING_PAGE);
    doc.pump(&mut text);
    let button = doc.query("#button").unwrap();
    let cs = doc.computed_style(button).unwrap();
    let measured = text.measure("Discover file types...", &cs, None).w;
    for inset in [24.0, 24.25, 24.5, 24.75] {
        for (deficit, count) in [(0.8, 2), (0.2, 1)] {
            let width = measured - deficit;
            doc.load_html(&format!(
                "<style>body{{margin:0;padding-left:{inset}px}} \
                div{{font-family:system-ui;font-size:15px;font-weight:600;line-height:21px}} \
                #label{{width:{width}px;text-align:center}}</style> \
                <div id=label>Discover file types...</div><div id=next>next</div>"
            ));
            doc.pump(&mut text);
            let label = doc.box_of(doc.query("#label").unwrap()).unwrap();
            let next = doc.box_of(doc.query("#next").unwrap()).unwrap();
            assert_eq!(
                label.h,
                count as f32 * 21.0,
                "inset={inset}, deficit={deficit}"
            );
            assert_eq!(next.y, label.bottom());
            assert_eq!(painted_baselines(&doc).len(), count + 1);
        }
    }
}

#[test]
fn rounded_label_glyphs_stay_inside_the_button_at_every_scale() {
    let mut text = rwg_text::DWriteText::new().expect("real DirectWrite coverage");
    let mut doc = Document::new();
    let size = Size::new(520.0, 200.0);
    doc.set_viewport(size);
    doc.load_html(ROUNDING_PAGE);
    doc.pump(&mut text);
    assert_eq!(painted_baselines(&doc).len(), 1);
    let button = doc.box_of(doc.query("#button").unwrap()).unwrap();
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let shot = rwg_win::snapshot(&doc, size, scale).unwrap();
        for y in ((button.bottom() + 2.0) * scale).ceil() as u32
            ..((button.bottom() + 24.0) * scale) as u32
        {
            for x in (button.x * scale).ceil() as u32..(button.right() * scale) as u32 {
                let at = ((y * shot.width + x) * 4) as usize;
                assert!(
                    shot.rgba[at..at + 3].iter().all(|&v| v >= 245),
                    "glyph escaped at {x},{y}, scale={scale}"
                );
            }
        }
    }
}

#[test]
fn a_line_a_fraction_too_wide_is_one_line_in_layout_and_paint() {
    let mut mm = rwg_text::default_engine();
    let style = |doc: &Document| doc.computed_style(doc.query("#p").unwrap()).unwrap();

    // a text whose width is between a whole px and half a px more
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 400.0));
    doc.load_html("<p id=p style='font-family: Segoe UI; font-size: 15px'>x</p>");
    doc.pump(mm.as_mut());
    let cs = style(&doc);
    let (text, width) = [
        "A bar with its own room.",
        "Read the guide first.",
        "Open when ready",
        "Keep this device up to date",
        "Delete report.txt now",
        "Easy on the eyes at night",
    ]
    .into_iter()
    .map(|t| (t, mm.measure(t, &cs, None).w))
    .find(|(_, w)| {
        let frac = w - w.floor();
        frac > 0.02 && frac < 0.45
    })
    .expect("a text with a small fraction");
    let box_w = width.floor();

    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 400.0));
    doc.load_html(&format!(
        "<style>body {{ margin: 0 }} p {{ margin: 0; font-family: Segoe UI; \
         font-size: 15px; line-height: 20px }}</style>\
         <div style='width: {box_w}px'><p id=p>{text}</p><p>next</p></div>"
    ));
    doc.pump(mm.as_mut());
    let p = doc.query("#p").unwrap();
    let b = doc.box_of(p).unwrap();
    assert_eq!(b.w, box_w);
    assert_eq!(b.h, 20.0, "{text:?}, {width} in {box_w}: one line laid out");
    // painted on one line too: one row of glyphs before `next`'s
    let rows: Vec<f32> = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            rwg_gfx::DrawCmd::Glyphs { origin, .. } => Some(origin.y),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[1] - rows[0] > 19.0, "next on the next line: {rows:?}");
}
