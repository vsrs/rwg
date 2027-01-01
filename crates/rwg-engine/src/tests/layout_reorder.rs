use super::*;

const VP: Size = Size::new(360.0, 220.0);

fn pair(css: &str, content: &str) -> [Document; 2] {
    std::array::from_fn(|_| {
        let mut doc = Document::new();
        doc.set_viewport(VP);
        doc.load_html(&format!(
            "<style>html{{scrollbar-gutter:overlay}}body{{margin:0}}{css}</style>{content}"
        ));
        doc.pump(&mut CrudeText);
        doc
    })
}

fn move_first(doc: &mut Document, parent: &str) {
    let parent = doc.query(parent).unwrap();
    let child = doc
        .dom()
        .children(parent)
        .find(|&n| doc.dom().node(n).is_element())
        .unwrap();
    doc.inner.borrow_mut().el_append_child(parent, child);
}

fn compare(docs: &mut [Document; 2], reused: bool) {
    docs[1].inner.borrow_mut().layout_cache.get_mut().clear();
    for doc in docs.iter_mut() {
        doc.pump(&mut CrudeText);
    }
    assert_eq!(docs[0].display_list(), docs[1].display_list());
    assert_eq!(!docs[0].inner.borrow().layout.styles_fresh, reused);
    for name in ["#a", "#b", "#c"] {
        if let Some(node) = docs[0].query(name) {
            assert_eq!(docs[0].box_of(node), docs[1].box_of(node));
            if let Some(b) = docs[0].box_of(node) {
                let center = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
                assert_eq!(docs[0].hit_test(center), docs[1].hit_test(center));
            }
        }
    }
}

fn warm(docs: &mut [Document; 2]) {
    for doc in docs.iter_mut() {
        doc.set_viewport(Size::new(VP.w + 20.0, VP.h));
    }
    compare(docs, false);
    assert!(
        docs[0]
            .inner
            .borrow_mut()
            .layout_cache
            .get_mut()
            .is_resize(VP)
    );
}

const ROWS: &str = "<button id=sort>sort</button><div id=rows>\n\
    <div id=a class=row><b>Alpha</b><span>one two three words</span></div>\n\
    <div id=b class=row><b>Beta</b><span>four five six</span></div>\n\
    <div id=c class=row><b>Gamma</b><span>seven eight nine</span></div></div>";

#[test]
fn retained_reorder_preserves_paint_styles_geometry_and_hit_order() {
    let mut docs = pair(
        "#rows{display:flex;flex-direction:column;width:170px;height:80px;overflow:auto}\
         .row{display:flex;min-height:35px}.row b{width:60px;flex:none}.row span{flex:1}\
         .row:nth-child(odd){color:red}.row + .row span{background-color:yellow}\
         #sort.sorted{color:blue}",
        ROWS,
    );
    // The first move builds a retained tree; later moves keep the same boxes.
    for turn in 0..6 {
        for doc in docs.iter_mut() {
            let button = doc.query("#sort").unwrap();
            doc.set_attribute(button, "class", if turn % 2 == 0 { "sorted" } else { "" });
            if turn % 2 == 0 {
                move_first(doc, "#rows");
            } else {
                let parent = doc.query("#rows").unwrap();
                let children: Vec<_> = doc
                    .dom()
                    .children(parent)
                    .filter(|&n| doc.dom().node(n).is_element())
                    .collect();
                doc.inner.borrow_mut().el_insert_before(
                    parent,
                    *children.last().unwrap(),
                    Some(children[0]),
                );
            }
            let label = doc.query("#a span").unwrap();
            doc.set_text(label, "one two three words"); // no-op text writes keep eligibility
        }
        compare(&mut docs, turn != 0);
    }
}

#[test]
#[cfg(feature = "grid")]
fn retained_reorder_updates_grid_auto_placement() {
    let mut docs = pair(
        "#rows{display:grid;grid-template-columns:90px 130px;gap:7px}\
         #b{grid-column:span 2}.row:nth-child(odd){color:red}",
        ROWS,
    );
    warm(&mut docs);
    for _ in 0..5 {
        for doc in docs.iter_mut() {
            move_first(doc, "#rows");
        }
        compare(&mut docs, true);
    }
}

#[test]
fn retained_reorder_rebuilds_for_layout_style_changes() {
    let mut docs = pair(
        "#rows{display:flex;flex-direction:column}.row:nth-child(2){font-size:25px;width:110px}",
        ROWS,
    );
    warm(&mut docs);
    for doc in docs.iter_mut() {
        move_first(doc, "#rows");
    }
    compare(&mut docs, false);
}

#[test]
fn retained_layout_rebuilds_for_animated_width_during_reorder_or_resize() {
    for reorder in [true, false] {
        let mut docs = std::array::from_fn(|_| {
            let mut doc = transition_doc("#a{width:80px;transition:width 1s linear}", ROWS);
            let a = doc.query("#a").unwrap();
            doc.set_attribute(a, "style", "width:180px");
            doc.pump(&mut CrudeText);
            doc
        });
        warm(&mut docs);
        for doc in docs.iter_mut() {
            doc.set_animation_time(500.0);
            if reorder {
                move_first(doc, "#rows");
            } else {
                doc.set_viewport(Size::new(VP.w + 40.0, VP.h));
            }
        }
        compare(&mut docs, false);
        assert_eq!(
            docs[0].box_of(docs[0].query("#a").unwrap()).unwrap().w,
            130.0
        );
    }
}

#[test]
fn retained_reorder_rebuilds_for_mixed_text_intrinsic_and_topology_changes() {
    for change in 0..5 {
        let mut docs = pair(
            ".row{display:flex}",
            &format!("{ROWS}<input id=field size=4>"),
        );
        warm(&mut docs);
        for doc in docs.iter_mut() {
            move_first(doc, "#rows");
            match change {
                0 => {
                    let text = doc.query("#b span").unwrap();
                    doc.set_text(text, "changed and much longer text to wrap");
                }
                1 => {
                    let field = doc.query("#field").unwrap();
                    doc.set_attribute(field, "size", "30");
                }
                2 => {
                    let rows = doc.query("#rows").unwrap();
                    let mut d = doc.inner.borrow_mut();
                    let child = d.dom.create_element("div");
                    d.el_append_child(rows, child);
                }
                3 => {
                    let b = doc.query("#b").unwrap();
                    doc.inner.borrow_mut().el_remove_node(b);
                }
                _ => {
                    let b = doc.query("#b").unwrap();
                    let body = doc.body();
                    doc.inner.borrow_mut().el_append_child(body, b);
                }
            }
        }
        compare(&mut docs, false);
    }
}

#[test]
fn retained_reorder_refuses_inline_inside_marker_and_out_of_flow_subtrees() {
    for (css, html) in [
        (
            "",
            "<p id=rows><span id=a>one</span><span id=b>two</span></p>",
        ),
        (
            "li{list-style-position:inside}",
            "<ol id=rows><li id=a>one</li><li id=b>two</li></ol>",
        ),
        (
            "#a b{position:absolute}",
            "<div id=rows><div id=a><b>floating</b></div><div id=b>two</div></div>",
        ),
        (
            "#a::before{content:'floating';position:absolute}",
            "<div id=rows><div id=a>one</div><div id=b>two</div></div>",
        ),
    ] {
        let mut docs = pair(css, html);
        warm(&mut docs);
        for doc in docs.iter_mut() {
            move_first(doc, "#rows");
        }
        compare(&mut docs, false);
    }
}

#[test]
fn retained_reorder_rebuilds_when_a_paint_transform_changes_containment_elsewhere() {
    let mut docs = pair(
        "#floating{position:absolute;left:20px;top:15px}",
        &format!("{ROWS}<div id=anchor><b id=floating>floating</b></div>"),
    );
    warm(&mut docs);
    for doc in docs.iter_mut() {
        move_first(doc, "#rows");
        let anchor = doc.query("#anchor").unwrap();
        doc.set_attribute(anchor, "style", "transform:translateX(40px)");
    }
    compare(&mut docs, false);
}

#[test]
fn retained_reorder_recomputes_outside_list_numbers_in_document_order() {
    let mut docs = pair(
        "",
        "<ol id=rows start=9><li id=a>one</li><li id=b>two</li><li id=c>three</li></ol>",
    );
    warm(&mut docs);
    for _ in 0..5 {
        for doc in docs.iter_mut() {
            move_first(doc, "#rows");
        }
        compare(&mut docs, true);
    }
}

#[test]
fn retained_reorder_rebuilds_for_a_new_text_backend_generation() {
    struct OtherText(rwg_layout::TextCacheKey);
    impl rwg_layout::FontMetricsProvider for OtherText {
        fn font_metrics(&mut self, s: &rwg_css::ComputedStyle) -> rwg_layout::FontMetrics {
            rwg_layout::crude_font_metrics(s)
        }
    }
    impl rwg_layout::TextShaper for OtherText {
        fn shape(&mut self, text: &str, s: &rwg_css::ComputedStyle) -> rwg_layout::Shaped {
            let mut s = s.clone();
            s.font_size *= 1.5;
            rwg_layout::TextShaper::shape(&mut CrudeText, text, &s)
        }
    }
    impl rwg_layout::TextMeasure for OtherText {
        fn layout_cache_key(&self) -> Option<u64> {
            Some(self.0.get())
        }
        fn measure(&mut self, text: &str, s: &rwg_css::ComputedStyle, width: Option<f32>) -> Size {
            let mut s = s.clone();
            s.font_size *= 1.5;
            rwg_layout::crude_text_measure(text, &s, width)
        }
    }
    let mut docs = pair(".row{display:flex}", ROWS);
    warm(&mut docs);
    let mut backend = OtherText(Default::default());
    for turn in 0..2 {
        for doc in docs.iter_mut() {
            move_first(doc, "#rows");
        }
        docs[1].inner.borrow_mut().layout_cache.get_mut().clear();
        for doc in docs.iter_mut() {
            doc.pump(&mut backend);
        }
        assert_eq!(docs[0].display_list(), docs[1].display_list());
        assert_eq!(!docs[0].inner.borrow().layout.styles_fresh, turn != 0);
    }
}

#[test]
fn pinned_title_reorder_matches_fresh_body_layout() {
    let mut docs = pair(
        "title{height:25px}#rows{display:flex;flex-direction:column}.row{height:36px}",
        &format!("<title><span>Caption</span></title>{ROWS}"),
    );
    for turn in 0..4 {
        for doc in &mut docs {
            assert!(doc.title_chrome_mode().is_some());
            move_first(doc, "#rows");
        }
        compare(&mut docs, turn > 0);
    }
}

#[test]
fn native_insert_and_move_validate_siblings_and_preserve_identity() {
    let mut doc = Document::new();
    doc.load_html("<div id=rows><div id=a>A</div></div><div id=b>B</div>");
    let rows = doc.query("#rows").unwrap();
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let count = doc.dom().len();
    assert_eq!(doc.insert_element_before(rows, "div", Some(b)), None);
    assert_eq!(doc.dom().len(), count);
    assert!(!doc.move_child_before(rows, b, Some(a)));
    assert!(!doc.move_child_before(rows, a, Some(b)));
    let c = doc.insert_element_before(rows, "div", Some(a)).unwrap();
    doc.set_text(c, "C");
    assert_eq!(doc.dom().text_content(rows), "CA");
    assert!(doc.move_child_before(rows, c, None));
    assert!(doc.move_child_before(rows, c, Some(c)));
    assert_eq!(doc.dom().text_content(rows), "AC");
    assert_eq!(doc.dom().next_sibling(a), Some(c));
    doc.remove(c);
    assert!(!doc.move_child_before(rows, c, None));
    assert_eq!(doc.insert_element_before(rows, "div", Some(c)), None);
}

#[test]
fn moves_only_invalidate_selectors_that_can_observe_the_order() {
    for (selector, affected) in [
        ("other:first-child, input + i", false),
        (".row:first-child span", true),
        ("#a:is(:first-child) b", true),
        (".row:not(:where(:last-of-type)) span", true),
        ("#b + .row b", true),
        ("#a ~ div span", true),
        (":nth-child(2) b", true),
    ] {
        let css = format!("{selector}{{color:red}}");
        let mut docs = pair(&css, ROWS);
        for doc in &mut docs {
            move_first(doc, "#rows");
        }
        let d = &mut docs[0];
        {
            let mut inner = d.inner.borrow_mut();
            inner.resolve_sibling_styles();
            assert_eq!(inner.scan_dom_dirty().0, affected, "{selector}");
        }
        docs[1].inner.borrow_mut().needs_restyle = true;
        for doc in &mut docs {
            doc.pump(&mut CrudeText);
        }
        assert_eq!(docs[0].display_list(), docs[1].display_list(), "{selector}");
    }
}

#[test]
fn moves_keep_other_invalidations_and_check_both_parents() {
    let mut docs = pair(
        ".changed span{color:red} section:empty{height:60px}",
        "<section><i id=only></i></section><main><div id=a><span>A</span></div><div id=b>B</div></main>",
    );
    for doc in &mut docs {
        doc.set_attribute(doc.query("#a").unwrap(), "class", "changed");
        move_first(doc, "main");
    }
    for phase in 0..2 {
        if phase == 1 {
            for doc in &mut docs {
                let parent = doc.query("main").unwrap();
                let only = doc.query("#only").unwrap();
                doc.inner.borrow_mut().el_append_child(parent, only);
            }
        }
        docs[1].inner.borrow_mut().needs_restyle = true;
        for doc in &mut docs {
            doc.pump(&mut CrudeText);
        }
        assert_eq!(docs[0].display_list(), docs[1].display_list());
        let section = docs[0].query("section").unwrap();
        assert_eq!(docs[0].box_of(section), docs[1].box_of(section));
    }
}

#[test]
fn sibling_moves_reconcile_native_selectors_outside_the_stylesheet() {
    struct Marker;
    impl Behavior for Marker {}
    let [mut doc, _] = pair("", ROWS);
    doc.attach_behavior(".row:first-child", |_| Marker).unwrap();
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    assert!(doc.inner.borrow().behaviors.contains_key(&a));
    move_first(&mut doc, "#rows");
    doc.pump(&mut CrudeText);
    assert!(!doc.inner.borrow().behaviors.contains_key(&a));
    assert!(doc.inner.borrow().behaviors.contains_key(&b));
}

#[test]
fn filtered_siblings_preserve_positional_and_empty_matching() {
    for selector in ["section:empty", ".row:only-child span", ".row + .row span"] {
        let mut docs = pair(
            &format!("{selector}{{background-color:red;height:30px}}"),
            "<section><div class=row id=a>A</div><div class=row id=b><span>B</span></div></section>",
        );
        for name in ["#a", "#b"] {
            for doc in &mut docs {
                doc.remove(doc.query(name).unwrap());
            }
            docs[1].inner.borrow_mut().needs_restyle = true;
            for doc in &mut docs {
                doc.pump(&mut CrudeText);
            }
            assert_eq!(docs[0].display_list(), docs[1].display_list(), "{selector}");
        }
    }
}

#[test]
fn sparse_insertions_restyle_new_content_and_affected_siblings() {
    for (selector, affected) in [
        ("other:first-child, input + i", false),
        (".row:only-child span", true),
        ("div:first-child span", true),
        ("div:nth-child(2) span", true),
        ("div + .row span", true),
        ("div ~ div span", true),
    ] {
        let css = format!("main{{color:blue}} {selector}{{color:red}}");
        let mut docs = pair(
            &css,
            "<main><div class=row id=a><span>A</span></div></main>",
        );
        for (index, doc) in docs.iter_mut().enumerate() {
            let main = doc.query("main").unwrap();
            let old = doc.query("#a").unwrap();
            let new = doc.insert_element_before(main, "div", Some(old)).unwrap();
            doc.set_inner_html(new, "<span>B</span>");
            let mut d = doc.inner.borrow_mut();
            if index == 0 {
                d.resolve_sibling_styles();
                assert_eq!(
                    d.restyle_roots(),
                    [if affected { main } else { new }],
                    "{selector}"
                );
            } else {
                d.needs_restyle = true;
            }
        }
        compare(&mut docs, false);
    }
}

#[test]
fn first_insertion_updates_empty_parent_and_native_selectors() {
    struct Marker;
    impl Behavior for Marker {}
    let [mut doc, _] = pair(
        "main:empty {height:60px} main {height:80px}",
        "<main></main>",
    );
    let main = doc.query("main").unwrap();
    assert_eq!(doc.box_of(main).unwrap().h, 60.);
    let first = doc.insert_element_before(main, "div", None).unwrap();
    doc.pump(&mut CrudeText);
    assert_eq!(doc.box_of(main).unwrap().h, 80.);
    doc.attach_behavior("div:first-child", |_| Marker).unwrap();
    doc.pump(&mut CrudeText);
    assert!(doc.inner.borrow().behaviors.contains_key(&first));
    let next = doc.insert_element_before(main, "div", Some(first)).unwrap();
    doc.pump(&mut CrudeText);
    assert!(!doc.inner.borrow().behaviors.contains_key(&first));
    assert!(doc.inner.borrow().behaviors.contains_key(&next));
}

#[test]
fn changing_the_first_legend_updates_disabled_descendants() {
    let mut docs = pair(
        "input {color:blue} input:disabled {color:red} fieldset {padding:8px}",
        "<fieldset disabled><legend id=a><input id=b></legend></fieldset>",
    );
    for add in [true, false] {
        for doc in &mut docs {
            let parent = doc.query("fieldset").unwrap();
            if add {
                let old = doc.query("#a").unwrap();
                let new = doc
                    .insert_element_before(parent, "legend", Some(old))
                    .unwrap();
                doc.set_text(new, "First");
            } else {
                let first = doc.query("legend").unwrap();
                doc.remove(first);
            }
        }
        docs[1].inner.borrow_mut().needs_restyle = true;
        compare(&mut docs, false);
        let colors = docs.each_ref().map(|doc| {
            let input = doc.query("#b").unwrap();
            assert_eq!(doc.dom().is_disabled(input), add);
            doc.computed_style(input).unwrap().color
        });
        assert_eq!(colors[0], colors[1]);
    }
}

#[test]
fn retained_label_updates_match_fresh_wrap_min_width_and_transform() {
    for css in [
        "",
        "main{display:flex}",
        "main{display:grid;grid-template-columns:1fr 1fr}",
        "#a{min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
    ] {
        let mut docs = pair(
            &format!("main{{width:175px}}#a{{text-transform:uppercase}}{css}"),
            "<main><div id=a>one</div><div id=b>two</div><div id=c>three</div></main>",
        );
        warm(&mut docs);
        for value in [
            "unbreakableunbreakableunbreakable",
            "short",
            "one two three four five six seven eight",
            "x",
        ] {
            for doc in &mut docs {
                doc.set_text(doc.query("#a").unwrap(), value);
            }
            compare(&mut docs, true);
        }
    }
}

#[test]
fn absolute_labels_match_fresh_after_growing_and_shrinking() {
    for css in [
        "left:20px;top:15px",
        "right:8px;bottom:2px;box-sizing:border-box;padding:4px 7px;border:2px solid",
        "right:10%;width:72px;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis",
        "display:block;left:8px;right:4px;top:3px",
    ] {
        let mut docs = pair(
            &format!(
                "main{{position:relative;width:175px;height:80px;overflow:auto}}\
                      strong{{position:absolute;{css}}}"
            ),
            "<main><div><strong id=a>one</strong></div><div id=b>stable</div></main>",
        );
        warm(&mut docs);
        for value in [
            "123,456",
            "a long line of words that can wrap",
            "unbreakableunbreakableunbreakable",
            "x",
        ] {
            for doc in &mut docs {
                doc.set_text(doc.query("#a").unwrap(), value);
            }
            compare(&mut docs, true);
        }
    }
}

#[test]
fn transformed_pseudo_does_not_invalidate_unrelated_live_labels() {
    let rows = "<div>unchanged</div>".repeat(64);
    let mut docs = pair(
        "main{position:relative;height:100px}\
         main::before{content:'';position:absolute;width:18px;height:18px;transform:translateX(18px)}\
         strong{position:absolute;top:24px;left:8px}#b{left:185px;display:inline-block}",
        &format!("<main><strong id=a>42</strong><strong id=b>0%</strong></main>{rows}"),
    );
    for (i, (a, b)) in [("1024", "1%"), ("9", "12.5%"), ("123,456", "0%")]
        .into_iter()
        .enumerate()
    {
        for doc in &mut docs {
            doc.set_text(doc.query("#a").unwrap(), a);
            doc.set_text(doc.query("#b").unwrap(), b);
        }
        compare(&mut docs, i > 0);
    }
    for doc in &mut docs {
        doc.set_viewport(Size::new(420., 260.));
    }
    compare(&mut docs, true);
}

#[test]
fn retained_label_rejects_mixed_and_intrinsic_changes() {
    for (css, html, value) in [
        ("main{width:max-content}", "<div id=a>one</div>", "longer"),
        (
            "main,#a{position:absolute}",
            "<strong id=a>one</strong>",
            "longer",
        ),
        (
            "#a{position:absolute;width:max-content}",
            "<strong id=a>one</strong>",
            "longer",
        ),
        ("", "<div id=a>one</div>", " "),
        ("", "<div><span id=a>one</span> two</div>", "three"),
        ("", "<div id=a>one</div>", "longer"),
    ] {
        let mut docs = pair(css, &format!("<main>{html}<input id=b size=5></main>"));
        warm(&mut docs);
        for doc in &mut docs {
            doc.set_text(doc.query("#a").unwrap(), value);
            if css.is_empty() && value == "longer" {
                doc.set_attribute(doc.query("#b").unwrap(), "size", "10");
            }
        }
        compare(&mut docs, false);
    }
}

#[cfg(feature = "script")]
#[test]
fn keyed_label_batch_keeps_live_nodes_and_matches_fresh_layout() {
    let mut docs = pair("main{display:flex;flex-wrap:wrap}", "<main></main>");
    for doc in &mut docs {
        doc.enable_script().unwrap();
        doc.eval_script(
            r#"
            const main = document.querySelector('main');
            function render(s) {
                main.patch(Array.from({length: 80}, (_, i) =>
                    <div key={i}>{i % 20 ? "stable" : s}</div>));
            }
            render("original");
        "#,
        )
        .unwrap();
    }
    compare(&mut docs, false);
    let rows = docs[0].query_all("div");
    for (i, label) in ["short", "a longer line of text", "one"].iter().enumerate() {
        for doc in &mut docs {
            doc.eval_script(&format!("render('{label}')")).unwrap();
        }
        compare(&mut docs, i > 0);
        assert_eq!(docs[0].query_all("div"), rows);
        for (index, &id) in rows.iter().enumerate() {
            assert_eq!(
                docs[0].dom().text_content(id),
                if index % 20 == 0 { *label } else { "stable" }
            );
            assert_eq!(docs[0].box_of(id), docs[1].box_of(id));
        }
    }
}

#[test]
fn retained_nowrap_lines_match_fresh_when_resizing_and_clipping() {
    for css in [
        "text-align:left",
        "text-align:center",
        "text-align:right",
        "text-align:start;overflow:hidden;text-overflow:ellipsis",
        "text-align:start;direction:rtl",
    ] {
        let mut docs = pair(
            &format!("#a{{white-space:nowrap;{css}}} span{{padding-left:5%}}"),
            "<div id=a>one two three four five</div><div id=b><span>mixed</span> text</div>",
        );
        warm(&mut docs);
        for width in [94.5, 321., 53.75, 0., 218.] {
            for doc in &mut docs {
                doc.set_viewport(Size::new(width, VP.h));
            }
            compare(&mut docs, true);
        }
    }
}

#[test]
fn repeated_text_extends_the_deadline_and_idle_release_preserves_output() {
    let rows = "<div>unchanged</div>".repeat(64);
    let mut docs = pair("", &format!("<div id=a>A</div>{rows}"));
    let prepared = |doc: &Document| doc.inner.borrow().layout_cache.borrow().has_prepared();
    for (time, label, reused, timeout) in [
        (0., "isolated", false, 1_000.),
        (1_000., "first", false, 1_000.),
        (1_999., "second", true, 30_000.),
        (31_998., "third", true, 30_000.),
    ] {
        for doc in &mut docs {
            doc.set_animation_time(time);
            doc.set_text(doc.query("#a").unwrap(), label);
        }
        compare(&mut docs, reused);
        assert!(prepared(&docs[0]));
        assert_eq!(docs[0].next_timer_in(), Some(timeout));
    }
    let doc = &mut docs[0];
    assert_eq!(doc.next_timer_in(), Some(30_000.));
    doc.set_animation_time(61_997.);
    doc.pump(&mut CrudeText);
    assert!(prepared(doc));
    let list = doc.display_list().clone();
    doc.set_animation_time(61_998.);
    assert!(!doc.pump(&mut CrudeText));
    assert!(!prepared(doc));
    assert_eq!(doc.display_list(), &list);
    assert!(!doc.needs_pump());
    assert_eq!(doc.next_timer_in(), None);
    for doc in &mut docs {
        doc.set_text(doc.query("#a").unwrap(), "after idle");
    }
    compare(&mut docs, false);
    let doc = &mut docs[0];
    assert_eq!(doc.next_timer_in(), Some(1_000.));
    doc.set_animation_time(62_998.);
    assert!(!doc.pump(&mut CrudeText));
    assert!(!prepared(doc));
    assert_eq!(doc.next_timer_in(), None);
}

#[test]
fn retained_label_discards_partial_batch_and_dense_writes() {
    let rows = "<div>unchanged</div>".repeat(64);
    let mut docs = pair(
        "",
        &format!("<div id=a>A</div><div><span id=b>B</span> tail</div>{rows}"),
    );
    warm(&mut docs);
    for doc in &mut docs {
        doc.set_text(doc.query("#a").unwrap(), "updated first");
        doc.set_text(doc.query("#b").unwrap(), "nested");
    }
    compare(&mut docs, false);
    for doc in &mut docs {
        let a = doc.query("#a").unwrap();
        doc.set_text(a, "short");
        doc.set_text(a, "the last write should win");
    }
    compare(&mut docs, true);
    for doc in &mut docs {
        for id in doc.query_all("div").into_iter().skip(2) {
            doc.set_text(id, "changed");
        }
    }
    compare(&mut docs, false);
}
