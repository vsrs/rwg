//! Engine tests: the cascade, values and selectors as the engine sees them.

use super::*;

#[test]
fn css_diagnostics_reach_a_host_configured_sink() {
    // End-to-end: a Document built with a custom Diagnostics sink must
    // see CSS-originated diagnostics (malformed selector, unresolved
    // var()) through it, not just the low-level rwg-css unit tests --
    // this is the actual point of wiring `Stylist`/`Stylesheet::parse`
    // through `Document`'s own handle rather than each defaulting to its
    // own private stderr sink.
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();
    doc.load_html(
        "<style>\
            !!! { color: red } \
            a { --pad: 1px } \
            b { background-position: var(--missing) }\
         </style><a></a><b></b>",
    );
    let mut mm = m();
    doc.pump(&mut mm);

    let recorded = sink.0.lock().unwrap();
    assert!(
        recorded.iter().any(|d| d.target == "css.parser"),
        "the bad selector must be reported: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|d| d.target == "css.cascade"),
        "the unresolved var() must be reported: {recorded:?}"
    );
}

#[test]
fn resize_skips_stable_styles_and_preserves_pending_mutations() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500., 300.));
    doc.load_html("<style>body{margin:0} #a{width:50vw;height:20vh} #b{width:40%} #b.on{width:30%}</style><div id=a></div><div id=b></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    doc.set_viewport(Size::new(600., 400.));
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.restyle.is_zero());
    assert_eq!(
        (doc.box_of(a).unwrap().w, doc.box_of(a).unwrap().h),
        (300., 80.)
    );
    assert_eq!(doc.box_of(b).unwrap().w, 240.);
    doc.set_attribute(b, "class", "on");
    doc.set_viewport(Size::new(700., 400.));
    doc.pump(&mut mm);
    assert!((doc.box_of(b).unwrap().w - 210.).abs() < 0.01);
    doc.add_author_css("#b { height: 45px }");
    doc.set_viewport(Size::new(800., 400.));
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(b).unwrap().h, 45.);
}

#[test]
fn resize_compares_rule_and_sheet_media_in_both_directions() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500., 300.));
    doc.load_html(
        r#"<style>div{width:10px;height:20px}
      @media(min-width: 600px){@media(min-height: 250px){div{width:30px}}}
      </style><style media="(min-width: 700px)">div{height:40px}</style><div></div>"#,
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let node = doc.query("div").unwrap();
    for (w, h, width, height, changed) in [
        (550., 300., 10., 20., false),
        (620., 300., 30., 20., true),
        (650., 300., 30., 20., false),
        (710., 300., 30., 40., true),
        (720., 300., 30., 40., false),
        (720., 210., 10., 40., true),
        (520., 210., 10., 20., true),
    ] {
        doc.set_viewport(Size::new(w, h));
        assert_eq!(doc.inner.borrow().needs_restyle, changed, "{w} x {h}");
        doc.pump(&mut mm);
        let rect = doc.box_of(node).unwrap();
        assert_eq!((rect.w, rect.h), (width, height), "{w} x {h}");
    }
}

#[test]
fn resize_tracks_cascade_lengths_after_inline_and_variable_expansion() {
    let mut doc = Document::new();
    let mut mm = m();
    for (style, expected) in [
        ("--size:5vw;font-size:var(--size);width:2em", 80.),
        ("--v:10vmin;width:calc(var(--v) + 10px)", 50.),
        ("font-size:calc(2vh + 10px);width:2em", 36.),
        ("width:clamp(20px, 10vmax, 100px)", 80.),
    ] {
        doc.set_viewport(Size::new(500., 300.));
        doc.load_html("<div id=a></div>");
        doc.pump(&mut mm);
        let a = doc.query("#a").unwrap();
        doc.set_attribute(a, "style", style);
        doc.pump(&mut mm);
        doc.set_viewport(Size::new(800., 400.));
        doc.pump(&mut mm);
        assert_eq!(doc.box_of(a).unwrap().w, expected, "{style}");
    }
    doc.load_html("<div>plain</div>");
    doc.pump(&mut mm);
    doc.set_viewport(Size::new(600., 300.));
    assert!(doc.pump_timed(&mut mm).restyle.is_zero());
}

#[test]
fn calc_lengths_reach_layout() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } #b { width: calc(100% / 4) }          #c { width: calc(10vw + 1rem - 6px) }</style>         <div id=a style=\"font-size: 10px; width: calc(2em + 10px)\">a</div>         <div id=b>b</div><div id=c>c</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let w = |id: &str| doc.box_of(doc.query(id).unwrap()).unwrap().w;
    assert_eq!(w("#a"), 30.0);
    assert_eq!(w("#b"), 100.0);
    assert_eq!(w("#c"), 50.0);
    // `vw` resolved in the cascade follows the viewport
    doc.set_viewport(Size::new(600.0, 300.0));
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.query("#c").unwrap()).unwrap().w, 70.0);
}

#[cfg(feature = "grid")] // the tracks take the calculation
#[test]
fn calc_mixing_percent_resolves_against_the_containing_block() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } \
         #w { width: calc(100% - 20px); margin-left: calc(5% - 10px) } \
         #p { font-size: 10px; padding-left: calc(10% + 1em) } \
         #g { display: grid; grid-template-columns: calc(50% - 50px) 1fr } \
         #i { display: block; width: calc(50% - 10px) } \
         </style>\
         <div id=w>w</div><div id=p>p</div>\
         <div id=g><div id=g1>a</div><div id=g2>b</div></div><input id=i>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = |id: &str| doc.box_of(doc.query(id).unwrap()).unwrap();
    assert_eq!(b("#w").w, 380.0);
    // a replaced element is a leaf: taffy resolves its calc() there
    // (`width` is its content box; the UA adds padding and a border)
    let i = doc.query("#i").unwrap();
    assert_eq!(
        doc.inner.borrow().layout.get(i).unwrap().content_box.w,
        190.0
    );
    assert_eq!(b("#w").x, 10.0);
    // 10% of 400 + 1em of 10px
    let p = doc.query("#p").unwrap();
    assert_eq!(
        doc.inner.borrow().layout.get(p).unwrap().content_box.x,
        50.0
    );
    assert_eq!(b("#g1").w, 150.0);
    assert_eq!(b("#g2").w, 250.0);
    // the basis follows the container
    doc.set_viewport(Size::new(600.0, 300.0));
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.query("#w").unwrap()).unwrap().w, 580.0);
}

#[cfg(feature = "grid")] // the tracks take the calculation
#[test]
fn min_max_clamp_mixing_percent_resolve_in_layout() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } \
         #a { width: min(100%, 300px) } \
         #b { font-size: 10px; width: clamp(10em, 50%, 250px) } \
         #c { width: calc(max(25%, 50px) + 1rem) } \
         #d { margin-left: max(10%, 30px); height: 5px } \
         #g { display: grid; grid-template-columns: min(50%, 120px) 1fr } \
         </style>\
         <div id=a>a</div><div id=b>b</div><div id=c>c</div><div id=d>d</div>\
         <div id=g><div id=g1>x</div><div id=g2>y</div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = |d: &Document, id: &str| d.box_of(d.query(id).unwrap()).unwrap();
    assert_eq!(b(&doc, "#a").w, 300.0);
    assert_eq!(b(&doc, "#b").w, 200.0);
    assert_eq!(b(&doc, "#c").w, 116.0);
    assert_eq!(b(&doc, "#d").x, 40.0);
    assert_eq!(b(&doc, "#g1").w, 120.0);

    // a narrower container flips which side wins
    doc.set_viewport(Size::new(160.0, 300.0));
    doc.pump(&mut mm);
    assert_eq!(b(&doc, "#a").w, 160.0);
    assert_eq!(b(&doc, "#b").w, 100.0, "clamp's 10em floor");
    assert_eq!(b(&doc, "#c").w, 66.0, "max's 50px + 16px");
    assert_eq!(b(&doc, "#d").x, 30.0);
    assert_eq!(b(&doc, "#g1").w, 80.0);

    // the expression lives in the element's own style
    let cs = doc.computed_style(doc.query("#a").unwrap()).unwrap();
    assert!(matches!(cs.width, rwg_css::values::LengthValue::Expr(_)));
    assert!(cs.calc_expr(cs.width).is_some());
}

#[test]
fn ua_sheet_is_shared_and_a_replaced_one_survives_loads() {
    let mut a = Document::new();
    let b = Document::new();
    assert!(Rc::ptr_eq(
        &a.inner.borrow().ua_sheet,
        &b.inner.borrow().ua_sheet
    ));

    a.set_viewport(Size::new(200.0, 100.0));
    a.set_user_agent_css("div { display: block; color: #00ff00 }");
    a.load_html("<div id=x>x</div>");
    a.add_author_css("#x { padding-left: 3px }");
    let mut mm = m();
    a.pump(&mut mm);
    let cs = a.computed_style(a.query("#x").unwrap()).unwrap();
    assert_eq!(cs.color, rwg_value::Color::rgb(0, 0xff, 0));
    assert_eq!(cs.padding.left, rwg_css::values::LengthValue::Dip(3.0));
    // the other document still has the built-in one
    assert!(Rc::ptr_eq(
        &b.inner.borrow().ua_sheet,
        &rwg_css::ua::shared_sheet_for(rwg_css::ua::Theme::Windows)
    ));
}

#[test]
fn host_css_functions_reach_sheets_and_inline_styles() {
    use rwg_css::functions::{
        CssEvalContext, CssEvaluator, CssExpectedType, CssFunction, CssFunctionCall,
    };
    use rwg_value::{Color, Value};
    struct Fixed(Value);
    impl CssFunction for Fixed {
        fn evaluate(
            &self,
            _: &CssFunctionCall,
            _: &mut CssEvaluator<'_>,
            _: CssExpectedType,
            _: &CssEvalContext,
        ) -> Result<Value, rwg_css::functions::CssFunctionError> {
            Ok(self.0.clone())
        }
    }
    let brand = Color::rgb(0x12, 0x34, 0x56);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.register_css_function("brand", Fixed(Value::Color(brand)))
        .unwrap();
    doc.register_css_function("gap", Fixed(Value::dip(14.0)))
        .unwrap();
    // a built-in can't be replaced
    assert!(
        doc.register_css_function("rgb", Fixed(Value::Null))
            .is_err()
    );
    doc.load_html(
        "<style>#a { color: brand(); width: max(gap(), 10px) }          #a { background-color: unknown-fn() }</style>         <div id=a style=\"padding-left: gap()\">x</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let cs = doc.computed_style(doc.query("#a").unwrap()).unwrap();
    assert_eq!(cs.color, brand);
    assert_eq!(cs.width, rwg_css::values::LengthValue::Dip(14.0));
    assert_eq!(cs.padding.left, rwg_css::values::LengthValue::Dip(14.0));
    assert_eq!(
        cs.background_color.a, 0,
        "an unknown function drops its declaration"
    );
    assert_eq!(doc.box_of(doc.query("#a").unwrap()).unwrap().w, 14.0 + 14.0);

    // registered after the page loaded: everything restyles
    let late = Color::rgb(0, 0x80, 0);
    doc.register_css_function("unknown-fn", Fixed(Value::Color(late)))
        .unwrap();
    doc.pump(&mut mm);
    let cs = doc.computed_style(doc.query("#a").unwrap()).unwrap();
    assert_eq!(cs.background_color, late);
    // and stay through a later sheet's stylist rebuild
    doc.add_author_css("#a { border-left: 1px solid brand() }");
    doc.pump(&mut mm);
    let cs = doc.computed_style(doc.query("#a").unwrap()).unwrap();
    assert_eq!(cs.color, brand);
    assert_eq!(cs.border_color.left, brand);
}

#[test]
fn identical_siblings_share_one_computed_style() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 400.0));
    doc.load_html(
        "<style>.i{color:#333;font-size:13px} .i b{font-weight:700}</style>\
         <ul><li class=i><b>a</b></li><li class=i><b>b</b></li>\
             <li class=i><b>c</b></li><li class=i><b>d</b></li></ul>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let lis: Vec<NodeId> = {
        let d = doc.inner.borrow();
        d.dom
            .descendants_iter(d.body())
            .filter(|&n| d.dom.node(n).as_element().is_some_and(|e| e.name == "li"))
            .collect()
    };
    assert_eq!(lis.len(), 4);
    let d = doc.inner.borrow();
    let s0 = d.styles.get(&lis[0]).unwrap();
    for li in &lis[1..] {
        assert!(
            Rc::ptr_eq(s0, d.styles.get(li).unwrap()),
            "identical <li> siblings did not share a computed style"
        );
    }
}

#[test]
fn positional_rules_block_sharing_only_inside_their_scope() {
    let mut doc = Document::new();
    doc.load_html(
        "<style>ol > li:nth-child(odd) {color:red} .owner li:first-child{color:blue}</style>\
         <main><ul><li>a</li><li>b</li></ul></main>\
         <ol><li>a</li><li>b</li></ol>",
    );
    doc.pump(&mut m());
    let lists = doc.query_all("li");
    let can_share = |doc: &Document, n| {
        let d = doc.inner.borrow();
        d.stylist.can_share_style("li", d.dom.cursor(n))
    };
    assert!(can_share(&doc, lists[1]));
    assert!(!can_share(&doc, lists[3]));
    let root = doc.query("main").unwrap();
    doc.set_attribute(root, "class", "owner");
    doc.pump(&mut m());
    assert!(!can_share(&doc, lists[1]));
    for pair in lists.as_chunks::<2>().0 {
        assert_ne!(
            doc.computed_style(pair[0]).unwrap().color,
            doc.computed_style(pair[1]).unwrap().color
        );
    }
}

#[test]
fn shared_descendants_match_a_full_cascade_after_mutations() {
    // The impossible selector turns off style sharing in the control
    // without changing any matching rule.
    fn page(control: bool, extra: &str) -> Document {
        let guard = if control {
            "[never]:nth-child(1){color:blue}"
        } else {
            ""
        };
        let mut doc = Document::new();
        doc.set_viewport(Size::new(420., 320.));
        doc.load_html(&format!(
            "<style>{guard} main {{color:#123}} main.hot {{color:#456}} \
             article b {{color:#345}} .selected b {{color:#789}} \
             article:focus-within span {{color:#321}} {extra}</style>\
             <main><article><b>a</b><span>one</span><b>x</b></article>\
             <article><b>b</b><span>two</span><b>y</b></article>\
             <article><b>c</b><span>three</span><b>z</b></article></main>"
        ));
        doc.pump(&mut m());
        doc
    }
    for selector in [
        "main > article b",
        "article:first-child > b",
        "article:nth-child(even) span",
        "article + article b",
        "article ~ article > span",
        "article:not(:last-child) b",
        "article b:first-of-type",
        "article span + b",
        "section b:nth-child(odd)",
        "article > b:nth-last-child(odd)",
    ] {
        let rule = format!("{selector} {{font-size:27px}}");
        let mut actual = page(false, &rule);
        let mut reference = page(true, &rule);
        for step in 0..5 {
            for doc in [&mut actual, &mut reference] {
                let root = doc.query("main").unwrap();
                let rows = doc.query_all("article");
                match step {
                    1 => doc.set_attribute(root, "class", "hot"),
                    2 => doc.set_attribute(rows[1], "class", "selected"),
                    3 => doc.remove_attribute(root, "class"),
                    4 => doc.remove_attribute(rows[1], "class"),
                    _ => {}
                }
                doc.pump(&mut m());
            }
            let subject = "main, article, b, span";
            let nodes = actual.query_all(subject);
            assert_eq!(nodes.len(), 13);
            let controls = reference.query_all(subject);
            assert_eq!(nodes.len(), controls.len());
            for (a, b) in nodes.into_iter().zip(controls) {
                assert_eq!(
                    actual.computed_style(a),
                    reference.computed_style(b),
                    "{selector}, step {step}, node {a:?}"
                );
                assert_eq!(actual.box_of(a), reference.box_of(b));
            }
        }
    }
}

#[test]
fn sharing_distinguishes_disabled_scopes_and_legend_placement() {
    let mut doc = Document::new();
    doc.load_html(
        "<style>input:disabled {font-size:32px} input{font-size:15px} \
         legend {height:20px;margin:0;padding:0} fieldset {padding:10px;border:2px solid}</style>\
         <section disabled><input></section><section disabled><input></section>\
         <fieldset disabled><legend><input></legend><legend><input></legend></fieldset>",
    );
    let scopes = doc.query_all("section");
    doc.set_disabled_scope(scopes[1], true);
    doc.pump(&mut m());
    let sizes: Vec<_> = doc
        .query_all("input")
        .into_iter()
        .map(|n| doc.computed_style(n).unwrap().font_size)
        .collect();
    assert_eq!(sizes, [15., 32., 15., 32.]);
    let legends = doc.query_all("legend");
    assert_ne!(
        doc.computed_style(legends[0]).unwrap().margin.top,
        doc.computed_style(legends[1]).unwrap().margin.top
    );
}

#[test]
fn nth_child_rule_disables_sharing_for_that_tag() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 400.0));
    doc.load_html(
        "<style>li:nth-child(2n){color:#777}</style>\
         <ul><li>a</li><li>b</li><li>c</li></ul>\
         <div><span>x</span><span>y</span></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let d = doc.inner.borrow();
    let by_tag = |t: &str| -> Vec<NodeId> {
        d.dom
            .descendants_iter(d.body())
            .filter(|&n| d.dom.node(n).as_element().is_some_and(|e| e.name == t))
            .collect()
    };
    // <li> sharing is off (nth-child) - sibling 1 and 3 differ from 2 anyway,
    // but 1 and 3 must NOT be forced to share either: each ran the cascade.
    let li = by_tag("li");
    assert!(!Rc::ptr_eq(
        d.styles.get(&li[0]).unwrap(),
        d.styles.get(&li[1]).unwrap()
    ));
    // <span> is untouched by the structural rule -> identical siblings share.
    let sp = by_tag("span");
    assert!(Rc::ptr_eq(
        d.styles.get(&sp[0]).unwrap(),
        d.styles.get(&sp[1]).unwrap()
    ));
}

#[test]
fn container_query_length_unit_settles_within_one_pump() {
    // ADR-0054: `cq*` units resolve against the container's box as of
    // the *previous* layout pass, which starts out empty -- but
    // `relayout`'s "did a container change" signal reuses the existing
    // bounded convergence loop (`pump_timed`'s `MAX_PUMP_PASSES`), so a
    // single top-level `pump()` call still settles to the right answer,
    // not one frame later.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.load_html(
        "<style>body{margin:0} \
         #box{container-type:inline-size; width:300px; height:50px} \
         #child{width:50cqw; height:10px}</style>\
         <div id=box><div id=child></div></div>",
    );
    let mut mm = m();
    assert!(doc.pump(&mut mm));
    let child = doc.query("#child").unwrap();
    assert_eq!(doc.box_of(child).unwrap().w, 150.0);
    // and it's already settled -- no more work queued for this frame.
    assert!(!doc.needs_pump());
}

#[cfg(feature = "grid")]
#[test]
fn identical_sibling_containers_can_have_different_sizes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(700., 300.));
    doc.load_html(
        "<style>main {display:grid;grid-template-columns:100px 300px} \
         section {container-type:inline-size} b {color:blue} \
         @container (min-width:200px) {b {color:red}}</style>\
         <main><section><b>x</b></section><section><b>y</b></section></main>",
    );
    doc.pump(&mut m());
    let children = doc.query_all("b");
    let colors = |doc: &Document| {
        children
            .iter()
            .map(|&id| doc.computed_style(id).unwrap().color)
            .collect::<Vec<_>>()
    };
    let red = rwg_value::Color::rgb(255, 0, 0);
    let blue = rwg_value::Color::rgb(0, 0, 255);
    assert_eq!(colors(&doc), [blue, red]);
    let grid = doc.query("main").unwrap();
    doc.set_attribute(grid, "style", "grid-template-columns:300px 100px");
    doc.pump(&mut m());
    assert_eq!(colors(&doc), [red, blue]);
}

#[test]
fn container_query_rule_gates_on_the_containers_width() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.load_html(
        "<style>body{margin:0} \
         #box{container-type:inline-size; width:150px; height:50px} \
         #child{color:blue} \
         @container (min-width: 400px) { #child{color:red} }\
         </style>\
         <div id=box><div id=child>x</div></div>",
    );
    let mut mm = m();
    assert!(doc.pump(&mut mm));
    let child = doc.query("#child").unwrap();
    assert_eq!(
        doc.computed_style(child).unwrap().color,
        rwg_value::Color::rgb(0, 0, 255),
        "150px container does not satisfy min-width: 400px"
    );

    // widen the container past the query's threshold and re-pump.
    let box_id = doc.query("#box").unwrap();
    doc.set_attribute(
        box_id,
        "style",
        "container-type:inline-size; width:500px; height:50px",
    );
    assert!(doc.pump(&mut mm));
    assert_eq!(
        doc.computed_style(child).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0),
        "500px container now satisfies min-width: 400px"
    );
}

// --- virtual element styles (ADR-0062) ------------------------------

fn virtual_doc() -> (Document, NodeId) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>lv{display:block;color:#010203} \
         lv gutter{color:#ff0000;background-color:#222222} \
         lv run.error{font-weight:bold;background-color:#330000} \
         lv run.error.loud{text-decoration:underline} \
         run{color:#00ff00} \
         body:window-inactive lv gutter{color:#808080} \
         @media (prefers-color-scheme: dark){lv run.error{background-color:#ff8080}}</style>\
         <lv id=v></lv><run id=real></run>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let v = doc.query("#v").unwrap();
    (doc, v)
}

#[test]
fn virtual_style_matches_author_rules_and_inherits_from_its_parent() {
    let (doc, v) = virtual_doc();
    let g = doc.virtual_style(v, "gutter", &[]).unwrap();
    assert_eq!(g.color, rwg_value::Color::rgb(0xff, 0, 0));
    assert_eq!(g.background_color, rwg_value::Color::rgb(0x22, 0x22, 0x22));

    // a plain `run` gets the global `run{}` rule; `.error` adds its own
    let plain = doc.virtual_style(v, "run", &[]).unwrap();
    assert_eq!(plain.color, rwg_value::Color::rgb(0, 0xff, 0));
    let err = doc.virtual_style(v, "run", &["error"]).unwrap();
    assert_eq!(err.background_color, rwg_value::Color::rgb(0x33, 0, 0));
    assert!(err.font_weight >= 700);
    assert_eq!(err.raw_get("text-decoration"), None);
    let loud = doc.virtual_style(v, "run", &["error", "loud"]).unwrap();
    assert_eq!(
        loud.raw_get("text-decoration"),
        Some("underline"),
        "compound class"
    );

    // an unmatched virtual child inherits `lv`'s colour like a real one
    let other = doc.virtual_style(v, "thing", &[]).unwrap();
    assert_eq!(other.color, rwg_value::Color::rgb(1, 2, 3));
    // cached: the same `Rc` until something restyles `lv`
    assert!(Rc::ptr_eq(
        &g,
        &doc.virtual_style(v, "gutter", &[]).unwrap()
    ));
    // the virtual tag doesn't leak onto the DOM: the real `<run>` only
    // gets the global rule
    let real = doc.computed_style(doc.query("#real").unwrap()).unwrap();
    assert_eq!(real.background_color.a, 0);
}

#[test]
fn virtual_style_refreshes_on_media_and_ancestor_state_changes() {
    let (mut doc, v) = virtual_doc();
    let mut mm = m();
    assert_eq!(
        doc.virtual_style(v, "run", &["error"])
            .unwrap()
            .background_color,
        rwg_value::Color::rgb(0x33, 0, 0)
    );
    doc.set_dark_mode(true);
    doc.pump(&mut mm);
    assert_eq!(
        doc.virtual_style(v, "run", &["error"])
            .unwrap()
            .background_color,
        rwg_value::Color::rgb(0xff, 0x80, 0x80),
        "media query re-evaluated"
    );

    assert_eq!(
        doc.virtual_style(v, "gutter", &[]).unwrap().color,
        rwg_value::Color::rgb(0xff, 0, 0)
    );
    doc.set_window_active(false); // state on <body>, an ancestor of `lv`
    doc.pump(&mut mm);
    assert_eq!(
        doc.virtual_style(v, "gutter", &[]).unwrap().color,
        rwg_value::Color::rgb(0x80, 0x80, 0x80),
        "subtree restyle from an ancestor drops the cached entry"
    );
}

// --- :root / html styles and UA variables (ADR-0073) ------------------------

#[test]
fn one_root_variable_sizes_both_checkbox_forms() {
    let size_of = |css: &str| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 400.0));
        doc.load_html(&format!(
            "<style>{css}</style><input type=checkbox id=i><button type=checkbox id=b>x</button>"
        ));
        let mut mm = m();
        doc.pump(&mut mm);
        let i = doc.computed_style(doc.query("#i").unwrap()).unwrap().width;
        let b = doc.query("#b").unwrap();
        let ind = doc.virtual_style(b, "indicator", &[]).unwrap().width;
        (i, ind)
    };
    let d = rwg_css::values::LengthValue::Dip;
    assert_eq!(size_of(""), (d(13.0), d(13.0)), "UA default");
    assert_eq!(
        size_of(":root { --rwg-check-size: 18px }"),
        (d(18.0), d(18.0)),
        "one author override sizes both forms"
    );
}

#[test]
fn html_and_root_rules_inherit_into_body() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>html { font-size: 20px; color: #123456 } :root { --gap: 7px }         #p { padding-left: var(--gap) }</style><p id=p>x</p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let p = doc.computed_style(doc.query("#p").unwrap()).unwrap();
    assert_eq!(p.font_size, 20.0);
    assert_eq!(p.color, rwg_value::Color::rgb(0x12, 0x34, 0x56));
    assert_eq!(p.padding.left, rwg_css::values::LengthValue::Dip(7.0));
}

#[test]
fn a_class_on_html_restyles_the_page() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html("<style>html.big { --w: 50px } #d { display:block; width: var(--w, 10px) }</style><div id=d></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let d = doc.query("#d").unwrap();
    assert_eq!(doc.box_of(d).unwrap().w, 10.0);
    let html = doc.dom().parent(doc.body()).unwrap();
    doc.set_attribute(html, "class", "big");
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(d).unwrap().w, 50.0);
}

#[test]
fn a_virtual_part_matches_selectors_as_a_lone_stateless_child_under_real_ancestors() {
    // ADR-0062: a virtual part has no id, no attribute but `class`, no state;
    // structural pseudo-classes see it as its parent's only child; its
    // ancestors are real elements matched normally. Each rule below sets a
    // different property, so one style shows which ones matched.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>\
         p#host[data-k] gutter.g { padding-left: 1px }\
         :root gutter { padding-top: 2px }\
         p:last-child gutter { padding-right: 3px }\
         p:nth-of-type(1) gutter { padding-bottom: 4px }\
         gutter:first-child:last-child:only-child { margin-left: 5px }\
         gutter:nth-child(1):only-of-type { margin-top: 6px }\
         gutter:empty { margin-right: 7px }\
         gutter[class~=g] { margin-bottom: 8px }\
         gutter#x, gutter:hover, gutter:root, gutter[data-k], x + gutter, x ~ gutter { color: #ff0000 }\
         gutter[class] { letter-spacing: 9px }\
         </style><p id=host data-k=1><x></x></p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let host = doc.query("#host").unwrap();
    let g = doc.virtual_style(host, "gutter", &["g"]).unwrap();
    let d = rwg_css::values::LengthValue::Dip;
    assert_eq!(
        g.padding.left,
        d(1.0),
        "real ancestor: id + attribute + type"
    );
    assert_eq!(g.padding.top, d(2.0), ":root ancestor");
    assert_eq!(g.padding.right, d(3.0), "ancestor :last-child");
    assert_eq!(g.padding.bottom, d(4.0), "ancestor :nth-of-type");
    assert_eq!(g.margin.left, d(5.0), "the part is its parent's only child");
    assert_eq!(g.margin.top, d(6.0));
    assert_eq!(g.margin.right, d(7.0), "and empty");
    assert_eq!(g.margin.bottom, d(8.0), "class is its one attribute");
    assert_eq!(g.inh().letter_spacing, 9.0);
    assert_ne!(
        g.color,
        rwg_value::Color::rgb(255, 0, 0),
        "no id, no state, not :root, no other attribute, no siblings"
    );
    // without classes it has no `class` attribute either
    let bare = doc.virtual_style(host, "gutter", &[]).unwrap();
    assert_eq!(bare.inh().letter_spacing, 0.0);
}

// --- currentcolor (ADR-0116) --------------------------------------------------

/// A border or outline without a colour is the text's; `currentcolor` works
/// in `color` (the parent's), `background-color`, `border-color` and its
/// sides, `outline-color`; a shorthand that omits the colour resets it to
/// `currentcolor`; an element that sets no outline allocates no rare block.
#[test]
fn currentcolor_and_the_default_border_colour() {
    let doc = transition_doc(
        "#b { color: red; border: 2px solid }          #c { color: blue; border: 1px solid; border-color: currentcolor green }          #d { color: red } #d span { color: blue; color: currentcolor }          #e { color: green; background-color: currentcolor }          #o { color: green; outline: 2px solid }          .x { color: blue; border-color: red } .x.y { border: 1px solid }          #p { color: rgb(0, 0, 200) }",
        "<div id=b>b</div><div id=c>c</div><div id=d><span id=s>s</span></div>         <div id=e>e</div><div id=o>o</div><div class='x y' id=x>x</div><div id=p>p</div>",
    );
    let cs = |id: &str| doc.computed_style(doc.query(id).unwrap()).unwrap();
    let (red, blue, green) = (
        rwg_value::Color::rgb(255, 0, 0),
        rwg_value::Color::rgb(0, 0, 255),
        rwg_value::Color::rgb(0, 128, 0),
    );
    assert_eq!(cs("#b").border_color.top, red, "no colour: the text's");
    let c = cs("#c").border_color;
    assert_eq!(
        (c.top, c.right, c.bottom, c.left),
        (blue, green, blue, green)
    );
    assert_eq!(cs("#s").color, red, "color: currentcolor is the parent's");
    assert_eq!(cs("#e").background_color, green);
    assert_eq!(cs("#o").outline_color(), green);
    assert_eq!(cs("#x").border_color.top, blue, "the shorthand resets it");
    let p = cs("#p");
    assert_eq!(
        p.border_color.top,
        rwg_value::Color::rgb(0, 0, 200),
        "follows color"
    );
    assert!(
        !p.rare.is_set(),
        "the default outline needs no rare block of its own"
    );
}

/// While `color` transitions, the `currentcolor` border follows it each
/// frame; a border colour with its own transition keeps it.
#[test]
fn currentcolor_follows_an_animating_color() {
    let mut doc = transition_doc(
        "#t { color: rgb(0, 0, 0); border: 1px solid; transition: color 100ms linear }          #t.r { color: rgb(200, 0, 0) }          #u { color: rgb(0, 0, 0); border: 1px solid; border-left-color: rgb(0, 0, 0);               transition: color 100ms linear, border-left-color 100ms linear }          #u.r { color: rgb(200, 0, 0); border-left-color: rgb(0, 200, 0) }",
        "<div id=t>t</div><div id=u>u</div>",
    );
    for id in ["#t", "#u"] {
        let n = doc.query(id).unwrap();
        doc.set_attribute(n, "class", "r");
    }
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    let bc = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap())
            .unwrap()
            .border_color
    };
    assert_eq!(bc(&doc, "#t").top, rwg_value::Color::rgb(100, 0, 0));
    assert_eq!(bc(&doc, "#u").top, rwg_value::Color::rgb(100, 0, 0));
    assert_eq!(
        bc(&doc, "#u").left,
        rwg_value::Color::rgb(0, 100, 0),
        "its own transition"
    );
}

// --- border-radius in % / em, per corner (ADR-0115) ---------------------------

/// `%` of the smaller side (a circle on a square), `em` at the element's
/// font size, the per-corner longhands, `calc()` mixing both, the
/// elliptical form's first radii; painted with them; transitioning a `%`.
#[test]
fn border_radius_takes_percent_em_and_corners() {
    let mut doc = transition_doc(
        "div { background-color: red; height: 40px }          #a { width: 40px; border-radius: 50% }          #b { width: 100px; border-radius: 50% }          #c { width: 40px; font-size: 10px; border-radius: 1em 2em }          #d { width: 40px; border-top-left-radius: 6px; border-bottom-right-radius: 25% }          #e { width: 40px; border-radius: calc(50% - 4px) }          #f { width: 40px; border-radius: 10px / 20px }          #g { width: 40px; border-radius: 0px; transition: border-radius 100ms linear }          #g.round { border-radius: 50% }",
        "<div id=a></div><div id=b></div><div id=c></div><div id=d></div>         <div id=e></div><div id=f></div><div id=g></div>",
    );
    let radii = |doc: &Document, id: &str| {
        let n = doc.query(id).unwrap();
        let b = doc.box_of(n).unwrap();
        let r = doc.computed_style(n).unwrap().corner_radii(b.w, b.h);
        [r.tl, r.tr, r.br, r.bl]
    };
    assert_eq!(radii(&doc, "#a"), [20.0; 4], "a circle");
    assert_eq!(radii(&doc, "#b"), [20.0; 4], "of the smaller side");
    assert_eq!(radii(&doc, "#c"), [10.0, 20.0, 10.0, 20.0]);
    assert_eq!(radii(&doc, "#d"), [6.0, 0.0, 10.0, 0.0]);
    assert_eq!(radii(&doc, "#e"), [16.0; 4]);
    assert_eq!(radii(&doc, "#f"), [10.0; 4], "the horizontal radii");

    // painted: the circle's fill carries its corners
    let a = doc.box_of(doc.query("#a").unwrap()).unwrap();
    let painted = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::FillRoundRect { rect, corners, .. } | DrawCmd::BackgroundRoundRect { rect, corners, .. }
            if *rect == a && corners.tl == 20.0)
    });
    assert!(painted, "a round fill for #a");

    let g = doc.query("#g").unwrap();
    doc.set_attribute(g, "class", "round");
    frame(&mut doc, 0.0);
    frame(&mut doc, 50.0);
    assert_eq!(radii(&doc, "#g"), [10.0; 4], "half-way to 50%");
    frame(&mut doc, 100.0);
    assert_eq!(radii(&doc, "#g"), [20.0; 4]);

    // the flag that lets paint skip the rare block follows the
    // percentages: px only, or back to 0%, and it's off
    let flag = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap())
            .unwrap()
            .radius_pct
    };
    assert!(!flag(&doc, "#c"), "em only");
    assert!(flag(&doc, "#a") && flag(&doc, "#e") && flag(&doc, "#g"));
    doc.set_attribute(g, "class", "");
    frame(&mut doc, 200.0);
    frame(&mut doc, 300.0);
    assert_eq!(radii(&doc, "#g"), [0.0; 4]);
    assert!(!flag(&doc, "#g"), "back to 0%");
}

// --- ID selectors and escapes (ADR-0125) --------------------------------------

/// `#123` isn't an ID selector (its rule is dropped), `#\31 23` is the ID
/// "123", `[id="123"]` still selects it, and `#123` stays a colour.
#[test]
fn numeric_ids_need_an_escape() {
    let doc = transition_doc(
        r#"#123 { color: red } #\31 23 { background-color: #0f0 }
           [id="123"] { padding: 3px } #x { color: #123 }"#,
        "<div id=123>a</div><div id=x>x</div>",
    );
    let cs = |sel: &str| doc.computed_style(doc.query(sel).unwrap()).unwrap();
    let n = cs("[id='123']");
    assert_ne!(
        n.color,
        rwg_value::Color::rgb(255, 0, 0),
        "#123 is no ID selector"
    );
    assert_eq!(
        n.background_color,
        rwg_value::Color::rgb(0, 255, 0),
        "the escape is"
    );
    assert_eq!(n.padding.top, rwg_css::values::LengthValue::Dip(3.0));
    assert_eq!(
        cs("#x").color,
        rwg_value::Color::rgb(0x11, 0x22, 0x33),
        "a hex colour"
    );
}

// --- CSS-wide keywords (ADR-0123) ---------------------------------------------

/// `inherit` / `initial` / `unset` on longhands and shorthands, `all:
/// unset`, a raw property, `font-size: inherit` feeding `em`, and `var()`
/// that comes to `inherit`.
#[test]
fn css_wide_keywords() {
    let doc = transition_doc(
        "#p { color: red; padding: 7px; border: 3px solid blue; display: flex;               transform: scale(2); font-size: 20px; --k: inherit }          #p > * { color: green; padding: 1px; display: block; font-size: 10px }          #a { padding: inherit; display: inherit; color: initial }          #b { border: inherit; transform: inherit; font-size: inherit; width: 2em }          #c { color: unset; padding: unset }          #d { all: unset }          #e { color: var(--k) }          #f { display: inline; display: revert }",
        "<div id=p><i id=a>a</i><i id=b>b</i><i id=c>c</i><i id=d>d</i>         <i id=e>e</i><i id=f>f</i></div>",
    );
    let cs = |id: &str| doc.computed_style(doc.query(id).unwrap()).unwrap();
    let (red, black) = (rwg_value::Color::rgb(255, 0, 0), rwg_value::Color::BLACK);
    let a = cs("#a");
    assert_eq!(
        a.padding.top,
        rwg_css::values::LengthValue::Dip(7.0),
        "inherit"
    );
    assert_eq!(
        a.display,
        rwg_css::properties::Display::Flex,
        "inherit, non-inherited"
    );
    assert_eq!(a.color, black, "initial");
    let b = cs("#b");
    assert_eq!(b.border_width.left, 3.0, "a shorthand's longhands");
    assert_eq!(b.border_color.top, rwg_value::Color::rgb(0, 0, 255));
    assert_eq!(b.raw_get("transform"), Some("scale(2)"), "a raw property");
    assert_eq!(b.font_size, 20.0);
    // 2em of the inherited 20px, plus the inherited 3px borders and 1px padding
    assert_eq!(doc.box_of(doc.query("#b").unwrap()).unwrap().w, 48.0);
    let c = cs("#c");
    assert_eq!(c.color, red, "unset on an inherited property: inherit");
    assert_eq!(
        c.padding.top,
        rwg_css::values::LengthValue::Dip(0.0),
        "unset otherwise: initial"
    );
    let d = cs("#d");
    assert_eq!(d.color, red, "all: unset inherits colour");
    assert_eq!(
        d.display,
        rwg_css::properties::Display::Inline,
        "and resets display"
    );
    assert_eq!(d.padding.top, rwg_css::values::LengthValue::Dip(0.0));
    assert_eq!(cs("#e").color, red, "var() that comes to inherit");
    assert_eq!(
        cs("#f").display,
        rwg_css::properties::Display::Inline,
        "revert acts as unset: display's initial is inline"
    );
}

#[test]
fn text_overflow_reacts_to_style_and_font_changes_without_editing_text() {
    let mut doc = transition_doc(
        "body {text-overflow:ellipsis}
         div {width:52px;min-width:0;white-space:nowrap;overflow:hidden;font-size:16px}
         .short {text-overflow:inherit} .reset {text-overflow:initial}
         .fits {text-overflow:ellipsis;font-size:10px}",
        "<div id=name>abcdefghij</div>",
    );
    let name = doc.query("#name").unwrap();
    for (class, cut) in [
        ("", false),
        ("short", true),
        ("reset", false),
        ("short", true),
        ("fits", false),
    ] {
        doc.set_attribute(name, "class", class);
        doc.pump(&mut m());
        assert_eq!(painted_text(&doc, "\u{2026}").is_some(), cut, "{class}");
        assert_eq!(doc.dom().text_content(name), "abcdefghij");
    }
}

// --- text-transform (ADR-0122) ------------------------------------------------

/// The painted text is transformed, inherited, and a class change that
/// switches it re-lays the text out (the runs' widths change).
#[test]
fn text_transform_changes_the_shown_text() {
    let mut doc = transition_doc(
        "#u { text-transform: uppercase } #l { text-transform: lowercase }          #c { text-transform: capitalize } #c.off { text-transform: none }",
        "<p id=u>Hello <b>world</b></p><p id=l>MIXED Case</p>         <p id=c>the quick-brown fox</p>",
    );
    let texts = |doc: &Document| -> Vec<String> {
        doc.display_list()
            .cmds()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Text { run, .. } => Some(run.text.to_string()),
                _ => None,
            })
            .collect()
    };
    let all = texts(&doc).join("|");
    assert!(
        all.contains("HELLO") && all.contains("WORLD"),
        "inherited into <b>: {all}"
    );
    assert!(all.contains("mixed case"), "{all}");
    assert!(all.contains("The Quick-brown Fox"), "{all}");

    let c = doc.query("#c").unwrap();
    doc.set_attribute(c, "class", "off");
    doc.pump(&mut m());
    let all = texts(&doc).join("|");
    assert!(
        all.contains("the quick-brown fox"),
        "back to the source: {all}"
    );
}

// --- font shorthand (ADR-0121) ------------------------------------------------

/// `font` computes: size, weight, style, line-height, family; through
/// `var()` and a mixed-unit `calc()` too; a later `font` resets what it
/// omits.
#[test]
fn font_shorthand_computes() {
    let doc = transition_doc(
        "body { font-size: 10px }          #a { font: italic bold 30px/1.5 Georgia, serif }          #b { --lh: 2; font: 2em/var(--lh) monospace }          #c { font: calc(1em + 2px) serif }          #d { font-weight: 800; font-style: italic; font: 12px serif }",
        "<p id=a>a</p><p id=b>b</p><p id=c>c</p><p id=d>d</p>",
    );
    let cs = |id: &str| doc.computed_style(doc.query(id).unwrap()).unwrap();
    let a = cs("#a");
    assert_eq!((a.font_size, a.font_weight), (30.0, 700));
    assert_eq!(a.font_style, rwg_css::properties::FontStyle::Italic);
    assert_eq!(a.line_height_px(), 45.0);
    assert!(a.font_family.contains("Georgia"));
    let b = cs("#b");
    assert_eq!(b.font_size, 20.0);
    assert_eq!(b.line_height_px(), 40.0, "var() in the line-height");
    assert_eq!(cs("#c").font_size, 12.0, "calc(1em + 2px)");
    let d = cs("#d");
    assert_eq!(d.font_weight, 400, "reset by the shorthand");
    assert_eq!(d.font_style, rwg_css::properties::FontStyle::Normal);
}

// --- :state(name) (ADR-0119) --------------------------------------------------

/// `:state(busy)` is the same named state as `:busy`; a malformed one
/// drops its rule.
#[test]
fn state_function_matches_the_named_state() {
    let mut doc = transition_doc(
        "#a:state(busy) { color: red } #b:busy { color: red }          #c:state() { color: red } #d:state(x y) { color: red }",
        "<div id=a>a</div><div id=b>b</div><div id=c>c</div><div id=d>d</div>",
    );
    let red = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap()).unwrap().color
            == rwg_value::Color::rgb(255, 0, 0)
    };
    assert!(!red(&doc, "#a"));
    for id in ["#a", "#b", "#c", "#d"] {
        let n = doc.query(id).unwrap();
        doc.set_state(n, State::custom("busy"), true);
        doc.set_state(n, State::custom("x"), true);
    }
    doc.pump(&mut m());
    assert!(red(&doc, "#a") && red(&doc, "#b"));
    assert!(!red(&doc, "#c") && !red(&doc, "#d"), "malformed: dropped");
    assert!(doc.query("div:state(busy)").is_some());
}

// --- <fieldset disabled> (ADR-0118) -------------------------------------------

/// The controls inside a `<fieldset disabled>` are `:disabled`, out of the
/// Tab order and inert - except inside its first `<legend>`; the
/// fieldset's attribute going away enables them again.
#[test]
fn a_disabled_fieldset_disables_its_controls() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<fieldset id=f disabled><legend><button id=lb>legend</button></legend>         <button id=b>b</button><input id=i><input type=checkbox id=c>         <legend><button id=l2>second legend</button></legend></fieldset>         <button id=ok>ok</button>",
    );
    doc.pump(&mut m());
    let dis = |doc: &Document, id: &str| doc.query(&format!("{id}:disabled")).is_some();
    for id in ["#b", "#i", "#c", "#l2", "#f"] {
        assert!(dis(&doc, id), "{id} disabled");
    }
    assert!(!dis(&doc, "#lb"), "the first legend's control isn't");
    assert!(doc.query("#ok:enabled").is_some());

    // Tab: the legend's button, then past the fieldset
    let mut order = Vec::new();
    for _ in 0..3 {
        doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
        doc.pump(&mut m());
        let f = doc
            .focused()
            .map(|n| doc.dom().get_attribute(n, "id").unwrap().to_string());
        order.push(f.unwrap_or_default());
    }
    assert_eq!(order[..2], ["lb", "ok"]);

    // a click doesn't tick the checkbox
    click(&mut doc, "#c");
    doc.pump(&mut m());
    assert!(doc.query("#c:checked").is_none(), "inert");
    // nor a plain disabled one, or a radio (they ignored `disabled` before)
    let mut d2 = Document::new();
    d2.set_viewport(Size::new(300.0, 200.0));
    d2.load_html("<input type=checkbox id=c disabled><input type=radio id=r disabled>");
    d2.pump(&mut m());
    click(&mut d2, "#c");
    click(&mut d2, "#r");
    d2.pump(&mut m());
    assert!(d2.query(":checked").is_none());

    let f = doc.query("#f").unwrap();
    doc.remove_attribute(f, "disabled");
    doc.pump(&mut m());
    assert!(!dis(&doc, "#b") && !dis(&doc, "#c"));
    click(&mut doc, "#c");
    doc.pump(&mut m());
    assert!(doc.query("#c:checked").is_some(), "enabled again");
}

// --- :read-only / :read-write (ADR-0117) --------------------------------------

/// A text field is `:read-write` unless it has `readonly`, is disabled, or
/// a host put it in the `readonly` state; every other element is
/// `:read-only`.
#[test]
fn read_only_and_read_write_follow_the_attribute() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<input id=t><input id=r readonly><input id=d disabled>         <input id=c type=checkbox><textarea id=a></textarea>         <input id=e type=email><div id=v>x</div>",
    );
    doc.pump(&mut m());
    let rw = |doc: &Document, id: &str| doc.query(&format!("{id}:read-write")).is_some();
    let ro = |doc: &Document, id: &str| doc.query(&format!("{id}:read-only")).is_some();
    for id in ["#t", "#a", "#e"] {
        assert!(rw(&doc, id) && !ro(&doc, id), "{id} is editable");
    }
    for id in ["#r", "#d", "#c", "#v"] {
        assert!(ro(&doc, id) && !rw(&doc, id), "{id} is read-only");
    }
    let t = doc.query("#t").unwrap();
    doc.set_attribute(t, "readonly", "");
    assert!(ro(&doc, "#t"), "readonly added");
    doc.remove_attribute(t, "readonly");
    doc.set_state(t, StateKind::ReadOnly, true);
    assert!(ro(&doc, "#t"), "a host's readonly state");
}

// --- media queries (ADR-0114) -------------------------------------------------

/// `em` widths, an unknown feature, the range syntax, and
/// `prefers-reduced-motion` following `set_reduced_motion`.
#[test]
fn media_queries_take_units_and_reduced_motion() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>@media (min-width: 40em) { #a { color: red } }          @media (max-width: 20em) { #b { color: red } }          @media (frobnicate: yes) { #c { color: red } }          @media (width < 400px) { #d { color: red } }          @media (prefers-reduced-motion: reduce) { #e { color: red } }</style>         <p id=a>a</p><p id=b>b</p><p id=c>c</p><p id=d>d</p><p id=e>e</p>",
    );
    doc.pump(&mut m());
    let red = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap()).unwrap().color
            == rwg_value::Color::rgb(255, 0, 0)
    };
    assert!(!red(&doc, "#a"), "640px > 300px");
    assert!(red(&doc, "#b"), "300px <= 320px");
    assert!(!red(&doc, "#c"), "unknown: false");
    assert!(red(&doc, "#d"), "range syntax");
    assert!(!red(&doc, "#e"));
    assert!(doc.set_reduced_motion(true));
    assert!(!doc.set_reduced_motion(true), "no change");
    doc.pump(&mut m());
    assert!(red(&doc, "#e"));
}

// --- :disabled from the attribute (ADR-0113) ----------------------------------

/// `<button disabled>` / `<select disabled>` / `<input disabled>` match
/// `:disabled` (the UA sheet's greyed look applies) and stop matching when
/// the attribute goes; `:enabled` speaks about form controls only.
#[test]
fn the_disabled_attribute_matches_disabled() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>:enabled { outline-width: 7px } div:disabled { color: red }</style>         <button id=b disabled>x</button><select id=s disabled></select>         <input id=i type=checkbox disabled><button id=on>y</button>         <div id=d disabled>z</div>",
    );
    doc.pump(&mut m());
    let bg = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap())
            .unwrap()
            .background_color
    };
    let grey = rwg_value::Color::rgb(0xef, 0xef, 0xef);
    assert_eq!(bg(&doc, "#b"), grey, "button:disabled from the UA sheet");
    assert_eq!(bg(&doc, "#s"), grey, "select:disabled");
    assert_eq!(bg(&doc, "#i"), grey, "input[type=checkbox]:disabled");
    assert_ne!(bg(&doc, "#on"), grey);
    assert!(doc.query("button:disabled").is_some());

    let outline = |doc: &Document, id: &str| {
        doc.computed_style(doc.query(id).unwrap())
            .unwrap()
            .rare()
            .outline_width
    };
    assert_eq!(outline(&doc, "#on"), 7.0, ":enabled on an enabled control");
    assert_ne!(outline(&doc, "#b"), 7.0, "not on a disabled one");
    assert_ne!(outline(&doc, "#d"), 7.0, "nor on a div");
    assert_ne!(
        doc.computed_style(doc.query("#d").unwrap()).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0),
        "a div's disabled attribute means nothing"
    );

    let b = doc.query("#b").unwrap();
    doc.remove_attribute(b, "disabled");
    doc.pump(&mut m());
    assert_ne!(bg(&doc, "#b"), grey, "enabled again");
    assert_eq!(outline(&doc, "#b"), 7.0);
}

/// `rem` is the root element's font size (ADR-0159): in layout lengths
/// (`width`), in lengths the cascade resolves (`text-indent`), and for
/// `<html>`'s own `font-size` the initial 16px; a change to the root's
/// size reaches every `rem`.
#[test]
fn rem_is_the_root_elements_font_size() {
    let mut doc = transition_doc(
        "html { font-size: 0.625rem } body { margin: 0 } \
         #a { width: 4rem; height: 1px; text-indent: 2rem }",
        "<div id=a>x</div>",
    );
    let a = doc.query("#a").unwrap();
    // 0.625rem of the initial 16px: 10px
    assert_eq!(doc.box_of(a).unwrap().w, 40.0);
    assert_eq!(doc.computed_style(a).unwrap().inh().text_indent, 20.0);
    // the root's size changes: every rem follows
    let html = doc
        .dom()
        .children(doc.document())
        .find(|&c| doc.dom().node(c).is_element())
        .unwrap();
    doc.set_attribute(html, "style", "font-size: 20px");
    frame(&mut doc, 0.0);
    assert_eq!(doc.box_of(a).unwrap().w, 80.0);
    assert_eq!(doc.computed_style(a).unwrap().inh().text_indent, 40.0);
}

// --- dark controls (ADR-0200) ------------------------------------------------

#[test]
fn a_page_that_takes_a_dark_scheme_gets_dark_controls() {
    let page = |scheme: &str| {
        format!(
            "<style>:root {{ {scheme} }}</style>\
             <input id=f><input type=checkbox id=c checked>\
             <button id=b>b</button><button role=default id=d>d</button>\
             <button type=checkbox id=k>k</button>"
        )
    };
    let bg = |doc: &Document, s: &str| {
        doc.computed_style(doc.query(s).unwrap())
            .unwrap()
            .background_color
    };
    let rgb = rwg_value::Color::rgb;

    // the system dark, the page silent: light, as in browsers
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.set_dark_mode(true);
    doc.load_html(&page(""));
    doc.pump(&mut m());
    assert_eq!(bg(&doc, "#f"), rgb(0xff, 0xff, 0xff));
    assert!(
        !doc.dom()
            .has_state(doc.query("html").unwrap(), StateKind::Dark)
    );

    // the page takes a dark scheme: dark controls, after the first pump
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.set_dark_mode(true);
    doc.load_html(&page("color-scheme: light dark"));
    doc.pump(&mut m());
    assert!(
        doc.dom()
            .has_state(doc.query("html").unwrap(), StateKind::Dark)
    );
    assert_eq!(bg(&doc, "body"), rgb(0x1e, 0x1e, 0x1e));
    assert_eq!(bg(&doc, "#f"), rgb(0x2b, 0x2b, 0x2b));
    assert_eq!(bg(&doc, "#c"), rgb(0x44, 0x93, 0xf8));
    assert_eq!(bg(&doc, "#b"), rgb(0x3a, 0x3a, 0x3a));
    assert_eq!(bg(&doc, "#d"), rgb(0x1f, 0x6f, 0xeb));
    assert_eq!(
        bg(&doc, "#k").a,
        0,
        "a container checkbox stays transparent"
    );

    // the system turns light: light again
    doc.set_dark_mode(false);
    doc.pump(&mut m());
    assert_eq!(bg(&doc, "#f"), rgb(0xff, 0xff, 0xff));
    assert!(!doc.dark_scheme());

    // `dark` alone is dark whatever the system, as CSS has it; the page
    // switching its scheme at run time switches too (the window's frame
    // follows `dark_scheme`)
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.set_dark_mode(false);
    doc.load_html(&page("color-scheme: dark"));
    doc.pump(&mut m());
    assert!(doc.dark_scheme());
    assert_eq!(bg(&doc, "#f"), rgb(0x2b, 0x2b, 0x2b));
    let html = doc.query("html").unwrap();
    doc.set_attribute(html, "style", "color-scheme: light");
    doc.pump(&mut m());
    assert!(!doc.dark_scheme());
    assert_eq!(bg(&doc, "#f"), rgb(0xff, 0xff, 0xff));
}

/// The longhands of `border`, `animation` and `transition`, and the
/// logical `border-inline-*` / `border-block-*` parts: each sets its own
/// side or list, `currentColor` follows `color`.
#[test]
fn border_animation_and_transition_longhands() {
    use rwg_css::animation::{AnimationDirection, FillMode};
    use rwg_css::properties::BorderStyle;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>#a { color: rgb(9, 8, 7);\
           border-top-width: 1px; border-right-width: 2px;\
           border-bottom-width: 3px; border-left-width: 4px;\
           border-top-style: solid; border-right-style: dashed;\
           border-bottom-style: dotted; border-left-style: double;\
           border-top-color: rgb(1, 0, 0); border-right-color: rgb(2, 0, 0);\
           border-bottom-color: rgb(3, 0, 0); border-left-color: currentColor;\
           border-top-left-radius: 1px; border-top-right-radius: 2px;\
           border-bottom-right-radius: 3px; border-bottom-left-radius: 4px;\
           animation-name: spin; animation-duration: 2s;\
           animation-timing-function: linear; animation-delay: -100ms;\
           animation-iteration-count: 3; animation-direction: alternate;\
           animation-fill-mode: both;\
           transition-property: opacity; transition-duration: 300ms;\
           transition-delay: 50ms; transition-timing-function: ease-in;\
           transition-behavior: allow-discrete }\
         #b { color: rgb(5, 5, 5); border-inline-width: 6px 7px;\
           border-block-style: dashed; border-inline-color: currentColor;\
           border-block-color: rgb(4, 0, 0) }\
         @keyframes spin { to { opacity: 0 } }</style>\
         <div id=a>a</div><div id=b>b</div>",
    );
    doc.pump(&mut m());
    let a = doc.computed_style(doc.query("#a").unwrap()).unwrap();
    let w = a.border_width;
    assert_eq!((w.top, w.right, w.bottom, w.left), (1.0, 2.0, 3.0, 4.0));
    let st = a.border_style;
    assert_eq!(
        (st.top, st.right, st.bottom, st.left),
        (
            BorderStyle::Solid,
            BorderStyle::Dashed,
            BorderStyle::Dotted,
            BorderStyle::Double
        )
    );
    let c = a.border_color;
    assert_eq!((c.top.r, c.right.r, c.bottom.r), (1, 2, 3));
    assert_eq!((c.left.r, c.left.g, c.left.b), (9, 8, 7), "currentColor");
    let r = a.border_radius;
    assert_eq!((r.tl, r.tr, r.br, r.bl), (1.0, 2.0, 3.0, 4.0));
    let an = a.animation().expect("an animation");
    assert_eq!(an.name.len(), 1);
    assert_eq!(an.name[0].as_deref(), Some("spin"));
    assert_eq!(an.duration, [2000.0]);
    assert_eq!(an.delay, [-100.0]);
    assert_eq!(an.iteration_count, [3.0]);
    assert_eq!(an.direction, [AnimationDirection::Alternate]);
    assert_eq!(an.fill_mode, [FillMode::Both]);
    assert_eq!(an.timing.len(), 1);
    let tr = a.transition().expect("a transition");
    assert_eq!(tr.property.len(), 1);
    assert_eq!(tr.duration, [300.0]);
    assert_eq!(tr.delay, [50.0]);
    assert_eq!(tr.timing.len(), 1);
    assert_eq!(tr.allow_discrete, [true]);

    let b = doc.computed_style(doc.query("#b").unwrap()).unwrap();
    let w = b.border_width;
    assert_eq!((w.left, w.right), (6.0, 7.0), "inline: start, end");
    let st = b.border_style;
    assert_eq!(
        (st.top, st.bottom),
        (BorderStyle::Dashed, BorderStyle::Dashed)
    );
    let c = b.border_color;
    assert_eq!((c.left.r, c.right.r), (5, 5), "currentColor");
    assert_eq!((c.top.r, c.bottom.r), (4, 4));
}

/// `#a`'s computed style under `css`.
fn style_with(css: &str) -> rwg_css::ComputedStyle {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(&format!(
        "<style>#a {{ {css} }}</style><div id=a style=\"display:block\">a</div>"
    ));
    doc.pump(&mut m());
    doc.computed_style(doc.query("#a").unwrap()).unwrap()
}

/// A value a property doesn't take is dropped, as CSS does: the earlier
/// declaration of it holds, and nothing else changes.
#[test]
fn an_invalid_value_leaves_the_earlier_one() {
    // `direction` and `unicode-bidi` are properties with `rtl` only
    let rtl: &[(&str, &str)] = if cfg!(feature = "rtl") {
        &[
            ("direction: rtl", "direction: up"),
            ("unicode-bidi: plaintext", "unicode-bidi: sideways"),
        ]
    } else {
        &[]
    };
    for &(good, bad) in rtl.iter().chain(&[
        ("box-sizing: border-box", "box-sizing: padding-box"),
        ("overflow: hidden scroll", "overflow: hidden scroll auto"),
        ("overflow-y: scroll-indicator", "overflow-y: sideways"),
        ("font-style: oblique", "font-style: slanted"),
        ("visibility: collapse", "visibility: gone"),
        ("pointer-events: none", "pointer-events: 3px"),
        ("scroll-behavior: smooth", "scroll-behavior: fast"),
        ("text-transform: capitalize", "text-transform: shout"),
        ("word-break: keep-all", "word-break: never"),
        ("caret-animation: manual", "caret-animation: sometimes"),
        ("position: sticky", "position: floating"),
        ("flex-direction: column-reverse", "flex-direction: diagonal"),
        ("flex-wrap: wrap-reverse", "flex-wrap: maybe"),
        #[cfg(feature = "grid")]
        (
            "grid-template-columns: repeat(2, 1fr)",
            "grid-template-columns: repeat(0, 1fr)",
        ),
        #[cfg(feature = "grid")]
        (
            "grid-template-columns: repeat(2, 1fr)",
            "grid-template-columns: repeat(2, )",
        ),
        #[cfg(feature = "grid")]
        (
            "grid-auto-flow: column dense",
            "grid-auto-flow: column sideways",
        ),
        ("align-content: space-around", "align-content: everywhere"),
        ("text-align: justify", "text-align: middle"),
        ("vertical-align: 10%", "vertical-align: upward"),
        ("white-space: pre-line", "white-space: squash"),
        ("line-height: 20px", "line-height: tall"),
        ("font-weight: lighter", "font-weight: heavy"),
        ("outline-color: currentColor", "outline-color: shiny"),
        ("border-top-width: 2px", "border-top-width: 10%"),
        ("color: rgb(1, 2, 3)", "no-such-property: inherit"),
    ]) {
        assert_eq!(
            style_with(&format!("{good}; {bad}")),
            style_with(good),
            "{bad}"
        );
    }
}

/// Shorthands and keywords mean their longhands: 2 and 3 values spread
/// to the four sides, `medium` / `thick` widths, `flow-root`, the font
/// weight keywords, a logical side, a flex basis.
#[test]
fn shorthands_and_keywords_mean_their_longhands() {
    let sides = |p: &str, t: &str, r: &str, b: &str, l: &str| {
        format!("{p}-top{t}; {p}-right{r}; {p}-bottom{b}; {p}-left{l}")
    };
    let c = |n: u8| format!(": rgb({n}, 0, 0)");
    for (short, long) in [
        (
            "border-color: rgb(1, 0, 0) rgb(2, 0, 0) rgb(3, 0, 0)".to_string(),
            sides(
                "border",
                &format!("-color{}", c(1)),
                &format!("-color{}", c(2)),
                &format!("-color{}", c(3)),
                &format!("-color{}", c(2)),
            ),
        ),
        (
            "border-color: rgb(1, 0, 0) rgb(2, 0, 0)".to_string(),
            sides(
                "border",
                &format!("-color{}", c(1)),
                &format!("-color{}", c(2)),
                &format!("-color{}", c(1)),
                &format!("-color{}", c(2)),
            ),
        ),
        (
            "border-style: dashed solid dotted".to_string(),
            sides(
                "border",
                "-style: dashed",
                "-style: solid",
                "-style: dotted",
                "-style: solid",
            ),
        ),
        (
            "border-style: dashed solid".to_string(),
            sides(
                "border",
                "-style: dashed",
                "-style: solid",
                "-style: dashed",
                "-style: solid",
            ),
        ),
        (
            "margin: 1px 2px 3px".to_string(),
            sides("margin", ": 1px", ": 2px", ": 3px", ": 2px"),
        ),
        (
            "border-radius: 1px 2px 3px".to_string(),
            "border-top-left-radius: 1px; border-top-right-radius: 2px;\
              border-bottom-right-radius: 3px; border-bottom-left-radius: 2px"
                .to_string(),
        ),
        (
            "border: thick solid".to_string(),
            "border-width: 5px; border-style: solid".to_string(),
        ),
        (
            "border: medium solid".to_string(),
            "border-width: 3px; border-style: solid".to_string(),
        ),
        (
            "outline: thick solid".to_string(),
            "outline-width: 5px; outline-style: solid".to_string(),
        ),
        (
            "outline: medium solid".to_string(),
            "outline-width: 3px; outline-style: solid".to_string(),
        ),
        (
            "display: flow-root".to_string(),
            "display: block".to_string(),
        ),
        (
            "font-weight: lighter".to_string(),
            "font-weight: 300".to_string(),
        ),
        (
            "font-weight: normal".to_string(),
            "font-weight: 400".to_string(),
        ),
        (
            "border-inline-start-width: 3px; border-inline-start-style: solid".to_string(),
            "border-left-width: 3px; border-left-style: solid".to_string(),
        ),
        (
            "flex: 2 3 10px".to_string(),
            "flex-grow: 2; flex-shrink: 3; flex-basis: 10px".to_string(),
        ),
    ] {
        assert_eq!(style_with(&short), style_with(&long), "{short}");
    }
}

/// A CSS-wide keyword on a border shorthand reaches each of its
/// longhands: `inherit` copies the parent's sides (a percentage radius
/// too), `initial` resets them.
#[test]
fn css_wide_keywords_on_border_shorthands() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>#p { border: 1px solid rgb(1, 0, 0); border-top: 3px dashed rgb(3, 0, 0);\
           border-left: 4px dotted rgb(4, 0, 0); border-radius: 10% 2px }\
         #w { border-width: inherit; border-style: inherit; border-color: inherit;\
           border-radius: inherit }\
         #b { border: inherit }\
         #s { border-top: inherit; border-right: inherit; border-bottom: inherit;\
           border-left: inherit }\
         #i { border: 5px solid red; border: initial }</style>\
         <div id=p><div id=w>w</div><div id=b>b</div><div id=s>s</div><div id=i>i</div></div>",
    );
    doc.pump(&mut m());
    let cs = |sel: &str| doc.computed_style(doc.query(sel).unwrap()).unwrap();
    let p = cs("#p");
    for sel in ["#w", "#b", "#s"] {
        let c = cs(sel);
        assert_eq!(c.border_width, p.border_width, "{sel}");
        assert_eq!(c.border_style, p.border_style, "{sel}");
        assert_eq!(c.border_color, p.border_color, "{sel}");
    }
    let w = cs("#w");
    assert_eq!(w.border_radius, p.border_radius);
    assert_eq!(w.rare().border_radius_pct, p.rare().border_radius_pct);
    let i = cs("#i");
    // initial: no style, so no width (a `none` side computes to 0)
    assert_eq!(i.border_style.top, rwg_css::properties::BorderStyle::None);
    assert_eq!(i.border_width.top, 0.0);
}

/// `getComputedStyle` of an element that isn't laid out (ADR-0163):
/// lengths as written, in each unit; a corner's radius in px, `%` or
/// both.
#[test]
fn computed_lengths_of_an_element_without_a_box() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>#n { display: none }\
          #a { width: 10vw; height: 5vh; min-width: 2vmin; max-width: 3vmax;\
              min-height: 4rem }\
         #b { width: 7cqw; height: 6cqh; min-width: 5cqi; min-height: 4cqb;\
              max-width: 3cqmin; max-height: 2cqmax }\
         #c { width: min-content; height: fit-content; max-width: max-content;\
              border-top-left-radius: 10%; border-top-right-radius: 4px;\
              border-bottom-right-radius: calc(10% + 4px) }</style>\
         <div id=n><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    doc.pump(&mut m());
    let v = |sel: &str, p: &str| doc.computed_value(doc.query(sel).unwrap(), p).unwrap();
    for (p, want) in [
        ("width", "10vw"),
        ("height", "5vh"),
        ("min-width", "2vmin"),
        ("max-width", "3vmax"),
        ("min-height", "4rem"),
    ] {
        assert_eq!(v("#a", p), want, "{p}");
    }
    for (p, want) in [
        ("width", "7cqw"),
        ("height", "6cqh"),
        ("min-width", "5cqi"),
        ("min-height", "4cqb"),
        ("max-width", "3cqmin"),
        ("max-height", "2cqmax"),
    ] {
        assert_eq!(v("#b", p), want, "{p}");
    }
    assert_eq!(v("#c", "width"), "min-content");
    assert_eq!(v("#c", "height"), "fit-content");
    assert_eq!(v("#c", "max-width"), "max-content");
    let r = v("#c", "border-radius");
    assert!(
        r.contains("10%") && r.contains("4px") && r.contains("calc(10% + 4px)"),
        "{r}"
    );
}

// --- system colours (ADR-0257) --------------------------------------------------

/// `AccentColor` and friends - `sys-color()` - are the theme's defaults
/// until the host gives its own; a dark page takes the host's dark set;
/// they work inside `color-mix()`, and a word that only looks like one
/// (`animation-name: highlight`) stays a word.
#[test]
fn system_colors_are_the_hosts() {
    use rwg_css::system_colors::SystemColors;
    let page = |scheme: &str| {
        format!(
            "<style>:root {{ {scheme} }}\
             #a {{ background-color: AccentColor; color: highlighttext }}\
             #v {{ background-color: sys-color(AccentColor) }}\
             #m {{ background-color: color-mix(in srgb, AccentColor 50%, transparent) }}\
             @keyframes highlight {{ from {{ opacity: 0 }} to {{ opacity: 1 }} }}\
             #n {{ animation-name: highlight; animation-duration: 1s }}</style>\
             <div id=a>a</div><div id=v>v</div><div id=m>m</div><div id=n>n</div>"
        )
    };
    let style = |doc: &Document, s: &str| doc.computed_style(doc.query(s).unwrap()).unwrap();
    let rgb = rwg_value::Color::rgb;

    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(&page(""));
    doc.pump(&mut m());
    let theme = style(&doc, "#v").background_color;
    assert_eq!(
        Some(theme),
        rwg_css::ua::default_system_colors_for(rwg_css::ua::Theme::Windows, false).accent_color,
        "the theme's default"
    );
    assert_eq!(style(&doc, "#a").background_color, theme);
    let name = style(&doc, "#n")
        .animation()
        .and_then(|a| a.name.first().cloned().flatten())
        .map(|n| n.to_string());
    assert_eq!(name.as_deref(), Some("highlight"));

    let purple = rgb(0x95, 0x3d, 0x96);
    let light = SystemColors {
        accent_color: Some(purple),
        highlight_text: Some(rgb(1, 2, 3)),
        ..Default::default()
    };
    let dark = SystemColors {
        accent_color: Some(rgb(0xa5, 0x50, 0xa7)),
        ..Default::default()
    };
    doc.set_system_colors(&light, &dark);
    doc.pump(&mut m());
    assert_eq!(style(&doc, "#a").background_color, purple);
    assert_eq!(style(&doc, "#a").color, rgb(1, 2, 3));
    let half = style(&doc, "#m").background_color;
    assert!((half.a as i32 - 128).abs() <= 1, "{half:?}");
    assert_eq!((half.r, half.g, half.b), (purple.r, purple.g, purple.b));

    // a dark page: the dark set
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.set_dark_mode(true);
    doc.set_system_colors(&light, &dark);
    doc.load_html(&page("color-scheme: light dark"));
    doc.pump(&mut m());
    doc.pump(&mut m());
    assert_eq!(style(&doc, "#a").background_color, rgb(0xa5, 0x50, 0xa7));
}

// --- UA themes (ADR-0256) -------------------------------------------------------

#[test]
fn keyboard_focus_rings_are_for_buttons_inputs_selects_and_links() {
    use rwg_css::{properties::BorderStyle, ua::Theme};

    for theme in [Theme::Windows, Theme::Mac] {
        for dark in [false, true] {
            let mut doc = Document::new();
            doc.set_ua_theme(theme);
            doc.set_dark_mode(dark);
            doc.load_html(
                "<button>Go</button><button type=split>More</button>
                 <button type=radio>A</button><button type=checkbox>B</button>
                 <input type=text><input type=password><input type=checkbox><input type=radio>
                 <select><option>One</option></select><a href='#'>Link</a>
                 <a tabindex=0>Anchor</a><div tabindex=0>Custom</div><textarea></textarea>",
            );
            doc.pump(&mut m());
            for (selector, expected) in [
                ("button, input, select, a[href]", BorderStyle::Solid),
                ("a[tabindex], div[tabindex], textarea", BorderStyle::None),
            ] {
                for id in doc.query_all(selector) {
                    doc.set_focus(Some(id), true);
                    doc.pump(&mut m());
                    assert_eq!(doc.focused(), Some(id));
                    assert_eq!(
                        doc.computed_style(id).unwrap().rare().outline_style,
                        expected,
                        "{theme:?}, dark={dark}, {selector}, {id:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn keyboard_focus_highlights_a_splitter_like_hover_without_an_outline() {
    use rwg_css::{properties::BorderStyle, ua::Theme};

    for theme in [Theme::Windows, Theme::Mac] {
        for dark in [false, true] {
            let mut doc = Document::new();
            doc.set_ua_theme(theme);
            doc.set_dark_mode(dark);
            doc.set_viewport(Size::new(400., 200.));
            doc.load_html(
                "<frameset cols='*, *'><div>left</div><splitter><button>right</button></frameset>",
            );
            doc.pump(&mut m());
            let grip = doc.query("splitter").unwrap();
            let style = |doc: &Document| doc.computed_style(grip).unwrap();
            let idle = style(&doc).background_color;
            doc.set_state(grip, StateKind::Hover, true);
            doc.pump(&mut m());
            let hover = style(&doc).background_color;
            assert_ne!(hover, idle, "{theme:?}, dark={dark}");
            doc.set_state(grip, StateKind::Hover, false);
            doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
            doc.pump(&mut m());
            assert_eq!(doc.focused(), Some(grip));
            assert_eq!(
                style(&doc).background_color,
                hover,
                "{theme:?}, dark={dark}"
            );
            assert_eq!(style(&doc).rare().outline_style, BorderStyle::None);

            let button = doc.query("button").unwrap();
            doc.set_focus(Some(button), true);
            doc.pump(&mut m());
            assert_eq!(style(&doc).background_color, idle);
            assert_eq!(
                doc.computed_style(button).unwrap().rare().outline_style,
                BorderStyle::Solid
            );
        }
    }
}

/// Every theme's sheets - light and dark - parse with nothing dropped.
#[test]
fn every_ua_theme_parses_cleanly() {
    use rwg_css::ua::Theme;
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    for theme in [Theme::Windows, Theme::Mac] {
        assert!(theme.available(), "the tests build every theme");
        let sink = Arc::new(Recording::default());
        let diagnostics = Diagnostics::new(sink.clone());
        let light = rwg_css::ua::shared_sheet_for(theme);
        let dark = rwg_css::ua::shared_dark_sheet_for(theme);
        assert!(light.rules.len() > 50 && dark.rules.len() > 10, "{theme:?}");
        let (src, dark_src) = match theme {
            Theme::Windows => (
                include_str!("../../../rwg-css/src/ua/win.css"),
                include_str!("../../../rwg-css/src/ua/win-dark.css"),
            ),
            Theme::Mac => (
                include_str!("../../../rwg-css/src/ua/mac.css"),
                include_str!("../../../rwg-css/src/ua/mac-dark.css"),
            ),
        };
        rwg_css::parser::Stylesheet::parse_with_diagnostics(src, &diagnostics);
        rwg_css::parser::Stylesheet::parse_with_diagnostics(dark_src, &diagnostics);
        assert!(
            sink.0.lock().unwrap().is_empty(),
            "{theme:?}: {:?}",
            sink.0.lock().unwrap()
        );
    }
}

/// The root supplies the system face to page text and controls in both
/// themes; author root rules propagate while code keeps its monospace face.
#[test]
fn ua_system_font_inherits_and_an_author_root_override_reaches_controls() {
    use rwg_css::ua::Theme;
    for theme in [Theme::Windows, Theme::Mac] {
        for dark in [false, true] {
            let mut doc = Document::new();
            doc.set_ua_theme(theme);
            doc.set_dark_mode(dark);
            doc.load_html(
                "<p>Text</p><button>OK</button><input><textarea>Text</textarea>\
                 <select><option>Choice</option></select><code>Code</code>",
            );
            doc.pump(&mut m());
            let inherited = ["html", "body", "p", "button", "input", "textarea", "select"];
            for family in ["system-ui", "Georgia, serif"] {
                for selector in inherited {
                    let cs = doc.computed_style(doc.query(selector).unwrap()).unwrap();
                    assert_eq!(cs.font_family, family, "{theme:?}, dark={dark}, {selector}");
                }
                let code = doc.computed_style(doc.query("code").unwrap()).unwrap();
                assert!(code.font_family.starts_with("ui-monospace"));
                if family == "system-ui" {
                    doc.add_author_css("html { font-family: Georgia, serif }");
                    doc.pump(&mut m());
                }
            }
        }
    }
}

/// The macOS theme: AppKit's type size, push buttons, text fields with a
/// ring at any focus, a pop-up button's accent `arrow` part; the default
/// button and the arrow follow the host's accent; a dark page gets the
/// dark controls.
#[test]
fn the_mac_theme_is_appkits() {
    use rwg_css::ua::Theme;
    let page = |scheme: &str| {
        format!(
            "<style>:root {{ {scheme} }}</style>\
             <button id=b>b</button><button role=default id=d>d</button>\
             <input id=f><input type=checkbox id=c checked>\
             <select id=s><option>A</option></select>"
        )
    };
    let style = |doc: &Document, s: &str| doc.computed_style(doc.query(s).unwrap()).unwrap();
    let rgb = rwg_value::Color::rgb;
    let mut doc = Document::new();
    doc.set_ua_theme(Theme::Mac);
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(&page(""));
    doc.pump(&mut m());

    assert_eq!(style(&doc, "html").font_size, 13.0);
    let b = style(&doc, "#b");
    assert_eq!(b.background_color, rgb(0xff, 0xff, 0xff));
    assert_eq!(b.corner_radii(60.0, 20.0).tl, 6.0);
    let accent = rgb(0x00, 0x7a, 0xff);
    assert_eq!(style(&doc, "#d").background_color, accent);
    assert_eq!(style(&doc, "#c").background_color, accent);
    let s = doc.query("#s").unwrap();
    let arrow = doc.virtual_style(s, "arrow", &[]).unwrap();
    assert_eq!(arrow.width, rwg_css::values::LengthValue::Dip(16.0));
    assert_eq!(arrow.background_color, accent);
    assert!(
        arrow
            .raw()
            .iter()
            .any(|(k, v)| k == "arrow-shape" && v == "updown")
    );

    // a text field rings at a mouse focus too
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), false);
    doc.pump(&mut m());
    assert_eq!(style(&doc, "#f").rare().outline_width, 3.0);

    // the user's accent
    let purple = rgb(0x95, 0x3d, 0x96);
    let colors = rwg_css::system_colors::SystemColors {
        accent_color: Some(purple),
        ..Default::default()
    };
    assert!(doc.set_system_colors(&colors, &colors));
    doc.pump(&mut m());
    assert_eq!(style(&doc, "#d").background_color, purple);
    assert_eq!(
        doc.virtual_style(s, "arrow", &[]).unwrap().background_color,
        purple
    );

    // a dark page: translucent white controls
    let mut doc = Document::new();
    doc.set_ua_theme(Theme::Mac);
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.set_dark_mode(true);
    doc.load_html(&page("color-scheme: light dark"));
    doc.pump(&mut m());
    doc.pump(&mut m());
    let b = style(&doc, "#b").background_color;
    assert_eq!((b.r, b.g, b.b), (0xff, 0xff, 0xff));
    assert_eq!(b.a, 0x40, "{b:?}");
}

/// A control's text is the theme's, not the page's: a dark page that
/// declares no `color-scheme` keeps light controls, and their text dark on
/// them, as browsers' `color: ButtonText` / `FieldText` do.
#[test]
fn controls_take_their_text_colour_from_the_theme() {
    use rwg_css::ua::Theme;
    for theme in [Theme::Windows, Theme::Mac] {
        let mut doc = Document::new();
        doc.set_ua_theme(theme);
        doc.set_viewport(Size::new(400.0, 200.0));
        doc.load_html(
            "<style>body { background: #111; color: #eee }</style>\
             <button id=b>b</button><input type=button id=i value=i>\
             <input id=f><textarea id=t></textarea>\
             <select id=s><option>A</option></select>",
        );
        doc.pump(&mut m());
        for id in ["#b", "#i", "#f", "#t", "#s"] {
            let c = doc.computed_style(doc.query(id).unwrap()).unwrap().color;
            assert!(
                c.r < 0x40 && c.g < 0x40 && c.b < 0x40,
                "{theme:?} {id}: {c:?}"
            );
        }
    }
}

/// A system colour in a shorthand that tries a length first (`outline:
/// 3px solid sys-color(focusring)`, the Mac theme's focused field) is the
/// colour, with nothing reported: `sys-color()` probed as a length is just
/// not a length (ADR-0257).
#[test]
fn a_system_colour_in_a_shorthand_reports_nothing() {
    use rwg_css::ua::Theme;
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();
    doc.set_ua_theme(Theme::Mac);
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>#b { border: 2px solid ButtonBorder; column-rule: 1px solid Highlight }</style>\
         <input id=f autofocus><div id=b>b</div>",
    );
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), false);
    doc.pump(&mut m());

    let style = |s: &str| doc.computed_style(doc.query(s).unwrap()).unwrap();
    let ring = style("#f");
    assert_eq!(ring.rare().outline_width, 3.0);
    assert_ne!(ring.rare().outline_color.a, 0);
    assert_eq!(style("#b").border_width.top, 2.0);
    let recorded = sink.0.lock().unwrap();
    assert!(recorded.is_empty(), "{recorded:?}");
}
