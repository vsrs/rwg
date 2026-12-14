use super::*;
use crate::{DrawCmd, RecordingCanvas};
use rwg_geom::{Edges, Size};

fn border(style: BorderStyle) -> BorderSpec {
    BorderSpec {
        widths: Edges::all(2.0),
        color_top: Color::rgba(10, 80, 200, 128),
        color_right: Color::rgba(10, 80, 200, 128),
        color_bottom: Color::rgba(10, 80, 200, 128),
        color_left: Color::rgba(10, 80, 200, 128),
        styles: [style; 4],
    }
}

#[test]
fn solid_and_zero_width_hidden_sides_keep_the_native_fast_path() {
    let mut c = RecordingCanvas::new(Size::new(100.0, 100.0));
    let mut b = border(BorderStyle::Solid);
    assert!(!paint_styled_border(
        &mut c,
        Rect::new(0.0, 0.0, 80.0, 60.0),
        Corners::ZERO,
        &b
    ));
    b.styles[0] = BorderStyle::Hidden;
    b.widths.top = 0.0;
    assert!(!paint_styled_border(
        &mut c,
        Rect::new(0.0, 0.0, 80.0, 60.0),
        Corners::ZERO,
        &b
    ));
    assert!(c.finish().is_empty());
}

#[test]
fn hidden_sides_do_not_paint_even_if_a_native_caller_supplies_widths() {
    for style in [BorderStyle::None, BorderStyle::Hidden] {
        let mut c = RecordingCanvas::new(Size::new(100.0, 100.0));
        assert!(paint_styled_border(
            &mut c,
            Rect::new(0.0, 0.0, 80.0, 60.0),
            Corners::uniform(10.0),
            &border(style)
        ));
        assert!(c.finish().is_empty());
    }
}

#[test]
fn geometry_is_finite_inside_the_box_and_preserves_alpha() {
    for style in [
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
        BorderStyle::Groove,
        BorderStyle::Ridge,
        BorderStyle::Inset,
        BorderStyle::Outset,
    ] {
        for width in [0.5, 1.0, 1.5, 6.0, 100.0] {
            let mut b = border(style);
            b.widths = Edges {
                top: width,
                right: width * 2.0,
                bottom: width / 2.0,
                left: 0.0,
            };
            b.styles[3] = BorderStyle::Hidden;
            let mut c = RecordingCanvas::new(Size::new(100.0, 100.0));
            paint_styled_border(
                &mut c,
                Rect::new(10.0, 10.0, 80.0, 60.0),
                Corners {
                    tl: 70.0,
                    tr: 0.0,
                    br: 20.0,
                    bl: 3.0,
                },
                &b,
            );
            let list = c.finish();
            assert!(!list.is_empty(), "{style:?}/{width}");
            for cmd in list.cmds() {
                let DrawCmd::FillPath { path, color, .. } = cmd else {
                    panic!("only shared paths");
                };
                assert_eq!(color.a, 128);
                let r = path.bounds();
                assert!(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite());
                assert!(
                    r.x >= 9.99 && r.y >= 9.99 && r.right() <= 90.01 && r.bottom() <= 70.01,
                    "{style:?}/{width}: {r:?}"
                );
            }
        }
    }
}

#[test]
fn matching_translucent_sides_are_one_fill_and_dots_are_curves() {
    for style in [
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
    ] {
        let mut c = RecordingCanvas::new(Size::new(100.0, 100.0));
        paint_styled_border(
            &mut c,
            Rect::new(0.0, 0.0, 80.0, 60.0),
            Corners::uniform(10.0),
            &border(style),
        );
        let list = c.finish();
        assert_eq!(list.len(), 1, "avoid alpha seams at matching corners");
        let DrawCmd::FillPath { path, .. } = &list.cmds()[0] else {
            unreachable!()
        };
        if style == BorderStyle::Dotted {
            assert!(
                path.elements()
                    .iter()
                    .any(|el| matches!(el, crate::PathEl::CubicTo(..)))
            );
        }
    }
}

#[test]
fn invalid_and_transparent_borders_are_noops() {
    let mut c = RecordingCanvas::new(Size::new(100.0, 100.0));
    let mut b = border(BorderStyle::Dashed);
    for rect in [
        Rect::new(0.0, 0.0, 0.0, 30.0),
        Rect::new(0.0, 0.0, f32::NAN, 30.0),
    ] {
        assert!(paint_styled_border(&mut c, rect, Corners::ZERO, &b));
    }
    b.widths = Edges::all(f32::INFINITY);
    paint_styled_border(&mut c, Rect::new(0.0, 0.0, 80.0, 60.0), Corners::ZERO, &b);
    b.widths = Edges::all(2.0);
    b.color_top.a = 0;
    b.color_right.a = 0;
    b.color_bottom.a = 0;
    b.color_left.a = 0;
    paint_styled_border(&mut c, Rect::new(0.0, 0.0, 80.0, 60.0), Corners::ZERO, &b);
    assert!(c.finish().is_empty());
}

fn polygons(list: &crate::DisplayList) -> Vec<Vec<Point>> {
    let mut result = Vec::new();
    for cmd in list.cmds() {
        let DrawCmd::FillPath { path, .. } = cmd else {
            panic!("expected fill")
        };
        for el in path.elements() {
            match *el {
                crate::PathEl::MoveTo(p) => result.push(vec![p]),
                crate::PathEl::LineTo(p) => result.last_mut().unwrap().push(p),
                crate::PathEl::Close => (),
                _ => panic!("dashes use polygon bands"),
            }
        }
    }
    result
}

fn contains(polygons: &[Vec<Point>], p: Point) -> bool {
    polygons.iter().any(|polygon| {
        let mut inside = false;
        for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
        }
        inside
    })
}

#[test]
fn closed_dash_contour_has_no_double_dash_or_gap_at_any_corner() {
    for width in [0.5, 1.0, 1.5, 2.0, 6.0] {
        for radius in [0.0_f32, 10.0, 24.0] {
            let mut b = border(BorderStyle::Dashed);
            b.widths = Edges::all(width);
            let mut canvas = RecordingCanvas::new(Size::new(400.0, 160.0));
            paint_styled_border(
                &mut canvas,
                Rect::new(0.0, 0.0, 400.0, 160.0),
                Corners::uniform(radius),
                &b,
            );
            let shapes = polygons(&canvas.finish());
            // Independently walk the centre line, including every corner and
            // the closing join. Runs must have normal dash/gap lengths there.
            let r = (radius - width / 2.0).max(0.0);
            let x = width / 2.0;
            let y = width / 2.0;
            let w = 400.0 - width;
            let h = 160.0 - width;
            let mut ink = Vec::new();
            let mut lengths = Vec::new();
            let step = 0.04;
            for side in 0..4 {
                let straight = if side % 2 == 0 { w } else { h } - 2.0 * r;
                let len = straight + FRAC_PI_2 * r;
                let n = (len / step).ceil() as usize;
                for i in 0..n {
                    let d = (i as f32 + 0.5) * len / n as f32;
                    let (u, v) = if d < straight {
                        (r + d, 0.0)
                    } else {
                        let a = (d - straight) / r;
                        (r + straight + r * a.sin(), r - r * a.cos())
                    };
                    let p = match side {
                        0 => Point::new(x + u, y + v),
                        1 => Point::new(x + w - v, y + u),
                        2 => Point::new(x + w - u, y + h - v),
                        _ => Point::new(x + v, y + h - u),
                    };
                    ink.push(contains(&shapes, p));
                    lengths.push(len / n as f32);
                }
            }
            let start = (1..ink.len())
                .find(|i| ink[*i] != ink[*i - 1])
                .expect("pattern gaps");
            let mut run = 0.0;
            for j in 0..ink.len() {
                let i = (start + j) % ink.len();
                run += lengths[i];
                if ink[i] != ink[(i + 1) % ink.len()] {
                    assert!(
                        run < 3.15 * width + step * 2.0,
                        "long join {run}, width {width}, radius {radius}"
                    );
                    assert!(
                        run > 2.5 * width - step * 2.0,
                        "short join {run}, width {width}, radius {radius}"
                    );
                    run = 0.0;
                }
            }
        }
    }
}

#[test]
fn joined_square_dots_have_no_duplicate_corner_marks() {
    for styles in [
        [BorderStyle::Dotted; 4],
        [
            BorderStyle::Dotted,
            BorderStyle::Solid,
            BorderStyle::Solid,
            BorderStyle::Dotted,
        ],
    ] {
        let mut b = border(BorderStyle::Dotted);
        b.styles = styles;
        let mut c = RecordingCanvas::new(Size::new(80.0, 60.0));
        paint_styled_border(&mut c, Rect::new(0.0, 0.0, 80.0, 60.0), Corners::ZERO, &b);
        let list = c.finish();
        let starts: Vec<_> = list
            .cmds()
            .iter()
            .flat_map(|cmd| {
                let DrawCmd::FillPath { path, .. } = cmd else {
                    panic!()
                };
                path.elements().iter().filter_map(|el| {
                    if let crate::PathEl::MoveTo(p) = el {
                        Some(*p)
                    } else {
                        None
                    }
                })
            })
            .collect();
        assert_eq!(
            starts
                .iter()
                .filter(|p| distance(**p, Point::new(2.0, 1.0)) < 0.001)
                .count(),
            1,
            "one full top-left corner dot, including left/top wrap"
        );
    }
}

#[test]
fn open_chains_keep_normal_dashes_through_all_four_join_orientations() {
    for count in [2, 3] {
        for first in 0..4 {
            for width in [0.5, 1.5, 6.0] {
                let mut b = border(BorderStyle::None);
                b.widths = Edges::all(width);
                for i in 0..count {
                    b.styles[(first + i) % 4] = BorderStyle::Dashed;
                }
                let mut c = RecordingCanvas::new(Size::new(400.0, 400.0));
                paint_styled_border(
                    &mut c,
                    Rect::new(0.0, 0.0, 400.0, 400.0),
                    Corners::uniform(24.0),
                    &b,
                );
                let shapes = polygons(&c.finish());
                let r = 24.0 - width / 2.0;
                let arc = FRAC_PI_2 * r;
                let len = 80.0 + arc;
                let step = 0.04;
                let mut run = 0.0_f32;
                let mut longest = 0.0_f32;
                for i in 0..(len / step) as usize {
                    let d = i as f32 * step;
                    let mut p = if d < 40.0 {
                        Point::new(336.0 + d, width / 2.0)
                    } else if d < 40.0 + arc {
                        let a = (d - 40.0) / r;
                        Point::new(376.0 + r * a.sin(), 24.0 - r * a.cos())
                    } else {
                        Point::new(400.0 - width / 2.0, 24.0 + d - 40.0 - arc)
                    };
                    for _ in 0..first {
                        p = Point::new(400.0 - p.y, p.x);
                    }
                    if contains(&shapes, p) {
                        run += step;
                        longest = longest.max(run);
                    } else {
                        run = 0.0;
                    }
                }
                assert!(longest > 2.5 * width, "missing dash");
                assert!(
                    longest < 3.2 * width + step * 2.0,
                    "{count} sides, start {first}, width {width}: long join {longest}"
                );
            }
        }
    }
}
