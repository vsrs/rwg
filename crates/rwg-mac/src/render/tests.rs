//! The CoreGraphics canvas drawn off-screen and read back pixel by pixel:
//! what a `DrawCmd`-level test can't see (a flipped image, a clip that
//! doesn't mask, a shadow under its box).

use super::*;
use rwg_gfx::{DecodedImage, GradientStop, RecordingCanvas};

#[test]
fn css_styled_borders_keep_gaps_and_relief_at_multiple_scales() {
    use rwg_gfx::BorderStyle;
    for scale in [1.0, 1.25, 1.5, 2.0] {
        for radius in [0.0, 12.0] {
            for style in [
                BorderStyle::Dashed,
                BorderStyle::Dotted,
                BorderStyle::Double,
                BorderStyle::Groove,
                BorderStyle::Ridge,
                BorderStyle::Inset,
                BorderStyle::Outset,
            ] {
                let r = draw(100.0, 80.0, scale, |c| {
                    c.stroke_border(
                        Rect::new(10.0, 10.0, 80.0, 60.0),
                        Corners::uniform(radius),
                        &BorderSpec {
                            widths: rwg_geom::Edges::all(6.0),
                            color_top: RED,
                            color_right: RED,
                            color_bottom: RED,
                            color_left: RED,
                            styles: [style; 4],
                        },
                    )
                });
                let at = |x: f32, y: f32| rgb(r.pixel((x * scale) as usize, (y * scale) as usize));
                assert_eq!(at(50.0, 40.0), [255; 3]);
                if matches!(style, BorderStyle::Dashed | BorderStyle::Dotted) {
                    assert!((30..70).any(|x| at(x as f32, 12.0) == [255; 3]));
                    assert!((30..70).any(|x| at(x as f32, 12.0) != [255; 3]));
                }
                if style == BorderStyle::Double {
                    assert_eq!(at(50.0, 13.0), [255; 3]);
                    assert_eq!(at(50.0, 11.0), [255, 0, 0]);
                }
                if matches!(
                    style,
                    BorderStyle::Groove
                        | BorderStyle::Ridge
                        | BorderStyle::Inset
                        | BorderStyle::Outset
                ) {
                    assert_ne!(at(50.0, 11.0), at(50.0, 68.0));
                }
            }
        }
    }
}

const WHITE: Color = Color {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};
const RED: Color = Color {
    r: 255,
    g: 0,
    b: 0,
    a: 255,
};
const BLUE: Color = Color {
    r: 0,
    g: 0,
    b: 255,
    a: 255,
};
const GREEN: Color = Color {
    r: 0,
    g: 128,
    b: 0,
    a: 255,
};
const BLACK: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

/// Record with `f`, render on white at `scale`.
fn draw(w: f32, h: f32, scale: f32, f: impl FnOnce(&mut RecordingCanvas)) -> Renderer {
    let mut rec = RecordingCanvas::new(Size::new(w, h));
    f(&mut rec);
    let list = rec.finish();
    let mut r = Renderer::new(Size::new(w, h), scale).expect("a bitmap");
    r.render(WHITE, &list, None, None);
    r
}

fn rgb(p: [u8; 4]) -> [u8; 3] {
    [p[0], p[1], p[2]]
}

fn near(a: [u8; 4], b: Color, tol: u8) -> bool {
    a[0].abs_diff(b.r) <= tol
        && a[1].abs_diff(b.g) <= tol
        && a[2].abs_diff(b.b) <= tol
        && a[3].abs_diff(b.a) <= tol
}

#[test]
fn a_rect_lands_where_the_page_puts_it_top_left_origin() {
    let r = draw(40.0, 30.0, 1.0, |c| {
        c.fill_rect(Rect::new(10.0, 5.0, 10.0, 10.0), RED)
    });
    assert_eq!(r.px(), (40, 30));
    assert_eq!(rgb(r.pixel(15, 10)), [255, 0, 0]);
    // above and left of it: the background
    assert_eq!(rgb(r.pixel(15, 2)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(5, 10)), [255, 255, 255]);
    // y grows down: the rect isn't at the bottom
    assert_eq!(rgb(r.pixel(15, 25)), [255, 255, 255]);
}

#[test]
fn retina_draws_twice_the_pixels() {
    let r = draw(20.0, 10.0, 2.0, |c| {
        c.fill_rect(Rect::new(5.0, 0.0, 5.0, 5.0), BLUE)
    });
    assert_eq!(r.px(), (40, 20));
    assert_eq!(rgb(r.pixel(10, 0)), [0, 0, 255]);
    assert_eq!(rgb(r.pixel(19, 9)), [0, 0, 255]);
    assert_eq!(rgb(r.pixel(20, 10)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(9, 0)), [255, 255, 255]);
}

/// Paths through CoreGraphics (ADR-0273), as `rwg-win`'s test: a circle
/// fills its inside, two nested circles leave a hole under `EvenOdd` only,
/// a stroke covers its width and a square cap reaches past the end.
#[test]
fn paths_fill_and_stroke() {
    use std::f32::consts::TAU;
    let circle = |b: &mut rwg_gfx::PathBuilder, r: f32| {
        b.arc(Point::new(20.0, 20.0), r, 0.0, TAU).close();
    };
    let mut b = rwg_gfx::PathBuilder::new();
    circle(&mut b, 16.0);
    let disc = b.build();
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.fill_path(&disc, FillRule::NonZero, RED)
    });
    assert_eq!(rgb(r.pixel(20, 20)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(20, 6)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(2, 2)), [255, 255, 255]);

    circle(&mut b, 16.0);
    circle(&mut b, 8.0);
    let ring = b.build();
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.fill_path(&ring, FillRule::EvenOdd, RED)
    });
    assert_eq!(rgb(r.pixel(20, 20)), [255, 255, 255], "a hole");
    assert_eq!(rgb(r.pixel(20, 8)), [255, 0, 0], "the ring");
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.fill_path(&ring, FillRule::NonZero, RED)
    });
    assert_eq!(rgb(r.pixel(20, 20)), [255, 0, 0], "no hole");

    let line = Path::polyline(&[Point::new(10.0, 20.0), Point::new(30.0, 20.0)]);
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.stroke_path(&line, &Stroke::new(6.0), RED)
    });
    assert_eq!(rgb(r.pixel(20, 18)), [255, 0, 0], "within its width");
    assert_eq!(rgb(r.pixel(20, 26)), [255, 255, 255], "past its width");
    assert_eq!(rgb(r.pixel(32, 20)), [255, 255, 255], "a butt cap stops");
    let square = Stroke::new(6.0).cap(LineCap::Square);
    let r = draw(40.0, 40.0, 1.0, |c| c.stroke_path(&line, &square, RED));
    assert_eq!(rgb(r.pixel(32, 20)), [255, 0, 0], "a square one doesn't");
}

#[test]
fn a_rounded_rect_leaves_its_corners_out() {
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.fill_round_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Corners::uniform(15.0), RED)
    });
    assert_eq!(rgb(r.pixel(1, 1)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(38, 38)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(20, 20)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(20, 1)), [255, 0, 0]);
}

#[test]
fn a_clip_masks_and_pops() {
    let r = draw(40.0, 20.0, 1.0, |c| {
        c.push_clip_rect(Rect::new(0.0, 0.0, 20.0, 20.0), Corners::default());
        c.fill_rect(Rect::new(0.0, 0.0, 40.0, 10.0), RED);
        c.pop_clip();
        c.fill_rect(Rect::new(0.0, 10.0, 40.0, 10.0), BLUE);
    });
    assert_eq!(rgb(r.pixel(10, 5)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(30, 5)), [255, 255, 255]);
    // after the pop nothing is clipped
    assert_eq!(rgb(r.pixel(30, 15)), [0, 0, 255]);
}

#[test]
fn a_rounded_clip_cuts_the_corner() {
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.push_clip_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Corners::uniform(20.0));
        c.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), RED);
        c.pop_clip();
    });
    assert_eq!(rgb(r.pixel(1, 1)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(20, 20)), [255, 0, 0]);
}

#[test]
fn opacity_blends_the_group_once() {
    let r = draw(20.0, 20.0, 1.0, |c| {
        c.push_opacity(0.5);
        // two overlapping rects: a group, so the overlap isn't darker
        c.fill_rect(Rect::new(0.0, 0.0, 15.0, 20.0), BLACK);
        c.fill_rect(Rect::new(5.0, 0.0, 15.0, 20.0), BLACK);
        c.pop_opacity();
    });
    let a = r.pixel(2, 10);
    let both = r.pixel(10, 10);
    assert!((120..=135).contains(&a[0]), "half black on white: {a:?}");
    assert_eq!(a, both, "the overlap is the same grey");
}

#[test]
fn a_transform_moves_what_it_wraps() {
    let r = draw(40.0, 20.0, 1.0, |c| {
        c.push_transform(Affine::translate(20.0, 0.0));
        c.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), RED);
        c.pop_transform();
        c.fill_rect(Rect::new(0.0, 10.0, 10.0, 10.0), BLUE);
    });
    assert_eq!(rgb(r.pixel(25, 5)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(5, 5)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(5, 15)), [0, 0, 255]);
}

#[test]
fn a_transform_keeps_rwgs_matrix_order() {
    // a shear along x: x' = x + 1 * y, so a box's lower rows lean right
    let shear = Affine {
        a: 1.0,
        b: 1.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };
    let p = shear.transform_point(Point::new(2.0, 18.0));
    let r = draw(60.0, 20.0, 1.0, |c| {
        c.push_transform(shear);
        c.fill_rect(Rect::new(0.0, 0.0, 4.0, 20.0), RED);
        c.pop_transform();
    });
    assert_eq!(rgb(r.pixel(p.x as usize, p.y as usize)), [255, 0, 0]);
    assert_eq!(rgb(r.pixel(2, 18)), [255, 255, 255]);
}

#[test]
fn a_damage_clip_keeps_the_rest_of_the_last_frame() {
    let mut r = draw(40.0, 20.0, 1.0, |c| {
        c.fill_rect(Rect::new(0.0, 0.0, 40.0, 20.0), RED)
    });
    // the next frame is all blue, but only its left half is redrawn
    let mut rec = RecordingCanvas::new(Size::new(40.0, 20.0));
    rec.fill_rect(Rect::new(0.0, 0.0, 40.0, 20.0), BLUE);
    r.render(
        WHITE,
        &rec.finish(),
        Some(Rect::new(0.0, 0.0, 20.0, 20.0)),
        None,
    );
    assert_eq!(rgb(r.pixel(10, 10)), [0, 0, 255]);
    assert_eq!(rgb(r.pixel(30, 10)), [255, 0, 0]);
}

#[test]
fn a_linear_gradient_runs_from_its_first_stop_to_its_last() {
    let g = Gradient::Linear {
        angle_deg: 90.0, // to right
        corner: None,
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: RED,
            },
            GradientStop {
                offset: 1.0,
                color: BLUE,
            },
        ],
    };
    let r = draw(100.0, 10.0, 1.0, |c| {
        c.fill_gradient(Rect::new(0.0, 0.0, 100.0, 10.0), Corners::default(), &g)
    });
    let left = r.pixel(1, 5);
    let right = r.pixel(98, 5);
    assert!(left[0] > 240 && left[2] < 15, "{left:?}");
    assert!(right[2] > 240 && right[0] < 15, "{right:?}");
}

#[test]
fn a_radial_gradient_is_its_first_colour_in_the_middle() {
    let g = Gradient::Radial(Box::new(rwg_gfx::Radial::new(vec![
        GradientStop {
            offset: 0.0,
            color: RED,
        },
        GradientStop {
            offset: 1.0,
            color: BLUE,
        },
    ])));
    let r = draw(100.0, 50.0, 1.0, |c| {
        c.fill_gradient(Rect::new(0.0, 0.0, 100.0, 50.0), Corners::default(), &g)
    });
    let mid = r.pixel(50, 25);
    let corner = r.pixel(0, 0);
    assert!(mid[0] > 230 && mid[2] < 30, "{mid:?}");
    assert!(corner[2] > 230 && corner[0] < 30, "{corner:?}");
}

#[test]
fn a_border_has_a_colour_per_side() {
    let b = BorderSpec {
        widths: rwg_geom::Edges {
            top: 4.0,
            right: 4.0,
            bottom: 4.0,
            left: 4.0,
        },
        color_top: RED,
        color_right: BLUE,
        color_bottom: GREEN,
        color_left: BLACK,
        styles: Default::default(),
    };
    for corners in [Corners::default(), Corners::uniform(10.0)] {
        let r = draw(60.0, 60.0, 1.0, |c| {
            c.stroke_border(Rect::new(0.0, 0.0, 60.0, 60.0), corners, &b)
        });
        assert!(near(r.pixel(30, 1), RED, 2), "{corners:?}");
        assert!(near(r.pixel(58, 30), BLUE, 2), "{corners:?}");
        assert!(near(r.pixel(30, 58), GREEN, 2), "{corners:?}");
        assert!(near(r.pixel(1, 30), BLACK, 2), "{corners:?}");
        // the inside is left alone
        assert_eq!(rgb(r.pixel(30, 30)), [255, 255, 255], "{corners:?}");
    }
}

/// A hairline border with a colour per side and rounded corners, off the
/// pixel grid (a 0.5px edge at 2x, a box at a half point): every side
/// shows at its full colour - a mask exactly the hairline wide left two of
/// them at a quarter (ADR-0256).
#[test]
fn a_hairline_border_of_two_colours_shows_every_side() {
    let b = BorderSpec {
        widths: rwg_geom::Edges {
            top: 0.5,
            right: 0.5,
            bottom: 0.5,
            left: 0.5,
        },
        color_top: BLACK,
        color_right: BLACK,
        color_bottom: RED,
        color_left: BLACK,
        styles: Default::default(),
    };
    for at in [0.0, 0.25, 0.5] {
        let r = draw(40.0, 40.0, 2.0, |c| {
            c.stroke_border(
                Rect::new(10.0 + at, 10.0 + at, 14.0, 14.0),
                Corners::uniform(4.0),
                &b,
            )
        });
        // the darkest pixel of each side's middle, across its edge
        let dark = |xs: &[(usize, usize)]| xs.iter().map(|&(x, y)| r.pixel(x, y)[0]).min().unwrap();
        let mid = (2.0 * (17.0 + at)) as usize;
        let edge = |v: f32| (2.0 * v) as usize;
        let top = dark(&[(mid, edge(10.0 + at)), (mid, edge(10.0 + at) + 1)]);
        let left = dark(&[(edge(10.0 + at), mid), (edge(10.0 + at) + 1, mid)]);
        let right = dark(&[(edge(24.0 + at) - 1, mid), (edge(24.0 + at), mid)]);
        assert!(
            top < 140 && left < 140 && right < 140,
            "at {at}: {top} {left} {right}"
        );
    }
}

#[test]
fn a_rounded_border_of_one_colour_is_a_ring() {
    let b = BorderSpec {
        widths: rwg_geom::Edges::all(3.0),
        color_top: RED,
        color_right: RED,
        color_bottom: RED,
        color_left: RED,
        styles: Default::default(),
    };
    let r = draw(60.0, 60.0, 1.0, |c| {
        c.stroke_border(Rect::new(0.0, 0.0, 60.0, 60.0), Corners::uniform(20.0), &b)
    });
    assert!(near(r.pixel(30, 1), RED, 2));
    assert_eq!(rgb(r.pixel(30, 30)), [255, 255, 255]);
    // outside the rounded corner
    assert_eq!(rgb(r.pixel(1, 1)), [255, 255, 255]);
}

#[test]
fn a_box_shadow_falls_outside_the_box_and_not_under_it() {
    let r = draw(100.0, 100.0, 2.0, |c| {
        c.box_shadow(
            Rect::new(30.0, 30.0, 40.0, 40.0),
            Corners::default(),
            BLACK,
            Point::new(10.0, 10.0),
            0.0,
            0.0,
            false,
        )
    });
    // offset down-right by 10: the shadow shows past the box's right and
    // bottom edges (px are at scale 2)
    assert_eq!(rgb(r.pixel(150, 150)), [0, 0, 0], "below right of the box");
    // not under the box itself (CSS)
    assert_eq!(rgb(r.pixel(100, 100)), [255, 255, 255], "under the box");
    // not up-left of it
    assert_eq!(rgb(r.pixel(50, 50)), [255, 255, 255]);
}

#[test]
fn a_blurred_shadow_fades() {
    let r = draw(100.0, 100.0, 1.0, |c| {
        c.box_shadow(
            Rect::new(30.0, 30.0, 40.0, 40.0),
            Corners::uniform(4.0),
            BLACK,
            Point::new(0.0, 0.0),
            10.0,
            0.0,
            false,
        )
    });
    let near_edge = r.pixel(72, 50)[0];
    let farther = r.pixel(78, 50)[0];
    assert!(near_edge < farther, "{near_edge} then {farther}");
    assert!(near_edge < 200, "some shadow at the edge: {near_edge}");
    assert_eq!(rgb(r.pixel(95, 50)), [255, 255, 255]);
}

/// A 2 x 2 image: red, green / blue, white.
fn quad_image() -> ImageHandle {
    let px = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    ImageHandle(Arc::new(DecodedImage {
        width: 2,
        height: 2,
        rgba: px.concat(),
    }))
}

#[test]
fn an_image_draws_upright() {
    let img = quad_image();
    let r = draw(20.0, 20.0, 1.0, |c| {
        c.draw_image(Rect::new(0.0, 0.0, 20.0, 20.0), img, 1.0, false)
    });
    assert!(
        near(r.pixel(2, 2), RED, 30),
        "top-left: {:?}",
        r.pixel(2, 2)
    );
    assert!(near(
        r.pixel(17, 2),
        Color {
            r: 0,
            g: 255,
            b: 0,
            a: 255
        },
        30
    ));
    assert!(
        near(r.pixel(2, 17), BLUE, 30),
        "bottom-left: {:?}",
        r.pixel(2, 17)
    );
}

#[test]
fn a_tiled_image_repeats_from_the_boxs_corner() {
    let img = quad_image();
    let r = draw(10.0, 10.0, 1.0, |c| {
        c.draw_image(Rect::new(2.0, 2.0, 6.0, 6.0), img, 1.0, true)
    });
    // native size: one px a pixel, red at the box's corner and every
    // second px from it
    assert!(near(r.pixel(2, 2), RED, 30), "{:?}", r.pixel(2, 2));
    assert!(near(r.pixel(4, 4), RED, 30), "{:?}", r.pixel(4, 4));
    assert!(near(r.pixel(2, 3), BLUE, 30), "{:?}", r.pixel(2, 3));
    // outside the box: nothing
    assert_eq!(rgb(r.pixel(0, 0)), [255, 255, 255]);
    assert_eq!(rgb(r.pixel(9, 9)), [255, 255, 255]);
}

#[test]
fn a_decoration_line_dotted_leaves_gaps_solid_doesnt() {
    let line = |style| DecorationLine {
        p0: Point::new(0.0, 5.0),
        p1: Point::new(100.0, 5.0),
        thickness: 2.0,
        color: BLACK,
        style,
        wave_amplitude: None,
        wave_wavelength: None,
    };
    let ink = |r: &Renderer| (0..100).filter(|&x| r.pixel(x, 5)[0] < 128).count();
    let solid = draw(100.0, 10.0, 1.0, |c| {
        c.draw_decoration_line(line(LineStyle::Solid))
    });
    let dotted = draw(100.0, 10.0, 1.0, |c| {
        c.draw_decoration_line(line(LineStyle::Dotted))
    });
    let dashed = draw(100.0, 10.0, 1.0, |c| {
        c.draw_decoration_line(line(LineStyle::Dashed))
    });
    assert!(ink(&solid) >= 98, "{}", ink(&solid));
    assert!(ink(&dotted) < 70 && ink(&dotted) > 20, "{}", ink(&dotted));
    assert!(ink(&dashed) < 70 && ink(&dashed) > 30, "{}", ink(&dashed));
}

#[test]
fn a_wavy_line_leaves_its_centre_line() {
    let r = draw(100.0, 20.0, 1.0, |c| {
        c.draw_decoration_line(DecorationLine {
            p0: Point::new(0.0, 10.0),
            p1: Point::new(100.0, 10.0),
            thickness: 1.0,
            color: BLACK,
            style: LineStyle::Wavy,
            wave_amplitude: Some(4.0),
            wave_wavelength: Some(20.0),
        })
    });
    let above = (0..100).any(|x| (4..8).any(|y| r.pixel(x, y)[0] < 160));
    let below = (0..100).any(|x| (12..16).any(|y| r.pixel(x, y)[0] < 160));
    assert!(above && below);
}

#[test]
fn draw_text_inks_below_its_top_left_corner() {
    let run = TextRun {
        text: "Hello".into(),
        font_family: "system-ui, sans-serif".into(),
        font_size: 20.0,
        font_weight: 400,
        italic: false,
        color: BLACK,
        letter_spacing: 0.0,
        wrap_width: None,
        align: 0,
        line_height: 24.0,
        underline: false,
        line_through: false,
    };
    let r = draw(100.0, 40.0, 1.0, |c| {
        c.draw_text(Point::new(10.0, 10.0), &run)
    });
    let inked = |y0: usize, y1: usize| (0..100).any(|x| (y0..y1).any(|y| r.pixel(x, y)[0] < 128));
    assert!(inked(10, 34), "the glyphs are under the corner");
    assert!(
        !inked(0, 9),
        "nothing above it: the text isn't upside down or off"
    );
    // left to right from x = 10
    assert!(!(0..9).any(|x| (0..40).any(|y| r.pixel(x, y)[0] < 128)));
}

#[test]
fn glyph_runs_from_coretext_ink_at_their_baseline() {
    use rwg_layout::TextShaper;
    let mut st = rwg_css::properties::ComputedStyle::initial();
    st.font_family = "system-ui".into();
    st.font_size = 20.0;
    let shaped = rwg_text::CoreTextText::new().shape("Hello", &st);
    assert!(!shaped.runs.is_empty());
    let r = draw(100.0, 40.0, 1.0, |c| {
        c.draw_glyphs(Point::new(10.0, 30.0), &shaped.runs, BLACK)
    });
    let inked = |y0: usize, y1: usize| (0..100).any(|x| (y0..y1).any(|y| r.pixel(x, y)[0] < 128));
    assert!(inked(12, 31), "glyphs above the baseline");
    assert!(
        !inked(32, 40),
        "nothing below it ('Hello' has no descender)"
    );
    assert!(!inked(0, 8), "nothing far above it");
}

#[test]
fn a_punched_rect_is_transparent_but_keeps_its_content() {
    let mut rec = RecordingCanvas::new(Size::new(40.0, 40.0));
    rec.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), BLUE);
    rec.enter_node(7);
    rec.begin_background();
    rec.fill_rect(Rect::new(0.0, 0.0, 40.0, 10.0), RED);
    rec.fill_round_rect(Rect::new(0.0, 0.0, 4.0, 4.0), Corners::default(), RED);
    rec.end_background();
    rec.fill_rect(Rect::new(30.0, 0.0, 4.0, 4.0), GREEN);
    rec.draw_decoration_line(DecorationLine {
        p0: Point::new(0.0, 5.0),
        p1: Point::new(40.0, 5.0),
        thickness: 2.0,
        color: GREEN,
        style: LineStyle::Solid,
        wave_amplitude: None,
        wave_wavelength: None,
    });
    rec.leave_node();
    let list = rec.finish();
    let mut r = Renderer::new(Size::new(40.0, 40.0), 1.0).unwrap();
    // a damage clip elsewhere: the punch is made all the same
    r.render(
        WHITE,
        &list,
        Some(Rect::new(0.0, 30.0, 40.0, 10.0)),
        Some((Rect::new(0.0, 0.0, 40.0, 10.0), Some(7))),
    );
    assert_eq!(r.pixel(20, 1)[3], 0, "the title's own fill is gone");
    assert_eq!(r.pixel(1, 1)[3], 0, "the rounded background is gone");
    assert_eq!(rgb(r.pixel(31, 1)), [0, 128, 0], "control fill stays");
    assert!(
        near(r.pixel(20, 5), GREEN, 40),
        "its content stays: {:?}",
        r.pixel(20, 5)
    );
    assert_eq!(rgb(r.pixel(20, 35)), [0, 0, 255], "below: the page");
}

#[test]
fn a_material_box_is_cleared_and_what_follows_paints_over_it() {
    // ADR-0271: the page under it is gone, round corners kept; its tint
    // and content are drawn on the cleared pixels
    let r = draw(40.0, 40.0, 1.0, |c| {
        c.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), BLUE);
        c.material(
            Rect::new(0.0, 0.0, 30.0, 30.0),
            Corners::uniform(10.0),
            "sidebar",
        );
        c.fill_rect(Rect::new(10.0, 10.0, 5.0, 5.0), GREEN);
    });
    assert_eq!(r.pixel(20, 25)[3], 0, "cleared: {:?}", r.pixel(20, 25));
    assert_eq!(rgb(r.pixel(1, 1)), [0, 0, 255], "outside the round corner");
    assert!(near(r.pixel(12, 12), GREEN, 10), "{:?}", r.pixel(12, 12));
    assert_eq!(rgb(r.pixel(35, 35)), [0, 0, 255], "outside the box");
}

#[test]
fn a_bounded_opacity_layer_keeps_transformed_content() {
    let r = draw(60.0, 60.0, 2.0, |c| {
        c.push_transform(Affine::translate(30.0, 30.0));
        c.push_opacity(0.5);
        c.fill_rect(Rect::new(0.0, 0.0, 20.0, 20.0), BLACK);
        c.pop_opacity();
        c.pop_transform();
    });
    let p = r.pixel(80, 80);
    assert!((120..=135).contains(&p[0]), "half black at (40, 40): {p:?}");
    assert_eq!(rgb(r.pixel(40, 40)), [255, 255, 255], "nothing outside it");
}

/// ADR-0259: a frame redrawn only inside the damage the engine computes
/// for a re-recorded list (`DisplayList::damage_from`, grown a point as
/// the window grows it) has the same pixels as the frame drawn whole -
/// each of a box moved and grown, rotated, faded, a shadow and italic
/// glyphs moved, on its own (together, one's damage would hide another's).
#[test]
fn a_frame_redrawn_inside_its_damage_is_the_frame_drawn_whole() {
    use rwg_layout::TextShaper;
    let mut st = rwg_css::properties::ComputedStyle::initial();
    st.font_family = "system-ui".into();
    st.font_size = 28.0;
    st.font_style = rwg_css::properties::FontStyle::Italic;
    let text = rwg_text::CoreTextText::new().shape("fjWg", &st);
    // [box, rotation, opacity, shadow, glyphs]
    let scene = |t: [f32; 5]| {
        let mut rec = RecordingCanvas::new(Size::new(160.0, 120.0));
        rec.fill_rect(Rect::new(0.0, 0.0, 160.0, 120.0), Color::rgb(240, 240, 240));
        rec.fill_rect(
            Rect::new(10.0 + t[0] * 20.0, 10.0, 30.0 + t[0] * 10.0, 12.0),
            RED,
        );
        rec.push_clip_rect(Rect::new(0.0, 30.0, 100.0, 50.0), Corners::default());
        rec.push_opacity(1.0 - t[2] * 0.5);
        rec.push_transform(
            Affine::translate(-60.0, -55.0)
                .then(Affine::rotate(t[1] * 0.6))
                .then(Affine::translate(60.0, 55.0)),
        );
        rec.fill_rect(Rect::new(40.0, 40.0, 40.0, 30.0), BLUE);
        rec.pop_transform();
        rec.pop_opacity();
        rec.pop_clip();
        rec.box_shadow(
            Rect::new(110.0, 40.0 + t[3] * 15.0, 30.0, 20.0),
            Corners::default(),
            BLACK,
            Point::new(3.0, 3.0),
            6.0,
            0.0,
            false,
        );
        rec.draw_glyphs(Point::new(10.0 + t[4] * 7.0, 100.0), &text.runs, GREEN);
        rec.finish()
    };
    let old = scene([0.0; 5]);
    let mut first = Renderer::new(Size::new(160.0, 120.0), 2.0).unwrap();
    first.render(WHITE, &old, None, None);
    for which in 0..5 {
        let mut t = [0.0; 5];
        t[which] = 1.0;
        let new = scene(t);
        let damage = new.damage_from(&old).expect("bounded");
        assert!(
            !damage.is_empty() && damage.w < 160.0,
            "{which}: {damage:?}"
        );
        let mut partial = Renderer::new(Size::new(160.0, 120.0), 2.0).unwrap();
        partial.render(WHITE, &old, None, None);
        let grown = Rect::from_ltrb(
            damage.x - 1.0,
            damage.y - 1.0,
            damage.right() + 1.0,
            damage.bottom() + 1.0,
        );
        partial.render(WHITE, &new, Some(grown), None);
        let mut whole = Renderer::new(Size::new(160.0, 120.0), 2.0).unwrap();
        whole.render(WHITE, &new, None, None);
        for y in 0..240 {
            for x in 0..320 {
                let (p, w) = (partial.pixel(x, y), whole.pixel(x, y));
                assert!(
                    p.iter().zip(w).all(|(a, b)| a.abs_diff(b) <= 1),
                    "change {which}: ({x}, {y}) {p:?} vs {w:?}, damage {damage:?}"
                );
            }
        }
    }
}

/// A resize to the same pixels keeps the bitmap (and what's on it); to
/// others, a new bitmap at the new size and scale, drawn whole.
#[test]
fn a_resize_keeps_the_bitmap_only_at_the_same_pixels() {
    let mut r = draw(20.0, 10.0, 2.0, |c| {
        c.fill_rect(Rect::new(0.0, 0.0, 20.0, 10.0), RED)
    });
    let kept = r.image().expect("an image");
    assert!(r.resize(Size::new(20.0, 10.0), 2.0));
    assert_eq!(rgb(r.pixel(39, 19)), [255, 0, 0], "the same bitmap");
    assert!(r.resize(Size::new(30.0, 10.0), 1.0));
    assert_eq!(r.size(), Size::new(30.0, 10.0));
    let image = r.image().expect("an image");
    assert_eq!(CGImage::width(Some(&image)), 30);
    assert_eq!(
        CGImage::width(Some(&kept)),
        40,
        "the old image keeps its pixels"
    );
    r.render(
        WHITE,
        &RecordingCanvas::new(Size::new(30.0, 10.0)).finish(),
        None,
        None,
    );
    assert_eq!(rgb(r.pixel(29, 9)), [255, 255, 255]);
}

/// Run with cargo test --release -p rwg-mac --lib retained_replay_timing
/// -- --ignored --nocapture. Excludes recording and window presentation.
#[test]
#[ignore = "offscreen CoreGraphics timing probe"]
fn retained_replay_timing() {
    use rwg_layout::TextShaper;
    use std::time::Instant;

    let size = Size::new(800., 600.);
    let mut r = Renderer::new(size, 2.).unwrap();
    let mut style = rwg_css::properties::ComputedStyle::initial();
    style.font_family = "system-ui".into();
    let text = rwg_text::CoreTextText::new().shape("Retained row", &style);
    assert!(!text.runs.is_empty());
    for (name, rows, glyphs) in [
        ("short", 30, true),
        ("dense", 2048, false),
        ("solid", 100_000, false),
        ("text", 10_000, true),
    ] {
        let mut rec = RecordingCanvas::new(size);
        rec.push_transform(Affine::IDENTITY);
        for i in 0..rows {
            let rect = if name == "dense" {
                Rect::new((i % 64) as f32 * 12., (i / 64) as f32 * 18., 11., 17.)
            } else {
                Rect::new(0., i as f32 * 20., 800., 19.)
            };
            rec.fill_rect(rect, RED);
            if glyphs {
                rec.draw_glyphs(Point::new(8., rect.y + 15.), &text.runs, BLACK);
            }
        }
        rec.pop_transform();
        let mut list = rec.finish();
        for (mode, clip) in [
            ("full", None),
            ("partial", Some(Rect::new(12., 44., 60., 14.))),
        ] {
            let mut times = Vec::new();
            for frame in 0..25 {
                if clip.is_none() && rows >= 10_000 {
                    let y = if frame % 2 == 0 { -4000. } else { -4020. };
                    assert!(
                        list.set_cmd(0, rwg_gfx::DrawCmd::PushTransform(Affine::translate(0., y)))
                    );
                }
                let start = Instant::now();
                r.render(WHITE, &list, clip, None);
                let ns = start.elapsed().as_nanos();
                if frame == 0 && clip.is_none() {
                    eprintln!("{name} cold {ns} ns");
                }
                if frame >= 4 {
                    times.push(ns);
                }
            }
            times.sort_unstable();
            eprintln!("{name} {mode} {} ns", times[times.len() / 2]);
        }
    }
}

#[test]
fn clipped_replay_matches_unfiltered_coregraphics_pixels() {
    use rwg_layout::TextShaper;

    let size = Size::new(160., 120.);
    let whole = Rect::new(0., 0., size.w, size.h);
    let mut style = rwg_css::properties::ComputedStyle::initial();
    style.font_family = "system-ui".into();
    style.font_style = rwg_css::properties::FontStyle::Italic;
    style.font_size = 18.;
    let mut runs = rwg_text::CoreTextText::new().shape("fjWg", &style).runs;
    runs[0].glyphs[0].dx = -9.;
    runs[0].glyphs[1].dy = 5.;
    assert!(crate::text::glyph_bounds(Point::new(20., 20.), &runs).is_some());
    let mut rec = RecordingCanvas::new(size);
    rec.push_transform(Affine::IDENTITY);
    for i in 0..640 {
        let y = i as f32 * 24.;
        rec.fill_rect(
            Rect::new(0., y, 100., 22.),
            if i % 2 == 0 { RED } else { GREEN },
        );
        rec.draw_glyphs(Point::new(20., y + 18.), &runs, BLACK);
        rec.push_clip_rect(Rect::new(100., y, 20., 16.), Corners::uniform(4.));
        rec.fill_rect(Rect::new(98., y, 24., 20.), BLUE);
        rec.pop_clip();
    }
    rec.pop_transform();
    // An invisible group must still consume its entry in the layer prepass.
    rec.push_opacity(0.3);
    rec.fill_rect(Rect::new(0., 500., 2., 2.), RED);
    rec.pop_opacity();
    rec.push_opacity(0.5);
    rec.push_transform(Affine::rotate(0.1));
    rec.fill_rect(Rect::new(12., 8., 50., 40.), BLUE);
    rec.fill_rect(Rect::new(30., 8., 32., 40.), RED);
    rec.pop_transform();
    rec.pop_opacity();
    rec.box_shadow(
        Rect::new(130., 24., 12., 24.),
        Corners::ZERO,
        BLACK,
        Point::new(-6., 0.),
        8.,
        0.,
        false,
    );
    let mut list = rec.finish();
    for scale in [1., 1.25, 2.] {
        let mut actual = Renderer::new(size, scale).unwrap();
        let mut reference = Renderer::new(size, scale).unwrap();
        for (scroll, clip) in [
            (0., None),
            (24., Some(Rect::new(8., 8., 120., 40.))),
            (12000., None),
            (0., Some(whole)),
        ] {
            assert!(list.set_cmd(
                0,
                rwg_gfx::DrawCmd::PushTransform(Affine::translate(0., -scroll))
            ));
            actual.render(WHITE, &list, clip, None);
            // The same native clip, but send every command to CoreGraphics.
            let area = clip.unwrap_or(whole);
            CGContext::save_g_state(Some(&reference.ctx));
            CGContext::clip_to_rect(Some(&reference.ctx), cg_rect(area));
            reference.fill_rect(area, WHITE);
            reference.layers = bounds::opacity_layers(list.iter());
            reference.next_layer = 0;
            list.replay(&mut reference);
            CGContext::restore_g_state(Some(&reference.ctx));
            for y in 0..actual.px.1 {
                for x in 0..actual.px.0 {
                    assert_eq!(
                        actual.pixel(x, y),
                        reference.pixel(x, y),
                        "scale {scale}, scroll {scroll}, clip {clip:?}, pixel ({x},{y})"
                    );
                }
            }
        }
    }
}

#[test]
fn uncertain_glyph_bounds_keep_the_draw() {
    use rwg_layout::TextShaper;
    let style = rwg_css::properties::ComputedStyle::initial();
    let mut runs = rwg_text::CoreTextText::new().shape("A", &style).runs;
    let origin = Point::new(1., 10.);
    assert!(crate::text::glyph_bounds(origin, &[]).is_none());
    let color = rwg_text::CoreTextText::new().shape("a\u{1F600}", &style);
    assert!(crate::text::glyph_bounds(origin, &color.runs).is_none());
    runs[0].glyphs[0].dx = f32::NAN;
    assert!(crate::text::glyph_bounds(origin, &runs).is_none());
    runs[0].glyphs[0].dx = 0.;
    runs[0].face = rwg_gfx::FontFace(Arc::new(()));
    assert!(crate::text::glyph_bounds(origin, &runs).is_none());
}
