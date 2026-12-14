use rwg::{Document, Size};
use rwg_example_borders::{SIZE, STYLES, page};
use rwg_gfx::{BorderStyle, DrawCmd};

fn document(html: &str, size: Size, dark: bool) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(size);
    doc.set_dark_mode(dark);
    doc.load_html(html);
    for _ in 0..4 {
        doc.pump(&mut rwg::CrudeText);
    }
    doc
}

#[derive(Default)]
struct Diagnostics(std::sync::Mutex<Vec<String>>);

impl rwg::DiagnosticSink for Diagnostics {
    fn emit(&self, diagnostic: &rwg::Diagnostic) {
        if diagnostic.level >= rwg::DiagnosticLevel::Warn {
            self.0
                .lock()
                .unwrap()
                .push(format!("{}: {}", diagnostic.target, diagnostic.message));
        }
    }
}

#[test]
fn gallery_parses_without_warnings_and_preserves_every_style_and_width() {
    let diagnostics = std::sync::Arc::new(Diagnostics::default());
    rwg::set_diagnostics(diagnostics.clone());
    let expected = [
        BorderStyle::None,
        BorderStyle::Hidden,
        BorderStyle::Solid,
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
        BorderStyle::Groove,
        BorderStyle::Ridge,
        BorderStyle::Inset,
        BorderStyle::Outset,
    ];
    for dark in [false, true] {
        let doc = document(&page(), SIZE, dark);
        for (style, expected) in STYLES.into_iter().zip(expected) {
            for (column, width) in [6.0, 6.0, 0.5, 1.0, 1.5, 2.0].into_iter().enumerate() {
                let node = doc.query(&format!("#{style}-{column}")).unwrap();
                let cs = doc.computed_style(node).unwrap();
                assert_eq!(cs.border_width.top, width);
                let rect = doc.box_of(node).unwrap();
                assert_eq!(rect.w, 150.0);
                assert_eq!(rect.h, 46.0);
                if matches!(expected, BorderStyle::None | BorderStyle::Hidden) {
                    continue;
                }
                assert!(doc.display_list().cmds().iter().any(|cmd| matches!(cmd,
                    DrawCmd::Border { outer, border, .. }
                    if *outer == rect && border.styles == [expected; 4] && border.widths.top == width)),
                    "{style}, {width}px lost before rendering");
            }
        }
        assert!(doc.display_list().cmds().iter().any(|cmd| matches!(cmd,
            DrawCmd::Border { border, .. } if border.styles ==
                [BorderStyle::Dashed, BorderStyle::Dotted, BorderStyle::Double, BorderStyle::Ridge])));
    }
    assert!(
        diagnostics.0.lock().unwrap().is_empty(),
        "{:?}",
        diagnostics.0.lock().unwrap()
    );
}

#[test]
fn explicit_dark_gallery_survives_a_light_system_theme() {
    let doc = document(&rwg_example_borders::page_for_theme(true), SIZE, false);
    let body = doc.query("body").unwrap();
    assert_eq!(
        doc.computed_style(body).unwrap().background_color,
        rwg::Color::rgb(32, 32, 32)
    );
}

#[cfg(windows)]
mod pixels {
    use super::*;

    fn shot(style: &str, width: f32, radius: f32, scale: f32, dark: bool) -> rwg::win::Snapshot {
        let bg = if dark { "#202020" } else { "#ffffff" };
        let html = format!(
            "<style>html,body{{margin:0;background:{bg}}} #b{{box-sizing:border-box;position:absolute;left:10px;top:10px;width:180px;height:100px;border:{width}px {style} #2080c0;border-radius:{radius}px}}</style><div id=b></div>"
        );
        let size = Size::new(200.0, 120.0);
        let doc = document(&html, size, dark);
        rwg::win::snapshot(&doc, size, scale).unwrap()
    }

    fn pixel(s: &rwg::win::Snapshot, x: u32, y: u32) -> [u8; 4] {
        s.rgba[((y * s.width + x) * 4) as usize..((y * s.width + x) * 4 + 4) as usize]
            .try_into()
            .unwrap()
    }

    #[test]
    fn patterns_have_real_gaps_at_fractional_widths_and_all_dpi_scales() {
        for dark in [false, true] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                for radius in [0.0, 10.0, 40.0] {
                    for width in [0.5, 1.0, 1.5, 2.0, 6.0] {
                        for style in ["solid", "dashed", "dotted"] {
                            let s = shot(style, width, radius, scale, dark);
                            let bg = pixel(&s, 0, 0);
                            let y = ((10.0 + width * 0.5) * scale).floor() as u32;
                            let samples: Vec<_> = ((55.0 * scale) as u32..(145.0 * scale) as u32)
                                .map(|x| pixel(&s, x, y))
                                .collect();
                            assert!(
                                samples.iter().any(|p| *p != bg),
                                "no ink: {style}/{width}/{radius}/{scale}"
                            );
                            if style == "solid" {
                                assert!(samples.iter().all(|p| *p != bg), "solid has a gap");
                            } else if width * scale >= 2.0 {
                                assert!(
                                    samples.contains(&bg),
                                    "no transparent gaps: {style}/{width}/{radius}/{scale}"
                                );
                            } else {
                                // A subpixel gap need not contain an entire
                                // device pixel. Its coverage must still fall
                                // below the adjacent ink rather than stay solid.
                                let coverage: Vec<u32> = samples
                                    .iter()
                                    .map(|p| {
                                        p[..3]
                                            .iter()
                                            .zip(&bg[..3])
                                            .map(|(a, b)| u32::from(a.abs_diff(*b)))
                                            .sum()
                                    })
                                    .collect();
                                if style == "dotted" && width * scale < 2.0 {
                                    // A subpixel dot every device pixel can
                                    // alias to constant coverage. Compare its
                                    // ink with a solid line, not its contrast.
                                    let solid = shot("solid", width, radius, scale, dark);
                                    let solid_ink: u32 = ((55.0 * scale) as u32
                                        ..(145.0 * scale) as u32)
                                        .map(|x| {
                                            pixel(&solid, x, y)[..3]
                                                .iter()
                                                .zip(&bg[..3])
                                                .map(|(a, b)| u32::from(a.abs_diff(*b)))
                                                .sum::<u32>()
                                        })
                                        .sum();
                                    assert!(
                                        coverage.iter().sum::<u32>() * 4 < solid_ink * 3,
                                        "subpixel dot gaps lost"
                                    );
                                } else {
                                    assert!(
                                        coverage.iter().min().unwrap() * 2
                                            < *coverage.iter().max().unwrap(),
                                        "subpixel pattern lost: {style}/{width}/{radius}/{scale}"
                                    );
                                }
                            }
                            assert_eq!(
                                pixel(&s, (100.0 * scale) as u32, (60.0 * scale) as u32),
                                bg,
                                "border paints the interior"
                            );
                            if radius > 0.0 {
                                assert_eq!(
                                    pixel(&s, (10.0 * scale) as u32, (10.0 * scale) as u32),
                                    bg,
                                    "rounded border paints outside its corner"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn double_and_relief_styles_have_their_required_bands() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for radius in [0.0, 14.0] {
                let s = shot("double", 9.0, radius, scale, false);
                let at = |x: f32, y: f32| pixel(&s, (x * scale) as u32, (y * scale) as u32);
                assert_eq!(at(100.0, 11.0), [32, 128, 192, 255]);
                assert_eq!(at(100.0, 14.0), [255; 4]);
                assert_eq!(at(100.0, 17.0), [32, 128, 192, 255]);
                for style in ["groove", "ridge", "inset", "outset"] {
                    let s = shot(style, 8.0, radius, scale, false);
                    let at = |x: f32, y: f32| pixel(&s, (x * scale) as u32, (y * scale) as u32);
                    let top = at(100.0, 11.0);
                    let bottom = at(100.0, 108.0);
                    let inset = style == "groove" || style == "inset";
                    assert_eq!(top[0] < bottom[0], inset, "{style} relief direction");
                    if style == "groove" || style == "ridge" {
                        assert_ne!(top, at(100.0, 16.0), "{style} needs two shades");
                    } else {
                        assert_eq!(top, at(100.0, 16.0), "{style} is one band");
                    }
                }
            }
        }
    }

    #[test]
    fn dots_are_round_and_mixed_sides_do_not_change_solid_sides() {
        let s = shot("dotted", 8.0, 0.0, 2.0, false);
        assert_eq!(
            pixel(&s, 28, 28),
            [32, 128, 192, 255],
            "square corner needs a full corner dot"
        );
        assert_eq!(pixel(&s, 20, 20), [255; 4], "corner dot must stay circular");
        // A dot has less ink near its outer edge than along its diameter.
        let count = |y| (40..360).filter(|x| pixel(&s, *x, y) != [255; 4]).count();
        assert!(count(27) > count(20), "dots must not be rectangular dashes");
        let size = Size::new(200.0, 120.0);
        let doc = document(
            "<style>html,body{margin:0;background:white} div{position:absolute;left:10px;top:10px;width:180px;height:100px;box-sizing:border-box;border:4px solid #2080c0;border-top-style:dashed;border-right-style:dotted;border-bottom-style:double;border-radius:12px}</style><div></div>",
            size,
            false,
        );
        let s = rwg::win::snapshot(&doc, size, 3.0).unwrap();
        assert!(
            (30..90).all(|y| pixel(&s, 33, y * 3) == [32, 128, 192, 255]),
            "left must stay solid"
        );
        assert!(
            (40..160).any(|x| pixel(&s, x * 3, 33) == [255; 4]),
            "top needs dash gaps"
        );
        assert_eq!(
            pixel(&s, 300, 324),
            [255; 4],
            "bottom double needs its own gap"
        );
    }

    #[test]
    fn curved_runs_have_pattern_gaps_and_hidden_neighbours_give_up_the_corner() {
        for style in ["dashed", "dotted"] {
            let s = shot(style, 6.0, 40.0, 2.0, false);
            let arc: Vec<_> = (5..85)
                .map(|angle| {
                    let a = (angle as f32).to_radians();
                    pixel(
                        &s,
                        ((50.0 - 37.0 * a.cos()) * 2.0) as u32,
                        ((50.0 - 37.0 * a.sin()) * 2.0) as u32,
                    )
                })
                .collect();
            assert!(arc.contains(&[255; 4]), "{style} has no curved gaps");
            assert!(
                arc.iter().any(|p| p[2] < 250),
                "{style} misses the curved run"
            );
        }
        let size = Size::new(200.0, 120.0);
        let doc = document(
            "<style>html,body{margin:0;background:white} div{position:absolute;left:10px;top:10px;width:180px;height:100px;box-sizing:border-box;border:8px double #2080c0;border-left-style:none;border-radius:20px}</style><div></div>",
            size,
            false,
        );
        let s = rwg::win::snapshot(&doc, size, 2.0).unwrap();
        assert_eq!(
            pixel(&s, 20, 120),
            [255; 4],
            "hidden left side must not paint"
        );
        // Leftmost point of the top-left corner belongs entirely to top.
        assert_ne!(
            pixel(&s, 20, 58),
            [255; 4],
            "zero-width neighbour must not steal half the corner"
        );
    }
}
