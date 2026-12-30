use super::*;
use rwg_css::Origin;
use rwg_css::cascade::Stylist;
use rwg_dom::html;

/// helper: parse html+css, cascade every element, run layout
fn run(html_src: &str, css: &str, vp: Size) -> (Dom, DomId, LayoutTree, NodeMap<ComputedStyle>) {
    run_with(html_src, css, vp, None)
}

#[test]
fn text_overflow_fits_whole_clusters_and_keeps_source_and_measurements() {
    let name = "a\u{430}\u{431}def";
    let (dom, root, layout, _) = run(
        &format!("<div id=a>{name}</div><div id=b>{name}</div><div id=c>{name}</div><div id=d>{name}</div><div id=e>{name}</div>"),
        "div {font-size:10px; white-space:nowrap; overflow:hidden; width:22px; text-overflow:ellipsis}
         #b {width:32px} #c {width:4px} #d {overflow:visible;min-width:0} #e {text-overflow:clip;min-width:0}",
        Size::new(300., 200.),
    );
    let painted = |id| {
        let n = q(&dom, root, id);
        assert_eq!(dom.text_content(n), name);
        let line = layout.inline_of(n).unwrap();
        assert!((line.size.w - 6.0 * 5.2).abs() < 0.01);
        line.fragments
            .iter()
            .map(|f| f.text.as_str())
            .collect::<String>()
    };
    assert_eq!(painted("#a"), "a\u{430}\u{431}\u{2026}");
    assert_eq!(painted("#b"), name);
    assert_eq!(painted("#c"), "");
    assert_eq!(painted("#d"), name);
    assert_eq!(painted("#e"), name);
}

#[test]
fn text_overflow_places_the_marker_at_the_left_edge_of_an_rtl_label() {
    let vp = Size::new(300., 200.);
    let (dom, root, _, mut styles) = run(
        "<div>abcdef</div>",
        "div {font-size:10px; white-space:nowrap; overflow:hidden; width:22px; text-overflow:ellipsis}",
        vp,
    );
    let label = q(&dom, root, "div");
    // The standalone layout crate builds without the CSS rtl parser.
    styles.get_mut(&label).unwrap().direction = rwg_css::properties::Direction::Rtl;
    let layout = layout_subtree(&dom, root, vp, |id| &styles[&id], CrudeText, None, None);
    let parts = &layout.inline_of(label).unwrap().fragments;
    assert_eq!(parts[0].text, "def");
    assert_eq!(parts[1].text, "\u{2026}");
    assert!((parts[1].rect.right() - parts[0].rect.x).abs() < 0.01);
    assert!((parts[0].rect.right() - 22.0).abs() < 0.01);
}

#[test]
fn text_overflow_uses_the_block_style_and_the_remaining_inline_space() {
    use rwg_css::properties::TextOverflow;
    let (dom, root, layout, styles) = run(
        "<div id=a>ab<span>cdef</span></div><div id=b>ab<br>cdefgh</div>",
        "div {font-size:10px;white-space:nowrap;width:22px;overflow:clip;text-overflow:ellipsis}",
        Size::new(300., 200.),
    );
    let n = q(&dom, root, "#a");
    let parts = &layout.inline_of(n).unwrap().fragments;
    assert_eq!(
        styles[&q(&dom, root, "span")].rare().text_overflow,
        TextOverflow::Clip
    );
    assert_eq!(
        parts.iter().map(|f| &*f.text).collect::<Vec<_>>(),
        ["ab", "c", "\u{2026}"]
    );
    assert_eq!(parts[2].node, Some(n));
    assert!(parts[2].rect.right() <= 22.0);
    let lines = layout.inline_of(q(&dom, root, "#b")).unwrap();
    assert_eq!(lines.fragments.last().unwrap().text, "cdefgh");
}

#[test]
fn short_inline_contexts_allocate_no_spare_item_slots() {
    let vp = Size::new(300.0, 100.0);
    let (dom, body, _, styles) = run(
        "<div id=empty></div><div id=one>one</div><div id=three>one<br>two</div>",
        "",
        vp,
    );
    let calcs = CalcTable::default();
    for (selector, count) in [("#empty", 0), ("#one", 1), ("#three", 3)] {
        let items = build::inline_items_for(
            &dom,
            q(&dom, body, selector),
            |id| &styles[&id],
            &StyleRcs::default(),
            taffy_adapter::LenCtx {
                vp,
                container: None,
                calcs: &calcs,
            },
        );
        assert_eq!(items.len(), count);
        assert_eq!(items.capacity(), count, "{selector}");
    }
}

#[test]
fn retained_reorder_keeps_box_identity_and_does_not_reshape_unchanged_lines() {
    use std::{cell::Cell, rc::Rc};
    struct CountText(Rc<Cell<usize>>, Cell<bool>);
    impl FontMetricsProvider for CountText {
        fn font_metrics(&mut self, s: &ComputedStyle) -> FontMetrics {
            crude_font_metrics(s)
        }
    }
    impl TextShaper for CountText {
        fn cache_shaping(&self) -> bool {
            assert!(!self.1.replace(true), "opt-out checked twice in one pass");
            false
        }

        fn shape(&mut self, text: &str, s: &ComputedStyle) -> Shaped {
            self.0.set(self.0.get() + 1);
            CrudeText.shape(text, s)
        }
    }
    impl TextMeasure for CountText {
        fn layout_cache_key(&self) -> Option<u64> {
            Some(0)
        }
        fn measure(&mut self, text: &str, s: &ComputedStyle, width: Option<f32>) -> Size {
            self.0.set(self.0.get() + 1);
            crude_text_measure(text, s, width)
        }
    }
    let (mut dom, body, _, styles) = run(
        "<div id=rows><div id=a>one</div><div id=b>two</div><div id=c>three</div></div>",
        "body{margin:0;line-height:20px} #rows{display:flex;flex-direction:column;width:150px}",
        Size::new(300.0, 200.0),
    );
    let calls = Rc::new(Cell::new(0));
    let mut cache = LayoutCache::default();
    for width in [300.0, 320.0] {
        layout_subtree_cached(
            &dom,
            body,
            Size::new(width, 200.0),
            |id| &styles[&id],
            CountText(calls.clone(), Cell::new(false)),
            Some(PageGutter::new(&styles[&body])),
            None,
            &mut cache,
        );
    }
    let boxes = cache.prepared.as_ref().unwrap().map.clone();
    let rows = q(&dom, body, "#rows");
    let a = q(&dom, body, "#a");
    dom.append_child(rows, a);
    cache.note_reorder(rows);
    calls.set(0);
    let result = layout_subtree_cached(
        &dom,
        body,
        Size::new(320.0, 200.0),
        |id| &styles[&id],
        CountText(calls.clone(), Cell::new(false)),
        Some(PageGutter::new(&styles[&body])),
        None,
        &mut cache,
    );
    assert!(!result.styles_fresh);
    assert_eq!(
        calls.get(),
        0,
        "unchanged text keeps intrinsic answers and final lines"
    );
    assert_eq!(cache.prepared.as_ref().unwrap().map, boxes);
}

#[cfg(feature = "table")]
#[test]
fn shared_table_tracks_use_the_direct_solver_only_for_supported_boxes() {
    for (css, body, direct) in [
        ("", "<td>x</td><td>word word</td>", true),
        (
            "table {grid-template-columns:64px auto}",
            "<td>x</td><td>word word</td>",
            true,
        ),
        (
            "table {grid-template-columns:64px 90px}",
            "<td>x</td><td></td>",
            true,
        ),
        (
            "table {grid-template-columns:40% 1fr}",
            "<td>x</td><td>y</td>",
            false,
        ),
        ("", "<td colspan=2>x</td>", false),
        ("", "<td><div>block</div></td>", false),
        ("td {padding:2%}", "<td>x</td>", false),
        ("tr {height:70px}", "<td>x</td>", false),
    ] {
        let vp = Size::new(280., 200.);
        let (dom, root, _, styles) = run(
            &format!("<table><tbody><tr>{body}</tr></tbody></table>"),
            css,
            vp,
        );
        let mut cache = LayoutCache::default();
        for width in [260., 280.] {
            layout_subtree_cached(
                &dom,
                root,
                Size::new(width, 200.),
                |n| &styles[&n],
                CrudeText,
                Some(PageGutter::new(&styles[&root])),
                None,
                &mut cache,
            );
        }
        let p = cache.prepared.as_ref().unwrap();
        let node = p.map[&q(&dom, root, "table")];
        assert_eq!(
            matches!(p.taffy.get_node_context(node), Some(Leaf::Table(_))),
            direct,
            "{css} {body}"
        );
    }
}

#[cfg(feature = "table")]
#[test]
fn table_cell_lines_survive_width_changes_but_not_new_inputs() {
    let vp = Size::new(400., 200.);
    let (mut dom, root, _, mut styles) = run(
        "<table><tr><td>abc</td></tr></table>",
        "table{width:200px}td{white-space:nowrap}",
        vp,
    );
    let cell = q(&dom, root, "td");
    let table = q(&dom, root, "table");
    let mut cache = LayoutCache::default();
    let mut solve = |dom: &Dom, styles: &NodeMap<ComputedStyle>| {
        cache.clear();
        layout_subtree_cached(
            dom,
            root,
            vp,
            |n| &styles[&n],
            CrudeText,
            Some(PageGutter::new(&styles[&root])),
            None,
            &mut cache,
        )
    };
    solve(&dom, &styles);
    let a = solve(&dom, &styles);
    styles.get_mut(&table).unwrap().width = LengthValue::Dip(260.);
    let b = solve(&dom, &styles);
    assert_ne!(
        a.get(cell).unwrap().content_box.w,
        b.get(cell).unwrap().content_box.w
    );
    assert!(std::ptr::eq(
        a.inline_of(cell).unwrap(),
        b.inline_of(cell).unwrap()
    ));
    let old = dom.first_child(cell).unwrap();
    dom.detach(old);
    let new = dom.create_text("much longer text");
    dom.append_child(cell, new);
    let c = solve(&dom, &styles);
    assert!(c.inline_of(cell).unwrap().size.w > b.inline_of(cell).unwrap().size.w);
    styles.get_mut(&cell).unwrap().text_align = rwg_css::properties::TextAlign::Right;
    let d = solve(&dom, &styles);
    assert!(!std::ptr::eq(
        c.inline_of(cell).unwrap(),
        d.inline_of(cell).unwrap()
    ));
    styles.get_mut(&table).unwrap().width = LengthValue::Dip(330.);
    let e = solve(&dom, &styles);
    assert!(!std::ptr::eq(
        d.inline_of(cell).unwrap(),
        e.inline_of(cell).unwrap()
    ));

    let cs = styles.get_mut(&cell).unwrap();
    cs.text_align = rwg_css::properties::TextAlign::Left;
    cs.overflow_x = rwg_css::properties::Overflow::Hidden;
    cs.rare_mut().text_overflow = rwg_css::properties::TextOverflow::Ellipsis;
    let wide = solve(&dom, &styles);
    styles.get_mut(&table).unwrap().width = LengthValue::Dip(220.);
    let narrow = solve(&dom, &styles);
    assert!(!std::ptr::eq(
        wide.inline_of(cell).unwrap(),
        narrow.inline_of(cell).unwrap()
    ));
}

#[cfg(feature = "table")]
#[test]
fn flat_table_sizes_match_grid_with_constrained_space() {
    let html =
        "<table><tbody><tr><td>First heading</td><td>Column two</td><td>Last heading here</td></tr>
        <tr><td>A</td><td>Second word</td><td>Third</td></tr></tbody></table>";
    let mut errors = Vec::new();
    for extra in [
        "",
        "table {grid-template-columns:30px auto auto}",
        "td {white-space:nowrap}",
        "td{min-width:30px}",
        "td{width:60px}",
        "table{padding:3px;border:1px solid red}",
        "td{box-sizing:border-box}",
        "td{vertical-align:middle}",
        "td{white-space:nowrap}table{grid-template-columns:30px 60px 100px}",
        "table{width:auto}",
        "body{display:flex}table{width:auto}",
    ] {
        for width in [83, 180, 302, 548] {
            let vp = Size::new(width as f32, 600.);
            let css =
                format!("table{{width:100%}}td{{padding:2px 4px;border:1px solid red}}{extra}");
            let (dom, root, direct, _) = run(html, &css, vp);
            let (_, _, grid, _) = run(
                html,
                &format!("{css}table{{grid-template-rows:auto auto}}"),
                vp,
            );
            for n in dom.descendants(root) {
                if let Some(a) = direct.get(n) {
                    let b = grid.get(n).unwrap();
                    if a.border_box != b.border_box || a.scroll_size != b.scroll_size {
                        errors.push(format!(
                            "{extra} @ {width} {:?} {:?} vs {:?} {:?}",
                            a.border_box, a.scroll_size, b.border_box, b.scroll_size
                        ));
                        break;
                    }
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// as [`run`], but with an explicit `natural_size_of` resolver (for `img`
/// intrinsic-size tests).
fn run_with(
    html_src: &str,
    css: &str,
    vp: Size,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> (Dom, DomId, LayoutTree, NodeMap<ComputedStyle>) {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, html_src);
    let body = html::body_of(&dom, doc);

    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.media.viewport_w = vp.w;
    st.media.viewport_h = vp.h;
    st.add_sheet(Origin::Author, rwg_css::parser::Stylesheet::parse(css));

    // cascade in document order so parents are ready
    let mut styles: NodeMap<ComputedStyle> = Default::default();
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let parent_style = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        let cs = st.compute(dom.cursor(n), parent_style.as_ref(), &[]);
        styles.insert(n, cs);
    }

    let styles2 = styles.clone();
    let lt = layout_subtree(
        &dom,
        body,
        vp,
        |id| {
            styles2
                .get(&id)
                .or_else(|| dom.parent(id).and_then(|parent| styles2.get(&parent)))
                .unwrap()
        },
        CrudeText,
        None,
        natural_size_of,
    );
    (dom, body, lt, styles)
}

/// Container query length units (ADR-0054) resolve against the nearest
/// ancestor's `container-type` box *as of the previous layout pass* -
/// there is no such thing as "this pass's own container size" inside
/// `build_node`, since taffy hasn't computed anything yet when the style
/// tree is built. Mirrors the real two-pass pattern `rwg-engine` runs:
/// lay out once with no container info, record `container-type` boxes,
/// lay out again feeding those back in.
#[test]
fn container_query_length_unit_resolves_against_the_container_from_the_previous_pass() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=box><div id=child></div></div>");
    let body = html::body_of(&dom, doc);
    let box_id = dom
        .query_selector(body, &rwg_dom::matching::compile("#box").unwrap())
        .unwrap();
    let child_id = dom
        .query_selector(body, &rwg_dom::matching::compile("#child").unwrap())
        .unwrap();

    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    let vp = Size::new(800.0, 600.0);
    st.media.viewport_w = vp.w;
    st.media.viewport_h = vp.h;
    st.add_sheet(
        Origin::Author,
        rwg_css::parser::Stylesheet::parse(
            "body{margin:0} \
             #box{container-type:inline-size; width:300px; height:100px} \
             #child{width:50cqw; height:20px}",
        ),
    );
    let mut order = vec![body];
    order.extend(dom.descendants(body));
    let mut styles: NodeMap<ComputedStyle> = Default::default();
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let parent_style = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        let cs = st.compute(dom.cursor(n), parent_style.as_ref(), &[]);
        styles.insert(n, cs);
    }
    let styles2 = styles.clone();

    // pass 1: no container info yet -- `50cqw` computes to zero.
    let lt1 = layout_subtree(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        CrudeText,
        None,
        None,
    );
    assert_eq!(lt1.get(child_id).unwrap().border_box.w, 0.0);

    // record #box's content-box size, exactly as rwg-engine does after
    // every relayout for elements with `container-type` set.
    let mut container_boxes: NodeMap<(f32, f32)> = Default::default();
    let box_content = lt1.get(box_id).unwrap().content_box;
    container_boxes.insert(box_id, (box_content.w, box_content.h));

    // pass 2: `50cqw` now resolves against #box's real width (300px).
    let lt2 = layout_subtree_with_containers(
        &dom,
        body,
        vp,
        |id| styles2.get(&id).unwrap(),
        CrudeText,
        None,
        None,
        |id| container_boxes.get(&id).copied(),
    );
    assert_eq!(lt2.get(child_id).unwrap().border_box.w, 150.0);
}

#[test]
fn block_stack() {
    let (dom, body, lt, _s) = run(
        "<div id=a></div><div id=b></div>",
        "body{margin:0} div{height:50px}",
        Size::new(200.0, 400.0),
    );
    let a = dom
        .query_selector(body, &rwg_dom::matching::compile("#a").unwrap())
        .unwrap();
    let b = dom
        .query_selector(body, &rwg_dom::matching::compile("#b").unwrap())
        .unwrap();
    let ba = lt.get(a).unwrap().border_box;
    let bb = lt.get(b).unwrap().border_box;
    assert_eq!(ba.y, 0.0);
    assert_eq!(ba.h, 50.0);
    assert_eq!(bb.y, 50.0);
    assert_eq!(ba.w, 200.0); // block fills width
}

#[test]
fn flex_row_spacing() {
    let (dom, body, lt, _s) = run(
        "<div class=row><i></i><i></i></div>",
        "body{margin:0} .row{display:flex; gap:10px} .row i{width:40px;height:20px}",
        Size::new(300.0, 100.0),
    );
    let items: Vec<_> = dom
        .query_selector_all(body, &rwg_dom::matching::compile(".row i").unwrap())
        .into_iter()
        .map(|n| lt.get(n).unwrap().border_box)
        .collect();
    assert_eq!(items[0].x, 0.0);
    assert_eq!(items[1].x, 50.0); // 40 + 10 gap
    assert_eq!(items[0].w, 40.0);
}

#[test]
fn padding_border_content_box() {
    let (dom, body, lt, _s) = run(
        "<div id=x>hi</div>",
        "body{margin:0} #x{box-sizing:border-box;width:100px;height:100px;padding:10px;border:5px solid black}",
        Size::new(200.0, 200.0),
    );
    let x = dom
        .query_selector(body, &rwg_dom::matching::compile("#x").unwrap())
        .unwrap();
    let bl = lt.get(x).unwrap();
    assert_eq!(bl.border_box.w, 100.0);
    // content-box = 100 - 2*(10+5) = 70
    assert_eq!(bl.content_box.w, 70.0);
    assert_eq!(bl.border.top, 5.0);
    assert_eq!(bl.padding.left, 10.0);
}

#[test]
fn text_paragraph_height_wraps() {
    let (dom, body, lt, _s) = run(
        "<p>the quick brown fox jumps over the lazy dog again and again</p>",
        "body{margin:0} p{width:80px; font-size:16px; line-height:20px}",
        Size::new(200.0, 400.0),
    );
    let p = dom
        .query_selector(body, &rwg_dom::matching::compile("p").unwrap())
        .unwrap();
    let h = lt.get(p).unwrap().border_box.h;
    assert!(h >= 40.0, "expected multi-line paragraph, got h={h}");
}

#[test]
fn display_none_absent() {
    let (dom, body, lt, _s) = run(
        "<div id=a></div><div id=b></div>",
        "body{margin:0} #a{display:none} #b{height:30px}",
        Size::new(100.0, 100.0),
    );
    let a = dom
        .query_selector(body, &rwg_dom::matching::compile("#a").unwrap())
        .unwrap();
    let b = dom
        .query_selector(body, &rwg_dom::matching::compile("#b").unwrap())
        .unwrap();
    assert!(lt.get(a).is_none());
    assert_eq!(lt.get(b).unwrap().border_box.y, 0.0);
}

#[test]
fn reserved_gutter_tracks_scrollbar_width_and_margins() {
    // default: scrollbar-width 12 + inner 0 + outer 2 -> 14px gutter
    let (dom, body, lt, _s) = run(
        "<div id=s><div id=tall></div></div>",
        "body{margin:0} #s{width:100px;height:60px;overflow:auto} #tall{height:400px}",
        Size::new(200.0, 200.0),
    );
    let s = dom
        .query_selector(body, &rwg_dom::matching::compile("#s").unwrap())
        .unwrap();
    let bl = lt.get(s).unwrap();
    assert_eq!(bl.scrollbar.right, 14.0);
    assert_eq!(bl.content_box.w, 86.0);

    // explicit thickness + logical margins add up: 10 + 2 + 4 = 16
    let (dom, body, lt, _s) = run(
        "<div id=s><div id=tall></div></div>",
        "body{margin:0} #s{width:100px;height:60px;overflow:scroll; \
         scrollbar-width:10px; scrollbar-margin:auto 2px 4px} #tall{height:400px}",
        Size::new(200.0, 200.0),
    );
    let s = dom
        .query_selector(body, &rwg_dom::matching::compile("#s").unwrap())
        .unwrap();
    let bl = lt.get(s).unwrap();
    assert_eq!(bl.scrollbar.right, 16.0);
    assert_eq!(bl.content_box.w, 84.0);
}

#[test]
fn overflow_auto_promotes_only_the_axis_declared_auto() {
    let (dom, body, lt, _) = run(
        "<div id=s><div id=tall></div></div>",
        "body{margin:0} #s{width:100px;height:60px;overflow-x:auto;overflow-y:hidden} \
         #tall{height:400px}",
        Size::new(200.0, 200.0),
    );
    let s = q(&dom, body, "#s");
    let bl = lt.get(s).unwrap();
    assert_eq!(
        bl.scrollbar.right, 0.0,
        "overflow-y:hidden must not reserve a vertical scrollbar gutter"
    );

    let (dom, body, lt, _) = run(
        "<div id=s><div id=wide></div></div>",
        "body{margin:0} #s{width:100px;height:60px;overflow-x:hidden;overflow-y:auto} \
         #wide{width:400px;height:20px}",
        Size::new(200.0, 200.0),
    );
    let s = q(&dom, body, "#s");
    let bl = lt.get(s).unwrap();
    assert_eq!(
        bl.scrollbar.bottom, 0.0,
        "overflow-x:hidden must not reserve a horizontal scrollbar gutter"
    );
}

#[test]
fn overflow_auto_converges_when_one_scrollbar_causes_the_other() {
    let (dom, body, lt, _) = run(
        "<div id=s><div id=content></div></div>",
        "body{margin:0} #s{width:100px;height:60px;overflow:auto} \
         #content{width:100px;height:400px}",
        Size::new(200.0, 200.0),
    );
    let s = q(&dom, body, "#s");
    let bl = lt.get(s).unwrap();
    assert!(bl.scrollbar.right > 0.0, "vertical overflow needs a gutter");
    assert!(
        bl.scrollbar.bottom > 0.0,
        "the vertical gutter makes the fixed-width child overflow horizontally"
    );
}

fn q(dom: &Dom, body: DomId, sel: &str) -> DomId {
    dom.query_selector(body, &rwg_dom::matching::compile(sel).unwrap())
        .unwrap()
}

// --- inline elements' boxes (ADR-0235) ---------------------------------

/// The fragment whose text is `text`, and an element's boxes, in `p`'s lines.
fn frag<'a>(il: &'a inline::InlineLayout, text: &str) -> &'a inline::TextFragment {
    il.fragments
        .iter()
        .find(|f| f.text == text)
        .unwrap_or_else(|| panic!("no fragment {text:?}"))
}

fn boxes_of(il: &inline::InlineLayout, n: DomId) -> Vec<&inline::InlineBox> {
    il.boxes.iter().filter(|b| b.node == n).collect()
}

#[test]
fn an_inline_elements_margin_border_and_padding_take_room_on_its_line() {
    let (dom, body, lt, _) = run(
        "<p id=p>ab<span id=s>cd</span>ef</p>",
        &format!("{ATOM_CSS} span{{margin:0 3px;border:1px solid;padding:2px 4px}}"),
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let (ab, cd, ef) = (frag(il, "ab"), frag(il, "cd"), frag(il, "ef"));
    // margin 3 + border 1 + padding 4 on each side
    assert_eq!(cd.rect.x, ab.rect.right() + 8.0);
    assert_eq!(ef.rect.x, cd.rect.right() + 8.0);
    let bs = boxes_of(il, q(&dom, body, "#s"));
    assert_eq!(bs.len(), 1);
    let b = bs[0];
    // the border box: inside the margins, the text's font tall plus the
    // border and padding above and below
    assert_eq!(
        (b.rect.x, b.rect.right()),
        (ab.rect.right() + 3.0, ef.rect.x - 3.0)
    );
    assert_eq!(b.rect.y, cd.rect.y - 3.0);
    assert!(b.left && b.right);
    // a plain element takes no room, and its box is its text's
    let (dom, body, lt, _) = run(
        "<p id=p>ab<span id=s>cd</span>ef</p>",
        ATOM_CSS,
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let (ab, cd) = (frag(il, "ab"), frag(il, "cd"));
    assert_eq!(cd.rect.x, ab.rect.right());
    let b = boxes_of(il, q(&dom, body, "#s"))[0];
    assert_eq!((b.rect.x, b.rect.w), (cd.rect.x, cd.rect.w));
}

/// An inline element's percentage padding is of its block's width, the
/// vertical one too, as in CSS (ADR-0235).
#[test]
fn an_inline_elements_percentage_padding_is_of_the_blocks_width() {
    let (dom, body, lt, _) = run(
        "<p id=p>ab<span id=s>cd</span>ef</p>",
        &format!("{ATOM_CSS} p{{width:200px}} span{{padding:5% 10%}}"),
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let (ab, cd, ef) = (frag(il, "ab"), frag(il, "cd"), frag(il, "ef"));
    assert_eq!(cd.rect.x, ab.rect.right() + 20.0);
    assert_eq!(ef.rect.x, cd.rect.right() + 20.0);
    let b = boxes_of(il, q(&dom, body, "#s"))[0];
    assert_eq!(b.rect.y, cd.rect.y - 10.0);
}

#[test]
fn an_inline_element_broken_across_lines_has_a_box_on_each() {
    // `bbb ccc` doesn't fit beside `aaa`: one piece per line, the
    // padding only where the element starts and ends
    let (dom, body, lt, _) = run(
        "<p id=p>aaa <span id=s>bbb ccc</span> ddd</p>",
        &format!("{ATOM_CSS} p{{width:50px}} span{{padding:0 5px}}"),
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let bs = boxes_of(il, q(&dom, body, "#s"));
    assert_eq!(bs.len(), 2, "{bs:?}");
    let (bbb, ccc) = (frag(il, "bbb"), frag(il, "ccc"));
    assert_eq!((bs[0].row, bs[1].row), (bbb.row, ccc.row));
    assert!(bbb.row < ccc.row);
    assert!(bs[0].left && !bs[0].right && !bs[1].left && bs[1].right);
    assert_eq!(bs[0].rect.x, bbb.rect.x - 5.0);
    assert_eq!(
        bs[0].rect.right(),
        bbb.rect.right(),
        "no padding at the break"
    );
    assert_eq!((ccc.rect.x, bs[1].rect.x), (0.0, 0.0));
    assert_eq!(bs[1].rect.right(), ccc.rect.right() + 5.0);
}

#[test]
fn an_inline_elements_start_goes_to_the_next_line_with_its_text() {
    // `bbbb` and its padding don't fit after `aaaa`: the padding goes
    // with the word, and the space before it stays outside the box
    let (dom, body, lt, _) = run(
        "<p id=p>aaaa <span id=s>bbbb</span></p>",
        &format!("{ATOM_CSS} p{{width:50px}} span{{padding:0 6px}}"),
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let (aaaa, bbbb) = (frag(il, "aaaa"), frag(il, "bbbb"));
    assert!(aaaa.row < bbbb.row);
    assert_eq!(bbbb.rect.x, 6.0);
    let bs = boxes_of(il, q(&dom, body, "#s"));
    assert_eq!(bs.len(), 1, "{bs:?}");
    assert_eq!((bs[0].row, bs[0].rect.x), (bbbb.row, 0.0));

    // on one line: the space between the words, then the padding
    let (dom, body, lt, _) = run(
        "<p id=p>aaaa <span id=s>bbbb</span></p>",
        &format!("{ATOM_CSS} span{{padding:0 6px}}"),
        Size::new(400.0, 300.0),
    );
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let (aaaa, bbbb) = (frag(il, "aaaa"), frag(il, "bbbb"));
    let b = boxes_of(il, q(&dom, body, "#s"))[0];
    assert!(b.rect.x > aaaa.rect.right(), "the space is outside the box");
    assert_eq!(bbbb.rect.x, b.rect.x + 6.0);
}

// --- atomic inline boxes (ADR-0139) -----------------------------------
// 10px text: 5.2px per char, ascent 8, descent 2, line-height 10
const ATOM_CSS: &str = "body{margin:0} p{margin:0;font-size:10px;line-height:10px}";

#[test]
fn an_image_in_a_sentence_sits_on_the_baseline_and_raises_the_line() {
    let (dom, body, lt, _) = run(
        "<p id=p>ab <img id=i width=20 height=30> cd</p>",
        ATOM_CSS,
        Size::new(400.0, 300.0),
    );
    let p = q(&dom, body, "#p");
    let i = q(&dom, body, "#i");
    let img = lt.get(i).expect("the image has a box").border_box;
    // after "ab " (3 x 5.2); its bottom on the baseline, which the 30px
    // box pushed down to 30
    assert!((img.x - 15.6).abs() < 0.01, "{img:?}");
    assert_eq!((img.y, img.w, img.h), (0.0, 20.0, 30.0));
    let il = lt.inline_of(p).unwrap();
    assert_eq!(il.atoms.len(), 1);
    assert_eq!(il.last_baseline, Some(30.0));
    // the text shares the baseline (ascent 8), "cd" after the image
    let cd = il.fragments.iter().find(|f| f.text == "cd").unwrap();
    assert!((cd.rect.x - 40.8).abs() < 0.01, "{:?}", cd.rect);
    assert_eq!(cd.rect.y, 22.0);
    assert_eq!(lt.get(p).unwrap().border_box.h, 32.0);
}

#[test]
fn vertical_align_middle_centres_a_box_on_the_x_height() {
    let (dom, body, lt, _) = run(
        "<p id=p>ab <img id=i width=20 height=30></p>",
        &format!("{ATOM_CSS} #i{{vertical-align:middle}}"),
        Size::new(400.0, 300.0),
    );
    let p = q(&dom, body, "#p");
    let img = lt.get(q(&dom, body, "#i")).unwrap().border_box;
    let baseline = lt.inline_of(p).unwrap().last_baseline.unwrap();
    // its middle half an x-height (0.25em) above the baseline, and the
    // line no taller than the box needs
    assert_eq!(img.y + img.h / 2.0, baseline - 2.5);
    assert_eq!(img.y, 0.0);
    assert_eq!(lt.get(p).unwrap().border_box.h, 30.0);
}

#[test]
fn a_flex_row_aligns_text_and_a_checkbox_on_the_first_baseline() {
    // ADR-0193: a text leaf reports its first line's baseline, a
    // checkbox its middle + 0.35em (its capitals' middle)
    let (dom, body, lt, _) = run(
        "<div id=r><input type=checkbox id=c><span id=t>caption</span><span id=g>Big</span></div>",
        "body{margin:0} #r{display:flex;align-items:baseline;font-size:10px;line-height:20px}             input{width:13px;height:13px;margin:0;padding:0;border:1px solid}             #g{font-size:20px}",
        Size::new(400.0, 300.0),
    );
    let b = |s| lt.get(q(&dom, body, s)).unwrap();
    let (t, g, c) = (b("#t").border_box, b("#g").border_box, b("#c").content_box);
    // crude metrics: ascent 0.8em, the half-leading above it
    let baseline = t.y + (20.0 - 10.0) / 2.0 + 8.0;
    assert_eq!(g.y + (20.0 - 20.0) / 2.0 + 16.0, baseline, "{t:?} {g:?}");
    // (boxes round to whole px)
    assert!((c.y + c.h / 2.0 - (baseline - 3.5)).abs() <= 0.5, "{c:?}");
}

#[test]
#[cfg(feature = "grid")]
fn a_grid_row_aligns_text_on_the_first_baseline() {
    let (dom, body, lt, _) = run(
        "<div id=r><span id=t>small</span><span id=g>Big</span></div>",
        "body{margin:0} #r{display:grid;grid-template-columns:100px 100px;             align-items:baseline;font-size:10px;line-height:20px} #g{font-size:20px}",
        Size::new(400.0, 300.0),
    );
    let b = |s| lt.get(q(&dom, body, s)).unwrap().border_box;
    let (t, g) = (b("#t"), b("#g"));
    assert_eq!(t.y + 13.0, g.y + 16.0, "{t:?} {g:?}");
}

#[test]
fn a_checkbox_in_a_line_centres_on_its_caption() {
    let (dom, body, lt, _) = run(
        "<p id=p><input type=checkbox id=c> one</p>",
        &format!("{ATOM_CSS} input{{width:13px;height:13px;margin:0;padding:0;border:0}}"),
        Size::new(400.0, 300.0),
    );
    let p = q(&dom, body, "#p");
    let c = lt.get(q(&dom, body, "#c")).unwrap().content_box;
    let baseline = lt.inline_of(p).unwrap().last_baseline.unwrap();
    // (boxes round to whole px)
    assert!((c.y + c.h / 2.0 - (baseline - 3.5)).abs() <= 0.5, "{c:?}");
}

#[test]
fn an_inline_block_wraps_whole_with_the_words_around_it() {
    let html = "<p id=p>aaa bbb <span id=s>cc dd</span></p>";
    let css = format!("{ATOM_CSS} #s{{display:inline-block}}");
    let (dom, body, lt, _) = run(html, &css, Size::new(60.0, 300.0));
    let s = lt
        .get(q(&dom, body, "#s"))
        .expect("an inline-block has a box");
    // "aaa bbb " is 41.6px: the 26px box doesn't fit after it, so it
    // starts the second line - one line itself, not broken
    assert_eq!((s.border_box.x, s.border_box.y), (0.0, 10.0));
    assert_eq!(s.border_box.h, 10.0);
    assert!(s.border_box.w >= 26.0, "{:?}", s.border_box);

    // `nowrap`: no break before it either
    let (dom, body, lt, _) = run(
        html,
        &format!("{css} p{{white-space:nowrap}}"),
        Size::new(60.0, 300.0),
    );
    let s = lt.get(q(&dom, body, "#s")).unwrap().border_box;
    assert_eq!(s.y, 0.0);
    assert!((s.x - 41.6).abs() < 0.01, "{s:?}");
}

#[test]
fn a_box_wider_than_the_line_takes_a_line_of_its_own() {
    let (dom, body, lt, _) = run(
        "<p id=p>aa <span id=s>x</span> bb</p>",
        &format!("{ATOM_CSS} #s{{display:inline-block;width:100px}}"),
        Size::new(60.0, 300.0),
    );
    let s = lt.get(q(&dom, body, "#s")).unwrap().border_box;
    assert_eq!((s.x, s.y, s.w), (0.0, 10.0, 100.0));
    let il = lt.inline_of(q(&dom, body, "#p")).unwrap();
    let bb = il.fragments.iter().find(|f| f.text == "bb").unwrap();
    assert_eq!((bb.rect.x, bb.rect.y), (0.0, 20.0));
}

#[test]
fn controls_and_nested_inline_blocks_in_text_get_boxes() {
    // these used to be flattened into the line (or dropped, for a
    // replaced element) with no box: no border, no background, no hit
    let (dom, body, lt, _) = run(
        "<div id=d><button id=b>OK</button></div>\
         <p>Name <input id=i></p>\
         <p>a <span><b id=n>x</b></span></p>",
        &format!("{ATOM_CSS} #n{{display:inline-block;padding:2px}}"),
        Size::new(400.0, 300.0),
    );
    let b = lt.get(q(&dom, body, "#b")).expect("button").border_box;
    assert!(b.w > 20.0 && b.h > 10.0, "{b:?}");
    let d = lt.get(q(&dom, body, "#d")).unwrap().border_box;
    assert!(d.h >= b.h, "the div holds the button: {d:?} {b:?}");
    let i = lt.get(q(&dom, body, "#i")).expect("input").border_box;
    assert!((i.x - 26.0).abs() < 0.01, "after \"Name \": {i:?}");
    let n = lt.get(q(&dom, body, "#n")).expect("inline-block in a span");
    assert_eq!(n.padding.left, 2.0);
}

#[test]
fn crude_measure_hard_breaks_and_wrapping() {
    let s = {
        let mut s = ComputedStyle::initial();
        s.font_size = 10.0;
        s.line_height = rwg_css::properties::LineHeight::Number(1.0);
        s
    };
    // a hard break stacks two lines
    let two = crude_text_measure("a\nbbbb", &s, None);
    let one = crude_text_measure("a", &s, None);
    assert!(two.h > one.h);
    assert!(two.w >= one.w);
    // min-content (avail <= 0) = the longest word
    let mc = crude_text_measure("i wordy x", &s, Some(0.0));
    let word = crude_text_measure("wordy", &s, None);
    assert!((mc.w - word.w).abs() < 1.0);
    // wrapping at a finite width adds rows
    let wrapped = crude_text_measure("one two three four five", &s, Some(20.0));
    assert!(wrapped.h > one.h);
    // whitespace-only run still has advance width
    assert!(crude_text_measure("   ", &s, None).w > 0.0);
    assert_eq!(crude_text_measure("", &s, None).w, 0.0);
    // max-content (None) fits on one line
    let full = crude_text_measure("one two three", &s, None);
    assert!((full.h - one.h).abs() < 0.01);
}

#[test]
fn crude_font_metrics_splits_ascent_descent() {
    let mut s = ComputedStyle::initial();
    s.font_size = 20.0;
    let fm = crude_font_metrics(&s);
    assert!((fm.ascent - 16.0).abs() < 0.01);
    assert!((fm.descent - 4.0).abs() < 0.01);
    assert_eq!(fm.line_gap, 0.0);
    assert!((fm.line_height() - 20.0).abs() < 0.01);
    // the blanket impl routes a bare measure fn through the same numbers
    let mut m = CrudeText;
    assert_eq!(FontMetricsProvider::font_metrics(&mut m, &s), fm);
}

#[test]
fn inline_context_collapses_and_keeps_br() {
    let (dom, body, lt, _s) = run(
        "<p>hello <b>bold</b><br>next line here</p>",
        "body{margin:0} p{width:400px; font-size:16px; line-height:20px}",
        Size::new(400.0, 200.0),
    );
    let p = q(&dom, body, "p");
    // <br> forces a second line
    assert!(lt.get(p).unwrap().border_box.h >= 40.0);
    assert!(lt.inline_of(p).is_some());
    let frags = &lt.inline_of(p).unwrap().fragments;
    assert!(frags.iter().any(|f| f.text.contains("hello")));
    assert!(frags.iter().any(|f| f.text.contains("bold")));
}

#[test]
fn absolutely_positioned_is_out_of_flow() {
    let (dom, body, lt, _s) = run(
        "<div id=flow></div><div id=abs></div>",
        "body{margin:0} #flow{height:30px} \
         #abs{position:absolute; top:100px; left:20px; width:40px; height:40px}",
        Size::new(300.0, 300.0),
    );
    // the in-flow div is unaffected by the absolute sibling
    assert_eq!(lt.get(q(&dom, body, "#flow")).unwrap().border_box.y, 0.0);
    let a = lt.get(q(&dom, body, "#abs")).unwrap().border_box;
    assert_eq!((a.x, a.y, a.w, a.h), (20.0, 100.0, 40.0, 40.0));
}

#[test]
fn overflow_container_reports_scroll_size() {
    let (dom, body, lt, _s) = run(
        "<div id=s><div id=big></div></div>",
        "body{margin:0} #s{width:100px;height:50px;overflow:auto} #big{width:300px;height:400px}",
        Size::new(200.0, 200.0),
    );
    let bl = lt.get(q(&dom, body, "#s")).unwrap();
    assert!(bl.scroll_size.h >= 400.0);
    assert!(bl.scroll_size.w >= 300.0);
}

#[test]
fn nested_flex_column_then_row() {
    let (dom, body, lt, _s) = run(
        "<div id=col><div id=r><i></i><i></i></div></div>",
        "body{margin:0} #col{display:flex;flex-direction:column} \
         #r{display:flex;gap:5px} #r i{width:20px;height:10px}",
        Size::new(200.0, 200.0),
    );
    let items: Vec<_> = dom
        .query_selector_all(body, &rwg_dom::matching::compile("#r i").unwrap())
        .into_iter()
        .map(|n| lt.get(n).unwrap().border_box)
        .collect();
    assert_eq!(items[0].x, 0.0);
    assert_eq!(items[1].x, 25.0);
}

#[cfg(feature = "grid")]
#[test]
fn grid_two_columns_places_items_side_by_side() {
    let (dom, body, lt, _s) = run(
        "<div id=g><span id=a></span><span id=b></span><span id=c></span></div>",
        "body{margin:0} #g{display:grid; grid-template-columns: 1fr 1fr; \
         column-gap:10px; row-gap:4px; width:210px} \
         #g span{height:20px}",
        Size::new(300.0, 300.0),
    );
    let bx = |sel: &str| lt.get(q(&dom, body, sel)).unwrap().border_box;
    let (a, b, c) = (bx("#a"), bx("#b"), bx("#c"));
    // two 100px columns with a 10px gap
    assert!(
        (a.w - 100.0).abs() < 0.5 && (b.w - 100.0).abs() < 0.5,
        "{a:?} {b:?}"
    );
    assert_eq!(a.x, 0.0);
    assert!((b.x - 110.0).abs() < 0.5, "col 2 at {}", b.x);
    assert_eq!(a.y, b.y); // same row
    // the 3rd item wraps to row 2 (row-gap 4)
    assert_eq!(c.x, 0.0);
    assert!((c.y - 24.0).abs() < 0.5, "row 2 at {}", c.y);
}

#[cfg(feature = "grid")]
#[test]
fn grid_column_span_and_line_placement() {
    let (dom, body, lt, _s) = run(
        "<div id=g><span id=a></span><span id=b></span></div>",
        "body{margin:0} #g{display:grid; grid-template-columns: 50px 50px 50px; width:150px} \
         #g span{height:10px} #a{grid-column: 1 / span 2} #b{grid-column: 3}",
        Size::new(300.0, 300.0),
    );
    let bx = |sel: &str| lt.get(q(&dom, body, sel)).unwrap().border_box;
    let (a, b) = (bx("#a"), bx("#b"));
    assert_eq!(a.x, 0.0);
    assert!((a.w - 100.0).abs() < 0.5, "spanning item width {}", a.w); // 2 tracks
    assert!((b.x - 100.0).abs() < 0.5, "line-3 item x {}", b.x);
    assert!((b.w - 50.0).abs() < 0.5);
}

#[test]
fn replaced_element_uses_width_height_attrs() {
    let (dom, body, lt, _s) = run(
        "<img id=a width=64 height=48><img id=b width=100 height=100>",
        "body{margin:0} #b{width:20px;height:10px}",
        Size::new(200.0, 200.0),
    );
    // `<img width=64>` takes its intrinsic size, not the container width
    let a = lt.get(q(&dom, body, "#a")).unwrap().border_box;
    assert_eq!((a.w, a.h), (64.0, 48.0));
    // CSS width/height override the attrs
    let b = lt.get(q(&dom, body, "#b")).unwrap().border_box;
    assert_eq!((b.w, b.h), (20.0, 10.0));
}

#[test]
fn img_with_no_size_takes_the_natural_size_from_the_resolver() {
    let natural_size_of = |url: &str| (url == "a.png").then(|| Size::new(80.0, 40.0));
    let (dom, body, lt, _s) = run_with(
        "<img id=a src=a.png>",
        "body{margin:0}",
        Size::new(200.0, 200.0),
        Some(&natural_size_of),
    );
    let a = lt.get(q(&dom, body, "#a")).unwrap().border_box;
    assert_eq!((a.w, a.h), (80.0, 40.0));
}

#[test]
fn img_with_only_width_preserves_the_natural_aspect_ratio() {
    // natural 200x100 (2:1); width:100 set -> height should follow at 50.
    let natural_size_of = |url: &str| (url == "a.png").then(|| Size::new(200.0, 100.0));
    let (dom, body, lt, _s) = run_with(
        "<img id=a src=a.png width=100>",
        "body{margin:0}",
        Size::new(200.0, 200.0),
        Some(&natural_size_of),
    );
    let a = lt.get(q(&dom, body, "#a")).unwrap().border_box;
    assert_eq!((a.w, a.h), (100.0, 50.0));
}

#[test]
fn img_with_only_height_preserves_the_natural_aspect_ratio() {
    // natural 200x100 (2:1); height:50 set -> width should follow at 100.
    let natural_size_of = |url: &str| (url == "a.png").then(|| Size::new(200.0, 100.0));
    let (dom, body, lt, _s) = run_with(
        "<img id=a src=a.png height=50>",
        "body{margin:0}",
        Size::new(200.0, 200.0),
        Some(&natural_size_of),
    );
    let a = lt.get(q(&dom, body, "#a")).unwrap().border_box;
    assert_eq!((a.w, a.h), (100.0, 50.0));
}

#[test]
fn img_with_no_size_and_unresolved_natural_size_has_no_intrinsic_height() {
    // no width/height, and the resolver reports "still loading" (`None`):
    // no *intrinsic* size is applied (same as any other replaced element
    // with nothing to size from yet - canvas/video/...), so the box falls
    // back to plain block behaviour: width stretches to the container
    // (200, unrelated to any image), height hugs empty content (0) until
    // a later relayout sees it resolved (`rwg-engine::poll_resources`
    // forces one on any completion).
    let natural_size_of = |_: &str| None;
    let (dom, body, lt, _s) = run_with(
        "<img id=a src=a.png>",
        "body{margin:0}",
        Size::new(200.0, 200.0),
        Some(&natural_size_of),
    );
    let a = lt.get(q(&dom, body, "#a")).unwrap().border_box;
    assert_eq!((a.w, a.h), (200.0, 0.0));
}

#[test]
fn unstyled_input_gets_a_usable_default_box() {
    let (dom, body, lt, _s) = run(
        "<input id=a><input id=b size=4><input id=c type=checkbox><input id=d>",
        "body{margin:0} input{font-size:16px} #d{width:40px}",
        Size::new(600.0, 200.0),
    );
    let bx = |sel: &str| lt.get(q(&dom, body, sel)).unwrap().border_box;

    // default `size=20` -> ~160px content + UA padding/border, not collapsed
    let a = bx("#a");
    assert!(a.w > 150.0 && a.w < 200.0, "default input width {}", a.w);
    assert!(a.h > 18.0 && a.h < 40.0, "default input height {}", a.h);

    // `size=4` scales down but the box is still there
    let b = bx("#b");
    assert!(b.w > 20.0 && b.w < a.w, "size=4 width {}", b.w);

    // checkbox stays a small square, not a 160px text field
    let c = bx("#c");
    assert!(c.w < 30.0 && c.h < 30.0, "checkbox {:?}", (c.w, c.h));

    // an explicit CSS width still wins (40px content + UA padding/border)
    let d = bx("#d");
    assert!(d.w > 40.0 && d.w < 60.0, "css-width input {}", d.w);
}

#[test]
fn inline_block_shrink_wraps_to_content() {
    let (dom, body, lt, _s) = run(
        "<span id=s>hi</span><div id=after></div>",
        "body{margin:0} #s{display:inline-block;font-size:16px} #after{height:5px}",
        Size::new(400.0, 200.0),
    );
    let s = lt.get(q(&dom, body, "#s")).unwrap().border_box;
    // does not stretch to the full 400px line
    assert!(s.w < 200.0 && s.w > 0.0);
}

#[test]
fn text_leaf_min_width_is_the_longest_word() {
    let (dom, body, lt, _s) = run(
        "<p id=p>i averylongunbreakableword x</p>",
        "body{margin:0} #p{width:1px; font-size:16px}",
        Size::new(400.0, 400.0),
    );
    // width:1px but the box can't go below the longest word
    let w = lt.get(q(&dom, body, "#p")).unwrap().border_box.w;
    assert!(w > 30.0, "expected >= longest word width, got {w}");
}

#[test]
fn nested_inline_elements_inherit_run_style() {
    let (dom, body, lt, _s) = run(
        "<p id=p>a <b>b <i>c</i></b> d</p>",
        "body{margin:0} #p{width:400px} b{font-weight:700} i{font-style:italic}",
        Size::new(400.0, 200.0),
    );
    let frags = &lt.inline_of(q(&dom, body, "#p")).unwrap().fragments;
    assert!(frags.iter().any(|f| f.text.contains('c')
        && f.style.font_style == rwg_css::properties::FontStyle::Italic
        && f.style.font_weight == 700));
}

thread_local! {
    pub(super) static PAGE_SOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn column_gaps_skip_only_the_redundant_full_width_solve() {
    // Same metrics without a stable key force the ordinary full-width pass.
    struct Uncached;
    impl FontMetricsProvider for Uncached {
        fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
            CrudeText.font_metrics(style)
        }
    }
    impl TextShaper for Uncached {
        fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
            CrudeText.shape(text, style)
        }
    }
    impl TextMeasure for Uncached {
        fn measure(&mut self, text: &str, style: &ComputedStyle, width: Option<f32>) -> Size {
            CrudeText.measure(text, style, width)
        }
    }
    let vp = Size::new(160., 100.);
    for (extra, saved) in [
        ("", 1),
        ("body { direction:rtl }", 1),
        ("#col { flex-direction:column-reverse }", 1),
        ("#col { margin-top:-40px }", 0),
        ("body { position:relative;top:-40px }", 0),
        ("#col { margin-bottom:calc(10% - 60px) }", 0),
        ("#a { width:240px }", 1), // horizontal bar still needs a pass
        ("#col { gap:50px }", 0),  // the gaps alone fit
        ("#col { flex-wrap:wrap }", 0),
        ("#col { flex-direction:row }", 0),
        ("#col { max-height:80px;overflow:hidden }", 0),
        ("body { height:80px;overflow:hidden }", 0),
        ("#a { position:absolute }", 0),
        ("#a { display:none }", 0),
        ("#a { margin-bottom:-50px }", 0),
        ("#col { gap:60% }", 0),
    ] {
        let (dom, root, _, styles) = run(
            "<div id=col><div id=a>one two three four five</div><div>two</div><div>three</div></div>",
            &format!(
                "body{{margin:0;scrollbar-width:12px}} #col{{display:flex;flex-direction:column;gap:60px}} {extra}"
            ),
            vp,
        );
        let mut gutter = PageGutter::new(&styles[&root]);
        gutter.rtl = styles[&root].direction == rwg_css::properties::Direction::Rtl;
        let style = |n| &styles[&n];
        PAGE_SOLVES.set(0);
        let reference = layout_subtree(&dom, root, vp, style, Uncached, Some(gutter), None);
        let before = PAGE_SOLVES.replace(0);
        let actual = layout_subtree(&dom, root, vp, style, CrudeText, Some(gutter), None);
        assert_eq!(PAGE_SOLVES.get() + saved, before, "{extra}");
        if extra.is_empty() {
            assert_eq!(before, 2);
            assert!(actual.page_gutter > 0.0);
        }
        assert_eq!(actual.page_gutter, reference.page_gutter, "{extra}");
        assert_eq!(actual.page_gutter_h, reference.page_gutter_h, "{extra}");
        assert_eq!(actual.root_size, reference.root_size, "{extra}");
        for (id, b) in reference.iter() {
            let a = actual.get(id).unwrap();
            assert_eq!(a.border_box, b.border_box, "{extra}");
            assert_eq!(a.scroll_size, b.scroll_size, "{extra}");
        }
    }
}

#[test]
fn automatic_gutter_does_not_create_its_own_overflow() {
    // Both words fit at full width. Reserving 12px first would wrap them,
    // add one line and keep the scrollbar on an otherwise fitting page.
    let vp = Size::new(160., 100.);
    let (dom, root, _, styles) = run(
        "<div>aaaaaaaaa bbbbbbbbb</div><div></div>",
        "body{margin:0;display:flex;flex-direction:column;gap:80px;
         font-size:16px;line-height:20px;scrollbar-width:12px}",
        vp,
    );
    let mut gutter = PageGutter::new(&styles[&root]);
    let layout = |g| layout_subtree(&dom, root, vp, |id| &styles[&id], CrudeText, Some(g), None);
    let full = layout(gutter);
    assert_eq!(full.page_gutter, 0.0);
    assert_eq!(full.root_size.h, vp.h);
    gutter.mode = rwg_css::properties::ScrollbarGutter::Predict;
    let predicted = layout(gutter);
    assert!(predicted.page_gutter > 0.0);
    assert!(predicted.root_size.h > vp.h);
}

#[test]
fn page_gutter_resolve_reduces_width() {
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=tall></div>");
    let body = html::body_of(&dom, doc);
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        rwg_css::parser::Stylesheet::parse("body{margin:0} #tall{height:5000px}"),
    );
    let mut styles: NodeMap<ComputedStyle> = Default::default();
    for n in std::iter::once(body).chain(dom.descendants(body)) {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let gutter = styles[&body].clone();
    let s2 = styles.clone();
    let vp = Size::new(200.0, 300.0);
    let with_gutter = layout_subtree(
        &dom,
        body,
        vp,
        |id| s2.get(&id).unwrap(),
        CrudeText,
        Some(PageGutter::new(&gutter)),
        None,
    );
    // the page overflows vertically -> a gutter is reserved off the width
    assert!(with_gutter.page_gutter > 0.0);
}

/// Starting from last time's gutter (ADR-0086) ends where the
/// full-width-first order does: overflowing, not overflowing, and a
/// height that grows with the width (fits at the reduced width,
/// overflows at the full one).
#[test]
fn a_reserved_last_time_hint_changes_no_outcome() {
    let lay = |css: &str, vp: Size, hint: bool| {
        let mut dom = Dom::new();
        let doc = html::parse_document(&mut dom, "<div id=x></div>");
        let body = html::body_of(&dom, doc);
        let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
        st.add_sheet(
            Origin::Author,
            rwg_css::parser::Stylesheet::parse(&format!(
                "body{{margin:0;scrollbar-width:12px}} {css}"
            )),
        );
        let mut styles: NodeMap<ComputedStyle> = Default::default();
        for n in std::iter::once(body).chain(dom.descendants(body)) {
            if !dom.node(n).is_element() {
                continue;
            }
            let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
            styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
        }
        let page = styles[&body].clone();
        let x = dom
            .descendants(body)
            .into_iter()
            .find(|&n| dom.node(n).is_element())
            .unwrap();
        let lt = layout_subtree(
            &dom,
            body,
            vp,
            |id| styles.get(&id).unwrap(),
            CrudeText,
            Some(PageGutter {
                style: &page,
                reserved_last_time: hint,
                reserved_h_last_time: false,
                mode: page.rare().scrollbar_gutter,
                rtl: false,
            }),
            None,
        );
        (lt.page_gutter, lt.get(x).unwrap().border_box)
    };
    let vp = Size::new(200.0, 300.0);
    for css in [
        "#x{height:5000px}",
        "#x{height:50px}",
        // 150% of the width: 300px at 200 wide (over 290), 282 at 188
        "#x{padding-top:150%}",
    ] {
        let vp = if css.contains('%') {
            Size::new(200.0, 290.0)
        } else {
            vp
        };
        assert_eq!(lay(css, vp, true), lay(css, vp, false), "{css}");
    }
    assert!(lay("#x{height:5000px}", vp, true).0 > 0.0);
    assert_eq!(lay("#x{height:50px}", vp, true).0, 0.0);
    let (g, b) = lay("#x{padding-top:150%}", Size::new(200.0, 290.0), true);
    assert!(g > 0.0 && b.h < 290.0, "gutter {g}, box {b:?}");
}

#[test]
fn layout_from_the_document_node_wraps_children_in_a_block() {
    // every other test roots layout at <body>; rooting at the Document node
    // exercises build_node's NodeKind::Document arm.
    let mut dom = Dom::new();
    let doc = html::parse_document(&mut dom, "<div id=a></div>");
    let mut st = Stylist::with_ua_theme(rwg_css::ua::Theme::Windows);
    st.add_sheet(
        Origin::Author,
        rwg_css::parser::Stylesheet::parse("body{margin:0} #a{height:20px}"),
    );
    // cascade every element from the document root down
    let mut styles: NodeMap<ComputedStyle> = Default::default();
    let mut order = vec![];
    order.extend(dom.descendants(doc));
    for &n in &order {
        if !dom.node(n).is_element() {
            continue;
        }
        let ps = dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        styles.insert(n, st.compute(dom.cursor(n), ps.as_ref(), &[]));
    }
    let s = styles.clone();
    let lt = layout_subtree(
        &dom,
        doc,
        Size::new(100.0, 100.0),
        |id| s.get(&id).unwrap(),
        CrudeText,
        None,
        None,
    );
    let a = dom
        .query_selector(doc, &rwg_dom::matching::compile("#a").unwrap())
        .unwrap();
    assert_eq!(lt.get(a).unwrap().border_box.h, 20.0);
}

#[test]
fn crude_measure_whitespace_and_empty_runs() {
    let s = ComputedStyle::initial();
    // empty string -> zero width, one line tall
    let z = crude_text_measure("", &s, None);
    assert_eq!(z.w, 0.0);
    assert!(z.h > 0.0);
    // a run of spaces still advances (one char_w per space)
    let sp = crude_text_measure("   ", &s, None);
    assert!(sp.w > 0.0 && sp.h == z.h);
    // fits-on-one-line branch when an explicit avail width is generous
    let fit = crude_text_measure("ab cd", &s, Some(10_000.0));
    assert_eq!(fit.h, z.h);
}

/// A `<button>` sized by its label is as wide under `box-sizing:
/// border-box` as without it: the padding and border go around the label,
/// not inside its width (the button was its label's width, the label
/// spilling over the padding).
#[test]
fn a_shrink_wrapped_box_keeps_its_padding_under_border_box() {
    let width = |css: &str| {
        let (dom, body, lt, _) = run(
            "<div style='display:flex'><button id=b>New</button></div>",
            &format!("body{{margin:0}} {css}"),
            Size::new(400.0, 300.0),
        );
        let b = lt.get(q(&dom, body, "#b")).unwrap();
        (b.border_box.w, b.content_box.w)
    };
    let content = width("");
    assert_eq!(width("* { box-sizing: border-box; }"), content);
    assert!(
        content.0 > content.1 + 10.0,
        "padding around the label {content:?}"
    );
}

#[test]
fn fractional_inline_measurements_do_not_share_a_whole_pixel_cache_entry() {
    let mut style = ComputedStyle::initial();
    style.font_size = 11.78;
    let items = [inline::InlineItem::Text {
        text: "Discover file types...".into(),
        style: style.into(),
        node: None,
    }];
    // About 134.76px of text: these widths round to the same integer but
    // lie on opposite sides of the existing 0.51px wrap tolerance.
    for widths in [[134.1, 134.4], [134.4, 134.1]] {
        let mut cache = Vec::new();
        let mut heights = Vec::new();
        for width in widths {
            let expected = inline::measure_inline(&items, Some(width), &mut CrudeText);
            let actual = build::inline_measure_cached(
                &items,
                &mut cache,
                Some(width),
                &mut CrudeText,
                Some(false),
            );
            assert_eq!(actual, expected, "width={width}, order={widths:?}");
            heights.push(actual.h);
            let entries = cache.len();
            assert_eq!(
                build::inline_measure_cached(
                    &items,
                    &mut cache,
                    Some(width),
                    &mut CrudeText,
                    Some(false),
                ),
                actual
            );
            assert_eq!(
                cache.len(),
                entries,
                "identical probes still reuse the cache"
            );
        }
        assert_ne!(heights[0], heights[1]);
    }
}

#[test]
fn fractional_flex_labels_keep_their_measured_lines_after_rounding() {
    let mut saw_large_loss = false;
    for wrapped in [false, true] {
        for left in [24.0, 24.2, 24.49, 24.51, 24.8] {
            for parent_width in [400.0, 400.5, 401.0] {
                let label = if wrapped {
                    "<span id=label>Discover file types...</span>"
                } else {
                    "Discover file types..."
                };
                let (dom, body, tree, styles) = run(
                    &format!(
                        "<div id=parent><button id=b><span id=icon></span>{label}</button></div>"
                    ),
                    &format!(
                        "*{{box-sizing:border-box}} body{{margin:0;padding-left:{left}px}} \
                        #parent{{display:flex;flex-direction:column;align-items:center;width:{parent_width}px;padding:8px 4px}} \
                        button{{display:flex;align-items:center;justify-content:center;gap:8px;min-height:36px; \
                        padding:6px 14px;border:1px solid black;font-size:11.78px;line-height:21px}} \
                        #icon{{width:20px;height:20px;flex-shrink:0}}"
                    ),
                    Size::new(520.0, 200.0),
                );
                let button = q(&dom, body, "#b");
                let text = if wrapped {
                    q(&dom, body, "#label")
                } else {
                    dom.children(button)
                        .find(|&n| matches!(dom.node(n).kind, rwg_dom::NodeKind::Text(_)))
                        .unwrap()
                };
                let il = tree.inline_of(text).unwrap();
                let cb = tree.get(text).unwrap().content_box;
                let width = CrudeText
                    .measure("Discover file types...", &styles[&button], None)
                    .w;
                saw_large_loss |= width - cb.w > 0.5;
                assert_eq!(
                    il.fragments.iter().map(|f| f.row).max(),
                    Some(0),
                    "wrapped={wrapped}, left={left}, parent={parent_width}, cb={cb:?}, text={width}"
                );
                assert_eq!(cb.h, 21.0);
                assert_eq!(tree.get(button).unwrap().border_box.h, 36.0);
            }
        }
    }
    assert!(saw_large_loss, "exercise rounding loss beyond half a pixel");
}

#[test]
fn fractional_assigned_widths_preserve_real_wraps_in_both_rounding_directions() {
    for left in [24.0, 24.25, 24.5, 24.75] {
        for (width, lines) in [(134.1, 2.0), (134.4, 1.0)] {
            let (dom, body, tree, _) = run(
                "<div id=p>Discover file types...</div><div id=next>next</div>",
                &format!(
                    "body{{margin:0;padding-left:{left}px}} \
                    div{{font-size:11.78px;line-height:21px}} \
                    #p{{width:{width}px;text-align:center}}"
                ),
                Size::new(520.0, 200.0),
            );
            let p = q(&dom, body, "#p");
            let il = tree.inline_of(p).unwrap();
            assert_eq!(il.size.h, lines * 21.0, "left={left}, width={width}");
            assert_eq!(tree.get(p).unwrap().content_box.h, il.size.h);
            assert_eq!(
                tree.get(q(&dom, body, "#next")).unwrap().border_box.y,
                il.size.h
            );
        }
    }
}

#[test]
fn fractional_padding_borders_and_reserved_gutters_keep_the_measured_width() {
    for rtl in [false, true] {
        for gutter in [0.0, 11.5] {
            for (width, lines) in [(134.1, 2.0), (134.4, 1.0)] {
                let overflow = if gutter > 0.0 {
                    "overflow-y:scroll;scrollbar-width:11.5px;scrollbar-margin:0 0 0"
                } else {
                    ""
                };
                let direction = if rtl { "rtl" } else { "ltr" };
                let outer = width + 2.0 * (7.75 + 1.25) + gutter;
                let (dom, body, tree, _) = run(
                    "<div id=p>Discover file types...</div><div id=next>next</div>",
                    &format!(
                        "body{{margin:0;padding-left:24.25px}} \
                        div{{font-size:11.78px;line-height:21px}} \
                        #p{{box-sizing:border-box;width:{outer}px;padding:3.25px 7.75px; \
                        border:1.25px solid black;direction:{direction};text-align:end;{overflow}}}"
                    ),
                    Size::new(520.0, 200.0),
                );
                let p = q(&dom, body, "#p");
                let il = tree.inline_of(p).unwrap();
                let b = tree.get(p).unwrap();
                assert_eq!(
                    il.size.h,
                    lines * 21.0,
                    "rtl={rtl}, gutter={gutter}, width={width}"
                );
                assert!((b.content_box.h - il.size.h).abs() <= 2.0, "{b:?}");
                assert!(
                    (tree.get(q(&dom, body, "#next")).unwrap().border_box.y
                        - b.border_box.bottom())
                    .abs()
                        <= 1.0
                );
            }
        }
    }
}
