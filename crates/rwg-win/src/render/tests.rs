use super::*;
use rwg_gfx::DecodedImage;
use std::sync::Arc;

#[test]
fn square_dashes_have_perpendicular_caps_on_straight_runs() {
    let pixels = render(200, 120, Color::TRANSPARENT, |r| {
        let mut b = border(Edges::all(6.0), [Color::rgba(32, 128, 192, 128); 4]);
        b.styles = [rwg_gfx::BorderStyle::Dashed; 4];
        r.stroke_border(Rect::new(10.0, 10.0, 180.0, 100.0), Corners::ZERO, &b);
    });
    for x in 30..170 {
        assert!(
            px(&pixels, 200, x, 11)
                .3
                .abs_diff(px(&pixels, 200, x, 14).3)
                <= 2,
            "straight dash cap must not slope across its width at {x}"
        );
    }
}

#[test]
fn styled_borders_leave_transparent_gaps_without_double_blending_corners() {
    use rwg_gfx::BorderStyle;
    for style in [
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
        BorderStyle::Groove,
        BorderStyle::Ridge,
        BorderStyle::Inset,
        BorderStyle::Outset,
    ] {
        for radius in [0.0, 12.0] {
            let pixels = render(100, 80, Color::TRANSPARENT, |r| {
                let mut b = border(Edges::all(6.0), [Color::rgba(32, 128, 192, 128); 4]);
                b.styles = [style; 4];
                r.stroke_border(
                    Rect::new(10.0, 10.0, 80.0, 60.0),
                    Corners::uniform(radius),
                    &b,
                );
            });
            assert!(
                pixels.iter().any(|p| p.3 == 128),
                "{style:?} must preserve alpha"
            );
            assert!(
                pixels.iter().all(|p| p.3 <= 128),
                "{style:?} must not blend a corner twice"
            );
            assert_eq!(
                px(&pixels, 100, 50, 40).3,
                0,
                "interior must stay transparent"
            );
            if matches!(style, BorderStyle::Dashed | BorderStyle::Dotted) {
                assert!(
                    (30..70).any(|x| px(&pixels, 100, x, 12).3 == 0),
                    "real transparent pattern gaps"
                );
            }
            if style == BorderStyle::Double {
                assert_eq!(
                    px(&pixels, 100, 50, 13).3,
                    0,
                    "transparent gap between double bands"
                );
            }
        }
    }
}

/// Render `paint` into a fresh `w x h` off-screen surface and read the
/// result back as `(r, g, b, a)` per pixel, row-major. `clear` seeds the
/// whole surface first, so a pixel that stayed `clear` means nothing
/// drew there. WIC returns premultiplied bytes: opaque colour tests can
/// compare them directly; transparent-surface tests inspect alpha.
fn render(
    w: u32,
    h: u32,
    clear: Color,
    paint: impl FnOnce(&mut Renderer),
) -> Vec<(u8, u8, u8, u8)> {
    let (mut r, bitmap) = Renderer::new_offscreen(w, h).expect("offscreen renderer");
    // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
    // (module docs, "Safety")
    unsafe {
        r.rt.BeginDraw();
        r.rt.SetTransform(&mat(Affine::IDENTITY));
        r.rt.Clear(Some(&colf(clear)));
    }
    paint(&mut r);
    // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
    // (module docs, "Safety")
    unsafe { r.rt.EndDraw(None, None) }.expect("EndDraw");

    let stride = w * 4;
    let mut buf = vec![0u8; (stride * h) as usize];
    // SAFETY: WIC CopyPixels into `buf`, which holds `stride * height` bytes for the
    // whole bitmap (null rect = all of it)
    unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut buf) }.expect("CopyPixels");
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            let i = ((y * w + x) * 4) as usize;
            (buf[i + 2], buf[i + 1], buf[i], buf[i + 3]) // BGRA -> RGBA
        })
        .collect()
}

fn px(pixels: &[(u8, u8, u8, u8)], w: u32, x: u32, y: u32) -> (u8, u8, u8, u8) {
    pixels[(y * w + x) as usize]
}

#[test]
fn caption_punch_preserves_hover_and_discards_authored_background() {
    use rwg_gfx::RecordingCanvas;
    let mut canvas = RecordingCanvas::new(Size::new(40.0, 40.0));
    canvas.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), Color::WHITE);
    canvas.enter_node(7);
    canvas.begin_background();
    canvas.fill_rect(Rect::new(0.0, 0.0, 40.0, 20.0), Color::rgb(200, 0, 0));
    canvas.end_background();
    canvas.fill_rect(Rect::new(4.0, 4.0, 12.0, 12.0), Color::rgba(0, 0, 0, 24));
    canvas.leave_node();
    let list = canvas.finish();
    let (mut renderer, bitmap) = Renderer::new_offscreen(40, 40).unwrap();
    renderer
        .render(
            Some(Color::WHITE),
            &list,
            None,
            Some(Rect::new(0.0, 0.0, 40.0, 20.0)),
            Some(7),
        )
        .unwrap();
    let mut bytes = vec![0; 40 * 40 * 4];
    // SAFETY: the buffer contains exactly the requested bitmap stride and height.
    unsafe { bitmap.CopyPixels(std::ptr::null(), 40 * 4, &mut bytes) }.unwrap();
    assert_eq!(
        &bytes[(8 * 40 + 8) * 4..(8 * 40 + 8) * 4 + 4],
        &[0, 0, 0, 24],
        "hover survives as translucent foreground"
    );
    assert_eq!(
        &bytes[(2 * 40 + 2) * 4..(2 * 40 + 2) * 4 + 4],
        &[0, 0, 0, 0],
        "CSS background stays punched out"
    );
    assert_eq!(
        &bytes[(30 * 40 + 2) * 4..(30 * 40 + 2) * 4 + 4],
        &[255; 4],
        "body remains opaque"
    );
}

#[test]
fn fill_rect_paints_the_real_colour() {
    let pixels = render(20, 20, Color::WHITE, |r| {
        r.fill_rect(Rect::new(5.0, 5.0, 10.0, 10.0), Color::rgb(220, 40, 40));
    });
    assert_eq!(
        px(&pixels, 20, 0, 0),
        (255, 255, 255, 255),
        "outside the rect stays white"
    );
    assert_eq!(
        px(&pixels, 20, 10, 10),
        (220, 40, 40, 255),
        "inside the rect is red"
    );
}

/// Paths through Direct2D (ADR-0273): a circle's fill covers its inside
/// and not the square's corners; two circles one inside the other leave a
/// hole under `EvenOdd` and none under `NonZero`; a stroke paints along
/// the line, its cap reaching past the end point.
#[test]
fn paths_fill_and_stroke_with_real_pixels() {
    let red = Color::rgb(220, 40, 40);
    let circle = rwg_gfx::PathBuilder::new()
        .arc(Point::new(20.0, 20.0), 16.0, 0.0, std::f32::consts::TAU)
        .close()
        .build();
    let pixels = render(40, 40, Color::WHITE, |r| {
        r.fill_path(&circle, FillRule::NonZero, red)
    });
    assert_eq!(px(&pixels, 40, 20, 20), (220, 40, 40, 255), "the middle");
    assert_eq!(
        px(&pixels, 40, 20, 6),
        (220, 40, 40, 255),
        "near the top edge"
    );
    assert_eq!(px(&pixels, 40, 2, 2), (255, 255, 255, 255), "a corner");

    let ring = rwg_gfx::PathBuilder::new()
        .arc(Point::new(20.0, 20.0), 16.0, 0.0, std::f32::consts::TAU)
        .close()
        .arc(Point::new(20.0, 20.0), 8.0, 0.0, std::f32::consts::TAU)
        .close()
        .build();
    let even = render(40, 40, Color::WHITE, |r| {
        r.fill_path(&ring, FillRule::EvenOdd, red)
    });
    assert_eq!(px(&even, 40, 20, 20), (255, 255, 255, 255), "a hole");
    assert_eq!(px(&even, 40, 20, 8), (220, 40, 40, 255), "the ring");
    let nonzero = render(40, 40, Color::WHITE, |r| {
        r.fill_path(&ring, FillRule::NonZero, red)
    });
    assert_eq!(px(&nonzero, 40, 20, 20), (220, 40, 40, 255), "no hole");

    let line = Path::polyline(&[Point::new(10.0, 20.0), Point::new(30.0, 20.0)]);
    let butt = render(40, 40, Color::WHITE, |r| {
        r.stroke_path(&line, &Stroke::new(6.0), red)
    });
    assert_eq!(px(&butt, 40, 20, 20), (220, 40, 40, 255), "on the line");
    assert_eq!(
        px(&butt, 40, 20, 18),
        (220, 40, 40, 255),
        "within its width"
    );
    assert_eq!(
        px(&butt, 40, 20, 26),
        (255, 255, 255, 255),
        "past its width"
    );
    assert_eq!(
        px(&butt, 40, 32, 20),
        (255, 255, 255, 255),
        "a butt cap stops"
    );
    let square = render(40, 40, Color::WHITE, |r| {
        r.stroke_path(&line, &Stroke::new(6.0).cap(LineCap::Square), red)
    });
    assert_eq!(
        px(&square, 40, 32, 20),
        (220, 40, 40, 255),
        "a square one doesn't"
    );
}

/// ADR-0271, as `rwg-mac`'s test: under a material box the page is
/// cleared to transparent, its round corners kept; what follows (its
/// tint, its content) paints on the cleared pixels.
#[test]
fn a_material_box_is_cleared_and_what_follows_paints_over_it() {
    let (blue, green) = (Color::rgb(0, 0, 255), Color::rgb(0, 128, 0));
    let pixels = render(40, 40, Color::WHITE, |r| {
        r.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), blue);
        r.material(
            Rect::new(0.0, 0.0, 30.0, 30.0),
            Corners::uniform(10.0),
            "mica",
        );
        r.fill_rect(Rect::new(10.0, 10.0, 5.0, 5.0), green);
    });
    assert_eq!(
        px(&pixels, 40, 20, 25).3,
        0,
        "cleared: {:?}",
        px(&pixels, 40, 20, 25)
    );
    assert_eq!(
        px(&pixels, 40, 1, 1),
        (0, 0, 255, 255),
        "outside the round corner"
    );
    assert_eq!(px(&pixels, 40, 12, 12), (0, 128, 0, 255), "painted over it");
    assert_eq!(px(&pixels, 40, 35, 35), (0, 0, 255, 255), "outside the box");

    // inside an opacity group the group's own layer is cleared, not the
    // page under it: no material shows there
    let pixels = render(40, 40, Color::WHITE, |r| {
        r.fill_rect(Rect::new(0.0, 0.0, 40.0, 40.0), blue);
        r.push_opacity(0.5);
        r.material(Rect::new(0.0, 0.0, 30.0, 30.0), Corners::default(), "mica");
        r.pop_opacity();
    });
    assert_eq!(
        px(&pixels, 40, 20, 20),
        (0, 0, 255, 255),
        "{:?}",
        px(&pixels, 40, 20, 20)
    );
}

#[test]
fn outline_ring_paints_around_a_box_via_stroke_border() {
    // ADR-0056: CSS `outline` (rwg-paint's `paint_box_inner`) emits
    // exactly this shape -- a `stroke_border` at the border box outset
    // by `offset + width`, same `BorderSpec` machinery as `border`
    // itself. Checked here at the pixel level (not just "the right
    // DrawCmd was emitted", which `rwg-paint`'s own test already
    // covers) so a real D2D stroke-geometry regression would be caught,
    // the same reasoning `rounded_clip_actually_masks_the_corner` above
    // exists for clipping.
    //
    // Layout: a 20x20 white canvas, a red "content/border box" at
    // (6,6)-(14,14), and an outline ring (2px offset + 2px width, so its
    // outer edge sits at (2,2)-(18,18) and its band occupies x/y in
    // [2,4) or [16,18)) in blue.
    let pixels = render(20, 20, Color::WHITE, |r| {
        r.fill_rect(Rect::new(6.0, 6.0, 8.0, 8.0), Color::rgb(220, 40, 40));
        r.stroke_border(
            Rect::new(2.0, 2.0, 16.0, 16.0),
            Corners::ZERO,
            &BorderSpec {
                widths: rwg_geom::Edges::all(2.0),
                color_top: Color::rgb(0, 0, 220),
                color_right: Color::rgb(0, 0, 220),
                color_bottom: Color::rgb(0, 0, 220),
                color_left: Color::rgb(0, 0, 220),
                styles: Default::default(),
            },
        );
    });
    assert_eq!(
        px(&pixels, 20, 0, 0),
        (255, 255, 255, 255),
        "outside the ring stays white"
    );
    assert_eq!(
        px(&pixels, 20, 10, 3),
        (0, 0, 220, 255),
        "top band of the outline ring"
    );
    assert_eq!(
        px(&pixels, 20, 3, 10),
        (0, 0, 220, 255),
        "left band of the outline ring"
    );
    assert_eq!(
        px(&pixels, 20, 10, 5),
        (255, 255, 255, 255),
        "the offset gap between the ring's inner edge and the box stays white"
    );
    assert_eq!(
        px(&pixels, 20, 10, 10),
        (220, 40, 40, 255),
        "the box itself is unaffected"
    );
}

/// A genuine end-to-end pixel check (ADR-0056): a real `rwg_engine`
/// `Document` - CSS parsed, cascaded, laid out, painted into a real
/// `DisplayList` - replayed into this file's own offscreen D2D surface
/// and read back, rather than only asserting a `DrawCmd` shape (as
/// `rwg-paint`'s own tests do) or hand-building the display list (as
/// every other test in this module does). Exercises the whole chain
/// `behavior:checkbox`'s native paint (`Checkbox::paint`) depends on:
/// UA-sheet `:checked`/`:indeterminate` styling, `Document::set_checked`/
/// `set_indeterminate`, and the actual glyph-shaped strokes.
#[test]
fn checkbox_paints_a_real_checkmark_and_indeterminate_dash() {
    let mut d = rwg_engine::Document::new();
    d.set_viewport(rwg_geom::Size::new(40.0, 40.0));
    d.load_html(
        "<style>body{margin:0;padding:10px}</style>\
         <input id=c type=checkbox style=\"width:16px;height:16px\">",
    );
    let mut mm = rwg_engine::CrudeText;
    d.pump(&mut mm);
    let c = d.query("#c").unwrap();
    let bb = d.box_of(c).unwrap();

    let render_doc = |d: &rwg_engine::Document| -> Vec<(u8, u8, u8, u8)> {
        render(40, 40, Color::WHITE, |r| {
            d.display_list().replay(r);
        })
    };
    let has_white_pixel_in_box = |pixels: &[(u8, u8, u8, u8)]| {
        (bb.y as u32..bb.bottom() as u32).any(|y| {
            (bb.x as u32..bb.right() as u32).any(|x| px(pixels, 40, x, y) == (255, 255, 255, 255))
        })
    };

    // unchecked: the box itself (border + white background from the UA
    // sheet) has no *extra* white ink drawn on top of it -- nothing to
    // distinguish here from the plain white fill, so instead assert the
    // accent fill is absent (proving `Checkbox::paint` drew nothing,
    // rather than merely "some white pixel exists somewhere").
    let accent = Color::rgb(0x0a, 0x58, 0xca);
    let pixels = render_doc(&d);
    assert!(
        !(bb.y as u32..bb.bottom() as u32).any(|y| (bb.x as u32..bb.right() as u32).any(|x| px(
            &pixels, 40, x, y
        ) == (
            accent.r, accent.g, accent.b, 255
        ))),
        "unchecked: no accent fill yet"
    );

    d.set_checked(c, true);
    d.pump(&mut mm);
    let pixels = render_doc(&d);
    assert!(
        (bb.y as u32..bb.bottom() as u32).any(|y| (bb.x as u32..bb.right() as u32).any(|x| px(
            &pixels, 40, x, y
        ) == (
            accent.r, accent.g, accent.b, 255
        ))),
        "checked: the UA sheet's accent fill must appear"
    );
    assert!(
        has_white_pixel_in_box(&pixels),
        "checked: a white checkmark must be painted on top of the accent fill"
    );

    d.set_indeterminate(c, true);
    d.pump(&mut mm);
    let pixels = render_doc(&d);
    assert!(
        has_white_pixel_in_box(&pixels),
        "indeterminate: a white dash must still be painted"
    );
}

/// A genuine end-to-end pixel check for the closed `<select>` box
/// (ADR-0057), same pattern as `checkbox_paints_a_real_checkmark_...`
/// above: real `Document` -> real cascade/layout/paint -> offscreen D2D
/// -> pixel readback. Exercises `behavior:select`'s native paint
/// (`Select::paint`: the selected option's label via real glyph
/// rendering, plus the dropdown chevron via the shared `stroke` helper)
/// on top of the UA sheet's plain CSS box.
#[test]
fn select_paints_its_selected_label_and_a_dropdown_chevron() {
    let mut d = rwg_engine::Document::new();
    d.set_viewport(rwg_geom::Size::new(120.0, 40.0));
    d.load_html(
        "<style>body{margin:0;padding:10px}</style>\
         <select id=s style=\"width:90px;height:20px\">\
         <option value=a>Alpha</option><option value=b>Beta</option></select>",
    );
    let mut mm = rwg_engine::CrudeText;
    d.pump(&mut mm);
    let s = d.query("#s").unwrap();
    let bb = d.box_of(s).unwrap();

    let render_doc = |d: &rwg_engine::Document| -> Vec<(u8, u8, u8, u8)> {
        render(120, 40, Color::WHITE, |r| {
            d.display_list().replay(r);
        })
    };
    // Both the chevron (a thin, diagonally-rotated `stroke()` fill) and
    // the label (real antialiased glyph rendering) can leave *no* fully
    // opaque pixel of the nominal ink colour once edge antialiasing blends
    // it with the white background -- unlike the checkbox's thicker,
    // shallower-angled checkmark strokes. A coarse "darker than white"
    // luma scan is the robust check for "something was drawn here",
    // without pinning exact glyph/AA pixels.
    let has_dark_pixel = |pixels: &[(u8, u8, u8, u8)], x0: u32, x1: u32| {
        (bb.y as u32..bb.bottom() as u32).any(|y| {
            (x0..x1).any(|x| {
                let (r, g, b, _) = px(pixels, 120, x, y);
                (r as u32 + g as u32 + b as u32) < 700
            })
        })
    };
    let pixels = render_doc(&d);
    let chevron_x0 = (bb.right() - 16.0).max(bb.x) as u32;
    assert!(
        has_dark_pixel(&pixels, chevron_x0, bb.right() as u32),
        "no dropdown chevron ink found in the box's right edge"
    );
    assert!(
        has_dark_pixel(&pixels, bb.x as u32, chevron_x0),
        "no label ink for the initial selection (Alpha)"
    );

    // switching the selected option repaints a visibly different label.
    let req = rwg_engine::PendingSelectPopup {
        anchor: s,
        options: vec![
            rwg_engine::SelectOption {
                value: "a".into(),
                label: "Alpha".into(),
            },
            rwg_engine::SelectOption {
                value: "b".into(),
                label: "Beta".into(),
            },
        ],
        selected: Some(0),
    };
    assert!(d.resolve_select_popup(&req, Some(1)));
    d.pump(&mut mm);
    let pixels_after = render_doc(&d);
    assert!(
        has_dark_pixel(&pixels_after, bb.x as u32, chevron_x0),
        "no label ink for the new selection (Beta)"
    );
    assert_ne!(
        pixels, pixels_after,
        "a different label must render different pixels"
    );
}

#[test]
fn rounded_clip_actually_masks_the_corner() {
    // Regression guard: background-image/<img> once painted a plain
    // rect regardless of border-radius. Same push_clip_rect / fill /
    // pop_clip sequence rwg-paint emits (see
    // `rounded_background_image_is_clipped_to_the_corner_radii` there),
    // checked here at the pixel level instead of just "a PushClip
    // DrawCmd is somewhere in the list".
    let pixels = render(20, 20, Color::WHITE, |r| {
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        r.push_clip_rect(rect, Corners::uniform(8.0));
        r.fill_rect(rect, Color::rgb(220, 40, 40));
        r.pop_clip();
    });
    assert_eq!(
        px(&pixels, 20, 10, 10),
        (220, 40, 40, 255),
        "centre is inside the rounded rect"
    );
    assert_eq!(
        px(&pixels, 20, 0, 0),
        (255, 255, 255, 255),
        "corner is outside the rounded rect -- the clip must mask it, not the plain square"
    );
}

#[test]
fn draw_image_uploads_and_paints_real_pixels() {
    // Regression guard: CreateBitmap silently rejected a straight-alpha
    // upload (D2DERR_UNSUPPORTED_PIXEL_FORMAT) and drew nothing --
    // every background-image/<img> painted blank. `image_bitmap`
    // swallowing that error is exactly what a `DrawCmd`-level test
    // can't see; this reads the actual resulting pixels back.
    let handle = ImageHandle(Arc::new(DecodedImage {
        width: 1,
        height: 1,
        rgba: vec![40, 90, 220, 255], // opaque blue
    }));
    let pixels = render(10, 10, Color::WHITE, |r| {
        r.draw_image(Rect::new(0.0, 0.0, 10.0, 10.0), handle.clone(), 1.0, false);
    });
    assert_eq!(px(&pixels, 10, 5, 5), (40, 90, 220, 255));
}

#[test]
fn image_cache_rejects_stale_identity_and_paints_replacement() {
    let pixels = render(1, 1, Color::WHITE, |r| {
        let original = ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![220, 40, 40, 255],
        }));
        r.image_bitmap(&original).expect("original upload");
        assert!(r.image_cache.get(&original).is_some());
        drop(original);

        let replacement = ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![40, 90, 220, 255],
        }));
        // The shared cache tests also inject a mismatched identity.
        assert!(r.image_cache.get(&replacement).is_none());
        r.draw_image(Rect::new(0.0, 0.0, 1.0, 1.0), replacement, 1.0, false);
    });
    assert_eq!(px(&pixels, 1, 0, 0), (40, 90, 220, 255));
}

#[test]
fn image_cache_sweeps_dead_entries_and_keeps_live_uploads() {
    let pixels = render(2, 1, Color::WHITE, |r| {
        let live = ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![220, 40, 40, 255],
        }));
        let live_bitmap = r.image_bitmap(&live).expect("live upload");
        let retired: Vec<_> = (0..256)
            .map(|_| {
                ImageHandle(Arc::new(DecodedImage {
                    width: 1,
                    height: 1,
                    rgba: vec![0, 0, 0, 255],
                }))
            })
            .collect();
        for image in &retired {
            r.image_bitmap(image).expect("temporary upload");
            r.image_bitmap(&live).expect("recently drawn");
        }
        assert_eq!(r.image_cache.entry_count(), 256);
        assert!(r.image_cache.get(&retired[0]).is_none());
        // Keep allocation addresses reserved even on the old implementation,
        // so the new upload cannot accidentally hit one of the retired keys.
        let guards: Vec<_> = retired.iter().map(|i| Arc::downgrade(&i.0)).collect();
        drop(retired);
        assert!(guards.iter().all(|w| w.upgrade().is_none()));

        let fresh = ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![40, 90, 220, 255],
        }));
        r.image_bitmap(&fresh).expect("fresh upload");
        assert_eq!(
            r.image_cache.entry_count(),
            2,
            "dead uploads are swept on a miss"
        );
        assert_eq!(
            r.image_bitmap(&live).expect("live cache hit").as_raw(),
            live_bitmap.as_raw(),
            "the live bitmap is reused"
        );
        r.draw_image(Rect::new(0.0, 0.0, 1.0, 1.0), live, 1.0, false);
        r.draw_image(Rect::new(1.0, 0.0, 1.0, 1.0), fresh, 1.0, false);
    });
    assert_eq!(px(&pixels, 2, 0, 0), (220, 40, 40, 255));
    assert_eq!(px(&pixels, 2, 1, 0), (40, 90, 220, 255));
}

/// Native cache-hit and 256-image replay timing, separate from the headless
/// engine bench: `cargo test -p rwg-win --release --lib image_cache_timing --
/// --ignored --nocapture --test-threads=1`.
#[test]
#[ignore]
fn image_cache_timing() {
    use std::hint::black_box;
    use std::time::Instant;

    let (mut r, _bitmap) = Renderer::new_offscreen(256, 1).expect("offscreen renderer");
    let images: Vec<_> = (0..256)
        .map(|i| {
            ImageHandle(Arc::new(DecodedImage {
                width: 1,
                height: 1,
                rgba: vec![i as u8, 40, 220, 255],
            }))
        })
        .collect();
    for image in &images {
        r.image_bitmap(image).expect("warm upload");
    }
    let mut hits = Vec::new();
    let mut replay = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        for i in 0..100_000 {
            black_box(r.image_bitmap(black_box(&images[i & 255])).expect("hit"));
        }
        hits.push(start.elapsed().as_secs_f64() * 1e9 / 100_000.0);
        let start = Instant::now();
        for _ in 0..200 {
            // SAFETY: drawing on this renderer's own offscreen target, paired
            // with EndDraw below; every image is live for the replay.
            unsafe { r.rt.BeginDraw() };
            for (i, image) in images.iter().enumerate() {
                r.draw_image(
                    Rect::new(i as f32, 0.0, 1.0, 1.0),
                    image.clone(),
                    1.0,
                    false,
                );
            }
            // SAFETY: completes the BeginDraw on the same target above.
            unsafe { r.rt.EndDraw(None, None) }.expect("EndDraw");
        }
        replay.push(start.elapsed().as_secs_f64() * 1e6 / 200.0);
    }
    hits.sort_by(f64::total_cmp);
    replay.sort_by(f64::total_cmp);
    eprintln!(
        "image cache: {:.2} ns/hit, {:.2} us/256 draws",
        hits[4], replay[4]
    );
}

#[test]
fn draw_image_tiled_repeats_at_native_size() {
    // background-image's default `repeat`: a 2px-wide image tiled
    // across a 10px box should alternate, not stretch to fill it.
    let handle = ImageHandle(Arc::new(DecodedImage {
        width: 2,
        height: 1,
        rgba: vec![
            220, 40, 40, 255, // red
            255, 255, 255, 255, // white
        ],
    }));
    let pixels = render(10, 1, Color::rgb(0, 0, 0), |r| {
        r.draw_image(Rect::new(0.0, 0.0, 10.0, 1.0), handle.clone(), 1.0, true);
    });
    // every even x should land back on the red column (5 repeats of the
    // 2px tile across 10px), not a single stretched gradient.
    assert_eq!(px(&pixels, 10, 0, 0).0, 220, "tile 0, red column");
    assert_eq!(px(&pixels, 10, 4, 0).0, 220, "tile 2, red column");
    assert_eq!(px(&pixels, 10, 8, 0).0, 220, "tile 4, red column");
}

#[test]
fn linear_gradient_to_right_interpolates_from_first_to_last_stop() {
    let gradient = Gradient::Linear {
        angle_deg: 90.0, // "to right"
        corner: None,
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 0, 0),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(0, 0, 255),
            },
        ],
    };
    let pixels = render(100, 10, Color::WHITE, |r| {
        r.fill_gradient(Rect::new(0.0, 0.0, 100.0, 10.0), Corners::ZERO, &gradient);
    });
    let near_left = px(&pixels, 100, 2, 5);
    let near_right = px(&pixels, 100, 97, 5);
    assert!(
        near_left.0 > 200 && near_left.2 < 50,
        "near the left edge should be close to the first stop (red): {near_left:?}"
    );
    assert!(
        near_right.2 > 200 && near_right.0 < 50,
        "near the right edge should be close to the last stop (blue): {near_right:?}"
    );
}

#[test]
fn rounded_linear_gradient_leaves_the_corner_untouched() {
    // Same rounded-corner guard as `rounded_clip_actually_masks_the_corner`
    // -- fill_gradient takes `corners` directly (like fill_round_rect),
    // no separate clip needed.
    let gradient = Gradient::Linear {
        angle_deg: 90.0,
        corner: None,
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(220, 40, 40),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(40, 90, 220),
            },
        ],
    };
    let pixels = render(20, 20, Color::WHITE, |r| {
        r.fill_gradient(
            Rect::new(0.0, 0.0, 20.0, 20.0),
            Corners::uniform(8.0),
            &gradient,
        );
    });
    assert_eq!(
        px(&pixels, 20, 0, 0),
        (255, 255, 255, 255),
        "corner outside the rounded rect stays white, not gradient-coloured"
    );
}

/// Corners rounded by 12 only at the top left and bottom right.
const DIAGONAL: Corners = Corners {
    tl: 12.0,
    tr: 0.0,
    br: 12.0,
    bl: 0.0,
};
const WHITE: (u8, u8, u8, u8) = (255, 255, 255, 255);
const RED: (u8, u8, u8, u8) = (220, 40, 40, 255);
const BLUE: (u8, u8, u8, u8) = (40, 90, 220, 255);

fn border(widths: Edges, colours: [Color; 4]) -> BorderSpec {
    BorderSpec {
        widths,
        color_top: colours[0],
        color_right: colours[1],
        color_bottom: colours[2],
        color_left: colours[3],
        styles: Default::default(),
    }
}

/// Each corner keeps its own radius: a square one stays square (it
/// used to take the largest radius of the four).
#[test]
fn fills_and_gradients_round_each_corner_by_its_own_radius() {
    let red = Color::rgb(220, 40, 40);
    let solid = render(40, 40, Color::WHITE, |r| {
        r.fill_round_rect(Rect::new(0.0, 0.0, 40.0, 40.0), DIAGONAL, red);
    });
    let gradient = Gradient::Linear {
        angle_deg: 90.0,
        corner: None,
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: red,
            },
            GradientStop {
                offset: 1.0,
                color: red,
            },
        ],
    };
    let graded = render(40, 40, Color::WHITE, |r| {
        r.fill_gradient(Rect::new(0.0, 0.0, 40.0, 40.0), DIAGONAL, &gradient);
    });
    for pixels in [&solid, &graded] {
        assert_eq!(px(pixels, 40, 1, 1), WHITE, "top left: rounded");
        assert_eq!(px(pixels, 40, 38, 38), WHITE, "bottom right: rounded");
        assert_eq!(px(pixels, 40, 39, 0), RED, "top right: square");
        assert_eq!(px(pixels, 40, 0, 39), RED, "bottom left: square");
        assert_eq!(px(pixels, 40, 20, 20), RED);
    }
}

/// A rounded border with per-corner radii, per-side widths or per-side
/// colours is the ring between its outer and inner edges: rounded where
/// the box is, as thick as each side says, each side in its colour.
#[test]
fn rounded_borders_follow_each_corner_side_width_and_colour() {
    let (red, blue) = (Color::rgb(220, 40, 40), Color::rgb(40, 90, 220));
    let all = |c| [c, c, c, c];
    let bx = Rect::new(0.0, 0.0, 40.0, 40.0);
    // one width and colour, per-corner radii
    let p = render(40, 40, Color::WHITE, |r| {
        r.stroke_border(bx, DIAGONAL, &border(Edges::all(2.0), all(red)));
    });
    assert_eq!(px(&p, 40, 1, 1), WHITE, "rounded corner");
    assert_eq!(px(&p, 40, 39, 0), RED, "square corner");
    assert_eq!(px(&p, 40, 20, 0), RED);
    assert_eq!(px(&p, 40, 20, 20), WHITE, "inside");
    // per-side widths, one radius: rounded (four square edge rects before)
    let p = render(40, 40, Color::WHITE, |r| {
        let w = Edges {
            top: 6.0,
            right: 1.0,
            bottom: 1.0,
            left: 1.0,
        };
        r.stroke_border(bx, Corners::uniform(12.0), &border(w, all(red)));
    });
    assert_eq!(px(&p, 40, 1, 1), WHITE, "rounded corner");
    assert_eq!(px(&p, 40, 20, 4), RED, "the thick top");
    assert_eq!(px(&p, 40, 20, 8), WHITE, "below it");
    assert_eq!(px(&p, 40, 0, 20), RED, "the thin left");
    assert_eq!(px(&p, 40, 2, 20), WHITE, "inside it");
    // per-side colours
    let p = render(40, 40, Color::WHITE, |r| {
        r.stroke_border(
            bx,
            Corners::uniform(8.0),
            &border(Edges::all(3.0), [red, blue, blue, blue]),
        );
    });
    assert_eq!(px(&p, 40, 20, 1), RED, "top");
    assert_eq!(px(&p, 40, 1, 20), BLUE, "left");
    assert_eq!(px(&p, 40, 38, 20), BLUE, "right");
    assert_eq!(px(&p, 40, 0, 0), WHITE, "rounded corner");
    assert_eq!(px(&p, 40, 20, 20), WHITE, "inside");
}

#[test]
fn radial_gradient_centre_matches_the_first_stop() {
    let gradient = Gradient::Radial(Box::new(rwg_gfx::Radial::new(vec![
        GradientStop {
            offset: 0.0,
            color: Color::rgb(220, 40, 40),
        },
        GradientStop {
            offset: 1.0,
            color: Color::rgb(40, 90, 220),
        },
    ])));
    let pixels = render(40, 40, Color::WHITE, |r| {
        r.fill_gradient(Rect::new(0.0, 0.0, 40.0, 40.0), Corners::ZERO, &gradient);
    });
    let centre = px(&pixels, 40, 20, 20);
    assert!(
        centre.0 > 200 && centre.2 < 80,
        "the centre should be close to the first stop: {centre:?}"
    );
}

/// ADR-0236: `to top right` in a 200 x 100 box: the top right corner is
/// the last stop's colour, the bottom left the first's, and the two other
/// corners the same, halfway.
#[test]
fn linear_gradient_to_a_corner_has_magic_corners() {
    let gradient = Gradient::Linear {
        angle_deg: 0.0,
        corner: Some(rwg_gfx::ToCorner {
            right: true,
            bottom: false,
        }),
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 0, 0),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(0, 0, 255),
            },
        ],
    };
    let pixels = render(200, 100, Color::WHITE, |r| {
        r.fill_gradient(Rect::new(0.0, 0.0, 200.0, 100.0), Corners::ZERO, &gradient);
    });
    let (tr, bl) = (px(&pixels, 200, 198, 1), px(&pixels, 200, 1, 98));
    let (tl, br) = (px(&pixels, 200, 1, 1), px(&pixels, 200, 198, 98));
    assert!(tr.2 > 230 && tr.0 < 25, "top right: {tr:?}");
    assert!(bl.0 > 230 && bl.2 < 25, "bottom left: {bl:?}");
    let near = |a: u8, b: u8| a.abs_diff(b) <= 12;
    assert!(near(tl.0, br.0) && near(tl.2, br.2), "{tl:?} vs {br:?}");
    assert!(tl.0 > 90 && tl.2 > 90, "halfway: {tl:?}");
}

/// ADR-0234: `circle closest-side at 20px 20px` - a circle reaching the
/// left, top and bottom edges: inside it the first stop's colour, past it
/// the last's.
#[test]
fn radial_gradient_takes_its_shape_size_and_centre() {
    let red = Color::rgb(220, 40, 40);
    let blue = Color::rgb(40, 90, 220);
    let gradient = Gradient::Radial(Box::new(rwg_gfx::Radial {
        circle: true,
        size: rwg_gfx::RadialSize::ClosestSide,
        center: (rwg_gfx::BoxLength::Px(20.0), rwg_gfx::BoxLength::Px(20.0)),
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: red,
            },
            GradientStop {
                offset: 0.5,
                color: red,
            },
            GradientStop {
                offset: 0.5,
                color: blue,
            },
            GradientStop {
                offset: 1.0,
                color: blue,
            },
        ],
    }));
    // 80 x 40: radius 20 from (20, 20), the hard edge at 10 from it
    let pixels = render(80, 40, Color::WHITE, |r| {
        r.fill_gradient(Rect::new(0.0, 0.0, 80.0, 40.0), Corners::ZERO, &gradient);
    });
    let near = px(&pixels, 80, 24, 20);
    let far = px(&pixels, 80, 60, 20);
    assert!(
        near.0 > 180 && near.2 < 90,
        "the first stop near the centre: {near:?}"
    );
    assert!(
        far.2 > 180 && far.0 < 90,
        "the last stop beyond the circle: {far:?}"
    );
}

#[test]
fn push_transform_actually_shifts_where_fill_rect_lands() {
    // rwg-paint (ADR-0046) already has DrawCmd-level coverage for
    // transform composition/pivoting; this is the pixel-level half --
    // confirming push_transform/pop_transform (pre-existing, already
    // used for scroll offsets) really do move where a fill lands
    // through the real D2D SetTransform call, not just record a command.
    let pixels = render(20, 20, Color::WHITE, |r| {
        r.push_transform(Affine::translate(10.0, 0.0));
        r.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgb(220, 40, 40));
        r.pop_transform();
    });
    assert_eq!(
        px(&pixels, 20, 2, 2),
        (255, 255, 255, 255),
        "the untransformed origin stays background"
    );
    assert_eq!(
        px(&pixels, 20, 12, 2),
        (220, 40, 40, 255),
        "the fill shows up at the translated position instead"
    );
}

#[test]
fn decoration_line_solid_paints_a_real_stroke() {
    let pixels = render(40, 20, Color::WHITE, |r| {
        r.draw_decoration_line(DecorationLine {
            p0: Point::new(2.0, 10.0),
            p1: Point::new(38.0, 10.0),
            thickness: 4.0,
            color: Color::rgb(220, 40, 40),
            style: LineStyle::Solid,
            wave_amplitude: None,
            wave_wavelength: None,
        });
    });
    assert_eq!(
        px(&pixels, 40, 20, 10),
        (220, 40, 40, 255),
        "centre of the stroke"
    );
    assert_eq!(
        px(&pixels, 40, 20, 2),
        (255, 255, 255, 255),
        "well above the stroke"
    );
    assert_eq!(
        px(&pixels, 40, 20, 18),
        (255, 255, 255, 255),
        "well below the stroke"
    );
}

#[test]
fn decoration_line_double_paints_two_strokes_with_a_gap() {
    // CSS `double`: two solid lines with a visible gap between them, not
    // one thicker rect -- the gap is the part a `fill_rect`-only
    // implementation couldn't have produced.
    let pixels = render(40, 20, Color::WHITE, |r| {
        r.draw_decoration_line(DecorationLine {
            p0: Point::new(2.0, 10.0),
            p1: Point::new(38.0, 10.0),
            thickness: 9.0,
            color: Color::rgb(220, 40, 40),
            style: LineStyle::Double,
            wave_amplitude: None,
            wave_wavelength: None,
        });
    });
    assert_eq!(
        px(&pixels, 40, 20, 7),
        (220, 40, 40, 255),
        "the upper stroke"
    );
    assert_eq!(
        px(&pixels, 40, 20, 13),
        (220, 40, 40, 255),
        "the lower stroke"
    );
    assert_eq!(
        px(&pixels, 40, 20, 10),
        (255, 255, 255, 255),
        "the gap between the two strokes stays background"
    );
}

#[test]
fn decoration_line_dotted_and_dashed_leave_real_gaps() {
    // Regression guard for the "real ID2D1StrokeStyle, not a rect
    // approximation" requirement: a genuinely dashed/dotted stroke must
    // show *both* painted and unpainted samples along its own centre
    // line -- a solid rect (or a mis-set stroke style D2D silently
    // ignores) would paint every sample.
    for style in [LineStyle::Dotted, LineStyle::Dashed] {
        let pixels = render(200, 10, Color::WHITE, |r| {
            r.draw_decoration_line(DecorationLine {
                p0: Point::new(0.0, 5.0),
                p1: Point::new(200.0, 5.0),
                thickness: 4.0,
                color: Color::rgb(220, 40, 40),
                style,
                wave_amplitude: None,
                wave_wavelength: None,
            });
        });
        // green/blue (not red -- the fill colour's own red channel is 220,
        // so it wouldn't distinguish "painted" from "background")
        let painted = (0..200).filter(|&x| px(&pixels, 200, x, 5).1 < 128).count();
        assert!(
            painted > 10,
            "{style:?}: expected some painted samples, got {painted}"
        );
        assert!(
            painted < 190,
            "{style:?}: expected some unpainted gaps, but {painted}/200 samples were painted"
        );
    }
}

#[test]
fn decoration_line_wavy_is_a_real_curve_not_a_straight_line() {
    // Regression guard for "a real bezier path, not a rect/zigzag
    // approximation dressed up as wavy": sample the painted y at several
    // x positions across one period and confirm it swings both above
    // and below the nominal centre line by a real margin -- a straight
    // (or barely-antialiased) line would only vary by ~1px.
    let pixels = render(120, 60, Color::WHITE, |r| {
        r.draw_decoration_line(DecorationLine {
            p0: Point::new(0.0, 30.0),
            p1: Point::new(120.0, 30.0),
            thickness: 6.0,
            color: Color::rgb(220, 40, 40),
            style: LineStyle::Wavy,
            wave_amplitude: None,
            wave_wavelength: None,
        });
    });
    let painted_y_at = |x: u32| -> Option<u32> {
        // green (not red -- the fill colour's own red channel is 220)
        (0..60).find(|&y| px(&pixels, 120, x, y).1 < 128)
    };
    let ys: Vec<u32> = (0..120).filter_map(painted_y_at).collect();
    assert!(!ys.is_empty(), "the wave must paint something");
    let (min_y, max_y) = (
        ys.iter().copied().min().unwrap(),
        ys.iter().copied().max().unwrap(),
    );
    assert!(
        max_y - min_y > 4,
        "a real wave should swing well above/below its nominal centre line \
         (min {min_y}, max {max_y}) -- a straight line wouldn't"
    );
}

/// Vertical swing (max painted y - min painted y) of a wavy line sampled
/// across its width -- shared by the amplitude/wavelength override tests
/// below.
fn wavy_vertical_swing(amplitude: Option<f32>, wavelength: Option<f32>) -> u32 {
    let pixels = render(200, 80, Color::WHITE, |r| {
        r.draw_decoration_line(DecorationLine {
            p0: Point::new(0.0, 40.0),
            p1: Point::new(200.0, 40.0),
            thickness: 2.0,
            color: Color::rgb(220, 40, 40),
            style: LineStyle::Wavy,
            wave_amplitude: amplitude,
            wave_wavelength: wavelength,
        });
    });
    let ys: Vec<u32> = (0..200)
        .filter_map(|x| (0..80).find(|&y| px(&pixels, 200, x, y).1 < 128))
        .collect();
    ys.iter().copied().max().unwrap_or(0) - ys.iter().copied().min().unwrap_or(0)
}

#[test]
fn decoration_line_wavy_amplitude_is_configurable() {
    // rwg extension, not CSS (ADR-0049): text-decoration-wavy-amplitude
    // must visibly change the rendered curve, not just be accepted and
    // ignored.
    let small = wavy_vertical_swing(Some(2.0), None);
    let large = wavy_vertical_swing(Some(20.0), None);
    assert!(
        large > small * 3,
        "a bigger wavy-amplitude must swing noticeably more (small {small}, large {large})"
    );
}

#[test]
fn decoration_line_wavy_wavelength_is_configurable() {
    // rwg extension, not CSS (ADR-0049): a shorter
    // text-decoration-wavy-wavelength must oscillate more often across
    // the same span -- counted here as sign changes of the painted y
    // around its own mean, a period-independent proxy for "how many
    // waves fit".
    let oscillations = |wavelength: Option<f32>| -> usize {
        let pixels = render(200, 40, Color::WHITE, |r| {
            r.draw_decoration_line(DecorationLine {
                p0: Point::new(0.0, 20.0),
                p1: Point::new(200.0, 20.0),
                thickness: 2.0,
                color: Color::rgb(220, 40, 40),
                style: LineStyle::Wavy,
                wave_amplitude: Some(8.0),
                wave_wavelength: wavelength,
            });
        });
        let ys: Vec<f32> = (0..200)
            .filter_map(|x| {
                (0..40)
                    .find(|&y| px(&pixels, 200, x, y).1 < 128)
                    .map(|y| y as f32)
            })
            .collect();
        let mean = ys.iter().sum::<f32>() / ys.len().max(1) as f32;
        ys.windows(2)
            .filter(|w| (w[0] - mean) * (w[1] - mean) < 0.0)
            .count()
    };
    let short = oscillations(Some(20.0));
    let long = oscillations(Some(160.0));
    assert!(
        short > long,
        "a shorter wavy-wavelength must oscillate more often across the same span \
         (short {short}, long {long})"
    );
}

/// Every test above drives D2D directly (`r.rt.BeginDraw()` / paint /
/// `EndDraw`), never through the actual public [`Renderer::render`]
/// entry point a real window uses -- so its damage-rect clip handling,
/// `RWG_WIN_DEBUG` trace dump and diagnostics routing had no coverage at
/// all. These exercise it directly via a recorded [`rwg_gfx::DisplayList`].
fn recorded_fill(w: f32, h: f32, rect: Rect, color: Color) -> rwg_gfx::DisplayList {
    use rwg_gfx::Canvas;
    let mut rec = rwg_gfx::RecordingCanvas::new(rwg_geom::Size::new(w, h));
    rec.fill_rect(rect, color);
    rec.finish()
}

#[test]
fn is_recreate_target_matches_only_that_one_hresult() {
    use windows::core::HRESULT;
    let recreate = windows::core::Error::from_hresult(HRESULT(D2DERR_RECREATE_TARGET as i32));
    assert!(is_recreate_target(&recreate));
    let other = windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL);
    assert!(!is_recreate_target(&other));
}

#[test]
fn render_entry_point_paints_a_full_redraw_with_no_clip() {
    let (mut r, bitmap) = Renderer::new_offscreen(20, 20).expect("offscreen renderer");
    let list = recorded_fill(
        20.0,
        20.0,
        Rect::new(5.0, 5.0, 10.0, 10.0),
        Color::rgb(220, 40, 40),
    );
    r.render(Some(Color::WHITE), &list, None, None, None)
        .expect("render");

    let stride = 20 * 4;
    let mut buf = vec![0u8; (stride * 20) as usize];
    // SAFETY: WIC CopyPixels into `buf`, which holds `stride * height` bytes for the
    // whole bitmap (null rect = all of it)
    unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut buf) }.expect("CopyPixels");
    let px = |x: u32, y: u32| {
        let i = ((y * 20 + x) * 4) as usize;
        (buf[i + 2], buf[i + 1], buf[i], buf[i + 3])
    };
    assert_eq!(
        px(0, 0),
        (255, 255, 255, 255),
        "outside the rect stays white"
    );
    assert_eq!(px(10, 10), (220, 40, 40, 255), "inside the rect is red");
}

#[test]
fn clipped_replay_matches_unculled_d2d_pixels() {
    let size = Size::new(200., 120.);
    let mut doc = rwg_engine::Document::new();
    doc.set_viewport(size);
    doc.load_html("<style>body{margin:0;font:italic 18px Segoe UI}</style>Test");
    doc.pump(&mut rwg_text::DWriteText::new().unwrap());
    let mut runs = doc
        .display_list()
        .cmds()
        .iter()
        .find_map(|cmd| match cmd {
            rwg_gfx::DrawCmd::Glyphs { runs, .. } => Some(runs.clone()),
            _ => None,
        })
        .unwrap();
    runs[0].glyphs[0].dx = 90.;
    runs[0].glyphs[0].dy = 40.;
    let mut c = rwg_gfx::RecordingCanvas::new(size);
    // Force indexed replay and exercise both skipped and visible scopes.
    c.push_transform(Affine::translate(1., 0.));
    for row in 0..400 {
        let rect = Rect::new(0., row as f32 * 14., 200., 14.);
        c.push_clip_rect(rect, Corners::ZERO);
        c.fill_rect(rect, Color::rgb(row as u8, 210, 230));
        c.pop_clip();
    }
    c.pop_transform();
    for i in 0..128 {
        c.draw_glyphs(Point::new(10., 64. + i as f32 * 120.), &runs, Color::BLACK);
    }
    c.fill_rect(Rect::new(2., 3., 12., 20.), Color::BLACK);
    c.push_transform(Affine::translate(42., 28.));
    c.push_clip_rect(Rect::new(0., 0., 100., 80.), Corners::ZERO);
    c.push_opacity(0.7);
    c.push_transform(Affine::rotate(0.24));
    c.fill_rect(Rect::new(-8., 10., 88., 56.), Color::rgb(120, 40, 90));
    c.pop_transform();
    c.pop_opacity();
    c.pop_clip();
    c.pop_transform();
    c.box_shadow(
        Rect::new(155., 40., 25., 35.),
        Corners::ZERO,
        Color::BLACK,
        Point::new(-4., 1.),
        12.,
        2.,
        false,
    );
    let list = c.finish();
    for scale in [1., 1.25, 2.] {
        let (mut r, bitmap) = Renderer::new_offscreen_scaled(size, scale).unwrap();
        let bounds = r.glyph_bounds(Point::new(10., 64.), &runs).unwrap();
        assert!(bounds.contains(Point::new(100., 24.)));
        let stride = (size.w * scale) as u32 * 4;
        let pixels = || {
            let mut buf = vec![0; stride as usize * (size.h * scale) as usize];
            // SAFETY: the buffer covers every row of this WIC bitmap.
            unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut buf) }.unwrap();
            buf
        };
        for clip in [
            Rect::new(4., 4., 2., 20.),
            Rect::new(99., 10., 14., 18.),
            Rect::new(38., 36., 36., 40.),
            Rect::new(140., 44., 9., 16.),
            Rect::new(0., 60., 200., 28.),
        ] {
            let reset = |r: &mut Renderer| {
                r.render(Some(Color::BLACK), &DisplayList::new(), None, None, None)
                    .unwrap();
            };
            reset(&mut r);
            // Same native clip and clear as render(), replaying every command.
            // SAFETY: balanced calls on this renderer's own target.
            unsafe {
                r.rt.BeginDraw();
                r.rt.PushAxisAlignedClip(&rectf(clip), D2D1_ANTIALIAS_MODE_ALIASED);
                r.rt.Clear(Some(&colf(Color::WHITE)));
                list.replay(&mut r);
                r.rt.PopAxisAlignedClip();
                r.rt.EndDraw(None, None).unwrap();
            }
            let expected = pixels();
            reset(&mut r);
            r.render(Some(Color::WHITE), &list, Some(clip), None, None)
                .unwrap();
            let actual = pixels();
            assert!(actual == expected, "scale {scale}, clip {clip:?}");
        }

        // Full paints arrive both without damage and with the entire client
        // invalidated. Start cold, then move cached rows into and out of view.
        let mut scrolled = list.clone();
        let viewport = Rect::new(0., 0., size.w, size.h);
        for (dy, clip) in [(0., None), (-5400.5, Some(viewport)), (-13.75, None)] {
            assert!(scrolled.set_cmd(
                0,
                rwg_gfx::DrawCmd::PushTransform(Affine::translate(1., dy)),
            ));
            // SAFETY: balanced calls on this renderer's own target.
            unsafe {
                r.rt.BeginDraw();
                r.rt.Clear(Some(&colf(Color::WHITE)));
                scrolled.replay(&mut r);
                r.rt.EndDraw(None, None).unwrap();
            }
            let expected = pixels();
            r.render(Some(Color::BLACK), &DisplayList::new(), None, None, None)
                .unwrap();
            r.render(Some(Color::WHITE), &scrolled, clip, None, None)
                .unwrap();
            assert!(pixels() == expected, "scale {scale}, scroll {dy}");
        }
    }
}

#[test]
fn render_entry_point_with_a_damage_clip_still_paints_correctly() {
    // a clip strictly inside the surface takes the PushAxisAlignedClip
    // branch (the "covers the whole surface, skip it" filter must not
    // fire here).
    let (mut r, bitmap) = Renderer::new_offscreen(20, 20).expect("offscreen renderer");
    let list = recorded_fill(
        20.0,
        20.0,
        Rect::new(5.0, 5.0, 10.0, 10.0),
        Color::rgb(220, 40, 40),
    );
    r.render(
        Some(Color::WHITE),
        &list,
        Some(Rect::new(0.0, 0.0, 12.0, 12.0)),
        None,
        None,
    )
    .expect("render with clip");

    let stride = 20 * 4;
    let mut buf = vec![0u8; (stride * 20) as usize];
    // SAFETY: WIC CopyPixels into `buf`, which holds `stride * height` bytes for the
    // whole bitmap (null rect = all of it)
    unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut buf) }.expect("CopyPixels");
    let px = |x: u32, y: u32| {
        let i = ((y * 20 + x) * 4) as usize;
        (buf[i + 2], buf[i + 1], buf[i], buf[i + 3])
    };
    assert_eq!(
        px(10, 10),
        (220, 40, 40, 255),
        "inside both the rect and the clip"
    );
}

#[test]
fn render_entry_point_with_rwg_win_debug_set_still_paints_correctly() {
    // Regression guard for the diagnostics migration: the RWG_WIN_DEBUG
    // per-frame dump now goes through `self.diagnostics.emit(...)`
    // instead of a bare `eprintln!` -- confirm turning it on doesn't
    // change (or break) the actual paint.
    //
    // SAFETY: `std::env::set_var`/`remove_var` mutate whole-process
    // state while `cargo test` runs other tests on parallel threads -
    // and those do read `RWG_WIN_DEBUG` (every `Renderer::render`
    // checks it). That's still sound here: std serialises its own
    // environment reads and writes behind one lock, and on Windows the
    // underlying `GetEnvironmentVariableW` / `SetEnvironmentVariableW`
    // are thread-safe; nothing in this process reads the environment
    // through a C `getenv`. At worst a concurrent render emits its
    // debug dump once. `catch_unwind` clears the var even if an
    // assertion panics.
    unsafe { std::env::set_var("RWG_WIN_DEBUG", "1") };
    let result = std::panic::catch_unwind(|| {
        let (mut r, bitmap) = Renderer::new_offscreen(20, 20).expect("offscreen renderer");
        let list = recorded_fill(
            20.0,
            20.0,
            Rect::new(5.0, 5.0, 10.0, 10.0),
            Color::rgb(220, 40, 40),
        );
        r.render(Some(Color::WHITE), &list, None, None, None)
            .expect("render");
        let stride = 20 * 4;
        let mut buf = vec![0u8; (stride * 20) as usize];
        // SAFETY: WIC CopyPixels into `buf`, which holds `stride * height` bytes for the
        // whole bitmap (null rect = all of it)
        unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut buf) }.expect("CopyPixels");
        let i = ((10 * 20 + 10) * 4) as usize;
        (buf[i + 2], buf[i + 1], buf[i], buf[i + 3])
    });
    // SAFETY: as for `set_var` above
    unsafe { std::env::remove_var("RWG_WIN_DEBUG") };
    assert_eq!(result.unwrap(), (220, 40, 40, 255));
}

// --- coverage round 12 ------------------------------------------------------

/// Box shadows through Direct2D: the 9-slice path (one corner radius), the
/// whole mask (radii that differ), drawn twice (from the cache), `spread`
/// growing the shape; an inset or transparent shadow draws nothing; a huge
/// blurred one takes the stacked approximation and still darkens.
#[test]
fn box_shadows_darken_around_their_box() {
    let black = Color::rgb(0, 0, 0);
    let white = (255, 255, 255, 255);
    let dark = |p: (u8, u8, u8, u8)| p.0 < 200;
    let shadow = |corners: Corners, blur: f32, spread: f32, inset: bool| {
        render(80, 80, Color::WHITE, |r| {
            for _ in 0..2 {
                r.box_shadow(
                    Rect::new(20.0, 20.0, 40.0, 40.0),
                    corners,
                    black,
                    Point::new(4.0, 4.0),
                    blur,
                    spread,
                    inset,
                );
            }
        })
    };
    for corners in [
        Corners::uniform(4.0),
        Corners {
            tl: 0.0,
            tr: 10.0,
            br: 0.0,
            bl: 10.0,
        },
    ] {
        let p = shadow(corners, 6.0, 0.0, false);
        assert!(
            dark(px(&p, 80, 44, 44)),
            "under the box: {:?}",
            px(&p, 80, 44, 44)
        );
        let edge = px(&p, 80, 66, 44);
        assert!(edge.0 > 0 && edge.0 < 255, "the blurred edge: {edge:?}");
        assert_eq!(px(&p, 80, 2, 2), white, "far away");
    }
    // spread, no blur: a hard edge 6px further out
    let p = shadow(Corners::default(), 0.0, 6.0, false);
    assert!(dark(px(&p, 80, 68, 44)), "{:?}", px(&p, 80, 68, 44));
    assert_eq!(px(&p, 80, 72, 44), white);
    // inset and transparent: nothing
    let p = shadow(Corners::uniform(4.0), 6.0, 0.0, true);
    assert_eq!(px(&p, 80, 44, 44), white);
    let p = render(80, 80, Color::WHITE, |r| {
        r.box_shadow(
            Rect::new(20.0, 20.0, 40.0, 40.0),
            Corners::default(),
            Color::TRANSPARENT,
            Point::new(0.0, 0.0),
            6.0,
            0.0,
            false,
        )
    });
    assert_eq!(px(&p, 80, 44, 44), white);
    // a box too big to rasterise a mask for: the stacked approximation
    let p = render(80, 80, Color::WHITE, |r| {
        r.box_shadow(
            Rect::new(-2000.0, -2000.0, 4000.0, 4000.0),
            Corners {
                tl: 1.0,
                tr: 2.0,
                br: 3.0,
                bl: 4.0,
            },
            black,
            Point::new(0.0, 0.0),
            40.0,
            0.0,
            false,
        )
    });
    assert!(dark(px(&p, 80, 40, 40)), "{:?}", px(&p, 80, 40, 40));
}

/// Text shaped by DirectWrite draws as glyph runs: ink where the letters
/// are; a colour emoji goes through the colour-layer path and draws in
/// colour, not in the text's grey.
#[test]
fn glyph_runs_draw_letters_and_colour_emoji() {
    let mut d = rwg_engine::Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 60.0));
    d.load_html(
        "<style>body{margin:0;font:24px 'Segoe UI';color:#000}</style>\
         <p style=margin:0>Hi</p><p style='margin:0;font-family:Segoe UI Emoji'>\u{1F600}</p>",
    );
    let mut m = rwg_text::DWriteText::new().expect("dwrite");
    d.pump(&mut m);
    assert!(
        d.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, rwg_gfx::DrawCmd::Glyphs { .. })),
        "DirectWrite shaped glyphs"
    );
    let p = render(200, 60, Color::WHITE, |r| d.display_list().replay(r));
    let row = |y0: u32, y1: u32| (y0..y1).flat_map(|y| (0..60).map(move |x| (x, y)));
    assert!(
        row(0, 30).any(|(x, y)| px(&p, 200, x, y).0 < 80),
        "black ink for Hi"
    );
    // the emoji's yellow: red and green high, blue low
    assert!(
        row(30, 60).any(|(x, y)| {
            let (r, g, b, _) = px(&p, 200, x, y);
            r > 180 && g > 120 && b < 100
        }),
        "a coloured emoji"
    );
}

/// A pushed transform moves what's drawn under it; popping it puts the
/// next drawing back.
#[test]
fn a_transform_moves_its_drawing() {
    let red = Color::rgb(220, 40, 40);
    let p = render(40, 40, Color::WHITE, |r| {
        r.push_transform(Affine::translate(20.0, 20.0));
        r.fill_rect(Rect::new(0.0, 0.0, 10.0, 10.0), red);
        r.pop_transform();
        r.fill_rect(Rect::new(0.0, 0.0, 5.0, 5.0), red);
    });
    assert_eq!(px(&p, 40, 25, 25), (220, 40, 40, 255), "moved");
    assert_eq!(px(&p, 40, 8, 8), (255, 255, 255, 255), "not at the origin");
    assert_eq!(px(&p, 40, 2, 2), (220, 40, 40, 255), "after the pop");
}
