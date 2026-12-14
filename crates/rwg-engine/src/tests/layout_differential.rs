//! Incremental layout must match a cold layout of the same serialized DOM.
//! No computed styles, geometry or gutter hints are copied into the oracle.
//! Page-auto cases avoid ADR-0086's intentional hysteresis band; element
//! cases use page overlay gutters to isolate their own reservations.

use super::*;

const VIEWPORT: Size = Size::new(360.0, 280.0);

#[derive(Debug)]
struct Probe {
    key: String,
    values: Vec<f32>,
    text: Vec<String>,
}

fn rect(values: &mut Vec<f32>, r: Rect) {
    values.extend([r.x, r.y, r.w, r.h]);
}

fn probe(doc: &Document) -> Vec<Probe> {
    let d = doc.inner.borrow();
    let range = d.scroll_range(d.root);
    let mut out = vec![Probe {
        key: "page".into(),
        values: vec![
            d.layout.root_size.w,
            d.layout.root_size.h,
            d.page_sb,
            d.page_sb_h,
            range.x,
            range.y,
        ],
        text: vec![],
    }];
    if let Some(g) = doc.scrollbar_geom(d.root) {
        for r in [g.v_track, g.v_thumb, g.h_track, g.h_thumb] {
            rect(&mut out[0].values, r);
        }
    }
    for (index, n) in d
        .dom
        .descendants_iter(d.root)
        .filter(|&n| d.dom.node(n).is_element())
        .enumerate()
    {
        let key = format!(
            "{}#{}@{index}",
            d.dom.node(n).as_element().unwrap().name,
            d.dom.get_attribute(n, "id").unwrap_or("")
        );
        let mut values = Vec::new();
        let mut text = Vec::new();
        if let Some(b) = d.layout.get(n) {
            rect(&mut values, b.border_box);
            rect(&mut values, b.content_box);
            for edge in [b.border, b.padding, b.margin, b.scrollbar] {
                values.extend([edge.top, edge.right, edge.bottom, edge.left]);
            }
            values.extend([b.scroll_size.w, b.scroll_size.h]);
            let low = d.clamp_scroll(n, Point::new(-1.0e6, -1.0e6));
            let high = d.clamp_scroll(n, Point::new(1.0e6, 1.0e6));
            values.extend([low.x, low.y, high.x, high.y]);
        }
        if let Some(line) = d.layout.inline_of(n) {
            values.extend([
                line.size.w,
                line.size.h,
                f32::from(line.first_baseline.is_some()),
                line.first_baseline.unwrap_or(0.0),
                f32::from(line.last_baseline.is_some()),
                line.last_baseline.unwrap_or(0.0),
            ]);
            for f in &line.fragments {
                text.push(format!("{}:{:?}:{}:{}", f.text, f.src, f.row, f.rtl));
                rect(&mut values, f.rect);
                values.push(f.ascent);
            }
            for row in &line.rows {
                values.extend([row.top, row.height, row.baseline, row.width]);
            }
            for b in &line.boxes {
                rect(&mut values, b.rect);
            }
        }
        if let Some(g) = doc.scrollbar_geom(n) {
            for r in [g.v_track, g.v_thumb, g.h_track, g.h_thumb] {
                rect(&mut values, r);
            }
        }
        out.push(Probe { key, values, text });
    }
    out
}

fn document(html: &str, viewport: Size) -> Document {
    let mut doc = Document::new();
    doc.set_animation_time(0.0);
    doc.set_viewport(viewport);
    doc.load_html(html);
    settle(&mut doc);
    doc
}

fn settle(doc: &mut Document) {
    doc.pump(&mut m());
    assert!(
        !doc.has_pending_work(),
        "fixture must settle within one bounded pump"
    );
}

fn assert_fresh(doc: &mut Document, viewport: Size, step: &str) {
    settle(doc);
    let html = doc.dom().outer_html(doc.document());
    let fresh = document(&html, viewport);
    // The oracle compares geometry of equivalent trees, not parser repairs.
    assert_eq!(fresh.dom().outer_html(fresh.document()), html, "{step}");
    let actual = probe(doc);
    let expected = probe(&fresh);
    assert_eq!(actual.len(), expected.len(), "{step}: element count");
    for (a, b) in actual.iter().zip(&expected) {
        assert_eq!(a.key, b.key, "{step}: element identity");
        assert_eq!(a.text, b.text, "{step}: {} text fragments", a.key);
        assert_eq!(
            a.values.len(),
            b.values.len(),
            "{step}: {} geometry presence",
            a.key
        );
        for (field, (&x, &y)) in a.values.iter().zip(&b.values).enumerate() {
            assert!(
                x.is_finite() && y.is_finite() && (x - y).abs() <= 0.001,
                "{step}: {} field {field}: incremental {x} != cold {y}\n{a:?}\n{b:?}",
                a.key
            );
        }
    }
}

fn set(doc: &mut Document, selector: &str, name: &str, value: &str) {
    let n = doc.query(selector).unwrap();
    doc.set_attribute(n, name, value);
}

#[test]
fn differential_nested_auto_scrollbar_growth_shrink_and_gutter_changes() {
    for depth in 1..=3 {
        for gutter in ["auto", "predict", "stable", "stable both-edges", "overlay"] {
            let mut children = "<div id=leaf style='width:40px;height:30px'></div>".to_string();
            for i in (0..depth).rev() {
                children = format!("<div class=nested id=n{i}>{children}</div>");
            }
            let mut doc = document(
                &format!(
                    "<style>html{{scrollbar-gutter:overlay}}body{{margin:0}}\
                 *{{box-sizing:border-box;scrollbar-width:9px;scrollbar-margin:0}}\
                 #frame{{width:180px;height:120px;overflow:auto}}\
                 .nested{{width:100%;height:100%;overflow:auto;scrollbar-gutter:{gutter}}}\
                 </style><div id=frame>{children}</div>"
                ),
                VIEWPORT,
            );
            for (w, h) in [
                (240, 180),
                (174, 116),
                (40, 30),
                (220, 20),
                (20, 200),
                (0, 0),
                (40, 30),
            ] {
                set(
                    &mut doc,
                    "#leaf",
                    "style",
                    &format!("width:{w}px;height:{h}px"),
                );
                assert_fresh(
                    &mut doc,
                    VIEWPORT,
                    &format!("depth={depth} gutter={gutter} leaf={w}x{h}"),
                );
                let leaf = doc.box_of(doc.query("#leaf").unwrap()).unwrap();
                assert_eq!((leaf.w, leaf.h), (w as f32, h as f32));
            }
            for mode in ["overlay", "stable both-edges", "auto", "predict", "auto"] {
                set(
                    &mut doc,
                    "#n0",
                    "style",
                    &format!("scrollbar-gutter:{mode}"),
                );
                assert_fresh(
                    &mut doc,
                    VIEWPORT,
                    &format!("depth={depth} gutter {gutter} -> {mode}"),
                );
            }
            for style in [
                "width:130px;height:70px;padding:3.5px;border:1.25px solid",
                "width:210px;height:150px;scrollbar-width:4px;scrollbar-margin:2px",
                "width:180px;height:120px;scrollbar-width:15px;scrollbar-margin:0",
                "",
            ] {
                set(&mut doc, "#frame", "style", style);
                assert_fresh(
                    &mut doc,
                    VIEWPORT,
                    &format!("depth={depth} gutter={gutter} frame={style}"),
                );
            }
        }
    }
}

#[test]
fn differential_inherited_text_reflow_display_and_overflow_axis_changes() {
    let mut doc = document(
        "<style>html{scrollbar-gutter:overlay}body{margin:0}\
        #frame{width:160px;height:90px;overflow:auto;scrollbar-width:10px;scrollbar-margin:0}\
        .large{font-size:25px}.small{font-size:11px}.hidden #text{display:none}\
        </style><div id=scope><div id=frame><p id=text>\
        alpha beta gamma delta epsilon zeta eta theta iota kappa lambda</p>\
        <div id=tail style='height:12px'></div></div></div>",
        VIEWPORT,
    );
    for class in ["large", "hidden", "small", "large", ""] {
        set(&mut doc, "#scope", "class", class);
        assert_fresh(&mut doc, VIEWPORT, &format!("inherited class={class}"));
    }
    for style in [
        "overflow-x:hidden;overflow-y:auto;width:110px",
        "overflow-x:auto;overflow-y:hidden;width:190px",
        "display:flex;flex-direction:column",
        "display:none",
        "display:block",
        "overflow:visible",
        "overflow:auto",
    ] {
        set(&mut doc, "#frame", "style", style);
        assert_fresh(&mut doc, VIEWPORT, style);
    }
    let text = doc.query("#text").unwrap();
    for value in [
        "short",
        "one two three four five six seven eight nine ten eleven twelve",
        "",
    ] {
        doc.set_text(text, value);
        assert_fresh(&mut doc, VIEWPORT, &format!("text={value}"));
    }
}

#[test]
fn differential_structural_removal_replacement_and_empty_sibling_selectors() {
    let mut doc = document(
        "<style>html{scrollbar-gutter:overlay}body{margin:0}\
        #frame{width:140px;height:80px;overflow:auto;scrollbar-width:10px;scrollbar-margin:0}\
        #frame:empty{padding:8px}#frame>div:first-child{margin-top:13px}\
        #frame>div:last-child{padding-bottom:17px}#frame>div+div{height:95px}\
        </style><div id=frame><div id=a style='height:150px'></div><div id=b></div></div>",
        VIEWPORT,
    );
    let a = doc.query("#a").unwrap();
    doc.remove(a);
    assert_fresh(&mut doc, VIEWPORT, "remove first sibling");
    let frame = doc.query("#frame").unwrap();
    for html in [
        "",
        "<div id=c style='width:220px;height:150px'></div>",
        "<div id=d style='height:10px'></div><div id=e></div>",
        "",
    ] {
        doc.set_inner_html(frame, html);
        assert_fresh(&mut doc, VIEWPORT, &format!("replace children: {html}"));
    }
}

#[test]
fn differential_page_bars_clear_away_from_the_hysteresis_band() {
    let mut doc = document(
        "<style>body{margin:0;scrollbar-width:10px;scrollbar-margin:0}</style>\
        <div id=leaf style='width:40px;height:30px'></div>",
        VIEWPORT,
    );
    for (w, h) in [(600, 500), (40, 30), (600, 30), (40, 500), (40, 30)] {
        set(
            &mut doc,
            "#leaf",
            "style",
            &format!("width:{w}px;height:{h}px"),
        );
        assert_fresh(&mut doc, VIEWPORT, &format!("page leaf={w}x{h}"));
    }
    for viewport in [
        Size::new(100.0, 80.0),
        VIEWPORT,
        Size::new(30.0, 20.0),
        VIEWPORT,
    ] {
        doc.set_viewport(viewport);
        assert_fresh(&mut doc, viewport, &format!("viewport={viewport:?}"));
    }
}

#[test]
fn differential_page_gutter_policy_changes_on_fitting_and_overflowing_content() {
    let mut doc = document(
        "<style>body{margin:0;scrollbar-width:10px;scrollbar-margin:0}</style>\
        <div id=leaf style='width:40px;height:30px'></div>",
        VIEWPORT,
    );
    for (w, h) in [(40, 30), (600, 500), (40, 30)] {
        set(
            &mut doc,
            "#leaf",
            "style",
            &format!("width:{w}px;height:{h}px"),
        );
        for mode in ["stable", "overlay", "stable both-edges", "predict", "auto"] {
            set(
                &mut doc,
                "html",
                "style",
                &format!("scrollbar-gutter:{mode}"),
            );
            assert_fresh(
                &mut doc,
                VIEWPORT,
                &format!("page gutter={mode} leaf={w}x{h}"),
            );
        }
    }
}

#[test]
fn differential_scrolled_frame_clamps_after_content_is_removed() {
    let mut doc = document(
        "<style>html{scrollbar-gutter:overlay}body{margin:0}\
        #frame{width:140px;height:80px;overflow:auto;scrollbar-margin:0}</style>\
        <div id=frame><div id=leaf style='width:400px;height:400px'></div></div>",
        VIEWPORT,
    );
    let frame = doc.query("#frame").unwrap();
    doc.scroll_to(frame, 1.0e6, 1.0e6, false);
    assert!(doc.scroll_offset(frame).x > 0.0 && doc.scroll_offset(frame).y > 0.0);
    doc.set_inner_html(frame, "<div id=small style='width:10px;height:10px'></div>");
    assert_fresh(
        &mut doc,
        VIEWPORT,
        "scrolled content replaced by fitting child",
    );
    assert_eq!(doc.scroll_offset(frame), Point::ZERO);
}
#[test]
fn retained_resize_matches_fresh_layout_and_invalidates_changed_inputs() {
    use crate::{CrudeText, Document};
    use rwg_geom::Size;
    let html = "<style>body{margin:0} #page{display:flex;height:100%;width:100%} \
        #sc{overflow:auto;flex:1;min-width:0} .row{display:flex;height:30px;gap:8px} \
        .row b{width:120px;flex:none} .row span{flex:1} select{flex:none} \
        @media(max-width:250px){.row{font-size:20px}}</style>\
        <div id=page><div id=sc><div class=row><b>fixed label</b><span>wrapping words here</span></div>\
        <div style='height:300px;width:280px'>overflow</div></div><input id=field size=6>\
        <select id=choices><option>longest label</option></select></div>";
    let mut cached = Document::new();
    let mut fresh = Document::new();
    for doc in [&mut cached, &mut fresh] {
        doc.set_viewport(Size::new(500.0, 200.0));
        doc.load_html(html);
        doc.pump(&mut CrudeText);
    }
    for (w, h) in [
        (400.0, 180.0),
        (200.0, 100.0),
        (600.0, 400.0),
        (400.0, 150.0),
    ] {
        for doc in [&mut cached, &mut fresh] {
            doc.set_viewport(Size::new(w, h));
        }
        fresh.inner.borrow_mut().layout_cache.get_mut().clear();
        cached.pump(&mut CrudeText);
        fresh.pump(&mut CrudeText);
        assert_eq!(
            cached.display_list(),
            fresh.display_list(),
            "viewport {w}x{h}"
        );
    }
    for doc in [&mut cached, &mut fresh] {
        let label = doc.query("b").unwrap();
        doc.set_text(label, "new wider label text");
        doc.set_viewport(Size::new(450.0, 160.0));
    }
    fresh.inner.borrow_mut().layout_cache.get_mut().clear();
    cached.pump(&mut CrudeText);
    fresh.pump(&mut CrudeText);
    assert_eq!(
        cached.display_list(),
        fresh.display_list(),
        "text plus resize"
    );

    for doc in [&mut cached, &mut fresh] {
        let input = doc.query("#field").unwrap();
        doc.set_attribute(input, "size", "32");
        doc.pump(&mut CrudeText); // settle the attribute before the resize
        doc.set_viewport(Size::new(460.0, 165.0));
    }
    fresh.inner.borrow_mut().layout_cache.get_mut().clear();
    cached.pump(&mut CrudeText);
    fresh.pump(&mut CrudeText);
    assert!(
        cached.inner.borrow().layout.styles_fresh,
        "intrinsic attribute rebuilds"
    );
    assert_eq!(
        cached.display_list(),
        fresh.display_list(),
        "intrinsic attribute plus resize"
    );

    // A caller can replace its text backend between frames. The generation
    // must invalidate both taffy's measurements and retained line fragments.
    struct OtherText(rwg_layout::TextCacheKey);
    impl rwg_layout::FontMetricsProvider for OtherText {
        fn font_metrics(&mut self, s: &rwg_css::ComputedStyle) -> rwg_layout::FontMetrics {
            rwg_layout::crude_font_metrics(s)
        }
    }
    impl rwg_layout::TextShaper for OtherText {
        fn shape(&mut self, t: &str, s: &rwg_css::ComputedStyle) -> rwg_layout::Shaped {
            let mut s = s.clone();
            s.font_size *= 1.5;
            rwg_layout::TextShaper::shape(&mut CrudeText, t, &s)
        }
    }
    impl rwg_layout::TextMeasure for OtherText {
        fn layout_cache_key(&self) -> Option<u64> {
            Some(self.0.get())
        }
        fn measure(&mut self, t: &str, s: &rwg_css::ComputedStyle, w: Option<f32>) -> Size {
            let mut s = s.clone();
            s.font_size *= 1.5;
            rwg_layout::crude_text_measure(t, &s, w)
        }
    }
    let mut other = OtherText(Default::default());
    let choices = cached.query("#choices").unwrap();
    let old_label_width = cached.box_of(choices).unwrap().w;
    for doc in [&mut cached, &mut fresh] {
        doc.set_viewport(Size::new(470.0, 170.0));
    }
    fresh.inner.borrow_mut().layout_cache.get_mut().clear();
    cached.pump(&mut other);
    fresh.pump(&mut other);
    assert!(
        cached.inner.borrow().layout.styles_fresh,
        "new backend rebuilds"
    );
    assert!(
        cached.box_of(choices).unwrap().w > old_label_width,
        "select label widths use the new backend"
    );
    assert_eq!(
        cached.display_list(),
        fresh.display_list(),
        "backend generation"
    );
}
