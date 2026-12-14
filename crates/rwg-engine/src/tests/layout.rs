//! Engine tests: layout and paint: flow, flex and grid, sticky and fixed boxes, markers, framesets.

use super::*;

/// `scrollbar-gutter` (ADR-0088) on elements: `stable` reserves the
/// vertical gutter without overflow, `both-edges` the same on the left;
/// `auto` reserves nothing until it overflows.
#[test]
fn scrollbar_gutter_on_an_element() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } \
         div { width: 200px; height: 50px; overflow: auto; scrollbar-width: 10px; \
               scrollbar-margin: 0 } \
         #s { scrollbar-gutter: stable } #b { scrollbar-gutter: stable both-edges } \
         #v { overflow: visible; scrollbar-gutter: stable } \
         </style><div id=a>a</div><div id=s>s</div><div id=b>b</div><div id=v>v</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let cb = |id: &str| {
        let n = doc.query(id).unwrap();
        doc.inner.borrow().layout.get(n).unwrap().content_box
    };
    assert_eq!(cb("#a").w, 200.0, "auto: no room until it overflows");
    // the room is the bar plus its margins
    let g = 200.0 - cb("#s").w;
    assert!(g >= 10.0, "stable: room always ({g})");
    assert_eq!((cb("#b").w, cb("#b").x), (200.0 - 2.0 * g, g), "both edges");
    // both gutters come out of the content: the box keeps its 200px
    assert_eq!(doc.box_of(doc.query("#b").unwrap()).unwrap().w, 200.0);
    assert_eq!(cb("#v").w, 200.0, "no scrollbar to make room for");
}

/// Elements' `predict` ends like `auto` either way; `overlay` takes no room
/// even when the content overflows (or with `overflow: scroll`), and its
/// bar is there and takes the pointer (ADR-0088).
#[test]
fn scrollbar_gutter_predict_and_overlay_on_elements() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(
        "<style>body { margin: 0 } \
         .box { width: 200px; height: 50px; overflow: auto; scrollbar-width: 10px } \
         .tall { height: 500px } \
         #pf, #pt { scrollbar-gutter: predict } \
         #o, #os { scrollbar-gutter: overlay } #os { overflow: scroll } \
         </style>\
         <div class=box id=af>a</div>\
         <div class=box id=at><div class=tall></div></div>\
         <div class=box id=pf>p</div>\
         <div class=box id=pt><div class=tall></div></div>\
         <div class=box id=o><div class=tall></div></div>\
         <div class=box id=os>s</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let cb = |id: &str| {
        let n = doc.query(id).unwrap();
        doc.inner.borrow().layout.get(n).unwrap().content_box.w
    };
    assert_eq!(cb("#pf"), cb("#af"), "predict, fits: like auto");
    assert_eq!(cb("#pt"), cb("#at"), "predict, overflows: like auto");
    assert!(cb("#at") < 200.0, "auto reserves once it overflows");
    assert_eq!(cb("#o"), 200.0, "overlay: no room though it overflows");
    assert_eq!(
        cb("#os"),
        200.0,
        "overlay: none for overflow: scroll either"
    );

    // the overlay bar is there, inside the box; it takes the pointer once
    // a scroll shows it (ADR-0100)
    let o = doc.query("#o").unwrap();
    let r = doc.box_of(o).unwrap();
    let g = doc.scrollbar_geom(o).expect("an overlay bar");
    assert!(
        g.v_thumb.right() <= r.right() && g.v_thumb.x > r.x + 150.0,
        "{g:?}"
    );
    let p = Point::new(g.v_thumb.x + g.v_thumb.w / 2.0, g.v_thumb.y + 2.0);
    assert!(doc.scrollbar_at(p).is_none(), "hidden until a scroll");
    doc.scroll_by(o, 0.0, 1.0);
    doc.pump(&mut mm);
    let g = doc.scrollbar_geom(o).unwrap();
    let p = Point::new(g.v_thumb.x + g.v_thumb.w / 2.0, g.v_thumb.y + 2.0);
    assert!(doc.scrollbar_at(p).is_some_and(|part| part.node == o));
}

/// The page's `scrollbar-gutter` comes from `<html>`, else `<body>`:
/// `stable` reserves the gutter on a page that fits, `both-edges` moves the
/// content over, `overlay` reserves nothing on a page that overflows, and
/// `predict` ends like `auto` (ADR-0088).
#[test]
fn scrollbar_gutter_on_the_page() {
    let run = |css: &str, tall: bool| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        let h = if tall { 2000 } else { 50 };
        doc.load_html(&format!(
            "<style>body {{ margin: 0; scrollbar-width: 12px }} {css} \
             #x {{ height: {h}px }}</style><div id=x>x</div>"
        ));
        let mut mm = m();
        doc.pump(&mut mm);
        let x = doc.box_of(doc.query("#x").unwrap()).unwrap();
        let sb = doc.inner.borrow().page_sb;
        (sb, x.x, x.w)
    };
    // the room is the bar plus its margins
    let g = run("", true).0;
    assert!(g >= 12.0);
    assert_eq!(run("", false), (0.0, 0.0, 400.0));
    assert_eq!(run("", true), (g, 0.0, 400.0 - g));
    assert_eq!(
        run("html { scrollbar-gutter: stable }", false),
        (g, 0.0, 400.0 - g)
    );
    assert_eq!(
        run("body { scrollbar-gutter: stable }", false),
        (g, 0.0, 400.0 - g)
    );
    assert_eq!(
        run("html { scrollbar-gutter: stable both-edges }", false),
        (g, g, 400.0 - 2.0 * g)
    );
    assert_eq!(
        run("html { scrollbar-gutter: overlay }", true),
        (0.0, 0.0, 400.0)
    );
    for tall in [false, true] {
        assert_eq!(
            run("html { scrollbar-gutter: predict }", tall),
            run("", tall),
            "predict ends like auto (tall: {tall})"
        );
    }
    // <html> wins over <body>
    assert_eq!(
        run(
            "html { scrollbar-gutter: overlay } body { scrollbar-gutter: stable }",
            true
        ),
        (0.0, 0.0, 400.0)
    );
}

#[test]
fn load_layout_paint_roundtrip() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>#box{width:100px;height:40px;background-color:#3366cc}</style>\
         <div id=box>hi</div>",
    );
    let mut mm = m();
    assert!(doc.pump(&mut mm));
    assert!(doc.display_list().iter().any(|c| matches!(c,
        DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == rwg_value::Color::rgb(0x33,0x66,0xcc))));
    assert!(!doc.pump(&mut mm));
}

#[test]
fn system_light_and_dark_are_explicit_theme_overrides() {
    // ADR-0058 follow-up: bare `type=system` tracks the OS theme
    // (`ThemePreference::Auto`, resolved by the Win32 host); the
    // `-light`/`-dark` spellings force a choice regardless of it.
    let mut doc = Document::new();
    doc.load_html("<title type=system-light><span>x</span></title>");
    assert_eq!(
        doc.title_chrome_mode(),
        Some(TitleChromeMode::System(ThemePreference::Light))
    );

    doc.load_html("<title type=system-dark><span>x</span></title>");
    assert_eq!(
        doc.title_chrome_mode(),
        Some(TitleChromeMode::System(ThemePreference::Dark))
    );

    // an unrecognized `type` value falls back to `Custom`, same as
    // omitting it entirely - a typo shouldn't silently claim native
    // buttons the author never asked for.
    doc.load_html("<title type=sytsem-dark><span>x</span></title>");
    assert_eq!(doc.title_chrome_mode(), Some(TitleChromeMode::Custom));
}

#[test]
fn shrink_to_fit_text_is_painted_on_as_many_lines_as_its_box_holds() {
    // A flex item sized to its text gets the text's max-content width
    // (CrudeText: 7 chars x 5.2px = 36.4px), then taffy rounds the box to
    // 36px. The paint pass used to re-wrap at the rounded width and draw
    // "bbb" on a second line the one-line box had no room for (found
    // live: a tooltip whose text wrapped and then showed a scrollbar).
    // Widths with a fraction >= .5 round up and never showed it.
    for text in ["aaa bbb", "aaa bbbb", "aaa bb"] {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(300.0, 100.0));
        doc.load_html(&format!(
            "<style>body{{margin:0;display:flex;align-items:flex-start}} \
             #t{{font-size:10px;line-height:12px}}</style><div id=t>{text}</div>"
        ));
        let mut mm = m();
        doc.pump(&mut mm);
        let lines: Vec<f32> = doc
            .display_list()
            .cmds()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::Text { origin, run }
                    if run.text.contains('a') || run.text.contains('b') =>
                {
                    Some(origin.y)
                }
                _ => None,
            })
            .collect();
        let first = lines[0];
        assert!(
            lines.iter().all(|&y| y == first),
            "{text:?}: painted on one line, got rows at {lines:?}"
        );
        let h = doc.box_of(doc.query("#t").unwrap()).unwrap().h;
        assert_eq!(h, 12.0, "{text:?}: a one-line box");
    }
}

#[test]
fn page_gutter_is_reserved_only_when_the_content_exceeds_the_viewport() {
    // Internal overflow that still fits - a 12px-tall box whose 16px
    // text line box spills out of it - used to reserve the 14px page
    // gutter anyway (`scroll_height() > 0`), laying everything out 14px
    // narrower with no bar drawn.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<style>body{margin:0 10px} #a{height:12px;font-size:16px}</style>\
         <div id=a>text</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.body()).unwrap().w, 280.0, "no gutter");
    assert!(doc.scrollbar_geom(doc.document()).is_none());

    // real overflow past the viewport still reserves it
    doc.load_html("<style>body{margin:0 10px} #a{height:400px}</style><div id=a>text</div>");
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.body()).unwrap().w, 266.0, "14px gutter");
    assert!(doc.scrollbar_geom(doc.document()).is_some());
}

#[test]
fn a_flex_or_grid_body_fills_the_viewport_width_like_a_block_one() {
    // taffy stretches only a block root; `body { display: flex }` used to
    // shrink to its content's width (found live: examples/logview's
    // toolbar + log view rendered at the toolbar's max-content width).
    let widths = |margin: &str| -> Vec<(f32, f32)> {
        ["block", "flex", "grid"]
            .iter()
            .map(|display| {
                let mut doc = Document::new();
                doc.set_viewport(Size::new(300.0, 100.0));
                doc.load_html(&format!(
                    "<style>body{{margin:{margin};display:{display};flex-direction:column}} \
                     #a{{height:20px}}</style><div id=a></div>"
                ));
                let mut mm = m();
                doc.pump(&mut mm);
                let body = doc.box_of(doc.body()).unwrap().w;
                let a = doc.box_of(doc.query("#a").unwrap()).unwrap().w;
                (body, a)
            })
            .collect()
    };
    // (the grid's own auto track doesn't stretch its item - a grid
    // detail, not the root's; only the body width is compared there)
    let w = widths("0");
    assert_eq!(
        w.iter().map(|x| x.0).collect::<Vec<_>>(),
        [300.0; 3],
        "block / flex / grid fill"
    );
    assert_eq!(
        (w[0].1, w[1].1),
        (300.0, 300.0),
        "a block / flex child stretches with it"
    );
    // with margins: the viewport minus them, for every display
    let w = widths("0 10px");
    assert_eq!(
        w.iter().map(|x| x.0).collect::<Vec<_>>(),
        [280.0; 3],
        "viewport minus margins: {w:?}"
    );
    assert_eq!((w[0].1, w[1].1), (280.0, 280.0));
    // an explicit width still wins
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html("<style>body{margin:0;display:flex;width:120px}</style><div>x</div>");
    let mut mm = m();
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.body()).unwrap().w, 120.0);
}

#[cfg(feature = "grid")]
#[test]
fn display_grid_lays_items_into_tracks() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} \
         #g{display:grid; grid-template-columns: repeat(3, 100px); column-gap:10px} \
         #g > span{height:20px} #wide{grid-column: 1 / span 2}</style>\
         <div id=g><span id=wide></span><span id=c></span></div>",
    );
    doc.pump(&mut m());
    let bb = |sel: &str| doc.box_of(doc.query(sel).unwrap()).unwrap();
    let (wide, c) = (bb("#wide"), bb("#c"));
    assert_eq!(wide.x, 0.0);
    assert!(
        (wide.w - 210.0).abs() < 0.5,
        "spans 2 tracks + gap: {}",
        wide.w
    );
    assert!((c.x - 220.0).abs() < 0.5, "3rd track x: {}", c.x); // 100+10+100+10
    assert!((c.w - 100.0).abs() < 0.5);
}

/// ADR-0139: a button in the middle of a paragraph is a box in the line -
/// painted with its own background, the paragraph's text around it, and a
/// click lands on it.
#[test]
fn a_button_inside_a_paragraph_is_painted_and_clicked() {
    let mut doc = hit_doc(
        "<style>body{margin:0} p{margin:0;font-size:10px}\
         button{background-color:#123456}</style>\
         <p id=p>before <button id=b>OK</button> after</p>",
    );
    let b = doc.query("#b").unwrap();
    let bx = doc.box_of(b).expect("the button has a box");
    assert!(bx.x > 20.0, "after the word before it: {bx:?}");
    let cmds = doc.display_list().cmds();
    assert!(cmds.iter().any(|c| matches!(c,
        DrawCmd::FillRoundRect { color, .. } | DrawCmd::BackgroundRoundRect { color, .. } | DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. }
            if *color == rwg_value::Color::rgb(0x12, 0x34, 0x56))));
    let texts: Vec<&str> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(&*run.text),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t.contains("before")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("after")), "{texts:?}");
    assert!(texts.contains(&"OK"), "{texts:?}");

    let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
    let c2 = clicks.clone();
    doc.on(b, EventKind::Click, move |_, _| c2.set(c2.get() + 1));
    let centre = Point::new(bx.x + bx.w / 2.0, bx.y + bx.h / 2.0);
    assert_eq!(id_at(&doc, centre.x, centre.y).as_deref(), Some("b"));
    click_at(&mut doc, centre);
    assert_eq!(clicks.get(), 1);
}

/// ADR-0156: `align-content` on a block container moves its content down
/// (center / end); a button centres its label the same way through the UA
/// sheet; a single-line flex container is left to taffy.
#[test]
fn align_content_centres_block_content_and_button_labels() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 500.0));
    doc.load_html(
        "<style>body{margin:0} div{width:100px}</style>\
         <div><button id=b style='height:40px;padding:0;border:0;font-size:10px;line-height:10px'>Go</button></div>\
         <div id=c style='height:100px;align-content:center'><div id=k style='height:20px'></div></div>\
         <div id=e style='height:100px;align-content:end'><div id=f style='height:20px'></div></div>\
         <div id=s style='height:100px;align-content:start'><div id=t style='height:20px'></div></div>\
         <div id=x style='display:flex;height:100px;align-content:center'><div id=y style='height:20px'></div></div>\
         <div id=o style='height:10px;align-content:center;font-size:10px;line-height:10px'>a b c d e f g h i j k l m n o p q r s t</div>",
    );
    doc.pump(&mut m());
    let y_of = |doc: &Document, id: &str| doc.box_of(doc.query(id).unwrap()).unwrap().y;
    // the label: 10px of text in a 40px box, 15px down
    let b = doc.box_of(doc.query("#b").unwrap()).unwrap();
    let label = doc
        .display_list()
        .cmds()
        .iter()
        .find_map(|c| match c {
            DrawCmd::Text { run, origin } if &*run.text == "Go" => Some(origin.y),
            _ => None,
        })
        .expect("the label");
    assert!((label - b.y - 15.0).abs() < 0.6, "{label} in {b:?}");
    assert_eq!(y_of(&doc, "#k") - y_of(&doc, "#c"), 40.0, "center");
    assert_eq!(y_of(&doc, "#f") - y_of(&doc, "#e"), 80.0, "end");
    assert_eq!(y_of(&doc, "#t") - y_of(&doc, "#s"), 0.0, "start");
    assert_eq!(y_of(&doc, "#y") - y_of(&doc, "#x"), 0.0, "flex: taffy's");
    // lines that overflow aren't moved up (safe): the first starts at the top
    let o = doc.box_of(doc.query("#o").unwrap()).unwrap();
    let first = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, origin } if run.text.starts_with('a') => Some(origin.y),
            _ => None,
        })
        .next()
        .expect("the overflowing lines");
    assert!((first - o.y).abs() < 0.6, "{first} in {o:?}");
}

/// List markers (ADR-0172): bullets as shapes centred in the list's
/// indent on the middle of the first line, a nested list's circles, numbers
/// right-aligned on the baseline counting from `start` (down when
/// `reversed`, restarting at `value`), letters and roman numerals, no
/// marker for `none` or a plain block, and a hovered item's marker in the
/// damage.
#[test]
fn list_items_get_markers() {
    use rwg_layout::marker::MarkerShape;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px;line-height:20px} ul,ol{margin:0}\
         #u li:hover{color:#ff0000}</style>\
         <ul id=u><li id=u1>one</li><li id=u2>two<ul><li id=n1>nested<ul><li id=sq>sq</li></ul></li></ul></li></ul><ul><li id=deep><div><div><div><div><div><div><div><div><div>deep</div></div></div></div></div></div></div></div></div></li></ul>\
         <ol id=o start=3><li id=o1>a</li><li id=o2 value=10>b</li><li id=o3>c</li></ol>\
         <ol reversed><li id=r1>x</li><li id=r2>y</li></ol>\
         <ol style=list-style-type:upper-roman><li id=rom>r</li><li>s</li><li>t</li><li id=rom4>u</li></ol>\
         <ol style=list-style:lower-alpha><li id=al>q</li></ol>\
         <ul style=list-style-type:none><li id=none>z</li></ul>\
         <ul><li id=blk style=display:block>w</li></ul>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |s: &str| doc.query(s).unwrap();
    let marker = |doc: &Document, n| doc.inner.borrow().layout.marker_of(n).cloned();
    let u1 = marker(&doc, id("#u1")).expect("a bullet");
    assert_eq!(u1.shape, MarkerShape::Disc);
    let b = doc.box_of(id("#u1")).unwrap();
    // centred in the 40px indent
    let (cx, cy) = (u1.rect.x + u1.rect.w / 2.0, u1.rect.y + u1.rect.h / 2.0);
    assert!((cx - (b.x - 20.0)).abs() < 0.5, "{u1:?} vs {b:?}");
    // on the first line's x-height: in the line, above its middle-ish
    assert!(cy > b.y + 4.0 && cy < b.y + 14.0, "{u1:?} vs {b:?}");
    assert!((u1.rect.w - 4.0).abs() < 0.5, "a third of 12px");
    assert_eq!(marker(&doc, id("#n1")).unwrap().shape, MarkerShape::Circle);
    assert_eq!(marker(&doc, id("#sq")).unwrap().shape, MarkerShape::Square);
    // a first line too deep to look for: by the item's top
    let deep = marker(&doc, id("#deep")).unwrap();
    let db = doc.box_of(id("#deep")).unwrap();
    assert!(
        deep.rect.y >= db.y && deep.rect.y < db.y + 12.0,
        "{deep:?} vs {db:?}"
    );
    let text = |doc: &Document, s: &str| marker(doc, doc.query(s).unwrap()).map(|m| m.text);
    assert_eq!(text(&doc, "#o1").as_deref(), Some("3."));
    assert_eq!(text(&doc, "#o2").as_deref(), Some("10."));
    assert_eq!(text(&doc, "#o3").as_deref(), Some("11."));
    assert_eq!(text(&doc, "#r1").as_deref(), Some("2."));
    assert_eq!(text(&doc, "#r2").as_deref(), Some("1."));
    assert_eq!(text(&doc, "#rom4").as_deref(), Some("IV."));
    assert_eq!(text(&doc, "#al").as_deref(), Some("a."));
    assert!(marker(&doc, id("#none")).is_none());
    assert!(
        marker(&doc, id("#blk")).is_none(),
        "display: block isn't a list item"
    );
    // a number ends left of the item, on the first line's baseline
    let o1 = marker(&doc, id("#o1")).unwrap();
    let ob = doc.box_of(id("#o1")).unwrap();
    assert!(
        o1.rect.right() < ob.x && o1.rect.right() > ob.x - 12.0,
        "{o1:?} vs {ob:?}"
    );
    // painted: a filled disc and a number
    let cmds = doc.display_list().cmds().to_vec();
    assert!(cmds.iter().any(|c| matches!(c,
        rwg_gfx::DrawCmd::FillRoundRect { rect, .. } | rwg_gfx::DrawCmd::BackgroundRoundRect { rect, .. } if *rect == u1.rect)));
    assert!(cmds.iter().any(|c| matches!(c,
        rwg_gfx::DrawCmd::Text { run, .. } if &*run.text == "3.")));
    // hovering an item repaints its marker too
    doc.set_state(id("#u1"), StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    let damage = stats.damage.expect("an incremental repaint");
    assert!(
        damage.contains(Point::new(cx, cy)),
        "{damage:?} misses the marker at {cx},{cy}"
    );
}

/// `position: sticky` (ADR-0174): a section heading in a scroller sticks to
/// its top while its section passes under it, then leaves with the section;
/// paint, hit-testing and `viewport_rect_of` all see it where it's stuck.
#[test]
fn sticky_heading_sticks_in_its_scroller_until_its_section_ends() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #sc{height:100px;width:200px;overflow:auto} \
         .sec{height:150px} h3{position:sticky;top:0;height:20px;margin:0}</style>\
         <div id=sc><div class=sec><h3 id=h1>A</h3></div>\
         <div class=sec><h3 id=h2>B</h3></div><div style=\"height:300px\"></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let sc = doc.query("#sc").unwrap();
    let (h1, h2) = (doc.query("#h1").unwrap(), doc.query("#h2").unwrap());
    let at = |doc: &Document, n| doc.viewport_rect_of(n).unwrap().y;
    assert_eq!(at(&doc, h1), 0.0);
    assert_eq!(at(&doc, h2), 150.0);

    doc.scroll_by(sc, 0.0, 50.0);
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(h1).unwrap().y, 0.0, "layout doesn't move it");
    assert_eq!(at(&doc, h1), 0.0, "stuck to the scroller's top");
    assert_eq!(doc.hit_test(Point::new(10.0, 5.0)), Some(h1));
    let shift = rwg_geom::Affine::translate(0.0, 50.0);
    assert!(
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::PushTransform(m) if *m == shift)),
        "painted moved"
    );

    // its section's end pushes it out; the next one takes over
    doc.scroll_by(sc, 0.0, 110.0);
    doc.pump(&mut mm);
    assert_eq!(at(&doc, h1), -30.0, "held at its section's bottom");
    assert_eq!(at(&doc, h2), 0.0);
    assert_eq!(doc.hit_test(Point::new(10.0, 5.0)), Some(h2));

    // back to the top: nothing's moved
    doc.scroll_to(sc, 0.0, 0.0, false);
    doc.pump(&mut mm);
    assert_eq!(at(&doc, h1), 0.0);
    assert_eq!(at(&doc, h2), 150.0);
    assert_eq!(doc.inner.borrow().layout.sticky_offset(h1), Point::ZERO);
}

/// A direct child uses its scroller's full content, not the visible viewport,
/// as its containing block. Descendant geometry, paint and hits follow it.
#[test]
fn sticky_direct_child_stays_visible_through_the_full_scroll_range() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #sc{margin:20px;width:180px;height:120px;\
         padding:7px;border:3px solid;overflow:scroll;scrollbar-width:8px;scrollbar-margin:0}\
         #h{position:sticky;top:5px;left:6px;width:70px;height:24px}\
         #overlay{position:absolute;top:0;left:0;width:100%;height:100%;background:#aaccee}\
         #rows{width:900px;height:1600px}</style>\
         <div id=sc><div id=h><div id=overlay>Drop</div></div><div id=rows></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let sc = doc.query("#sc").unwrap();
    let h = doc.query("#h").unwrap();
    let overlay = doc.query("#overlay").unwrap();
    let natural = doc.box_of(h).unwrap();
    let port = {
        let d = doc.inner.borrow();
        let b = d.layout.get(sc).unwrap();
        b.border_box.deflate(b.border).deflate(b.scrollbar)
    };
    for (x, y) in [(50.0, 80.0), (400.0, 950.0), (1.0e6, 1.0e6)] {
        doc.scroll_to(sc, x, y, false);
        doc.pump(&mut mm);
        let at = doc.viewport_rect_of(h).unwrap();
        assert_eq!(at.x, port.x + 6.0, "left edge after scrolling {x}, {y}");
        assert_eq!(at.y, port.y + 5.0, "top edge after scrolling {x}, {y}");
        assert_eq!(doc.viewport_rect_of(overlay), Some(at));
        assert_eq!(doc.hit_test(at.center()), Some(overlay));
        assert_eq!(doc.box_of(h), Some(natural), "scrolling must not relayout");
        let offset = doc.inner.borrow().layout.sticky_offset(h);
        let shift = rwg_geom::Affine::translate(offset.x, offset.y);
        assert!(
            doc.display_list()
                .cmds()
                .iter()
                .any(|c| matches!(c, DrawCmd::PushTransform(m) if *m == shift))
        );
    }
    doc.scroll_to(sc, 0.0, 0.0, false);
    doc.pump(&mut mm);
    assert_eq!(doc.viewport_rect_of(h), Some(natural));
    assert_eq!(doc.inner.borrow().layout.sticky_offset(h), Point::ZERO);
}

/// Overflow of an ordinary section must not extend its sticky child's range.
#[test]
fn sticky_section_ends_still_constrain_overflowing_content() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #sc{width:180px;height:100px;overflow:auto}\
         #section{width:240px;height:160px} #h{position:sticky;top:0;left:0;width:40px;height:20px}\
         #overflow{width:900px;height:1000px}</style>\
         <div id=sc><div id=section><div id=h>H</div><div id=overflow></div></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let sc = doc.query("#sc").unwrap();
    let h = doc.query("#h").unwrap();
    let section = doc.box_of(doc.query("#section").unwrap()).unwrap();
    doc.scroll_to(sc, 500.0, 700.0, false);
    doc.pump(&mut mm);
    let scroll = doc.scroll_offset(sc);
    assert!(scroll.x > section.w && scroll.y > section.h);
    let at = doc.viewport_rect_of(h).unwrap();
    assert_eq!(at.right(), section.right() - scroll.x);
    assert_eq!(at.bottom(), section.bottom() - scroll.y);
}

/// Stuck to the page: `top` and `bottom` against the viewport, within the
/// containing block; the page-scroll patch can't follow it, so a scroll
/// that moves it repaints in full.
#[test]
fn sticky_on_the_page_sticks_to_the_viewport_edges() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} #a{height:400px} #after{height:1000px} \
         #h{position:sticky;top:10px;height:20px} \
         #f{position:sticky;bottom:0;height:20px}</style>\
         <div id=a></div><div id=wrap><div id=h>h</div><div id=after></div>\
         <div id=f>f</div></div><div style=\"height:500px\"></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let (h, f) = (doc.query("#h").unwrap(), doc.query("#f").unwrap());
    assert_eq!(doc.viewport_rect_of(h).unwrap().y, 400.0, "not reached yet");

    doc.scroll_by(doc.document(), 0.0, 500.0);
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.damage.is_none(), "a full repaint: {:?}", stats.damage);
    assert_eq!(doc.box_of(h).unwrap().y, 400.0);
    assert_eq!(
        doc.viewport_rect_of(h).unwrap().y,
        10.0,
        "10px from the top"
    );
    assert_eq!(doc.hit_test(Point::new(5.0, 15.0)), Some(h));
    assert_eq!(
        doc.viewport_rect_of(f).unwrap().bottom(),
        100.0,
        "on the viewport's bottom"
    );

    // past the containing block, both go with it
    doc.scroll_by(doc.document(), 0.0, 1000.0);
    doc.pump(&mut mm);
    let wrap = doc.box_of(doc.query("#wrap").unwrap()).unwrap();
    let top = doc.scroll_offset(doc.document()).y;
    assert_eq!(
        doc.viewport_rect_of(f).unwrap().bottom(),
        wrap.bottom() - top
    );
    // the block's bottom holds it (overlapping `#f`, as it may)
    assert_eq!(
        doc.viewport_rect_of(h).unwrap().bottom(),
        wrap.bottom() - top
    );
}

/// `list-style-position: inside` (ADR-0175): the marker leads the item's
/// first line and the text flows after it; later lines start flush; the
/// numbers count as outside ones do; an item that starts with a block keeps
/// its marker outside; `list-style` sets both parts and `unset` inherits.
#[test]
fn inside_markers_lead_the_first_line() {
    use rwg_layout::marker::MarkerShape;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px;line-height:20px} ul,ol{margin:0}</style>\
         <ul style=list-style-position:inside><li id=i1>one</li>\
         <li id=wrap style=width:60px>aaaa bbbb cccc dddd</li>\
         <li id=bk><div>block</div></li>\
         <li id=un style=list-style-position:unset>u</li></ul>\
         <ol start=8 style=list-style-position:inside><li id=n1>a</li><li id=n2>b</li>\
         <li id=n3 value=20>c</li><li id=n4>d</li></ol>\
         <ol reversed style=list-style-position:inside><li id=r1>x</li><li id=r2>y</li></ol>\
         <ul style=\"list-style:inside square\"><li id=sq>s</li></ul>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |s: &str| doc.query(s).unwrap();
    let d = doc.inner.borrow();
    let marker = |n| d.layout.marker_of(n).cloned().unwrap();
    let content = |n| d.layout.get(n).unwrap().content_box;
    // the first text fragment's x and the line's top, document coords
    let first_text = |n| {
        let il = d.layout.inline_of(n).unwrap();
        let f = il
            .fragments
            .iter()
            .find(|f| !f.text.trim().is_empty())
            .unwrap();
        let c = content(n);
        (c.x + f.rect.x, c.y + f.rect.y)
    };

    let i1 = marker(id("#i1"));
    let c = content(id("#i1"));
    assert_eq!(i1.shape, MarkerShape::Disc);
    assert!(
        (i1.rect.x - c.x).abs() < 0.5,
        "at the line's start: {i1:?} vs {c:?}"
    );
    let (tx, _) = first_text(id("#i1"));
    assert!(
        tx > i1.rect.right() + 2.0,
        "the text after it: {tx} vs {i1:?}"
    );

    // a wrapped item: only its first line is pushed over
    let il = d.layout.inline_of(id("#wrap")).unwrap();
    let xs: Vec<f32> = il.fragments.iter().map(|f| f.rect.x).collect();
    assert!(xs[0] > 4.0 && xs.iter().skip(1).any(|&x| x < 0.5), "{xs:?}");

    let bk = marker(id("#bk"));
    assert!(bk.rect.right() < content(id("#bk")).x, "outside: {bk:?}");
    assert!(
        marker(id("#un")).rect.x >= content(id("#un")).x - 0.5,
        "inherited"
    );

    let text = |s: &str| marker(id(s)).text;
    assert_eq!(
        [text("#n1"), text("#n2"), text("#n3"), text("#n4")],
        ["8.", "9.", "20.", "21."]
    );
    assert_eq!([text("#r1"), text("#r2")], ["2.", "1."]);
    let n1 = marker(id("#n1"));
    let (tx, top) = first_text(id("#n1"));
    assert!((n1.rect.x - content(id("#n1")).x).abs() < 0.5, "{n1:?}");
    assert!(tx >= n1.rect.right(), "{tx} vs {n1:?}");
    assert!(
        n1.rect.y >= top - 0.5 && n1.rect.bottom() <= top + 20.5,
        "in the line"
    );

    let sq = marker(id("#sq"));
    assert_eq!(sq.shape, MarkerShape::Square);
    assert!(sq.rect.x >= content(id("#sq")).x - 0.5);
}

/// A text style that changes with no relayout reaches the painted text
/// (ADR-0176): a `:hover` colour on the element, inherited by a child,
/// on a link or a word in a line, both ways, and without going stale
/// after a relayout; a class, an attribute, a transition; a full restyle;
/// `text-decoration`; and `text-align`, which relays out.
#[test]
fn text_takes_a_style_change_that_doesnt_relay_out() {
    let blue = rwg_value::Color::rgb(0x09, 0x69, 0xda);
    let dark = rwg_value::Color::rgb(0x1a, 0x1a, 0x1a);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.set_animation_time(0.0);
    doc.load_html(
        "<style>body{margin:0;color:#1a1a1a} #h:hover{color:#0969da} #p:hover{color:#0969da} \
         a{color:#1a1a1a} a:hover{color:#0969da} .w:hover{color:#0969da} \
         .on{color:#0969da} [data-x]{color:#0969da} \
         #t{transition:color 100ms linear} #t.on{color:#0969da} \
         #u:hover{text-decoration:underline} #r:hover{text-align:right} \
         body:window-inactive #i{color:#0969da}</style>\
         <div id=h>alpha</div><div id=p>x <span>beta</span></div>\
         <p><a id=a href=#>gamma</a> and <span class=w id=w>delta</span></p>\
         <div id=c>eps</div><div id=x>zeta</div><div id=t>eta</div>\
         <div id=u>theta</div><div id=r>iota</div><div id=i>kappa</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let colour = |doc: &Document, t: &str| painted_text(doc, t).unwrap().0;
    for (sel, text) in [
        ("#h", "alpha"),
        ("#p", "beta"),
        ("#a", "gamma"),
        ("#w", "delta"),
    ] {
        let n = id(&doc, sel);
        doc.set_state(n, StateKind::Hover, true);
        let s = doc.pump_timed(&mut mm);
        assert_eq!(s.layout, std::time::Duration::ZERO, "{sel}: no relayout");
        assert_eq!(colour(&doc, text), blue, "{sel} hovered");
        // a relayout while hovered, then leaving: not stuck on the hover
        doc.set_viewport(Size::new(401.0, 400.0));
        doc.pump(&mut mm);
        doc.set_state(n, StateKind::Hover, false);
        doc.pump(&mut mm);
        assert_eq!(colour(&doc, text), dark, "{sel} left");
        doc.set_viewport(Size::new(400.0, 400.0));
        doc.pump(&mut mm);
    }

    let c = id(&doc, "#c");
    doc.set_attribute(c, "class", "on");
    doc.pump(&mut mm);
    assert_eq!(colour(&doc, "eps"), blue, "a class");
    let x = id(&doc, "#x");
    doc.set_attribute(x, "data-x", "1");
    doc.pump(&mut mm);
    assert_eq!(colour(&doc, "zeta"), blue, "an attribute");

    let t = id(&doc, "#t");
    doc.set_attribute(t, "class", "on");
    doc.pump(&mut mm);
    doc.set_animation_time(50.0);
    doc.pump(&mut mm);
    let mid = colour(&doc, "eta");
    assert!(mid != dark && mid != blue, "half-way: {mid:?}");
    doc.set_animation_time(200.0);
    doc.pump(&mut mm);
    doc.pump(&mut mm);
    assert_eq!(colour(&doc, "eta"), blue, "a transition's end");

    doc.set_window_active(false);
    doc.pump(&mut mm);
    assert_eq!(colour(&doc, "kappa"), blue, "a full restyle");

    let u = id(&doc, "#u");
    assert!(!painted_text(&doc, "theta").unwrap().2);
    doc.set_state(u, StateKind::Hover, true);
    doc.pump(&mut mm);
    assert!(painted_text(&doc, "theta").unwrap().2, "underlined");

    let r = id(&doc, "#r");
    assert_eq!(painted_text(&doc, "iota").unwrap().1, 0.0);
    doc.set_state(r, StateKind::Hover, true);
    doc.pump(&mut mm);
    assert!(
        painted_text(&doc, "iota").unwrap().1 > 300.0,
        "aligned right"
    );
}

/// Where the text `text` lands on screen: its origin through every
/// transform it was recorded under.
fn text_on_screen(doc: &Document, text: &str) -> Option<Point> {
    let mut stack: Vec<rwg_geom::Affine> = Vec::new();
    for c in doc.display_list().cmds() {
        match c {
            DrawCmd::PushTransform(m) => stack.push(*m),
            DrawCmd::PopTransform => {
                stack.pop();
            }
            DrawCmd::Text { run, origin, .. } if &*run.text == text => {
                return Some(
                    stack
                        .iter()
                        .rev()
                        .fold(*origin, |p, m| m.transform_point(p)),
                );
            }
            _ => {}
        }
    }
    None
}

/// `position: fixed` (ADR-0177): placed against the page's scrollport, not
/// its parent, with insets, percentages and shrink-to-fit; out of the flow;
/// painted, hit and measured where it is whatever the page scroll; a fixed
/// box inside a fixed box; `z-index` between them; `display: none`.
#[test]
fn fixed_boxes_stay_put_while_the_page_scrolls() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px} .tall{height:1000px} \
         #wrap{margin:50px 20px;height:40px;position:relative} \
         #bar{position:fixed;top:0;left:0;right:0;height:30px} \
         #fab{position:fixed;right:10px;bottom:10px;width:40px;height:40px;z-index:2} \
         #pct{position:fixed;left:50%;top:50%;width:10%;height:10px} \
         #shrink{position:fixed;right:0;top:100px} \
         #under{position:fixed;right:10px;bottom:10px;width:60px;height:60px} \
         #badge{position:fixed;left:5px;top:150px;width:8px;height:8px} \
         #gone{position:fixed;display:none}</style>\
         <div id=wrap><div id=bar>Bar<span id=badge></span></div><div id=fab></div>\
         <div id=under></div><div id=pct></div><div id=shrink>ab</div>\
         <div id=gone>g</div></div><div id=after class=tall>x</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |s: &str| doc.query(s).unwrap();
    let gutter = doc.inner.borrow().layout.page_gutter;
    assert!(gutter > 0.0, "the page scrolls");
    let w = 400.0 - gutter;

    // out of the flow: `#wrap` holds nothing, `#after` follows its margins
    assert_eq!(doc.box_of(id("#after")).unwrap().y, 140.0);
    assert_eq!(doc.box_of(id("#gone")), None);

    let check = |doc: &Document| {
        let r = |s: &str| doc.viewport_rect_of(doc.query(s).unwrap()).unwrap();
        assert_eq!(
            r("#bar"),
            Rect::new(0.0, 0.0, w, 30.0),
            "the scrollport's width"
        );
        assert_eq!(r("#fab"), Rect::new(w - 50.0, 150.0, 40.0, 40.0));
        assert_eq!(
            r("#pct"),
            Rect::new(w * 0.5, 100.0, (w * 0.1).round(), 10.0)
        );
        let s = r("#shrink");
        assert!(s.w > 0.0 && s.w < 50.0, "shrink-to-fit: {s:?}");
        assert_eq!((s.right(), s.y), (w, 100.0));
        assert_eq!(
            r("#badge"),
            Rect::new(5.0, 150.0, 8.0, 8.0),
            "a fixed box in one"
        );
        // hit where they are: `#fab` (z-index 2) over `#under`, which comes
        // later in the document
        assert_eq!(doc.hit_test(Point::new(w - 30.0, 170.0)), doc.query("#fab"));
        assert_eq!(
            doc.hit_test(Point::new(w - 65.0, 140.0)),
            doc.query("#under")
        );
        assert_eq!(doc.hit_test(Point::new(200.0, 10.0)), doc.query("#bar"));
        assert_eq!(doc.hit_test(Point::new(6.0, 151.0)), doc.query("#badge"));
        let bar = text_on_screen(doc, "Bar").unwrap();
        assert!(bar.y >= 0.0 && bar.y < 30.0, "painted in the bar: {bar:?}");
    };
    check(&doc);
    assert_eq!(doc.hit_test(Point::new(200.0, 60.0)), doc.query("#wrap"));
    let x = text_on_screen(&doc, "x").unwrap().y;

    doc.scroll_by(doc.document(), 0.0, 300.0);
    doc.pump(&mut mm);
    assert_eq!(doc.scroll_offset(doc.document()).y, 300.0);
    check(&doc);
    // the page under them scrolled
    assert_eq!(doc.hit_test(Point::new(200.0, 60.0)), doc.query("#after"));
    assert_eq!(text_on_screen(&doc, "x").unwrap().y, x - 300.0);
}

/// Fresh lines use their copied styles. A paint-only restyle, including
/// lines retained across a later resize, reads the current element style.
#[test]
fn text_reads_its_copied_style_only_while_it_is_current() {
    let blue = rwg_value::Color::rgb(0x09, 0x69, 0xda);
    let mut doc = Document::new();
    doc.load_html("<style>#t:hover{color:#0969da}</style><div id=t>text</div>");
    let mut mm = m();
    doc.pump(&mut mm);
    assert!(doc.inner.borrow().layout.styles_fresh, "just laid out");
    // The first resize prepares the reusable tree; later resizes retain it.
    doc.set_viewport(Size::new(600.0, 350.0));
    doc.pump(&mut mm);
    let t = doc.query("#t").unwrap();
    doc.set_state(t, StateKind::Hover, true);
    doc.pump(&mut mm);
    assert!(
        !doc.inner.borrow().layout.styles_fresh,
        "a paint-only restyle"
    );
    assert_eq!(painted_text(&doc, "text").unwrap().0, blue);
    // a full repaint before the next layout still reads the current style
    let (list, _) = doc.inner.borrow().repaint();
    let full = list.cmds().iter().any(|c| {
        matches!(c, DrawCmd::Text { run, .. } if &*run.text == "text" && run.color == blue)
            || matches!(c, DrawCmd::Glyphs { color, .. } if *color == blue)
    });
    assert!(full);
    doc.set_viewport(Size::new(500.0, 300.0));
    doc.pump(&mut mm);
    assert!(
        !doc.inner.borrow().layout.styles_fresh,
        "retained lines may carry old colors"
    );
    assert_eq!(painted_text(&doc, "text").unwrap().0, blue);
}

/// `::before` / `::after` (ADR-0180): text from `content` (strings and
/// `attr()`), inline around the owner's text and styled on their own; a
/// block one and an absolutely positioned one with no text; `none`; on
/// `:hover` and on an attribute change, both ways; hit as their owner; and
/// never seen by selectors, `textContent` or the markup.
#[test]
fn before_and_after_generate_boxes_from_content() {
    let red = rwg_value::Color::rgb(255, 0, 0);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px;line-height:20px}\
         .q::before{content:'<<';color:#ff0000} .q::after{content:'>>'}\
         a::after{content:' (' attr(title) ')'}\
         #bar{position:relative;width:100px}\
         #bar::before{content:'';display:block;height:4px;background-color:#0000ff}\
         #bar::after{content:'';position:absolute;right:0;top:0;width:6px;height:6px}\
         #none::before{content:none} #norm::before{color:red}\
         #h:hover::after{content:'!'}</style>\
         <p><span class=q id=q>quote</span></p><p><a id=a title=T>link</a></p>\
         <div id=bar>bar</div><div id=none>n</div><div id=norm>m</div>\
         <div id=h>hover</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let pseudo = |doc: &Document, s: &str, w| doc.dom().pseudo(doc.query(s).unwrap(), w);
    use rwg_dom::Pseudo::{After, Before};

    // inline, around the text, in order, in their own style
    let (lt, q, gt) = (
        painted_text(&doc, "<<").unwrap(),
        painted_text(&doc, "quote").unwrap(),
        painted_text(&doc, ">>").unwrap(),
    );
    assert!(lt.1 < q.1 && q.1 < gt.1, "{lt:?} {q:?} {gt:?}");
    assert_eq!(lt.0, red);
    assert_ne!(gt.0, red);
    // (the space before it is a fragment of its own)
    assert!(painted_text(&doc, "(T)").is_some(), "attr()");

    // a block one pushes the text down; an absolute one sits in a corner
    let bar = doc.box_of(id(&doc, "#bar")).unwrap();
    let b = doc.box_of(pseudo(&doc, "#bar", Before).unwrap()).unwrap();
    assert_eq!((b.y, b.h, b.w), (bar.y, 4.0, 100.0));
    let a = doc.box_of(pseudo(&doc, "#bar", After).unwrap()).unwrap();
    assert_eq!((a.right(), a.y, a.w), (bar.right(), bar.y, 6.0));
    assert!(bar.h >= 24.0, "the text below the block: {bar:?}");

    // `content: none`, and no `content` at all, generate nothing
    assert_eq!(pseudo(&doc, "#none", Before), None);
    assert_eq!(pseudo(&doc, "#norm", Before), None);

    // hit as its owner
    let aa = doc
        .viewport_rect_of(pseudo(&doc, "#bar", After).unwrap())
        .unwrap();
    assert_eq!(doc.hit_test(aa.center()), Some(id(&doc, "#bar")));

    // unseen by selectors, `textContent` and the markup
    let q_el = id(&doc, "#q");
    assert_eq!(doc.dom().text_content(q_el), "quote");
    assert_eq!(doc.dom().children(q_el).count(), 1);
    assert!(doc.query_all("*").iter().all(|&n| !doc.dom().is_pseudo(n)));

    // `:hover` makes one and takes it away; an attribute change updates it
    let h = id(&doc, "#h");
    doc.set_state(h, StateKind::Hover, true);
    doc.pump(&mut mm);
    assert!(painted_text(&doc, "!").is_some());
    doc.set_state(h, StateKind::Hover, false);
    doc.pump(&mut mm);
    assert!(painted_text(&doc, "!").is_none());
    assert_eq!(pseudo(&doc, "#h", After), None);
    doc.set_attribute(id(&doc, "#a"), "title", "Longer");
    doc.pump(&mut mm);
    assert!(painted_text(&doc, "(Longer)").is_some());

    // removing the owner frees them
    let p = pseudo(&doc, "#bar", Before).unwrap();
    let bar = id(&doc, "#bar");
    doc.inner.borrow_mut().el_remove_node(bar);
    doc.pump(&mut mm);
    assert!(doc.dom().get(p).is_none());
}

/// An absolutely positioned box inside a line of text is out of the flow
/// (ADR-0180): placed by its insets, taking no room in the line, whether
/// it's a child of the block or inside an inline element of it.
#[test]
fn an_absolute_box_in_a_line_is_out_of_the_flow() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px} p{position:relative;margin:0;padding:10px}         .a{position:absolute;right:0;top:0;width:7px;height:5px}</style>         <p id=p>one <span class=a id=a1></span>two <b>three<span class=a id=a2></span></b> four</p>         <p id=q>one two three four</p>",
    );
    doc.pump(&mut m());
    let bx = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    let p = bx("#p");
    for a in ["#a1", "#a2"] {
        let r = bx(a);
        assert_eq!(
            (r.right(), r.y, r.w, r.h),
            (p.right(), p.y, 7.0, 5.0),
            "{a}"
        );
    }
    // the lines are as if the boxes weren't there
    assert_eq!(bx("#q").h, p.h);
}

/// An inline-block in a line (an atom, ADR-0139) shrinks to its content
/// plus its padding once: it used to take the padding twice, because its
/// measured border-box width was set as a `content-box` width.
#[test]
fn an_inline_block_in_a_line_counts_its_padding_once() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(600.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} span{display:inline-block} .p{padding:0 12px;border:1px solid}</style>         <div><span id=a>Inbox</span> x</div><div><span id=b class=p>Inbox</span> x</div>         <span id=c class=p>Inbox</span><div>y</div>",
    );
    doc.pump(&mut m());
    let w = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap().w;
    assert_eq!(w("#b"), w("#a") + 26.0, "in a line");
    assert_eq!(w("#c"), w("#b"), "on its own");
}

/// Text that is a flex item of its own (an anonymous box around a bare
/// text run) keeps its box and is painted: `collect` once skipped every
/// non-element child, and such text vanished without a failing test.
#[test]
fn bare_text_in_a_flex_row_is_laid_out_and_painted() {
    let mut doc = Document::new();
    doc.load_html("<div id=r style=display:flex;padding:4px>list item text</div>");
    doc.pump(&mut m());
    let r = doc.query("#r").unwrap();
    let t = doc.dom().children(r).next().unwrap();
    let b = doc.box_of(t).expect("an anonymous box");
    assert!(b.w > 0.0 && b.h > 0.0);
    assert!(painted_text(&doc, "list").is_some() || painted_text(&doc, "list item text").is_some());
}

// --- coverage round 7 (ADR-0174 ... ADR-0180) ---------------------------------

/// Sticky insets in `%` and `calc()` resolve against the scrollport, and
/// `right` holds a box at the scroller's right edge until its containing
/// block's left edge comes by (ADR-0174).
#[test]
fn sticky_insets_in_percent_and_calc_and_on_the_right() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #sc{height:100px;width:200px;overflow:auto} \
         .sec{height:150px} h3{position:sticky;height:20px;margin:0} \
         #p{top:10%} #c{top:calc(5px + 10%)} \
         #row{width:600px;height:20px;display:flex} #r{position:sticky;right:0;width:30px;flex:none;margin-left:500px}</style>\
         <div id=sc><div class=sec><h3 id=p>p</h3></div><div class=sec><h3 id=c>c</h3></div>\
         <div id=row><div id=r>r</div></div><div style=\"height:300px\"></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let sc = doc.query("#sc").unwrap();
    let port = doc.viewport_rect_of(sc).unwrap();
    let at = |doc: &Document, s: &str| doc.viewport_rect_of(doc.query(s).unwrap()).unwrap();
    // the scrollport: the box less the bars (the wide row makes one below)
    let bars = doc.inner.borrow().layout.get(sc).unwrap().scrollbar;
    let h = 100.0 - bars.bottom;
    doc.scroll_by(sc, 0.0, 40.0);
    doc.pump(&mut mm);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(near(at(&doc, "#p").y, port.y + 0.1 * h), "10% of the port");
    doc.scroll_by(sc, 0.0, 150.0);
    doc.pump(&mut mm);
    assert!(near(at(&doc, "#c").y, port.y + 5.0 + 0.1 * h), "5px + 10%");
    // the row is 300px down in the scroller: bring it into view; `#r` sits
    // at x 500, past the port's right edge, and sticks to it
    doc.scroll_by(sc, 0.0, 300.0 - doc.scroll_offset(sc).y);
    doc.pump(&mut mm);
    let r = at(&doc, "#r");
    assert_eq!(
        r.right(),
        port.right() - bars.right,
        "stuck to the right edge"
    );
}

/// A fixed box holding a list: its markers move with it (ADR-0177); a
/// restyle from `<body>` re-emits it on its own; a fixed box on a page
/// with container queries is laid out with them.
#[test]
fn a_fixed_box_takes_its_markers_and_its_restyles_with_it() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} .tall{height:1000px} body.dim{color:#808080}\
         #f{position:fixed;left:40px;top:50px;width:150px}\
         #cq{container-type:inline-size;width:100px} #in{width:50cqw;height:4px}</style>\
         <div class=tall></div><div id=f><ul><li id=li>item</li></ul>\
         <div id=cq><div id=in></div></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let li = doc.query("#li").unwrap();
    let marker = doc.inner.borrow().layout.marker_of(li).unwrap().rect;
    let item = doc.box_of(li).unwrap();
    assert!(
        marker.right() <= item.x && marker.y >= 50.0,
        "{marker:?} by {item:?}"
    );
    assert!(item.x > 40.0, "inside the fixed box");
    // `cqw` inside the fixed box: half its container
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.query("#in").unwrap()).unwrap().w, 50.0);

    // a restyle from `<body>`: the fixed box is re-emitted, once
    doc.scroll_by(doc.document(), 0.0, 200.0);
    doc.pump(&mut mm);
    let body = doc.body();
    doc.set_attribute(body, "class", "dim");
    let stats = doc.pump_timed(&mut mm);
    let gray = rwg_value::Color::rgb(0x80, 0x80, 0x80);
    assert_eq!(painted_text(&doc, "item").unwrap().0, gray);
    assert_damage_covers(stats.damage, doc.viewport_rect_of(li).unwrap());
    let items = doc
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, DrawCmd::Text { run, .. } if &*run.text == "item"))
        .count();
    assert_eq!(items, 1);
}

/// A pseudo-element whose style changes with no new text repaints
/// incrementally, its box inside the damage even outside its owner;
/// `display: none` generates nothing (ADR-0180).
#[test]
fn a_pseudo_element_restyles_in_place() {
    let red = rwg_value::Color::rgb(255, 0, 0);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #o{position:relative;margin:40px;width:100px;height:20px}\
         #o::after{content:'tag';position:absolute;left:150px;top:0;color:#000000}\
         #o:hover::after{color:#ff0000} #o::before{content:'x';display:none}</style>\
         <div id=o></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let o = doc.query("#o").unwrap();
    assert_eq!(
        doc.dom().pseudo(o, rwg_dom::Pseudo::Before),
        None,
        "display: none"
    );
    let tag = doc.dom().pseudo(o, rwg_dom::Pseudo::After).unwrap();
    doc.set_state(o, StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(painted_text(&doc, "tag").unwrap().0, red);
    assert_eq!(
        doc.dom().pseudo(o, rwg_dom::Pseudo::After),
        Some(tag),
        "the same node"
    );
    let tag_box = doc.viewport_rect_of(tag).unwrap();
    assert!(tag_box.x > doc.viewport_rect_of(o).unwrap().right());
    assert_damage_covers(stats.damage, tag_box);
}

/// A `position: fixed` box under an ancestor with a `transform` stays in
/// it, as an absolute box would (ADR-0177): placed against it, scrolled
/// with the page, moved by its transform; a sibling outside stays fixed to
/// the window. Dropping the transform relays out and lets it go to the
/// window; bringing it back takes it in again.
#[test]
fn a_transformed_ancestor_contains_its_fixed_boxes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} .tall{height:1000px}         #panel{position:absolute;left:100px;top:50px;width:200px;height:150px}         #x{position:fixed;right:0;top:0;width:20px;height:20px}         #free{position:fixed;right:0;top:0;width:10px;height:10px}</style>         <div class=tall></div><div id=panel style=transform:translateX(0px)><div id=x></div></div>         <div id=free></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let (panel, x, free) = (
        doc.query("#panel").unwrap(),
        doc.query("#x").unwrap(),
        doc.query("#free").unwrap(),
    );
    assert_eq!(
        doc.box_of(x).unwrap(),
        Rect::new(280.0, 50.0, 20.0, 20.0),
        "in the panel's corner"
    );
    assert!(!doc.inner.borrow().unscrolled.contains(&x));
    assert!(doc.inner.borrow().unscrolled.contains(&free));

    // the page scroll moves it with the panel; the free one stays
    doc.scroll_by(doc.document(), 0.0, 30.0);
    doc.pump(&mut mm);
    assert_eq!(doc.viewport_rect_of(x).unwrap().y, 20.0);
    assert_eq!(doc.viewport_rect_of(free).unwrap().y, 0.0);
    // the panel's transform moves it too: hit where it's drawn
    doc.set_attribute(panel, "style", "transform:translateX(40px)");
    doc.pump(&mut mm);
    assert_eq!(doc.hit_test(Point::new(330.0, 25.0)), Some(x));
    assert_ne!(doc.hit_test(Point::new(290.0, 25.0)), Some(x));

    // no transform: a fixed box of the window
    doc.set_attribute(panel, "style", "transform:none");
    doc.pump(&mut mm);
    let w = 400.0 - doc.inner.borrow().layout.page_gutter;
    assert_eq!(
        doc.viewport_rect_of(x).unwrap(),
        Rect::new(w - 20.0, 0.0, 20.0, 20.0)
    );
    doc.set_attribute(panel, "style", "will-change:transform");
    doc.pump(&mut mm);
    assert_eq!(
        doc.box_of(x).unwrap(),
        Rect::new(280.0, 50.0, 20.0, 20.0),
        "back in the panel"
    );

    // a transform on an element with no fixed box below stays paint-only
    let tall = doc.query(".tall").unwrap();
    doc.set_attribute(tall, "style", "transform:scale(1)");
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(stats.layout, std::time::Duration::ZERO);
}

/// An out-of-flow box is placed against its containing block, not its
/// parent (ADR-0182): the nearest positioned ancestor for `absolute`
/// (several levels up, through an inline element too), the viewport with
/// none (ADR-0183); a `fixed` one in a transformed panel against the panel, past a
/// positioned header between them. Painted and hit where it's placed.
#[test]
fn out_of_flow_boxes_are_placed_against_their_containing_block() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} .a{position:absolute;right:0;top:0;width:10px;height:10px}         #cb{position:relative;margin-left:100px;width:200px;height:60px}         #mid{margin-left:30px;width:80px} #top{position:absolute;left:5px;bottom:0;width:6px;height:6px}         #panel{position:absolute;left:40px;top:150px;width:150px;height:100px;transform:translateX(0px)}         #head{position:relative;margin:20px;height:30px} #x{position:fixed;right:4px;top:4px;width:12px;height:12px}         p{position:relative;width:300px;margin:0}</style>         <div id=cb><div><div id=mid><div class=a id=a1></div></div></div></div>         <div><div id=top></div></div>         <div id=panel><div id=head><div id=x></div></div></div>         <p id=p>text <b>bold <i class=a id=a2></i></b> more</p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let bx = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    let cb = bx("#cb");
    assert_eq!(
        (bx("#a1").right(), bx("#a1").y),
        (cb.right(), cb.y),
        "#cb, two levels up"
    );
    // no positioned ancestor: the viewport (ADR-0183)
    assert_eq!(
        (bx("#top").x, bx("#top").bottom()),
        (5.0, 400.0),
        "the viewport"
    );
    let panel = bx("#panel");
    assert_eq!(
        (bx("#x").right(), bx("#x").y),
        (panel.right() - 4.0, panel.y + 4.0),
        "the panel, past its positioned header"
    );
    let p = bx("#p");
    assert_eq!(
        (bx("#a2").right(), bx("#a2").y),
        (p.right(), p.y),
        "through an inline element"
    );
    // hit where they are
    for s in ["#a1", "#x", "#a2"] {
        let r = doc.viewport_rect_of(doc.query(s).unwrap()).unwrap();
        assert_eq!(doc.hit_test(r.center()), doc.query(s), "{s}");
    }
}

/// The page sits in a viewport-sized initial containing block (ADR-0183):
/// `<body>`'s margins move it and count in the document's size and the
/// page scrollbar's test; `height: 100%` on it is the viewport's; with no
/// positioned ancestor, `bottom: 0` is the viewport's bottom, and a
/// positioned `<body>` takes its absolute boxes itself.
#[test]
fn body_margins_move_the_page_in_a_viewport_sized_block() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:8px 10px 30px 12px} #d{height:40px}         #a{position:absolute;right:0;bottom:0;width:6px;height:6px}</style>         <div id=d></div><div id=a></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let body = doc.box_of(doc.body()).unwrap();
    assert_eq!(
        body,
        Rect::new(12.0, 8.0, 400.0 - 22.0, 40.0),
        "moved and narrowed"
    );
    let d = doc.box_of(doc.query("#d").unwrap()).unwrap();
    assert_eq!((d.x, d.y), (12.0, 8.0));
    let a = doc.box_of(doc.query("#a").unwrap()).unwrap();
    assert_eq!(
        (a.right(), a.bottom()),
        (400.0, 300.0),
        "the viewport's corner"
    );
    assert_eq!(doc.inner.borrow().layout.root_size.h, 8.0 + 40.0 + 30.0);
    assert_eq!(doc.inner.borrow().layout.page_gutter, 0.0, "fits");

    // taller than the viewport with its margins: the page scrolls
    doc.load_html("<style>body{margin:20px 0} #d{height:270px}</style><div id=d></div>");
    doc.pump(&mut mm);
    assert!(
        doc.inner.borrow().layout.page_gutter > 0.0,
        "20 + 270 + 20 > 300"
    );
    assert_eq!(doc.inner.borrow().layout.root_size.h, 310.0);

    // `height: 100%` is the viewport's; a positioned body takes its boxes
    doc.load_html(
        "<style>body{margin:0;height:100%;position:relative;width:200px}         #a{position:absolute;right:0;bottom:0;width:6px;height:6px}</style><div id=a></div>",
    );
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(doc.body()).unwrap().h, 300.0);
    let a = doc.box_of(doc.query("#a").unwrap()).unwrap();
    assert_eq!((a.right(), a.bottom()), (200.0, 300.0), "the body's corner");
}

/// `<frameset>` (ADR-0184): `cols` sizes the panes (`px`, `*`, `%`, the
/// splitters taking their CSS width); a drag on a splitter moves the
/// boundary, keeps each pane's unit, holds `min-width`, and fires
/// `change`; two `*` panes trade weight; the arrow keys move a focused
/// splitter; `rows` stacks a nested one; a new `cols` relays out.
#[test]
fn a_frameset_sizes_its_panes_and_drags_its_splitters() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} #f{width:610px;height:200px} #a{min-width:80px}</style>         <frameset id=f cols=\"100px, *, 20%\">           <div id=a>a</div><splitter id=s1><div id=b>b</div><splitter id=s2>           <frameset id=c rows=\"*, 40px\"><div id=c1>c1</div><splitter id=s3><div id=c2>c2</div></frameset>         </frameset>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let w = |doc: &Document, s: &str| doc.box_of(id(doc, s)).unwrap().w;
    let h = |doc: &Document, s: &str| doc.box_of(id(doc, s)).unwrap().h;
    // 610 - two 5px splitters = 600 for the panes
    assert_eq!(
        (w(&doc, "#a"), w(&doc, "#c"), w(&doc, "#b")),
        (100.0, 122.0, 600.0 - 100.0 - 122.0)
    );
    assert_eq!(
        (h(&doc, "#c2"), h(&doc, "#c1")),
        (40.0, 200.0 - 40.0 - 5.0),
        "rows"
    );
    let f = id(&doc, "#f");
    let cols = |doc: &Document| doc.dom().get_attribute(f, "cols").unwrap().to_string();
    let changes = Rc::new(Cell::new(0));
    let c2 = changes.clone();
    doc.on(f, EventKind::Change, move |_, _| c2.set(c2.get() + 1));

    // drag the first splitter 50px right: `a` (px) grows, `b` (*) gives
    let s1 = doc.viewport_rect_of(id(&doc, "#s1")).unwrap().center();
    let left = MouseButton::Left;
    doc.pointer_down(s1, left, Modifiers::default());
    doc.pointer_moved(Point::new(s1.x + 30.0, s1.y), Modifiers::default(), 1);
    doc.pointer_moved(
        Point::new(s1.x + 50.0, s1.y + 80.0),
        Modifiers::default(),
        1,
    );
    doc.pump(&mut mm);
    assert_eq!(cols(&doc), "150px, *, 20%");
    assert_eq!(w(&doc, "#a"), 150.0);
    doc.pointer_up(Point::new(s1.x + 50.0, s1.y), left, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(changes.get(), 1, "change once, at the end");
    // far left: held by `a`'s min-width
    let s1 = doc.viewport_rect_of(id(&doc, "#s1")).unwrap().center();
    doc.pointer_down(s1, left, Modifiers::default());
    doc.pointer_moved(Point::new(s1.x - 300.0, s1.y), Modifiers::default(), 1);
    doc.pointer_up(Point::new(s1.x - 300.0, s1.y), left, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(w(&doc, "#a"), 80.0);
    // the second splitter: `b` (*) and `c` (%) - `c` keeps its unit
    let s2 = doc.viewport_rect_of(id(&doc, "#s2")).unwrap().center();
    doc.pointer_down(s2, left, Modifiers::default());
    doc.pointer_moved(Point::new(s2.x - 61.0, s2.y), Modifiers::default(), 1);
    doc.pointer_up(Point::new(s2.x - 61.0, s2.y), left, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(cols(&doc), "80px, *, 30%", "122 + 61 of 610");

    // a drag leaves focus where it was; Tab reaches a splitter
    let s1n = id(&doc, "#s1");
    assert_eq!(doc.focused(), None, "the drags took no focus");
    doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(s1n), "the first focusable");
    // keys on a focused splitter: 10px, 50 with Shift
    doc.key_down(
        NamedKey::ArrowRight,
        Code::ArrowRight,
        Modifiers::default(),
        false,
    );
    doc.pump(&mut mm);
    assert_eq!(w(&doc, "#a"), 90.0);
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    doc.key_down(NamedKey::ArrowLeft, Code::ArrowLeft, shift, false);
    doc.pump(&mut mm);
    assert_eq!(w(&doc, "#a"), 80.0, "50 left, held at 80");
    assert_eq!(changes.get(), 5, "a change per drag and per key");

    // two shares trade weight; a new `rows` from outside relays out
    let c = id(&doc, "#c");
    doc.set_attribute(c, "rows", "*, *");
    doc.pump(&mut mm);
    let (h1, h2) = (h(&doc, "#c1"), h(&doc, "#c2"));
    assert!((h1 - h2).abs() <= 1.0, "{h1} / {h2}");
    let s3 = doc.viewport_rect_of(id(&doc, "#s3")).unwrap().center();
    doc.pointer_down(s3, left, Modifiers::default());
    doc.pointer_moved(Point::new(s3.x, s3.y + 39.0), Modifiers::default(), 1);
    doc.pointer_up(Point::new(s3.x, s3.y + 39.0), left, Modifiers::default());
    doc.pump(&mut mm);
    let rows = rwg_layout::frameset::parse_tracks(doc.dom().get_attribute(c, "rows").unwrap());
    let rwg_layout::frameset::Track::Flex(w1) = rows[0] else {
        panic!("{rows:?}")
    };
    assert!(
        (w1 - 2.0 * (h1 + 39.0) / (h1 + h2)).abs() < 0.01,
        "{rows:?}"
    );
    assert!((h(&doc, "#c1") - (h1 + 39.0)).abs() <= 1.0);
}

/// `min-content`, `max-content`, `fit-content` widths (ADR-0186), against
/// the widths an inline-block shrinks to (the same measure): `max-content`
/// is the line unwrapped, `min-content` the longest word; `fit-content`
/// is `max-content` while there's room, the room when there isn't (less
/// the margins, and the author's `max-width`), never under `min-content`;
/// under `content-box` padding and border come on top; an absolute box
/// with both insets and `margin: auto` centres at its fitted width.
#[test]
fn content_widths_min_max_and_fit() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(600.0, 400.0));
    doc.load_html(
        "<style>body{margin:0;font-size:12px} .ib{display:inline-block}         .w{width:400px} .n{width:60px} .t{width:5px}</style>         <div><span class=ib id=line>two words</span> <span class=ib id=word>words</span></div>         <div class=w><div id=max style=width:max-content>two words</div></div>         <div class=w><div id=min style=width:min-content>two words</div></div>         <div class=w><div id=fit style=width:fit-content>two words</div></div>         <div class=n><div id=fitn style=width:fit-content>two words two words</div></div>         <div class=t><div id=fitt style=width:fit-content>two words</div></div>         <div class=w><div id=pad style=\"width:fit-content;padding:0 10px;border:2px solid\">two words</div></div>         <div class=n><div id=marg style=\"width:fit-content;margin:0 10px\">two words two words</div></div>         <div class=w><div id=cap style=\"width:fit-content;max-width:30px\">two words two words</div></div>         <div class=w style=position:relative;height:20px>           <div id=abs style=\"position:absolute;left:0;right:0;margin:0 auto;width:fit-content\">two words</div></div>",
    );
    doc.pump(&mut m());
    let w = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    let (line, word) = (w("#line").w, w("#word").w);
    assert!(word < line);
    assert_eq!(w("#max").w, line, "max-content: the line");
    assert_eq!(w("#min").w, word, "min-content: the longest word");
    assert_eq!(w("#fit").w, line, "room: as max-content");
    assert_eq!(w("#fitn").w, 60.0, "no room: the room");
    assert_eq!(w("#fitt").w, word, "never under min-content");
    assert_eq!(w("#pad").w, line + 24.0, "padding and border on top");
    assert_eq!(w("#marg").w, 40.0, "the room less the margins");
    assert_eq!(w("#cap").w, 30.0, "the author's max-width");
    let abs = w("#abs");
    assert_eq!(abs.w, line);
    assert_eq!(abs.x, (400.0 - line) / 2.0, "centred");
    assert_eq!(
        doc.computed_style(doc.query("#fit").unwrap())
            .unwrap()
            .width,
        rwg_css::values::LengthValue::FitContent
    );
}

/// The window size a page asks for (ADR-0187): `<html>`'s `fit-content`
/// width and height are the page's content (`<body>`'s margins included),
/// at most the limits; a long text takes the limit and the height at that
/// width; `<html>`'s `min-` / `max-` sizes and a length hold; `auto` asks
/// nothing.
#[test]
fn a_page_asks_for_its_window_size() {
    let limits = Size::new(1000.0, 700.0);
    let mut mm = m();
    let mut ask = |css: &str, body: &str| {
        let mut doc = Document::new();
        doc.load_html(&format!("<style>{css}</style>{body}"));
        doc.content_size(&mut mm, limits)
    };
    let box_ = "<div style=width:300px;height:100px></div>";
    let fit = "html{width:fit-content;height:fit-content} body{margin:10px 20px}";
    // (max-content keeps its px to spare, ADR-0186)
    assert_eq!(
        ask(fit, box_),
        ContentSize {
            width: Some(341.0),
            height: Some(120.0)
        }
    );
    // more text than fits: the limit across, and the height it wraps to
    let long = "<p style=margin:0>".to_string() + &"many words in a long line ".repeat(60) + "</p>";
    let c = ask(fit, &long);
    assert_eq!(c.width, Some(1000.0));
    let h = c.height.unwrap();
    assert!(h > 40.0 && h <= 700.0, "{h}");
    // taller than the limit: the limit
    let tall = "<div style=height:2000px></div>";
    assert_eq!(ask(fit, tall).height, Some(700.0));
    // `<html>`'s min / max, a length, auto
    assert_eq!(
        ask(
            "html{width:fit-content;min-width:500px;height:fit-content;max-height:50px} body{margin:0}",
            box_
        ),
        ContentSize {
            width: Some(500.0),
            height: Some(50.0)
        }
    );
    assert_eq!(
        ask("html{width:640px}", box_),
        ContentSize {
            width: Some(640.0),
            height: None
        }
    );
    assert_eq!(ask("", box_), ContentSize::default());
}

#[test]
fn an_inline_flex_column_in_a_line_lays_out_its_items() {
    // `display: inline-flex` (one word) used to parse to nothing, so the
    // element stayed `inline` and its children ran on as text
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} p{margin:0}</style>\
         <p>x <span id=s style='display:inline-flex;flex-direction:column'>\
         <b id=a>aa</b><b id=b>bb</b></span> y</p>",
    );
    doc.pump(&mut m());
    let r = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    let (s, a, b) = (r("#s"), r("#a"), r("#b"));
    assert!(s.w < 100.0, "shrinks to its content: {s:?}");
    assert_eq!(a.x, b.x, "a column: {a:?} {b:?}");
    assert!(b.y >= a.y + a.h - 0.5, "b below a: {a:?} {b:?}");
}

/// A line aligns by its block's `text-align`, not by its first item's: a
/// `<button>` alone in a paragraph (its own `text-align: center` is for its
/// label) sits at the start, as after text; a centred paragraph centres it.
#[test]
fn a_line_aligns_by_its_block_not_its_first_box() {
    let x_of = |html: &str| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(600.0, 200.0));
        doc.load_html(&format!("<style>body {{ margin: 0 }}</style>{html}"));
        doc.pump(&mut m());
        let b = doc.query("#b").unwrap();
        (doc.box_of(b).unwrap().x, doc.box_of(b).unwrap().w)
    };
    assert_eq!(x_of("<p><button id=b>Delete</button></p>").0, 0.0);
    assert!(x_of("<p>text <button id=b>Delete</button></p>").0 > 0.0);
    assert_eq!(x_of("<div><button id=b>Delete</button></div>").0, 0.0);
    let (x, w) = x_of("<p style='text-align: center'><button id=b>Delete</button></p>");
    assert!((x - (600.0 - w) / 2.0).abs() < 1.0, "{x}");
    let (x, w) = x_of("<p style='text-align: right'><button id=b>Delete</button></p>");
    assert!((x - (600.0 - w)).abs() < 1.0, "{x}");
}

/// A fieldset's first legend sits in its top border (ADR-0263): pulled up
/// by the border and padding, the content below it a padding away; the
/// border starts at the legend's middle and is cut where the legend is. A
/// second legend, and one taken out of flow, are ordinary boxes.
#[test]
fn a_fieldset_legend_sits_in_the_top_border() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } \
         fieldset { margin: 0; border: 2px solid #808080; padding: 10px } \
         legend { height: 20px; margin: 0; padding: 0 } #c { height: 5px } \
         #abs { position: absolute } \
         </style><fieldset id=f><legend id=l>Group</legend><legend id=l2>2</legend>\
         <div id=c></div></fieldset>\
         <fieldset id=g><legend id=abs>A</legend><div id=d></div></fieldset>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let bb = |id: &str| doc.box_of(doc.query(id).unwrap()).unwrap();
    let (f, l, l2, c) = (bb("#f"), bb("#l"), bb("#l2"), bb("#c"));
    assert_eq!(l.y, f.y, "pulled up by the border and the padding");
    assert_eq!(l2.y, l.bottom() + 10.0, "the padding below the legend");
    assert_eq!(c.y, l2.bottom(), "a second legend is content");
    // the legend takes the top border and padding's room
    assert_eq!(f.h, 20.0 + 10.0 + 20.0 + 5.0 + 10.0 + 2.0);
    assert!(l.w < 100.0, "as wide as its text: {}", l.w);
    let g = bb("#g");
    assert_eq!(
        bb("#d").y,
        g.y + 2.0 + 10.0,
        "an absolute legend: nothing moves"
    );

    // the border from the legend's middle, stroked three times around the gap
    let cmds = doc.display_list().cmds();
    let frames: Vec<Rect> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Border { outer, .. } if outer.x == f.x && outer.w == f.w => Some(*outer),
            _ => None,
        })
        .collect();
    let mid = l.y + l.h / 2.0 - 1.0;
    assert!(
        frames.iter().filter(|r| r.y == mid).count() == 3,
        "three strokes from y = {mid}: {frames:?}"
    );
    let clips: Vec<Rect> = cmds
        .iter()
        .filter_map(|c| match c {
            DrawCmd::PushClip { rect, .. } if rect.y >= mid && rect.y <= mid + 2.0 => Some(*rect),
            _ => None,
        })
        .collect();
    assert!(
        clips.iter().any(|r| r.right() == l.x)
            && clips.iter().any(|r| r.x == l.right())
            && clips
                .iter()
                .any(|r| (r.x, r.right()) == (l.x, l.right()) && r.y == mid + 2.0),
        "left of the legend, right of it, and under the top border: {clips:?}"
    );
    // the fieldset without a legend in flow: one stroke, its whole box
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DrawCmd::Border { outer, .. } if *outer == g))
    );
}

/// All the text a document paints, in order.
fn painted(doc: &Document) -> String {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run.text.to_string()),
            _ => None,
        })
        .collect()
}

/// A `<q>` is in its language's quotation marks, the inner ones inside
/// another `<q>` (ADR-0266); `no-open-quote` draws nothing.
#[test]
fn a_quotation_is_in_its_languages_marks() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 300.0));
    doc.load_html(
        "<p>He said <q>go <q>now</q></q>.</p>\
         <p lang=ru-RU><q>Da</q></p><p lang=de><q>Ja</q></p><p lang=ja><q>Hai</q></p>\
         <style>.n::before { content: no-open-quote }</style><p><q class=n>bare</q></p>",
    );
    doc.pump(&mut m());
    // (the spaces between runs are gaps, not characters)
    let text = painted(&doc);
    for want in [
        "He said\u{201C}go\u{2018}now\u{2019}\u{201D}.",
        "\u{AB}Da\u{BB}",
        "\u{201E}Ja\u{201C}",
        "\u{300C}Hai\u{300D}",
        "bare\u{201D}",
    ] {
        assert!(text.contains(want), "{want:?} in {text:?}");
    }
}

/// `<wbr>` lets a long word wrap there, with no space and no hyphen; not
/// where the text doesn't wrap, and the min-content width is its longer
/// part (ADR-0266).
#[test]
fn a_word_wraps_at_wbr() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0 } div { width: 60px; font-size: 16px } \
         #fit { width: min-content }</style>\
         <div id=w>aaaaaa<wbr>bbbbbb</div><div id=n style='white-space: nowrap'>aaaaaa<wbr>bbbbbb</div>\
         <div id=plain>aaaaaabbbbbb</div><span id=fit><span>aaaaaaaa<wbr>bb</span></span>",
    );
    doc.pump(&mut m());
    let h = |id: &str| doc.box_of(doc.query(id).unwrap()).unwrap().h;
    assert!(
        h("#w") > h("#plain") * 1.5,
        "two lines: {} vs {}",
        h("#w"),
        h("#plain")
    );
    assert!((h("#n") - h("#plain")).abs() <= 1.0, "nowrap: one line");
    assert!(
        painted(&doc).contains("aaaaaabbbbbb"),
        "no space where it doesn't wrap"
    );
    let fit = doc.box_of(doc.query("#fit").unwrap()).unwrap().w;
    let plain = doc.box_of(doc.query("#plain").unwrap()).unwrap().w;
    assert!(
        fit > 0.0 && fit < plain * 2.0,
        "min-content is the longer part: {fit}"
    );
}
