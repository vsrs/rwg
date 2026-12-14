use super::*;
use rwg_css::Origin;
use rwg_css::cascade::Stylist;
use rwg_css::parser::Stylesheet;
use rwg_dom::html;
use rwg_geom::Size;
use rwg_gfx::{DrawCmd, RecordingCanvas};
use std::collections::HashMap;

fn render(html_src: &str, css: &str, vp: Size) -> Vec<DrawCmd> {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, html_src);
    let body = html::body_of(&dom, doc);

    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.media.viewport_w = vp.w;
    st.media.viewport_h = vp.h;
    st.add_sheet(Origin::Author, Stylesheet::parse(css));

    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );

    let mut c = RecordingCanvas::new(vp);
    let styles3 = styles.clone();
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles3.get(&id).unwrap(),
        |_| rwg_geom::Point::ZERO,
        None,
        None,
    );
    c.finish().into_cmds()
}

#[test]
fn paints_background_and_border() {
    let cmds = render(
        "<div id=x></div>",
        "body{margin:0} #x{width:50px;height:20px;background-color:#ff0000;border:2px solid #00ff00}",
        Size::new(100.0, 100.0),
    );
    assert!(cmds.iter().any(|c| matches!(c,
        DrawCmd::FillRect { color,  .. } | DrawCmd::BackgroundRect { color,  .. } if *color == Color::rgb(255,0,0))));
    assert!(cmds.iter().any(|c| matches!(c,
        DrawCmd::Border { border, .. } if border.widths.top == 2.0
            && border.color_top == Color::rgb(0,255,0))));
}

#[test]
fn outline_paints_outside_the_border_box_offset() {
    // ADR-0056: a real, paint-only ring outside the border box.
    let cmds = render(
        "<div id=x></div>",
        "body{margin:0} #x{width:50px;height:20px;\
         outline:3px solid #0000ff;outline-offset:2px}",
        Size::new(100.0, 100.0),
    );
    let outline = cmds
        .iter()
        .find(|c| matches!(c, DrawCmd::Border { border, .. } if border.color_top == Color::rgb(0,0,255)))
        .expect("an outline Border command");
    let DrawCmd::Border { outer, border, .. } = outline else {
        unreachable!()
    };
    assert_eq!(border.widths.top, 3.0);
    // outer edge = border box (0,0,50,20) grown by offset+width = 5px
    assert_eq!(*outer, Rect::new(-5.0, -5.0, 60.0, 30.0));
}

#[test]
fn outline_none_or_zero_width_paints_nothing() {
    for css in [
        "#x{width:50px;height:20px;outline-color:#00f;outline-width:3px}", // no style -> initial `none`
        "#x{width:50px;height:20px;outline:3px solid #00f;outline-style:none}",
        "#x{width:50px;height:20px;outline:0px solid #00f}",
    ] {
        let cmds = render(
            "<div id=x></div>",
            &format!("body{{margin:0}} {css}"),
            Size::new(100.0, 100.0),
        );
        assert!(
            !cmds.iter().any(|c| matches!(c, DrawCmd::Border { border, .. } if border.color_top == Color::rgb(0,0,255))),
            "{css}"
        );
    }
}

#[test]
fn outline_style_auto_renders_as_solid() {
    let cmds = render(
        "<div id=x></div>",
        "body{margin:0} #x{width:50px;height:20px;outline:2px auto #ff00ff}",
        Size::new(100.0, 100.0),
    );
    let outline = cmds
        .iter()
        .find(|c| matches!(c, DrawCmd::Border { border, .. } if border.color_top == Color::rgb(255,0,255)))
        .expect("an outline Border command");
    let DrawCmd::Border { border, .. } = outline else {
        unreachable!()
    };
    assert!(
        border.styles == [rwg_gfx::BorderStyle::Solid; 4],
        "auto -> solid, not dashed/dotted"
    );
}

#[test]
fn extract_url_reads_the_bare_and_quoted_forms() {
    assert_eq!(extract_url("url(a/b.png)").as_deref(), Some("a/b.png"));
    assert_eq!(extract_url("url(\"a/b.png\")").as_deref(), Some("a/b.png"));
    assert_eq!(extract_url("url('a/b.png')").as_deref(), Some("a/b.png"));
    assert_eq!(extract_url("  url( a.png )  ").as_deref(), Some("a.png"));
    assert_eq!(extract_url("none"), None);
    assert_eq!(extract_url("linear-gradient(red, blue)"), None);
}

#[test]
fn extract_gradient_reads_linear_and_radial() {
    assert_eq!(extract_gradient("url(a.png)"), None);
    assert_eq!(extract_gradient("none"), None);

    let g = extract_gradient("linear-gradient(red, blue)").unwrap();
    assert_eq!(
        g,
        Gradient::Linear {
            angle_deg: 180.0,
            corner: None,
            stops: vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::rgb(255, 0, 0)
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::rgb(0, 0, 255)
                },
            ],
        }
    );

    let g = extract_gradient("radial-gradient(red, blue)").unwrap();
    assert_eq!(
        g,
        Gradient::Radial(Box::new(Radial::new(vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(255, 0, 0)
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(0, 0, 255)
            },
        ])))
    );
}

/// ADR-0234: a radial gradient's shape, size and position.
#[test]
fn extract_gradient_parses_a_radial_shape_size_and_position() {
    let radial = |src: &str| match extract_gradient(src) {
        Some(Gradient::Radial(r)) => Some((r.circle, r.size, r.center)),
        _ => None,
    };
    let px = BoxLength::Px;
    let f = BoxLength::Fraction;
    let mid = (f(0.5), f(0.5));
    assert_eq!(
        radial("radial-gradient(circle, red, blue)"),
        Some((true, RadialSize::FarthestCorner, mid))
    );
    assert_eq!(
        radial("radial-gradient(closest-side ellipse, red, blue)"),
        Some((false, RadialSize::ClosestSide, mid))
    );
    assert_eq!(
        radial("radial-gradient(circle farthest-side at top left, red, blue)"),
        Some((true, RadialSize::FarthestSide, (f(0.0), f(0.0))))
    );
    // one length is a circle, two an ellipse
    assert_eq!(
        radial("radial-gradient(40px at 25% 10px, red, blue)"),
        Some((true, RadialSize::Radius(40.0), (f(0.25), px(10.0))))
    );
    assert_eq!(
        radial("radial-gradient(50% 20px, red, blue)"),
        Some((false, RadialSize::Radii(f(0.5), px(20.0)), mid))
    );
    assert_eq!(
        radial("radial-gradient(at bottom, red, blue)"),
        Some((false, RadialSize::FarthestCorner, (f(0.5), f(1.0))))
    );
    assert_eq!(
        radial("radial-gradient(at right 20%, red, blue)"),
        Some((false, RadialSize::FarthestCorner, (f(1.0), f(0.2))))
    );
    // what CSS rejects, or rwg doesn't take, draws nothing
    for bad in [
        "radial-gradient(circle 50%, red, blue)",
        "radial-gradient(ellipse 10px, red, blue)",
        "radial-gradient(circle ellipse, red, blue)",
        "radial-gradient(2em, red, blue)",
        "radial-gradient(circle red, blue)",
        "radial-gradient(at left right, red, blue)",
    ] {
        assert_eq!(radial(bad), None, "{bad}");
    }
}

/// ADR-0236: `to` a corner, its keywords in either order.
#[test]
fn extract_gradient_parses_a_to_corner() {
    let corner = |src: &str| match extract_gradient(src) {
        Some(Gradient::Linear { corner, .. }) => corner,
        _ => None,
    };
    let c = |right, bottom| Some(ToCorner { right, bottom });
    assert_eq!(
        corner("linear-gradient(to top right, red, blue)"),
        c(true, false)
    );
    assert_eq!(
        corner("linear-gradient(to right top, red, blue)"),
        c(true, false)
    );
    assert_eq!(
        corner("linear-gradient(to bottom left, red, blue)"),
        c(false, true)
    );
    assert_eq!(
        corner("linear-gradient(to left bottom, red, blue)"),
        c(false, true)
    );
    assert_eq!(corner("linear-gradient(to right, red, blue)"), None);
    // two sides along one axis isn't a corner
    assert_eq!(
        extract_gradient("linear-gradient(to top bottom, red, blue)"),
        None
    );
}

#[test]
fn extract_gradient_parses_an_explicit_angle_and_a_to_side() {
    let deg = |src: &str| match extract_gradient(src).unwrap() {
        Gradient::Linear { angle_deg, .. } => angle_deg,
        Gradient::Radial(_) => panic!("expected Linear"),
    };
    assert_eq!(deg("linear-gradient(45deg, red, blue)"), 45.0);
    assert_eq!(deg("linear-gradient(0.5turn, red, blue)"), 180.0);
    assert_eq!(deg("linear-gradient(to top, red, blue)"), 0.0);
    assert_eq!(deg("linear-gradient(to right, red, blue)"), 90.0);
    assert_eq!(deg("linear-gradient(to left, red, blue)"), 270.0);
    // no direction given -> CSS's own default, "to bottom"
    assert_eq!(deg("linear-gradient(red, blue)"), 180.0);
}

#[test]
fn extract_gradient_from_the_background_shorthand() {
    assert_eq!(
        extract_gradient("linear-gradient(red, blue) no-repeat"),
        extract_gradient("linear-gradient(red, blue)")
    );
}

#[test]
fn resolve_stop_positions_spaces_unpositioned_stops_evenly() {
    let red = Color::rgb(255, 0, 0);
    let stops = resolve_stop_positions(vec![
        (red, None),
        (red, None),
        (red, Some(0.8)),
        (red, None),
        (red, None),
    ]);
    let offsets: Vec<f32> = stops.iter().map(|s| s.offset).collect();
    // 0 (default), then evenly spaced up to the explicit 0.8, then
    // evenly spaced from 0.8 up to 1.0 (default on the last stop).
    assert_eq!(offsets, vec![0.0, 0.4, 0.8, 0.9, 1.0]);
}

#[test]
fn transform_functions_compose_in_css_order_not_reversed() {
    // The well-known "gotcha": `rotate(90deg) translateX(100px)` moves a
    // point *diagonally* (here, straight along y), not along x --
    // translateX runs in the coordinate system `rotate` already set up,
    // i.e. the LAST-listed function transforms a point first
    // (innermost) and the FIRST-listed function transforms it last
    // (outermost). (0,0) -> translateX(100) -> (100,0) -> rotate(90deg)
    // -> (0,100), not the other way around.
    let m = parse_transform("rotate(90deg) translateX(100px)").unwrap();
    let p = m.transform_point(Point::ZERO);
    assert!((p.x - 0.0).abs() < 0.01, "{p:?}");
    assert!((p.y - 100.0).abs() < 0.01, "{p:?}");
}

#[test]
fn transform_translate_then_scale_scales_first() {
    // `translate(10px) scale(2)`: scale (last-listed) applies to the
    // point first, then translate -- (1,0) -> scale(2) -> (2,0) ->
    // translate(10,0) -> (12,0). If it were the other way around
    // (translate first) this would be (22,0) instead.
    let m = parse_transform("translate(10px) scale(2)").unwrap();
    let p = m.transform_point(Point::new(1.0, 0.0));
    assert!((p.x - 12.0).abs() < 0.01, "{p:?}");
    assert!((p.y - 0.0).abs() < 0.01, "{p:?}");
}

#[test]
fn transform_none_and_unsupported_functions_are_none() {
    assert!(parse_transform("none").is_none());
    assert!(parse_transform("").is_none());
    // an unknown function or an unresolvable length rejects the whole
    // value, not just its part
    assert!(parse_transform("translateX(10px) wobble(5deg)").is_none());
    assert!(parse_transform("translate(50%, 50%)").is_none());
    // skew* and matrix() since ADR-0095
    assert!(parse_transform("translateX(10px) skewY(5deg)").is_some());
    assert!(parse_transform("matrix(1,0,0,1,0,0)").is_some());
}

#[test]
fn transform_origin_parses_percentages_and_keywords_and_falls_back_to_centre() {
    assert_eq!(parse_transform_origin(Some("0% 100%")), (0.0, 1.0));
    assert_eq!(parse_transform_origin(Some("left top")), (0.0, 0.0));
    assert_eq!(parse_transform_origin(Some("right bottom")), (1.0, 1.0));
    assert_eq!(parse_transform_origin(Some("center center")), (0.5, 0.5));
    assert_eq!(parse_transform_origin(None), (0.5, 0.5));
    assert_eq!(parse_transform_origin(Some("garbage")), (0.5, 0.5));
}

#[test]
fn background_image_falls_back_to_the_shorthands_raw_text() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=x></div>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("#x{background:#fff url(x.png) no-repeat}"),
    );
    let x = dom
        .query_selector(body, &rwg_dom::matching::compile("#x").unwrap())
        .unwrap();
    let cs = st.compute(dom.cursor(x), None, &[]);
    assert_eq!(parse_background_image_url(&cs).as_deref(), Some("x.png"));
}

#[test]
fn background_image_url_resolves_through_image_of_and_paints() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=x></div>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.media.viewport_w = 100.0;
    st.media.viewport_h = 100.0;
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body{margin:0} #x{width:10px;height:10px;background-image:url(app://x.png)}",
        ),
    );
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let vp = Size::new(100.0, 100.0);
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );

    let handle = rwg_gfx::ImageHandle(std::sync::Arc::new(rwg_gfx::DecodedImage {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    }));
    let requested = std::cell::RefCell::new(Vec::new());
    let image_of = |url: &str| {
        requested.borrow_mut().push(url.to_string());
        (url == "app://x.png").then(|| handle.clone())
    };

    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles.get(&id).unwrap(),
        |_| Point::ZERO,
        None,
        Some(&image_of),
    );
    let cmds = c.finish().into_cmds();

    assert_eq!(*requested.borrow(), vec!["app://x.png".to_string()]);
    // background-image tiles at native size (CSS's own default), unlike <img>.
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DrawCmd::Image { image, tile: true, .. } | DrawCmd::BackgroundImage { image, tile: true, .. } if *image == handle))
    );
}

#[test]
fn rounded_background_image_is_clipped_to_the_corner_radii() {
    // otherwise a tiled image's square edge pokes out past a rounded
    // border - the same fix `background-color` already gets via
    // `fill_round_rect` (see `rounded_background_uses_round_rect`).
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=x></div>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body{margin:0} #x{width:10px;height:10px;border-radius:4px;background-image:url(app://x.png)}",
        ),
    );
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let vp = Size::new(100.0, 100.0);
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );
    let handle = rwg_gfx::ImageHandle(std::sync::Arc::new(rwg_gfx::DecodedImage {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    }));
    let image_of = move |_: &str| Some(handle.clone());

    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles.get(&id).unwrap(),
        |_| Point::ZERO,
        None,
        Some(&image_of),
    );
    let cmds = c.finish().into_cmds();

    let image_at = cmds
        .iter()
        .position(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
        .unwrap();
    assert!(
        matches!(&cmds[image_at - 1], DrawCmd::PushClip { corners, .. } if corners.tl == 4.0),
        "expected a rounded PushClip right before the image, got {:?}",
        cmds.get(image_at.wrapping_sub(1))
    );
    assert!(matches!(cmds[image_at + 1], DrawCmd::PopClip));
}

/// ADR-0235: an inline element's background image and shadow, on its box
/// in the line, before the line's text.
#[test]
fn an_inline_elements_image_and_shadow_paint_on_its_box() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<p>ab <span id=s>cd</span></p>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body{margin:0} p{margin:0} \
             #s{padding:0 6px;background-image:url(app://x.png);box-shadow:0 2px 4px #000}",
        ),
    );
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let vp = Size::new(200.0, 100.0);
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );
    let handle = rwg_gfx::ImageHandle(std::sync::Arc::new(rwg_gfx::DecodedImage {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    }));
    let image_of = move |_: &str| Some(handle.clone());
    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles.get(&id).unwrap(),
        |_| Point::ZERO,
        None,
        Some(&image_of),
    );
    let cmds = c.finish().into_cmds();
    let p = dom
        .parent(
            dom.query_selector(body, &rwg_dom::matching::compile("#s").unwrap())
                .unwrap(),
        )
        .unwrap();
    let il = lt.inline_of(p).unwrap();
    let cb = lt.get(p).unwrap().content_box;
    let b = il.boxes[0].rect;
    let at = |want: fn(&DrawCmd) -> bool| cmds.iter().position(want).expect("drawn");
    let shadow = at(|c| {
        matches!(
            c,
            DrawCmd::BoxShadow { .. } | DrawCmd::BackgroundShadow { .. }
        )
    });
    let image = at(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }));
    let text = at(|c| matches!(c, DrawCmd::Text { .. } | DrawCmd::Glyphs { .. }));
    assert!(shadow < image && image < text, "{cmds:?}");
    let (DrawCmd::Image { dst, tile, .. } | DrawCmd::BackgroundImage { dst, tile, .. }) =
        &cmds[image]
    else {
        unreachable!()
    };
    assert_eq!(*dst, Rect::new(cb.x + b.x, cb.y + b.y, b.w, b.h));
    assert!(*tile);
}

#[test]
fn rounded_img_is_clipped_to_the_corner_radii() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<img id=x src=app://x.png>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("#x{width:10px;height:10px;border-radius:4px}"),
    );
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let vp = Size::new(100.0, 100.0);
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );
    let handle = rwg_gfx::ImageHandle(std::sync::Arc::new(rwg_gfx::DecodedImage {
        width: 1,
        height: 1,
        rgba: vec![1, 2, 3, 255],
    }));
    let image_of = move |_: &str| Some(handle.clone());

    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles.get(&id).unwrap(),
        |_| Point::ZERO,
        None,
        Some(&image_of),
    );
    let cmds = c.finish().into_cmds();

    let image_at = cmds
        .iter()
        .position(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
        .unwrap();
    assert!(matches!(&cmds[image_at - 1], DrawCmd::PushClip { corners, .. } if corners.tl == 4.0));
    assert!(matches!(cmds[image_at + 1], DrawCmd::PopClip));
}

#[test]
fn img_src_resolves_through_image_of_and_paints_stretched_over_the_content_box() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<img id=x src=app://x.png>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.media.viewport_w = 100.0;
    st.media.viewport_h = 100.0;
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("body{margin:0} #x{width:10px;height:10px;padding:2px}"),
    );
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let styles2 = styles.clone();
    let vp = Size::new(100.0, 100.0);
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );
    let x = dom
        .query_selector(body, &rwg_dom::matching::compile("#x").unwrap())
        .unwrap();
    let content_box = lt.get(x).unwrap().content_box;

    let handle = rwg_gfx::ImageHandle(std::sync::Arc::new(rwg_gfx::DecodedImage {
        width: 4,
        height: 4,
        rgba: vec![9; 4 * 4 * 4],
    }));
    let requested = std::cell::RefCell::new(Vec::new());
    let image_of = |url: &str| {
        requested.borrow_mut().push(url.to_string());
        (url == "app://x.png").then(|| handle.clone())
    };

    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| styles.get(&id).unwrap(),
        |_| Point::ZERO,
        None,
        Some(&image_of),
    );
    let cmds = c.finish().into_cmds();

    assert_eq!(*requested.borrow(), vec!["app://x.png".to_string()]);
    // <img> stretches into its content box (padding excluded), not tiled.
    assert!(cmds.iter().any(|c| matches!(
        c,
        DrawCmd::Image { image, dst, tile: false, .. } | DrawCmd::BackgroundImage { image, dst, tile: false, .. }
            if *image == handle && *dst == content_box
    )));
}

#[test]
fn img_with_no_src_paints_nothing() {
    let cmds = {
        let mut dom = Dom::new();
        let doc = html::parse_document(&mut dom, "<img id=x>");
        let body = html::body_of(&dom, doc);
        let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
        st.add_sheet(
            Origin::Author,
            Stylesheet::parse("#x{width:10px;height:10px}"),
        );
        let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
        let mut order = vec![body];
        order.extend(dom.descendants(body));
        for &n in &order {
            if !dom.node(n).is_element() {
                continue;
            }
            let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
            styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
        }
        let styles2 = styles.clone();
        let vp = Size::new(100.0, 100.0);
        let lt = rwg_layout::layout_subtree(
            &dom,
            body,
            vp,
            |id| styles2.get(&id).unwrap(),
            rwg_layout::CrudeText,
            None,
            None,
        );
        let image_of = |_: &str| panic!("image_of must not be called without a src attribute");
        let mut c = RecordingCanvas::new(vp);
        paint_subtree(
            &mut c,
            &dom,
            &lt,
            body,
            |id| styles.get(&id).unwrap(),
            |_| Point::ZERO,
            None,
            Some(&image_of),
        );
        c.finish().into_cmds()
    };
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
    );
}

#[test]
fn background_image_still_loading_paints_nothing_but_still_asks() {
    // `image_of` returning `None` (still loading / failed) must not panic
    // or emit a placeholder - the engine's `poll_resources` will trigger a
    // repaint once it resolves (ADR-0041).
    let cmds = {
        let mut dom = Dom::new();
        let doc = html::parse_document(&mut dom, "<div id=x></div>");
        let body = html::body_of(&dom, doc);
        let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
        st.add_sheet(
            Origin::Author,
            Stylesheet::parse("#x{width:10px;height:10px;background-image:url(app://x.png)}"),
        );
        let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
        let mut order = vec![body];
        order.extend(dom.descendants(body));
        for &n in &order {
            if !dom.node(n).is_element() {
                continue;
            }
            let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
            styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
        }
        let styles2 = styles.clone();
        let vp = Size::new(100.0, 100.0);
        let lt = rwg_layout::layout_subtree(
            &dom,
            body,
            vp,
            |id| styles2.get(&id).unwrap(),
            rwg_layout::CrudeText,
            None,
            None,
        );
        let image_of = |_: &str| None;
        let mut c = RecordingCanvas::new(vp);
        paint_subtree(
            &mut c,
            &dom,
            &lt,
            body,
            |id| styles.get(&id).unwrap(),
            |_| Point::ZERO,
            None,
            Some(&image_of),
        );
        c.finish().into_cmds()
    };
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
    );
}

// `<input>` content rendering moved to `Behavior::paint` (ADR-0038) - see
// `rwg-engine` `edit_*` tests.

#[test]
fn rounded_background_uses_round_rect() {
    let cmds = render(
        "<div id=x></div>",
        "#x{width:40px;height:40px;background-color:#123456;border-radius:8px}",
        Size::new(100.0, 100.0),
    );
    assert!(cmds.iter().any(|c| matches!(c,
        DrawCmd::FillRoundRect { corners, .. } | DrawCmd::BackgroundRoundRect { corners, .. } if corners.tl == 8.0)));
}

#[test]
fn material_clears_under_the_box_before_its_background_tints_it() {
    // ADR-0271: the material, then the background over it, then content
    let cmds = render(
        "<div id=x><span>t</span></div>",
        "body{margin:0;background-color:white} #x{width:40px;height:30px;material:mica-alt sidebar;\
         border-radius:6px;background-color:rgba(0,0,0,0.1)}",
        Size::new(100.0, 100.0),
    );
    let at = |f: &dyn Fn(&DrawCmd) -> bool| cmds.iter().position(f).unwrap();
    let material = at(&|c| {
        matches!(c, DrawCmd::Material { rect, corners, names, .. } | DrawCmd::BackgroundMaterial { rect, corners, names, .. }
            if rect.w == 40.0 && rect.h == 30.0 && corners.tl == 6.0 && &**names == "mica-alt sidebar")
    });
    let tint = at(
        &|c| matches!(c, DrawCmd::FillRoundRect { rect, .. } | DrawCmd::BackgroundRoundRect { rect, .. } if rect.w == 40.0),
    );
    let body = at(
        &|c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::WHITE),
    );
    assert!(body < material && material < tint, "{cmds:#?}");

    let cmds = render(
        "<div id=x></div>",
        "#x{height:5px}",
        Size::new(100.0, 100.0),
    );
    assert!(!cmds.iter().any(|c| matches!(
        c,
        DrawCmd::Material { .. } | DrawCmd::BackgroundMaterial { .. }
    )));
}

#[test]
fn linear_gradient_background_image_paints_a_gradient_command() {
    let cmds = render(
        "<div id=x></div>",
        "body{margin:0} #x{width:20px;height:10px;background-image:linear-gradient(90deg,red,blue)}",
        Size::new(100.0, 100.0),
    );
    assert!(cmds.iter().any(|c| matches!(
        c,
        DrawCmd::Gradient { rect, gradient: Gradient::Linear { angle_deg, .. }, .. } | DrawCmd::BackgroundGradient { rect, gradient: Gradient::Linear { angle_deg, .. }, .. }
            if rect.w == 20.0 && rect.h == 10.0 && *angle_deg == 90.0
    )));
    // a gradient wins over -- doesn't also emit -- a url() background-image
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
    );
}

#[test]
fn rounded_gradient_carries_the_corner_radii_with_no_separate_clip() {
    // unlike background-image: url(...), fill_gradient takes `corners`
    // directly (like fill_round_rect) -- no PushClip/PopClip pair needed.
    let cmds = render(
        "<div id=x></div>",
        "#x{width:20px;height:20px;border-radius:6px;background-image:radial-gradient(red,blue)}",
        Size::new(100.0, 100.0),
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DrawCmd::Gradient { corners, .. } | DrawCmd::BackgroundGradient { corners, .. } if corners.tl == 6.0))
    );
    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::PushClip { .. })));
}

#[test]
fn transform_pushes_and_pops_around_the_box_content() {
    let cmds = render(
        "<div id=x></div>",
        "#x{width:10px;height:10px;background-color:red;transform:translate(50px,20px)}",
        Size::new(100.0, 100.0),
    );
    let push_idx = cmds
        .iter()
        .position(|c| matches!(c, DrawCmd::PushTransform(_)))
        .unwrap();
    let pop_idx = cmds
        .iter()
        .position(|c| matches!(c, DrawCmd::PopTransform))
        .unwrap();
    // the *red* fill specifically -- body gets its own (untransformed)
    // white background fill first, from the UA default.
    let fill_idx = cmds
        .iter()
        .position(
            |c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(255, 0, 0)),
        )
        .unwrap();
    assert!(
        push_idx < fill_idx && fill_idx < pop_idx,
        "fill must be inside the push/pop bracket"
    );

    // a pure translate is origin-independent (T(o)*Translate*T(-o) ==
    // Translate for any o) -- the pushed matrix should be exactly
    // Affine::translate(50,20), whatever transform-origin resolved to.
    match &cmds[push_idx] {
        DrawCmd::PushTransform(m) => {
            assert!((m.tx - 50.0).abs() < 0.01, "{m:?}");
            assert!((m.ty - 20.0).abs() < 0.01, "{m:?}");
        }
        _ => unreachable!(),
    }
}

#[test]
fn transform_none_pushes_nothing() {
    let cmds = render(
        "<div id=x></div>",
        "#x{width:10px;height:10px;background-color:red}",
        Size::new(100.0, 100.0),
    );
    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::PushTransform(_))));
}

#[test]
fn text_run_emitted_with_collapsed_whitespace() {
    let cmds = render(
        "<p>  hello    world  </p>",
        "p{width:400px}",
        Size::new(500.0, 200.0),
    );
    let t = cmds.iter().find_map(|c| match c {
        DrawCmd::Text { run, .. } => Some(run.clone()),
        _ => None,
    });
    let run = t.expect("expected a text run");
    assert_eq!(&*run.text, "hello world");
}

#[test]
fn mixed_inline_styles_emit_separate_runs() {
    let cmds = render(
        "<p>plain <b>bold</b> <em>italic</em></p>",
        "p{width:400px} b{font-weight:700} em{font-style:italic}",
        Size::new(500.0, 200.0),
    );
    let runs: Vec<&TextRun> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run),
            _ => None,
        })
        .collect();
    assert!(
        runs.len() >= 3,
        "expected a run per style, got {}",
        runs.len()
    );
    assert!(
        runs.iter()
            .any(|r| &*r.text == "plain" && r.font_weight == 400)
    );
    assert!(
        runs.iter()
            .any(|r| &*r.text == "bold" && r.font_weight == 700)
    );
    assert!(runs.iter().any(|r| &*r.text == "italic" && r.italic));
    // laid out on one line, left to right
    let ys: Vec<_> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { origin, .. } => Some(origin.y),
            _ => None,
        })
        .collect();
    assert!(
        ys.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5),
        "runs not on one line"
    );
}

#[test]
fn br_splits_a_paragraph_into_lines() {
    let cmds = render(
        "<p>first<br>second</p>",
        "p{width:400px}",
        Size::new(500.0, 200.0),
    );
    let mut ys: Vec<f32> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { origin, run } if &*run.text == "first" || &*run.text == "second" => {
                Some(origin.y)
            }
            _ => None,
        })
        .collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(ys.len(), 2);
    assert!(ys[1] - ys[0] > 5.0, "second line not below the first");
}

#[test]
fn opacity_wraps_subtree_in_layer() {
    let cmds = render(
        "<div id=x><span>y</span></div>",
        "#x{opacity:0.5;width:30px;height:30px;background-color:#000}",
        Size::new(100.0, 100.0),
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DrawCmd::PushOpacity(o) if (*o - 0.5).abs() < 1e-4))
    );
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PopOpacity)));
}

#[test]
fn overflow_hidden_pushes_clip() {
    let cmds = render(
        "<div id=x><div id=big></div></div>",
        "#x{width:20px;height:20px;overflow:hidden} #big{width:200px;height:200px;background-color:#f00}",
        Size::new(100.0, 100.0),
    );
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PushClip { .. })));
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PopClip)));
}

#[test]
fn ink_overflow_from_box_shadow() {
    let sh = |v: &str| {
        let mut cs = ComputedStyle::initial();
        cs.rare_mut().raw.push(("box-shadow".into(), v.into()));
        super::ink_overflow(&cs)
    };
    // `0 4px 12px 2px` -> reach 12*1.5+2+2 = 22, biased by the +4 y-offset
    let e = sh("0 4px 12px 2px rgba(0,0,0,0.3)");
    assert!((e.left - 22.0).abs() < 0.5 && (e.right - 22.0).abs() < 0.5);
    assert!((e.top - 18.0).abs() < 0.5 && (e.bottom - 26.0).abs() < 0.5);
    // inset shadows paint inside the box - no outward ink
    assert_eq!(sh("inset 0 0 8px #000"), rwg_geom::Edges::ZERO);
    // no shadow -> zero
    let none = ComputedStyle::initial();
    assert_eq!(super::ink_overflow(&none), rwg_geom::Edges::ZERO);
}

#[test]
fn rounded_overflow_clip_carries_the_corner_radii() {
    // the D2D backend masks the clip layer with a rounded-rect geometry -
    // the corners must reach the display list.
    let cmds = render(
        "<div id=x><div id=big></div></div>",
        "#x{width:20px;height:20px;overflow:hidden;border-radius:6px} \
         #big{width:200px;height:200px;background-color:#f00}",
        Size::new(100.0, 100.0),
    );
    assert!(cmds.iter().any(|c| matches!(c,
        DrawCmd::PushClip { corners, .. } if (corners.tl - 6.0).abs() < 0.5)));
}

#[test]
fn box_shadow_parsed_and_emitted() {
    let cmds = render(
        "<div id=x></div>",
        "#x{width:20px;height:20px;background-color:#fff;box-shadow:2px 4px 8px 1px rgba(0,0,0,0.5)}",
        Size::new(100.0, 100.0),
    );
    let sh = cmds.iter().find_map(|c| match c {
        DrawCmd::BoxShadow {
            offset,
            blur,
            spread,
            ..
        }
        | DrawCmd::BackgroundShadow {
            offset,
            blur,
            spread,
            ..
        } => Some((*offset, *blur, *spread)),
        _ => None,
    });
    assert_eq!(sh, Some((Point::new(2.0, 4.0), 8.0, 1.0)));
}

#[test]
fn z_index_orders_paint() {
    let cmds = render(
        "<div id=a></div><div id=b></div>",
        "div{position:absolute;width:10px;height:10px}
         #a{z-index:5;background-color:#aa0000}
         #b{z-index:1;background-color:#0000bb}",
        Size::new(100.0, 100.0),
    );
    // #b (z 1) should be filled before #a (z 5)
    let pos_b = cmds.iter().position(|c| {
        matches!(c,
        DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0,0,0xbb))
    });
    let pos_a = cmds.iter().position(|c| {
        matches!(c,
        DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0xaa,0,0))
    });
    assert!(
        pos_b < pos_a,
        "b({pos_b:?}) should paint before a({pos_a:?})"
    );
}

#[test]
fn visibility_hidden_suppresses_own_paint() {
    let cmds = render(
        "<div id=x></div>",
        "#x{width:20px;height:20px;background-color:#f00;visibility:hidden}",
        Size::new(100.0, 100.0),
    );
    assert!(
        !cmds.iter().any(
            |c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(255, 0, 0))
        )
    );
}

#[test]
fn text_decorations_reach_the_run() {
    let cmds = render(
        "<p><u>under</u> <s>strike</s></p>",
        "p{width:400px} u{text-decoration:underline} s{text-decoration:line-through}",
        Size::new(500.0, 200.0),
    );
    let runs: Vec<&TextRun> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run),
            _ => None,
        })
        .collect();
    assert!(runs.iter().any(|r| &*r.text == "under" && r.underline));
    assert!(runs.iter().any(|r| &*r.text == "strike" && r.line_through));
}

#[test]
fn ua_defaults_for_sciter_standard_inline_elements_take_effect_with_no_author_css() {
    // docs/sciter-compat-audit.md's "added" batch: the UA stylesheet's
    // own defaults for these tags, not an author rule re-declaring the
    // same property (unlike text_decorations_reach_the_run above, which
    // always supplied its own `text-decoration` for `<u>`/`<s>`).
    let cmds = render(
        "<p><u>under</u> <s>strike</s> <ins>ins</ins> <del>del</del> <mark>hi</mark></p>",
        "p{width:400px}",
        Size::new(500.0, 200.0),
    );
    let runs: Vec<&TextRun> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run),
            _ => None,
        })
        .collect();
    assert!(runs.iter().any(|r| &*r.text == "under" && r.underline));
    assert!(runs.iter().any(|r| &*r.text == "strike" && r.line_through));
    assert!(runs.iter().any(|r| &*r.text == "ins" && r.underline));
    assert!(runs.iter().any(|r| &*r.text == "del" && r.line_through));

    // <mark> is a `background-color`, not a text run flag -- check the
    // computed style directly instead of hunting for a fill command
    // (the exact box the highlight paints as is an inline-layout detail
    // this test shouldn't pin).
    let mark = style_with_tag("mark", "");
    assert_eq!(mark.background_color, Color::rgb(255, 255, 0));
}

#[test]
fn ua_default_display_for_newly_added_sciter_standard_block_elements() {
    use rwg_css::properties::Display;
    for tag in ["hgroup", "menu", "caption", "center"] {
        #[cfg(feature = "table")]
        let expected = if tag == "caption" {
            Display::TableCaption
        } else {
            Display::Block
        };
        #[cfg(not(feature = "table"))]
        let expected = Display::Block;
        assert_eq!(
            style_with_tag(tag, "").display,
            expected,
            "{tag} should use its UA display"
        );
    }
    // real HTML: `dialog` is hidden unless it has the boolean `open`
    // attribute (no JS `.show()`/`.showModal()`, no `::backdrop` --
    // docs/sciter-compat-audit.md).
    assert_eq!(style_with_tag("dialog", "").display, Display::None);
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<dialog open></dialog>");
    let body = html::body_of(&dom, doc);
    let el = dom.descendants(body).into_iter().next().unwrap();
    let st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    let body_style = st.compute(dom.cursor(body), None, &[]);
    assert_eq!(
        st.compute(dom.cursor(el), Some(&body_style), &[]).display,
        Display::Block
    );
}

/// As `style_with`, but for an arbitrary tag name instead of always `div`
/// -- needed to read a UA-only default with no author rule for that tag.
fn style_with_tag(tag: &str, decls: &str) -> ComputedStyle {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, &format!("<{tag}></{tag}>"));
    let body = html::body_of(&dom, doc);
    let el = dom.descendants(body).into_iter().next().unwrap();
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(&format!("{tag}{{{decls}}}")),
    );
    let body_style = st.compute(dom.cursor(body), None, &[]);
    st.compute(dom.cursor(el), Some(&body_style), &[])
}

/// A `<div>`'s computed style under `div{decls}`, for testing helpers that
/// take `&ComputedStyle` directly rather than a whole rendered page.
fn style_with(decls: &str) -> ComputedStyle {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div></div>");
    let body = html::body_of(&dom, doc);
    let div = dom.descendants(body).into_iter().next().unwrap();
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(&format!("div{{{decls}}}")),
    );
    st.compute(dom.cursor(div), None, &[])
}

fn glyph_run(width: f32) -> rwg_gfx::GlyphRun {
    rwg_gfx::GlyphRun {
        face: rwg_gfx::FontFace(std::sync::Arc::new(())),
        em: 16.0,
        glyphs: vec![rwg_gfx::Glyph {
            id: 1,
            advance: width,
            dx: 0.0,
            dy: 0.0,
            cluster: 0,
        }],
    }
}

#[test]
fn decoration_geometry_is_empty_without_text_decoration() {
    let style = style_with("font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(50.0)], Point::new(0.0, 100.0));
    assert!(lines.is_empty());
}

#[test]
fn decoration_geometry_underline_sits_below_the_baseline_and_spans_the_run() {
    let style = style_with("text-decoration:underline;font-size:20px");
    let baseline = Point::new(10.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(50.0)], baseline);
    assert_eq!(lines.len(), 1);
    let l = lines[0];
    assert_eq!(l.p0.x, baseline.x);
    assert_eq!(l.p1.x - l.p0.x, 50.0, "line spans the run's shaped width");
    assert!(l.p0.y > baseline.y, "underline must sit below the baseline");
    assert!(l.thickness >= 1.0);
    assert_eq!(l.style, LineStyle::Solid);
}

#[test]
fn decoration_geometry_line_through_sits_above_the_baseline() {
    let style = style_with("text-decoration:line-through;font-size:20px");
    let baseline = Point::new(0.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].p0.y < baseline.y,
        "strikethrough must sit above the baseline"
    );
}

#[test]
fn decoration_geometry_overline_sits_further_above_than_line_through() {
    let style = style_with("text-decoration:overline line-through;font-size:20px");
    let baseline = Point::new(0.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 2);
    let overline_y = lines.iter().map(|l| l.p0.y).fold(f32::INFINITY, f32::min);
    let line_through_y = lines
        .iter()
        .map(|l| l.p0.y)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        overline_y < line_through_y,
        "overline sits above line-through, both above the baseline"
    );
}

#[test]
fn decoration_geometry_emits_all_three_lines_when_all_are_set() {
    let style = style_with("text-decoration:underline overline line-through;font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], Point::new(0.0, 100.0));
    assert_eq!(lines.len(), 3);
}

#[test]
fn decoration_geometry_reads_style_colour_thickness_and_offset() {
    let style = style_with(
        "text-decoration-line:underline; text-decoration-style:wavy; \
         text-decoration-color:#ff0000; text-decoration-thickness:4px; \
         text-underline-offset:10px; font-size:20px",
    );
    let baseline = Point::new(0.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 1);
    let l = lines[0];
    assert_eq!(l.style, LineStyle::Wavy);
    assert_eq!(l.color, Color::rgb(255, 0, 0));
    assert_eq!(l.thickness, 4.0);
    assert_eq!(l.p0.y, baseline.y + 10.0);
}

#[test]
fn decoration_geometry_reads_style_and_colour_from_the_shorthand() {
    // `text-decoration: <line> <style> <color>` all in one value -- the
    // common authoring form -- must resolve the same as the longhands.
    let style = style_with("text-decoration: underline dashed blue; font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], Point::new(0.0, 100.0));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].style, LineStyle::Dashed);
    assert_eq!(lines[0].color, Color::rgb(0, 0, 255));
}

#[test]
fn decoration_geometry_defaults_colour_to_current_color() {
    let style = style_with("text-decoration:underline; color:#123456; font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], Point::new(0.0, 100.0));
    assert_eq!(lines[0].color, style.color);
}

#[test]
fn decoration_length_returns_none_for_auto_and_unset() {
    let style = style_with("font-size:20px");
    assert_eq!(decoration_length(&style, "text-decoration-thickness"), None);
    let style2 = style_with("text-decoration-thickness:auto;font-size:20px");
    assert_eq!(
        decoration_length(&style2, "text-decoration-thickness"),
        None
    );
}

#[test]
fn decoration_length_resolves_percent_against_font_size() {
    let style = style_with("text-underline-offset:50%;font-size:20px");
    assert_eq!(
        decoration_length(&style, "text-underline-offset"),
        Some(10.0)
    );
}

#[test]
fn decoration_length_passes_a_negative_value_through_unchanged() {
    // text-underline-relative-offset is the one decoration length that's
    // meaningfully negative (nudge the underline *up*).
    let style = style_with("text-underline-relative-offset:-2px;font-size:20px");
    assert_eq!(
        decoration_length(&style, "text-underline-relative-offset"),
        Some(-2.0)
    );
}

#[test]
fn underline_relative_offset_adds_to_the_auto_default() {
    let style =
        style_with("text-decoration:underline; text-underline-relative-offset:1px; font-size:20px");
    let baseline = Point::new(0.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 1);
    // auto default is 0.08em = 1.6px at font-size 20px; +1px relative
    assert!((lines[0].p0.y - (baseline.y + 1.6 + 1.0)).abs() < 0.01);
}

#[test]
fn underline_relative_offset_adds_to_an_explicit_offset_and_can_go_negative() {
    let style = style_with(
        "text-decoration:underline; text-underline-offset:10px; \
         text-underline-relative-offset:-3px; font-size:20px",
    );
    let baseline = Point::new(0.0, 100.0);
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 1);
    assert!((lines[0].p0.y - (baseline.y + 10.0 - 3.0)).abs() < 0.01);
}

#[test]
fn underline_relative_offset_does_not_affect_overline_or_line_through() {
    let style = style_with(
        "text-decoration:underline overline line-through; \
         text-underline-relative-offset:5px; font-size:20px",
    );
    let baseline = Point::new(0.0, 100.0);
    let plain = style_with("text-decoration:underline overline line-through; font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], baseline);
    let plain_lines = decoration_geometry(&plain, &[glyph_run(30.0)], baseline);
    assert_eq!(lines.len(), 3);
    // overline/line-through's y positions are unaffected -- only the
    // underline (whichever one moved by +5) should differ.
    let moved = lines
        .iter()
        .zip(plain_lines.iter())
        .filter(|(a, b)| (a.p0.y - b.p0.y).abs() > 0.01)
        .count();
    assert_eq!(moved, 1, "exactly the underline should have moved");
}

#[test]
fn decoration_geometry_reads_wavy_amplitude_and_wavelength() {
    let style = style_with(
        "text-decoration:underline wavy; text-decoration-wavy-amplitude:5px; \
         text-decoration-wavy-wavelength:40px; font-size:20px",
    );
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], Point::new(0.0, 100.0));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].wave_amplitude, Some(5.0));
    assert_eq!(lines[0].wave_wavelength, Some(40.0));
}

#[test]
fn decoration_geometry_wavy_params_default_to_none() {
    let style = style_with("text-decoration:underline wavy; font-size:20px");
    let lines = decoration_geometry(&style, &[glyph_run(30.0)], Point::new(0.0, 100.0));
    assert_eq!(lines[0].wave_amplitude, None);
    assert_eq!(lines[0].wave_wavelength, None);
}

#[test]
fn glyph_fragments_paint_decoration_as_a_real_line_alongside_the_glyphs() {
    // A fragment carrying pre-shaped runs (the ADR-0040 backend) must take
    // the draw_glyphs path even when decorated (ADR-0047/-0048) -- not
    // fall back to draw_text like a CrudeText / no-backend fragment would.
    let style = std::rc::Rc::new(style_with("text-decoration:underline;font-size:20px"));
    let il = rwg_layout::inline::InlineLayout {
        size: Size::new(50.0, 20.0),
        fragments: vec![rwg_layout::inline::TextFragment {
            text: "hi".into(),
            style: style.clone(),
            rect: Rect::new(0.0, 0.0, 50.0, 20.0),
            node: None,
            runs: vec![glyph_run(50.0)],
            ascent: 16.0,
            item: 0,
            src: 0..2,
            row: 0,
            rtl: false,
        }],
        ..Default::default()
    };
    let mut c = RecordingCanvas::new(Size::new(200.0, 200.0));
    emit_inline(&mut c, &il, Rect::new(0.0, 0.0, 200.0, 200.0));
    let cmds = c.finish().into_cmds();
    assert!(
        cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Glyphs { .. })),
        "decorated glyph-run fragment must still use draw_glyphs: {cmds:?}"
    );
    assert!(
        !cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Text { .. })),
        "a glyph-run fragment must not also fall back to draw_text: {cmds:?}"
    );
    assert!(
        cmds.iter()
            .any(|cmd| matches!(cmd, DrawCmd::DecorationLine(l) if l.color == style.color)),
        "underline must be emitted as a DecorationLine in the run's colour: {cmds:?}"
    );
}

#[test]
fn scroll_offset_translates_children() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=s><div id=big></div></div>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body{margin:0} #s{width:50px;height:50px;overflow:auto} \
             #big{width:200px;height:400px;background-color:#00f}",
        ),
    );
    let vp = Size::new(200.0, 200.0);
    let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
    for n in std::iter::once(body).chain(dom.descendants(body)) {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let s2 = styles.clone();
    let lt = rwg_layout::layout_subtree(
        &dom,
        body,
        vp,
        |id| s2.get(&id).unwrap(),
        rwg_layout::CrudeText,
        None,
        None,
    );
    let s3 = styles.clone();
    let scroller = dom
        .query_selector(body, &rwg_dom::matching::compile("#s").unwrap())
        .unwrap();
    let mut c = RecordingCanvas::new(vp);
    paint_subtree(
        &mut c,
        &dom,
        &lt,
        body,
        |id| s3.get(&id).unwrap(),
        |id| {
            if id == scroller {
                Point::new(0.0, 30.0)
            } else {
                Point::ZERO
            }
        },
        None,
        None,
    );
    let cmds = c.finish().into_cmds();
    // a scroll container translates its subtree
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PushTransform(_))));
    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::PopTransform)));
}

#[test]
fn scrollbar_geom_places_a_thumb() {
    let sb = ScrollbarStyle::OVERLAY;
    let v_track = Rect::new(90.0, 0.0, 10.0, 100.0);
    let g = scrollbar_geom(
        v_track,
        Rect::ZERO,
        Size::new(100.0, 400.0), // content taller than client
        Size::new(100.0, 100.0),
        Point::new(0.0, 50.0),
        &sb,
    );
    assert_eq!(g.v_track, v_track);
    assert!(!g.v_thumb.is_empty());
    assert!(g.v_thumb.h < v_track.h); // thumb shorter than the track
    assert!(g.v_thumb.y >= v_track.y && g.v_thumb.bottom() <= v_track.bottom() + 0.5);
    // no horizontal overflow -> no h thumb
    assert!(g.h_thumb.is_empty());
}

#[test]
fn fractional_scroll_range_uses_the_entire_inset_thumb_run() {
    let track = Rect::new(10.0, 20.0, 12.0, 196.0);
    let sb = ScrollbarStyle {
        thumb_block: 7.5,
        ..ScrollbarStyle::OVERLAY
    };
    for rtl in [false, true] {
        let sb = ScrollbarStyle { rtl, ..sb };
        for vertical in [true, false] {
            for t in [0.0, 0.5, 1.0] {
                let offset = if rtl && !vertical {
                    -0.5 + 0.5 * t
                } else {
                    0.5 * t
                };
                let g = if vertical {
                    scrollbar_geom(
                        track,
                        Rect::ZERO,
                        Size::new(100.0, 100.5),
                        Size::new(100.0, 100.0),
                        Point::new(0.0, offset),
                        &sb,
                    )
                } else {
                    scrollbar_geom(
                        Rect::ZERO,
                        Rect::new(20.0, 10.0, 196.0, 12.0),
                        Size::new(100.5, 100.0),
                        Size::new(100.0, 100.0),
                        Point::new(offset, 0.0),
                        &sb,
                    )
                };
                let (start, travel) = g.thumb_travel(vertical, sb.thumb_block);
                assert!(
                    (start - 27.5).abs() < 0.0001,
                    "the leading margin must be exactly 7.5 DIP"
                );
                assert!(travel > 0.0 && travel < 1.0);
                let actual = if vertical { g.v_thumb.y } else { g.h_thumb.x };
                assert!((actual - start - travel * t).abs() < 0.0001);
                if t == 1.0 {
                    let end = if vertical {
                        g.v_thumb.bottom()
                    } else {
                        g.h_thumb.right()
                    };
                    assert!(
                        (end - 208.5).abs() < 0.0001,
                        "the trailing margin must be exactly 7.5 DIP"
                    );
                }
            }
        }
    }
}

#[test]
fn scroll_frame_tracks_none_kind_is_noop() {
    let inner = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (v, h, win) = scroll_frame_tracks(
        inner,
        &ScrollbarStyle::OVERLAY,
        0.0,
        true,
        true,
        ScrollbarKind::None,
    );
    assert!(v.is_empty() && h.is_empty());
    assert_eq!(win, inner.size());
}

#[test]
fn scroll_frame_tracks_reserved_takes_space_off_content() {
    let inner = Rect::new(0.0, 0.0, 100.0, 100.0);
    let sb = ScrollbarStyle {
        thickness: 12.0,
        ends: Some(0.0),
        inner: 0.0,
        outer: 0.0,
        ..ScrollbarStyle::OVERLAY
    };
    // both axes overflow -> both gutters reserved
    let (v, h, win) = scroll_frame_tracks(inner, &sb, 0.0, true, true, ScrollbarKind::Reserved);
    assert!(!v.is_empty() && !h.is_empty());
    assert!((win.w - 88.0).abs() < 0.5); // 100 - 12
    assert!((win.h - 88.0).abs() < 0.5);
    assert!(v.x >= 88.0 - 0.5); // v track sits on the right
    assert!(h.y >= 88.0 - 0.5); // h track sits at the bottom

    // overlay kind does NOT take space off content
    let (_, _, ovl) = scroll_frame_tracks(inner, &sb, 0.0, true, true, ScrollbarKind::Overlay);
    assert_eq!(ovl, inner.size());
}

#[test]
fn scroll_axes_classifies_overflow_modes() {
    // build a laid-out overflow container and read scroll_axes off it
    fn one(css: &str) -> (ComputedStyle, rwg_layout::BoxLayout) {
        let mut dom = Dom::new();
        let doc = html::parse_document(&mut dom, "<div id=s><div id=big></div></div>");
        let body = html::body_of(&dom, doc);
        let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
        st.add_sheet(Origin::Author, Stylesheet::parse(css));
        let mut styles: HashMap<NodeId, ComputedStyle> = HashMap::new();
        for n in std::iter::once(body).chain(dom.descendants(body)) {
            if !dom.node(n).is_element() {
                continue;
            }
            let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
            styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
        }
        let s2 = styles.clone();
        let vp = Size::new(300.0, 300.0);
        let lt = rwg_layout::layout_subtree(
            &dom,
            body,
            vp,
            |id| s2.get(&id).unwrap(),
            rwg_layout::CrudeText,
            None,
            None,
        );
        let s = dom
            .query_selector(body, &rwg_dom::matching::compile("#s").unwrap())
            .unwrap();
        (styles[&s].clone(), *lt.get(s).unwrap())
    }

    let base = "body{margin:0} #s{width:80px;height:60px} #big{width:200px;height:400px}";
    let (cs, bl) = one(&format!("{base} #s{{overflow:auto}}"));
    let (ox, oy, kind) = scroll_axes(&cs, &bl);
    assert!(ox && oy && kind == ScrollbarKind::Reserved);

    let (cs, bl) = one(&format!("{base} #s{{overflow:hidden}}"));
    let (_, _, kind) = scroll_axes(&cs, &bl);
    assert_eq!(kind, ScrollbarKind::None);

    let (cs, bl) = one(&format!(
        "{base} #s{{overflow-y:scroll-indicator;overflow-x:hidden}}"
    ));
    let (_, _, kind) = scroll_axes(&cs, &bl);
    assert_eq!(kind, ScrollbarKind::Overlay);
}

#[test]
fn positioned_child_gets_its_own_paint_order() {
    let cmds = render(
        "<div id=box><span id=under>u</span><span id=over>o</span></div>",
        "body{margin:0} #box{position:relative;width:50px;height:50px} \
         #over{position:absolute;top:0;left:0}",
        Size::new(100.0, 100.0),
    );
    // the absolutely-positioned span still paints (a Text cmd for "o")
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DrawCmd::Text { run, .. } if &*run.text == "o"))
    );
}

// --- command-list snapshots (review2 P2.4) --------------------------
//
// A compact, float-rounded one-line-per-`DrawCmd` rendering. These pin the
// *structure and order* of the display list for a few rendering features;
// a diff on failure shows exactly which command moved. Update the literal
// when a change is intentional.

fn summ(cmds: &[DrawCmd]) -> String {
    fn r(v: f32) -> i64 {
        v.round() as i64
    }
    fn rc(x: &Rect) -> String {
        format!("{},{} {}x{}", r(x.x), r(x.y), r(x.w), r(x.h))
    }
    fn col(c: &Color) -> String {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    }
    let mut out = String::new();
    for c in cmds {
        let line = match c {
            DrawCmd::FillRect { rect, color, .. } | DrawCmd::BackgroundRect { rect, color, .. } => {
                format!("FillRect  {}  {}", rc(rect), col(color))
            }
            DrawCmd::FillRoundRect { rect, color, .. }
            | DrawCmd::BackgroundRoundRect { rect, color, .. } => {
                format!("FillRound {}  {}", rc(rect), col(color))
            }
            DrawCmd::Border { outer, border, .. } => format!(
                "Border    {}  w{} {}",
                rc(outer),
                r(border.widths.top),
                col(&border.color_top)
            ),
            DrawCmd::BoxShadow { rect, .. } | DrawCmd::BackgroundShadow { rect, .. } => {
                format!("BoxShadow {}", rc(rect))
            }
            DrawCmd::Text { origin, run } => format!(
                "Text      @{},{}  {}px  {:?}",
                r(origin.x),
                r(origin.y),
                r(run.font_size),
                &*run.text
            ),
            DrawCmd::Glyphs { origin, runs, .. } => format!(
                "Glyphs    @{},{}  {} run(s) {} glyph(s)",
                r(origin.x),
                r(origin.y),
                runs.len(),
                runs.iter().map(|gr| gr.glyphs.len()).sum::<usize>(),
            ),
            DrawCmd::Image { dst, .. } | DrawCmd::BackgroundImage { dst, .. } => {
                format!("Image     {}", rc(dst))
            }
            DrawCmd::FillPath { path, color, .. } => {
                format!("FillPath  {}  {}", rc(&path.bounds()), col(color))
            }
            DrawCmd::StrokePath {
                path,
                stroke,
                color,
            } => format!(
                "Stroke    {}  w{} {}",
                rc(&path.bounds()),
                r(stroke.width),
                col(color)
            ),
            DrawCmd::Material { rect, names, .. }
            | DrawCmd::BackgroundMaterial { rect, names, .. } => {
                format!("Material  {}  {names}", rc(rect))
            }
            DrawCmd::Gradient { rect, gradient, .. }
            | DrawCmd::BackgroundGradient { rect, gradient, .. } => {
                format!("Gradient  {}  {:?}", rc(rect), gradient)
            }
            DrawCmd::DecorationLine(l) => format!(
                "DecoLine  {},{} -> {},{}  w{} {:?} {}",
                r(l.p0.x),
                r(l.p0.y),
                r(l.p1.x),
                r(l.p1.y),
                r(l.thickness),
                l.style,
                col(&l.color)
            ),
            DrawCmd::PushClip { rect, .. } => format!("PushClip  {}", rc(rect)),
            DrawCmd::PopClip => "PopClip".into(),
            DrawCmd::PushOpacity(a) => format!("PushOpacity {a:.2}"),
            DrawCmd::PopOpacity => "PopOpacity".into(),
            DrawCmd::PushTransform(_) => "PushTransform".into(),
            DrawCmd::PopTransform => "PopTransform".into(),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[test]
fn snapshot_inline_text_mixed_styles_and_vertical_align() {
    let cmds = summ(&render(
        "<p id=p>hi <b>BOLD</b> <sub>lo</sub></p>",
        "body{margin:0} #p{width:400px;font-size:20px;line-height:24px;color:#111111} \
         b{color:#cc0000} sub{font-size:12px}",
        Size::new(400.0, 100.0),
    ));
    assert_eq!(
        cmds,
        "\
FillRect  0,0 400x64  #ffffff
Text      @0,22  20px  \"hi\"
Text      @31,22  20px  \"BOLD\"
Text      @83,30  12px  \"lo\"
"
    );
    // the `<sub>` run (y=30) sits below the 20px baseline runs (y=22) --
    // partly its own smaller font-size, partly the UA stylesheet's own
    // `sub { vertical-align: sub }` default now actually shifting it
    // (docs/sciter-compat-audit.md): y was 28 before that rule existed,
    // i.e. this test used to pass with `<sub>` positioned as ordinary
    // smaller baseline-aligned text, not real subscript.
}

#[test]
fn snapshot_overflow_hidden_brackets_children_in_a_clip() {
    let cmds = summ(&render(
        "<div id=box><div id=inner></div></div>",
        "body{margin:0} \
         #box{width:60px;height:40px;overflow:hidden;background-color:#eeeeee} \
         #inner{width:200px;height:200px;background-color:#3366ff}",
        Size::new(200.0, 200.0),
    ));
    assert_eq!(
        cmds,
        "\
FillRect  0,0 200x40  #ffffff
FillRect  0,0 60x40  #eeeeee
PushClip  0,0 60x40
FillRect  0,0 200x200  #3366ff
PopClip
"
    );
}

/// ADR-0202: a right-to-left frame's vertical bar sits on the left, the
/// horizontal track starts after its gutter, and the horizontal thumb
/// rests on the right at offset 0 (the box scrolls from 0 down to -range).
#[test]
fn a_right_to_left_frame_mirrors_its_bars() {
    let inner = Rect::new(0.0, 0.0, 100.0, 100.0);
    let sb = ScrollbarStyle {
        thickness: 12.0,
        ends: Some(0.0),
        inner: 0.0,
        outer: 0.0,
        rtl: true,
        ..ScrollbarStyle::OVERLAY
    };
    let (v, h, win) = scroll_frame_tracks(inner, &sb, 0.0, true, true, ScrollbarKind::Reserved);
    assert!((win.w - 88.0).abs() < 0.5);
    assert!(v.x.abs() < 0.5, "the v track on the left: {v:?}");
    assert!(
        (h.x - 12.0).abs() < 0.5 && (h.right() - 100.0).abs() < 0.5,
        "{h:?}"
    );
    let content = rwg_geom::Size::new(200.0, 100.0);
    let at = |x: f32| scrollbar_geom(v, h, content, win, Point::new(x, 0.0), &sb).h_thumb;
    let (start, end) = (at(0.0), at(-112.0));
    assert!(
        (start.right() - h.right()).abs() < 0.5,
        "at rest on the right: {start:?}"
    );
    assert!(
        (end.x - h.x).abs() < 0.5,
        "scrolled to the left end: {end:?}"
    );
}
