//! Content-space scrollbar metrics and reversible thumb movement (ADR-0298).
use super::*;
use rwg_value::Color;

fn scroller(extra: &str, width: f32, height: f32) -> (Document, NodeId) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 400.0));
    doc.load_html(&format!("<style>*{{box-sizing:border-box}}body{{margin:0}}#box{{width:300px;height:200px;padding:24px;overflow:auto;scrollbar-color:#c02040 #304050;{extra}}}#child{{width:{width}px;height:{height}px;background:#def}}</style><div id=box><div id=child>Content</div></div>"));
    doc.pump(&mut m());
    let node = doc.query("#box").unwrap();
    (doc, node)
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.002, "{a} != {b}");
}

#[test]
fn small_padded_overflow_has_a_painted_hittable_thumb() {
    let (mut doc, node) = scroller("", 100.0, 160.0);
    let g = doc.scrollbar_geom(node).unwrap();
    near(g.v_track.h, 196.0);
    assert!(!g.v_thumb.is_empty());
    near(g.v_thumb.h / g.v_track.h, 152.0 / 160.0);
    let hit = doc.scrollbar_at(g.v_thumb.center()).unwrap();
    assert_eq!(hit.node, node);
    assert!(hit.on_thumb);
    assert!(doc.display_list().cmds().iter().any(|cmd| matches!(cmd,
        DrawCmd::FillRoundRect { rect,color,.. } if *rect==g.v_thumb && *color==Color::rgb(192,32,64))),
        "paint and public geometry disagree");
    near(doc.scroll_by(node, 0.0, 100000.0).y, 8.0);
    let end = doc.scrollbar_geom(node).unwrap();
    near(end.v_thumb.bottom(), end.v_track.bottom());
    let (doc, node) = scroller("", 100.0, 140.0);
    assert!(doc.scrollbar_geom(node).is_none());
}

#[test]
fn thin_reserved_bars_keep_real_viewport_metrics_without_crossing_tracks() {
    let (mut doc, node) = scroller(
        "scrollbar-width:1px;scrollbar-margin:0px 0px 0px",
        260.0,
        160.0,
    );
    let b = *doc.inner.borrow().layout.get(node).unwrap();
    near(b.scrollbar.right, 1.0);
    near(b.scrollbar.bottom, 1.0);
    let g = doc.scrollbar_geom(node).unwrap();
    // Keep the established minimum drawn thickness, even though layout
    // reserved the author's thinner gutter. Tracks must still not overlap.
    near(g.v_track.w, 2.0);
    near(g.h_track.h, 2.0);
    assert!(g.v_track.bottom() <= g.h_track.y);
    assert!(g.h_track.right() <= g.v_track.x);
    near(g.v_thumb.h / g.v_track.h, 151.0 / 160.0);
    near(g.h_thumb.w / g.h_track.w, 251.0 / 260.0);
    let delta = doc.scroll_by(node, 100000.0, 100000.0);
    near(delta.x, 9.0);
    near(delta.y, 9.0);
}

#[test]
fn padded_frames_use_layout_metrics_and_drag_round_trips() {
    check_frames(false);
}

#[cfg(feature = "rtl")]
#[test]
fn padded_rtl_frames_use_negative_horizontal_offsets_and_round_trip() {
    check_frames(true);
}

fn check_frames(rtl: bool) {
    for gutter in ["auto", "overlay", "stable", "stable both-edges"] {
        for padding in ["24px", "11.5px 31px 17.5px 23px"] {
            for (width, height) in [(260.0, 20.0), (100.0, 180.0), (280.0, 180.0), (100.0, 80.0)] {
                let css = format!(
                    "padding:{padding};border-width:3px 5px 7px 11px;border-style:solid;border-radius:12px;scrollbar-gutter:{gutter};scrollbar-reveal:always;scrollbar-thumb-margin:3px 1px;direction:{}",
                    if rtl { "rtl" } else { "ltr" }
                );
                let (mut doc, node) = scroller(&css, width, height);
                let b = *doc.inner.borrow().layout.get(node).unwrap();
                let Some(g) = doc.scrollbar_geom(node) else {
                    assert!(width <= b.content_box.w + 1.0 && height <= b.content_box.h + 1.0);
                    continue;
                };
                let padding_box = b.border_box.deflate(b.border);
                for track in [g.v_track, g.h_track] {
                    if track.is_empty() {
                        continue;
                    }
                    assert!(
                        track.x >= padding_box.x
                            && track.y >= padding_box.y
                            && track.right() <= padding_box.right()
                            && track.bottom() <= padding_box.bottom()
                    );
                }
                if !g.v_track.is_empty() && !g.h_track.is_empty() {
                    let overlap_x =
                        g.v_track.right().min(g.h_track.right()) - g.v_track.x.max(g.h_track.x);
                    let overlap_y =
                        g.v_track.bottom().min(g.h_track.bottom()) - g.v_track.y.max(g.h_track.y);
                    assert!(
                        overlap_x <= 0.0 || overlap_y <= 0.0,
                        "tracks overlap: {g:?}"
                    );
                }
                let bounds = doc.inner.borrow().scroll_bounds(node);
                for vertical in [true, false] {
                    let (track, thumb, visible, total, lo, hi) = if vertical {
                        (
                            g.v_track,
                            g.v_thumb,
                            b.content_box.h,
                            b.scroll_size.h,
                            bounds.0.y,
                            bounds.1.y,
                        )
                    } else {
                        (
                            g.h_track,
                            g.h_thumb,
                            b.content_box.w,
                            b.scroll_size.w,
                            bounds.0.x,
                            bounds.1.x,
                        )
                    };
                    if track.is_empty() {
                        assert!(thumb.is_empty());
                        continue;
                    }
                    assert!(!thumb.is_empty(), "{css}; child {width}x{height}");
                    let length = if vertical { track.h } else { track.w };
                    let thumb_len = if vertical { thumb.h } else { thumb.w };
                    near(thumb_len / (length - 6.0), visible / total);
                    let hit = doc.scrollbar_at(thumb.center()).unwrap();
                    assert!(hit.on_thumb);
                    assert_eq!(hit.node, node);
                    let (start, travel) = g.thumb_travel(vertical, 3.0);
                    // Independent physical endpoints, not just a round-trip
                    // through the same helper used by the implementation.
                    near(
                        start,
                        if vertical {
                            track.y + 3.0
                        } else {
                            track.x + 3.0
                        },
                    );
                    near(travel, length - 6.0 - thumb_len);
                    assert!(travel > 0.0);
                    let before = doc.scroll_offset(node);
                    doc.scrollbar_drag_to(hit, if vertical { thumb.y } else { thumb.x });
                    let after = doc.scroll_offset(node);
                    near(
                        if vertical { after.y } else { after.x },
                        if vertical { before.y } else { before.x },
                    );
                    for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                        doc.scrollbar_drag_to(hit, start + t * travel);
                        let offset = doc.scroll_offset(node);
                        near(
                            if vertical { offset.y } else { offset.x },
                            lo + t * (hi - lo),
                        );
                        let next = doc.scrollbar_geom(node).unwrap();
                        let th = if vertical { next.v_thumb } else { next.h_thumb };
                        near(if vertical { th.y } else { th.x }, start + t * travel);
                        // Reapplying the drawn position must not jump.
                        doc.scrollbar_drag_to(hit, if vertical { th.y } else { th.x });
                        let after = doc.scroll_offset(node);
                        near(if vertical { after.y } else { after.x }, lo + t * (hi - lo));
                    }
                }
            }
        }
    }
}

#[test]
fn page_thumb_agrees_with_scroll_bounds_and_margin_on_both_axes() {
    check_page(false);
}

#[test]
fn short_page_overflow_from_the_horizontal_gutter_keeps_its_real_range() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<style>body{margin:0;scrollbar-width:12px;scrollbar-margin:0px 0px 2px}div{width:500px;height:194px}</style><div></div>");
    doc.pump(&mut m());
    let node = doc.document();
    let start = doc.scrollbar_geom(node).unwrap();
    near(start.v_track.h, 186.0);
    near(start.v_thumb.h / start.v_track.h, 186.0 / 194.0);
    near(doc.scroll_by(node, 0.0, 100000.0).y, 8.0);
    let end = doc.scrollbar_geom(node).unwrap();
    near(end.v_thumb.bottom(), end.v_track.bottom());
}

#[cfg(feature = "rtl")]
#[test]
fn rtl_page_thumb_agrees_with_negative_bounds() {
    check_page(true);
}

fn check_page(rtl: bool) {
    for gutter in ["auto", "overlay", "stable both-edges"] {
        let direction = if rtl { "rtl" } else { "ltr" };
        let mut doc = Document::new();
        doc.set_viewport(Size::new(300.0, 200.0));
        doc.load_html(&format!("<style>html{{scrollbar-gutter:{gutter};direction:{direction}}}body{{margin:0;scrollbar-thumb-margin:4px}}div{{width:500px;height:400px}}</style><div></div>"));
        doc.pump(&mut m());
        let node = doc.document();
        let bounds = doc.inner.borrow().scroll_bounds(node);
        let g = doc.scrollbar_geom(node).unwrap();
        let margin = if doc.inner.borrow().page_bars_reserved() {
            4.0
        } else {
            0.0
        };
        for vertical in [true, false] {
            let (start, travel) = g.thumb_travel(vertical, margin);
            let part = ScrollbarPart {
                node,
                axis: if vertical { SbAxis::Y } else { SbAxis::X },
                on_thumb: true,
                thumb_start: start,
            };
            for t in [0.0, 0.5, 1.0] {
                doc.scrollbar_drag_to(part, start + travel * t);
                let pos = doc.scroll_offset(node);
                let (lo, hi) = if vertical {
                    (bounds.0.y, bounds.1.y)
                } else {
                    (bounds.0.x, bounds.1.x)
                };
                near(if vertical { pos.y } else { pos.x }, lo + t * (hi - lo));
                let next = doc.scrollbar_geom(node).unwrap();
                near(
                    if vertical {
                        next.v_thumb.y
                    } else {
                        next.h_thumb.x
                    },
                    start + travel * t,
                );
            }
        }
    }
}
