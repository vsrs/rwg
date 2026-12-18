//! Engine tests: incremental repaint and damage, hit testing, `needs_pump`.

use super::*;

#[test]
fn removed_dirty_subtrees_repaint_page_and_surviving_views() {
    for context in ["page", "page-with-view", "view"] {
        for replace in [false, true] {
            let mut doc = Document::new();
            doc.set_viewport(Size::new(400.0, 300.0));
            let holder = "<div id=holder><div id=gone style='height:40px;overflow:auto;\
                background:#f00'><div id=child style='height:200px'>old</div></div></div>";
            let markup = if context == "view" {
                format!("<div id=view>{holder}<div id=live>live</div></div>")
            } else {
                format!("{holder}<div id=view><div id=live>live</div></div>")
            };
            doc.load_html(&format!("<style>body{{margin:0}}</style>{markup}"));
            let mut mm = m();
            doc.pump(&mut mm);
            let view = doc.query("#view").unwrap();
            if context != "page" {
                doc.inner
                    .borrow_mut()
                    .open_view(view, "Survivor".into(), false);
                doc.pump(&mut mm);
            }
            let gone = doc.query("#gone").unwrap();
            let child = doc.query("#child").unwrap();
            let holder = doc.query("#holder").unwrap();
            let live = doc.query("#live").unwrap();
            let old_box = doc.box_of(gone).unwrap();
            doc.request_paint(gone);
            doc.request_paint(child);
            assert!(doc.scroll_by(gone, 0.0, 8.0).y > 0.0);
            if !replace {
                doc.remove(gone);
            }
            // Replacement may reuse SlotMap slots; old generations stay dead.
            doc.set_inner_html(
                holder,
                "<div id=new style='height:40px;background:#0f0'>new</div>",
            );
            doc.set_attribute(live, "style", "background:#00f");
            doc.request_paint(live);
            let stats = doc.pump_timed(&mut mm);
            assert!(doc.dom().get(gone).is_none());
            assert!(doc.dom().get(child).is_none());
            assert!(stats.changed);
            if context == "view" {
                assert!(stats.views);
            } else if stats.damage.is_some() {
                // Structural removal may damage the full surface (None).
                assert_damage_covers(stats.damage, old_box);
            }
            let list = if context == "view" {
                doc.view_display_list(view).unwrap()
            } else {
                doc.display_list()
            };
            for removed in [gone, child] {
                assert!(
                    !list
                        .spans()
                        .iter()
                        .any(|s| s.owner == rwg_dom::node_key(removed))
                );
            }
            let new = doc.query("#new").unwrap();
            assert!(
                list.spans()
                    .iter()
                    .any(|s| s.owner == rwg_dom::node_key(new))
            );
            let retained = doc.display_list().clone();
            doc.repaint_full();
            assert_eq!(retained.cmds(), doc.display_list().cmds());
        }
    }
}

#[test]
fn tab_focus_shows_a_real_outline_on_button_hyperlink_and_checkbox() {
    // ADR-0056: the UA sheet's generic `:focus-visible { outline: ... }`
    // must actually reach the display list for every natively-focusable
    // control -- not just the input/textarea/button `:focus` border-
    // color highlight that already existed, which never covered
    // hyperlinks or checkboxes at all.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<button id=b>go</button>\
         <a id=a href=\"#x\">link</a>\
         <input id=c type=checkbox>\
         <div id=x></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let (b, a, c) = (
        doc.query("#b").unwrap(),
        doc.query("#a").unwrap(),
        doc.query("#c").unwrap(),
    );
    let accent = rwg_value::Color::rgb(0x0a, 0x58, 0xca);
    for id in [b, a, c] {
        doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
        doc.pump(&mut mm);
        assert_eq!(doc.focused(), Some(id));
        assert!(
            doc.display_list().iter().any(
                |cmd| matches!(cmd, DrawCmd::Border { border, .. } if border.color_top == accent)
            ),
            "no focus outline for {id:?}: {:?}",
            doc.display_list().cmds()
        );
    }
}

#[test]
fn set_text_works_on_text_nodes_and_elements() {
    let mut doc = hit_doc(
        "<style>body{margin:0;display:flex;align-items:flex-start}</style>\
         <span id=a>x</span><span id=b>one <b>two</b></span>",
    );
    let mut mm = m();
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let a_text = doc.dom().children(a).next().unwrap();
    let w0 = doc.box_of(a).unwrap().w;

    // an element with a lone text child: the node is kept, the box grows
    doc.set_text(a, "a much longer label");
    doc.pump(&mut mm);
    assert_eq!(doc.dom().children(a).collect::<Vec<_>>(), [a_text]);
    assert_eq!(doc.dom().text_content(a), "a much longer label");
    assert!(doc.box_of(a).unwrap().w > w0, "re-laid out");

    // the text node itself
    doc.set_text(a_text, "y");
    doc.pump(&mut mm);
    assert_eq!(doc.dom().text_content(a), "y");

    // mixed content is replaced by one literal text node - no markup
    doc.set_text(b, "<i>three</i>");
    doc.pump(&mut mm);
    let kids: Vec<_> = doc.dom().children(b).collect();
    assert_eq!(kids.len(), 1);
    assert!(!doc.dom().node(kids[0]).is_element());
    assert_eq!(doc.dom().text_content(b), "<i>three</i>");
    assert!(doc.query("b").is_none(), "old children are gone");
}

#[test]
fn hit_test_follows_z_index_and_positioned_paint_order() {
    // #low is later in the DOM but has a lower z-index: #high paints on top
    let doc = hit_doc(
        "<style>body{margin:0} div{position:absolute;left:0;top:0;width:100px;height:100px}\
         #high{z-index:2} #low{z-index:1}</style><div id=high></div><div id=low></div>",
    );
    assert_eq!(id_at(&doc, 50.0, 50.0).as_deref(), Some("high"));

    // a positioned box paints after (over) a later in-flow sibling
    let doc = hit_doc(
        "<style>body{margin:0} #over{position:relative;height:50px;top:40px} \
         #flow{height:100px}</style><div id=over></div><div id=flow></div>",
    );
    // y=60: inside both #over (40..90 after its offset) and #flow (50..150)
    assert_eq!(id_at(&doc, 10.0, 60.0).as_deref(), Some("over"));
}

#[test]
fn wide_hit_test_tracks_clipped_scroll_and_transformed_descendants() {
    let mut doc = hit_doc(&format!(
        "<style>body{{margin:0}}#list{{height:80px;overflow:auto}}\
         .row{{height:10px;width:50px}}#child{{height:10px;width:10px}}\
         #child.moved{{transform:translateX(120px)}}</style>\
         <div id=list>{}<div class=row><div id=child></div></div>{}</div>",
        "<div class=row></div>".repeat(128),
        "<div class=row></div>".repeat(130)
    ));
    let list = doc.query("#list").unwrap();
    let rows = doc.query_all(".row");
    let child = doc.query("#child").unwrap();
    assert_eq!(doc.hit_test(Point::new(5., 0.)), Some(rows[0]));
    for i in [127, 128, 251] {
        doc.scroll_to(list, 0., i as f32 * 10., false);
        doc.pump(&mut m());
        assert_eq!(doc.hit_test(Point::new(25., 0.)), Some(rows[i]));
        assert_eq!(doc.hit_test(Point::new(25., 79.)), Some(rows[i + 7]));
        if let Some(&next) = rows.get(i + 8) {
            assert_ne!(doc.hit_test(Point::new(25., 80.)), Some(next));
        }
    }
    doc.scroll_to(list, 0., 1280., false);
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(Point::new(5., 5.)), Some(child));
    doc.set_attribute(child, "class", "moved");
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(Point::new(125., 5.)), Some(child));
    assert_eq!(doc.hit_test(Point::new(5., 5.)), Some(rows[128]));
}

#[test]
fn wide_hit_test_respects_layer_changes_ties_and_pending_edits() {
    let mut doc = hit_doc(&format!(
        "<style>body{{margin:0}}.layer{{position:absolute;top:0;left:0;\
         height:40px;width:40px;z-index:-1}}#a.high{{z-index:5}}\
         #b.pass{{pointer-events:none}}#flow{{height:40px}}</style>\
         <div class=layer id=a></div>{}<div class=layer id=b></div><div id=flow></div>",
        "<div></div>".repeat(256)
    ));
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let body = doc.body();
    let p = Point::new(10., 10.);
    assert_eq!(doc.hit_test(p), Some(b));
    doc.set_attribute(a, "class", "layer high");
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(p), Some(a));
    doc.set_attribute(a, "class", "layer");
    doc.set_attribute(b, "class", "layer pass");
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(p), Some(a));
    doc.set_attribute(b, "class", "layer");
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(p), Some(b));
    doc.inner.borrow_mut().el_append_child(body, a);
    assert_eq!(doc.hit_test(p), Some(a));
    doc.pump(&mut m());
    assert_eq!(doc.hit_test(p), Some(a));
    doc.remove(a);
    assert_eq!(doc.hit_test(p), Some(b));
}

#[test]
fn wide_hit_test_falls_back_for_many_overlapping_layers() {
    let doc = hit_doc(&format!(
        "<style>div{{position:absolute;top:0;left:0;height:20px;width:20px}}\
         #top{{z-index:1}}</style><div id=top></div>{}",
        "<div></div>".repeat(256)
    ));
    assert_eq!(id_at(&doc, 5., 5.).as_deref(), Some("top"));
}

#[test]
fn hit_test_follows_transform() {
    let doc = hit_doc(
        "<style>body{margin:0} #t{width:50px;height:50px;transform:translateX(200px)}\
         #under{position:absolute;left:0;top:0;width:50px;height:50px;z-index:-1}</style>\
         <div id=t></div><div id=under></div>",
    );
    assert_eq!(
        id_at(&doc, 225.0, 25.0).as_deref(),
        Some("t"),
        "where it's drawn"
    );
    assert_ne!(
        id_at(&doc, 25.0, 25.0).as_deref(),
        Some("t"),
        "not where its layout box is"
    );

    // scaled down around its centre: the corners are no longer it
    let doc = hit_doc(
        "<style>body{margin:0} #s{width:100px;height:100px;transform:scale(0.5)}</style>\
         <div id=s></div>",
    );
    assert_eq!(id_at(&doc, 50.0, 50.0).as_deref(), Some("s"));
    assert_ne!(id_at(&doc, 5.0, 5.0).as_deref(), Some("s"));
}

#[test]
fn a_child_transformed_out_of_its_parent_is_still_hit() {
    // bounds pruning must account for the child's transformed extent
    let doc = hit_doc(
        "<style>body{margin:0} #p{width:60px;height:60px} \
         #c{width:20px;height:20px;transform:translate(250px,150px)}</style>\
         <div id=p><div id=c></div></div>",
    );
    assert_eq!(id_at(&doc, 260.0, 160.0).as_deref(), Some("c"));
}

#[test]
fn a_paint_only_transform_change_moves_the_hit_area() {
    let mut doc = hit_doc(
        "<style>body{margin:0} #t{width:50px;height:50px} \
         #t.moved{transform:translateX(300px)}</style><div id=t></div>",
    );
    assert_eq!(id_at(&doc, 25.0, 25.0).as_deref(), Some("t"));
    let t = doc.query("#t").unwrap();
    doc.set_attribute(t, "class", "moved");
    let mut mm = m();
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(stats.layout, std::time::Duration::ZERO, "paint-only change");
    assert_eq!(id_at(&doc, 325.0, 25.0).as_deref(), Some("t"));
    assert_ne!(id_at(&doc, 25.0, 25.0).as_deref(), Some("t"));
}

#[test]
fn hidden_boxes_are_not_hit() {
    let doc = hit_doc(
        "<style>body{margin:0} div{position:absolute;left:0;top:0;width:100px;height:100px}\
         #ghost{visibility:hidden;z-index:5}</style><div id=base></div><div id=ghost></div>",
    );
    assert_eq!(id_at(&doc, 50.0, 50.0).as_deref(), Some("base"));
}

#[test]
fn pointer_events_none_falls_through_but_an_auto_child_is_hit() {
    let doc = hit_doc(
        "<style>body{margin:0} #base,#overlay{position:absolute;left:0;top:0;width:200px;height:100px}\
         #overlay{pointer-events:none;z-index:5} #btn{width:50px;height:50px;pointer-events:auto}\
         #inert{width:50px;height:50px}</style>\
         <div id=base></div><div id=overlay><div id=btn></div><div id=inert></div></div>",
    );
    // the overlay itself and its inheriting child are transparent to hits
    assert_eq!(id_at(&doc, 150.0, 25.0).as_deref(), Some("base"));
    assert_eq!(id_at(&doc, 25.0, 75.0).as_deref(), Some("base"));
    // a child re-enabling pointer events is still the target
    assert_eq!(id_at(&doc, 25.0, 25.0).as_deref(), Some("btn"));
}

#[test]
fn pointer_events_none_inline_falls_back_to_its_block() {
    let doc = hit_doc(
        "<style>body{margin:0} p{margin:0} span{pointer-events:none}</style>\
         <p id=para><span id=s>some inline text</span></p>",
    );
    assert_eq!(id_at(&doc, 5.0, 5.0).as_deref(), Some("para"));
}

#[test]
fn needs_pump_tracks_every_public_mutator() {
    // Each public mutator must leave `needs_pump()` true until the next
    // `pump`, then clean. Regression: `set_viewport`/`set_media`/
    // `set_dark_mode`/`set_user_agent_css` invalidated layout/paint but not
    // the flag `needs_pump()` looked at, so a host loop gating on it stalled.
    type Mutator = (&'static str, fn(&mut Document));
    let cases: &[Mutator] = &[
        ("set_viewport", |d| d.set_viewport(Size::new(321.0, 654.0))),
        ("set_media", |d| {
            d.set_media(MediaContext {
                viewport_w: 400.0,
                viewport_h: 400.0,
                device_pixel_ratio: 2.0,
                dark: true,
                ..Default::default()
            })
        }),
        ("set_dark_mode", |d| {
            d.set_dark_mode(true);
        }),
        ("set_user_agent_css", |d| {
            d.set_user_agent_css("div{display:block}")
        }),
        ("set_state", |d| {
            let b = d.body();
            d.set_state(b, StateKind::Hover, true);
        }),
        ("set_attribute", |d| {
            let b = d.body();
            d.set_attribute(b, "data-x", "1");
        }),
        ("set_inner_html", |d| {
            let b = d.body();
            d.set_inner_html(b, "<i>x</i>");
        }),
    ];
    for (name, mutate) in cases {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(300.0, 300.0));
        doc.load_html("<div id=a>hi</div>");
        let mut mm = m();
        doc.pump(&mut mm);
        assert!(
            !doc.needs_pump(),
            "{name}: should be clean right after pump"
        );
        mutate(&mut doc);
        assert!(
            doc.needs_pump(),
            "{name}: needs_pump() must be true after the mutation"
        );
        doc.pump(&mut mm);
        assert!(
            !doc.needs_pump(),
            "{name}: should be clean after the follow-up pump"
        );
    }
}

#[test]
fn rejects_non_finite_external_input() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<div id=a style='height:50px'></div>");
    let mut mm = m();
    doc.pump(&mut mm);

    // a bogus viewport (NaN / negative) is clamped, not propagated
    doc.set_viewport(Size::new(f32::NAN, -10.0));
    assert_eq!(doc.viewport(), Size::new(0.0, 0.0));
    doc.set_viewport(Size::new(f32::INFINITY, 100.0));
    assert_eq!(doc.viewport(), Size::new(0.0, 100.0));
    // and layout still works after
    doc.set_viewport(Size::new(300.0, 200.0));
    assert!(doc.pump(&mut mm) || !doc.needs_pump());

    // NaN points / deltas are no-ops, not NaN poured into box math
    assert_eq!(doc.hit_test(Point::new(f32::NAN, 10.0)), None);
    assert_eq!(doc.scrollbar_at(Point::new(10.0, f32::NAN)), None);
    assert_eq!(
        doc.scroll_target_at(Point::new(f32::NAN, 0.0), 0.0, 10.0),
        None
    );
    let page = doc.document();
    assert_eq!(doc.scroll_by(page, 0.0, f32::NAN), Point::ZERO);
}

#[test]
fn state_change_triggers_repaint() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html(
        "<style>#b{width:20px;height:20px;background-color:#111}\
                #b:hover{background-color:#eee}</style><div id=b></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    assert_eq!(
        doc.computed_style(b).unwrap().background_color,
        rwg_value::Color::rgb(0x11, 0x11, 0x11)
    );
    doc.set_state(b, StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.changed);
    // background-color is paint-only - a hover must not relayout.
    assert_eq!(
        stats.layout,
        std::time::Duration::ZERO,
        "paint-only hover relayouted"
    );
    assert!(stats.paint > std::time::Duration::ZERO);
    assert_eq!(
        doc.computed_style(b).unwrap().background_color,
        rwg_value::Color::rgb(0xee, 0xee, 0xee)
    );
}

#[test]
fn incremental_repaint_matches_full_and_reports_damage() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>\
           .card{background-color:#fff;border:1px solid #ccc;margin:4px;padding:6px}\
           .card:hover{background-color:#f0f0f0}\
           .t{font-weight:700}\
         </style>\
         <div class=card id=a><div class=t>A</div>alpha</div>\
         <div class=card id=b><div class=t>B</div>beta</div>\
         <div class=card id=c><div class=t>C</div>gamma</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);

    // hover the middle card -> paint-only, must be incremental
    let b = doc.query("#b").unwrap();
    doc.set_state(b, StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(stats.layout, std::time::Duration::ZERO);
    let dmg = stats.damage.expect("hover should repaint incrementally");
    // damage covers card b's border box
    let bb = doc.box_of(b).unwrap();
    assert!(
        dmg.x <= bb.x + 0.5 && dmg.right() >= bb.right() - 0.5,
        "damage {dmg:?} doesn't cover {bb:?}"
    );

    // the incrementally-patched list must equal a fresh full rebuild
    let incremental = doc.display_list().clone();
    doc.repaint_full();
    let full = doc.display_list();
    assert_eq!(
        incremental.cmds(),
        full.cmds(),
        "incremental repaint diverged from a full rebuild"
    );
}

#[test]
fn a_removed_focus_ring_is_inside_the_damage() {
    // regression: Tab to a button (UA `:focus-visible` ring, 2px wide at a
    // 2px offset), then `:focus-visible` is dropped - the damage was just
    // the border box (+ the *new* style's ink, which no longer has a ring),
    // so the old ring stayed on screen.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} button{display:block;margin:40px;width:100px;height:30px}</style>         <button id=b>b</button><button id=c>c</button>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    let bb = doc.box_of(b).unwrap();
    // the ring appearing is inside the damage too (set directly: a Tab
    // itself happens to repaint everything)
    doc.set_state(b, StateKind::FocusVisible, true);
    assert_damage_covers(
        doc.pump_timed(&mut mm).damage,
        bb.inflate(rwg_geom::Edges::all(4.0)),
    );
    doc.set_state(b, StateKind::FocusVisible, false);
    doc.pump(&mut mm);

    doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    doc.pump(&mut mm);
    assert!(doc.dom().has_state(b, StateKind::FocusVisible));

    // a click on the button itself keeps the ring (ADR-0056)...
    let p = Point::new(bb.x + 10.0, bb.y + 10.0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(b));
    assert!(
        doc.dom().has_state(b, StateKind::FocusVisible),
        "same-element click"
    );
    // ...the ring dropped (a state change; moving focus to another element
    // also re-sets `:focus-within` up to `<html>` and repaints everything)
    // is repainted away: the damage covers where the ring was
    doc.set_state(b, StateKind::FocusVisible, false);
    let dmg = doc.pump_timed(&mut mm).damage;
    assert_damage_covers(dmg, bb.inflate(rwg_geom::Edges::all(4.0)));
    // and a click on the other button takes the ring away with the focus
    doc.set_state(b, StateKind::FocusVisible, true);
    doc.pump(&mut mm);
    click(&mut doc, "#c");
    doc.pump(&mut mm);
    assert_ne!(doc.focused(), Some(b));
    assert!(!doc.dom().has_state(b, StateKind::FocusVisible));
}

#[test]
fn a_removed_box_shadow_is_inside_the_damage() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #c{width:120px;height:40px;margin:60px}         #c:hover{box-shadow:0 0 10px 4px #000}</style><div id=c></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let c = doc.query("#c").unwrap();
    let bb = doc.box_of(c).unwrap();
    doc.set_state(c, StateKind::Hover, true);
    doc.pump(&mut mm);
    // un-hover: the new style has no shadow at all, the old one reached
    // blur + spread = 14px out
    doc.set_state(c, StateKind::Hover, false);
    assert_damage_covers(
        doc.pump_timed(&mut mm).damage,
        bb.inflate(rwg_geom::Edges::all(14.0)),
    );
}

#[test]
fn the_focus_ring_is_keyboard_only_for_text_fields_too() {
    // ADR-0056: unlike browsers, a mouse click never rings a text field
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} input{display:block;margin:20px;width:120px;height:24px}</style>\
         <input id=t>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let t = doc.query("#t").unwrap();
    let tb = doc.box_of(t).unwrap();
    click(&mut doc, "#t");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(t));
    assert!(
        !doc.dom().has_state(t, StateKind::FocusVisible),
        "mouse focus"
    );
    // keyboard focus rings it, and a click on the focused field keeps the
    // ring (focus doesn't change, so neither does how it was acquired)
    doc.set_focus(None, false);
    doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    doc.pump(&mut mm);
    assert!(
        doc.dom().has_state(t, StateKind::FocusVisible),
        "keyboard focus"
    );
    click(&mut doc, "#t");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(t));
    assert!(
        doc.dom().has_state(t, StateKind::FocusVisible),
        "kept on click"
    );
    let _ = tb;
}

#[test]
fn hover_damage_covers_the_box_shadow_ink() {
    // regression: a card with an outset box-shadow + `opacity` on hover -
    // the damage rect was just the border box, so the shadow tail outside
    // it kept last frame's pixels and ghosted.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} \
         #c{width:120px;height:40px;margin:40px;background-color:#fff;\
            box-shadow:0 4px 12px 0 rgba(0,0,0,0.2)} \
         #c:hover{opacity:0.5}</style>\
         <div id=c></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let c = doc.query("#c").unwrap();
    let bb = doc.box_of(c).unwrap();

    doc.set_state(c, StateKind::Hover, true);
    let dmg = doc
        .pump_timed(&mut mm)
        .damage
        .expect("opacity flip is paint-only -> incremental");
    // shadow reaches ~12px (blur) + 4px offset below, ~12px on the sides
    assert!(
        dmg.right() >= bb.right() + 10.0
            && dmg.x <= bb.x - 10.0
            && dmg.bottom() >= bb.bottom() + 14.0,
        "damage {dmg:?} doesn't cover the box-shadow around {bb:?}"
    );
}

#[test]
fn geometric_state_change_relayouts() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<style>#b{width:20px;height:20px} #b:hover{width:80px}</style><div id=b></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    assert_eq!(doc.box_of(b).unwrap().w, 20.0);
    doc.set_state(b, StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    assert!(
        stats.layout > std::time::Duration::ZERO,
        "width change skipped relayout"
    );
    assert_eq!(doc.box_of(b).unwrap().w, 80.0);
}

#[test]
fn inner_html_replaces_and_relayouts() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=host><p>old</p></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let host = doc.query("#host").unwrap();
    doc.set_inner_html(host, "<span>a</span><span>b</span><span>c</span>");
    doc.pump(&mut mm);
    assert_eq!(doc.dom().child_elements(host).count(), 3);
    assert_eq!(doc.dom().text_content(host), "abc");
}

#[test]
fn hit_test_finds_topmost() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} #a{width:100px;height:100px} \
         #b{width:40px;height:40px;margin:10px}</style>\
         <div id=a><div id=b></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    assert_eq!(doc.hit_test(Point::new(20.0, 20.0)), Some(b));
    assert_eq!(doc.hit_test(Point::new(80.0, 80.0)), Some(a));
    assert_eq!(doc.hit_test(Point::new(400.0, 400.0)), None);
}

/// The pointer entering the page (ADR-0173): `:hover` lands on `<html>`,
/// `<body>` and the box under it, yet only the box whose style changed is
/// repainted -- not everything from `<html>` down. A native control that
/// paints from its state alone, with no CSS rule on that state, is still
/// repainted when the state changes.
#[test]
fn hover_repaints_only_what_changed_and_controls_follow_their_state() {
    use crate::behavior::{Behavior, BehaviorPaintCtx};
    use rwg_value::Color;
    struct Lamp;
    impl Behavior for Lamp {
        fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
            let on = ctx.dom.has_state(ctx.node, State::custom("lit"));
            let c = if on {
                Color::rgb(0, 0xff, 0)
            } else {
                Color::rgb(0x33, 0x33, 0x33)
            };
            ctx.canvas.fill_rect(ctx.content_box, c);
        }
    }
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.register_behavior("lamp", |_| Lamp);
    doc.load_html(
        "<style>body{margin:0} .c{height:40px} .c:hover{background-color:#ff0000}         #l{behavior:lamp;height:20px}</style>         <div class=c id=a></div><div class=c id=b></div><div id=l></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc.pointer_moved(Point::new(5.0, 5.0), Modifiers::default(), 0);
    let s = doc.pump_timed(&mut mm);
    let a = doc.box_of(doc.query("#a").unwrap()).unwrap();
    assert_eq!(s.damage, Some(a), "only #a, not the page: {s:?}");
    // a state the lamp paints from, matched by no CSS rule
    let l = doc.query("#l").unwrap();
    doc.set_state(l, State::custom("lit"), true);
    let s = doc.pump_timed(&mut mm);
    let lb = doc.box_of(l).unwrap();
    assert!(
        s.damage
            .is_some_and(|d| d.contains(Point::new(lb.x + 1.0, lb.y + 1.0))),
        "{s:?}"
    );
    assert!(doc.display_list().cmds().iter().any(|c| matches!(c,
        rwg_gfx::DrawCmd::FillRect { color, .. } | rwg_gfx::DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0, 0xff, 0))));
}

/// A button in a toolbar stuck to the scrolled page: hit where it's drawn,
/// and its `:hover` repaint's damage is there too, not where layout put it
/// (ADR-0174).
#[test]
fn hover_inside_a_stuck_toolbar_damages_where_it_is_drawn() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} #bar{position:sticky;top:0;height:30px;display:flex}          #b{width:50px} #b:hover{background-color:#0969da} .tall{height:1000px}</style>         <div id=bar><span id=b>Back</span></div><div class=tall>x</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    doc.scroll_by(doc.document(), 0.0, 300.0);
    doc.pump(&mut mm);
    assert_eq!(doc.hit_test(Point::new(10.0, 10.0)), Some(b));
    doc.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    let stats = doc.pump_timed(&mut mm);
    assert!(doc.dom().has_state(b, StateKind::Hover));
    assert_damage_covers(stats.damage, doc.viewport_rect_of(b).unwrap());
}

/// A paint-only change in a fixed box repaints where it's drawn, whatever
/// the page scroll (ADR-0177); so does a restyle from `<body>`, whose own
/// repaint leaves the fixed box out.
#[test]
fn hover_in_a_fixed_box_damages_where_it_is_drawn() {
    let red = rwg_value::Color::rgb(255, 0, 0);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} .tall{height:1000px} \
         #bar{position:fixed;bottom:0;left:0;width:200px;height:30px;display:flex} \
         #b{width:50px} #b:hover{background-color:#0969da} \
         body.on #bar{color:#ff0000}</style>\
         <div class=tall>x</div><div id=bar><span id=b>Back</span></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    doc.scroll_by(doc.document(), 0.0, 300.0);
    doc.pump(&mut mm);
    assert_eq!(doc.viewport_rect_of(b).unwrap().y, 170.0);
    doc.pointer_moved(Point::new(10.0, 180.0), Modifiers::default(), 0);
    let stats = doc.pump_timed(&mut mm);
    assert!(doc.dom().has_state(b, StateKind::Hover));
    assert_damage_covers(stats.damage, doc.viewport_rect_of(b).unwrap());

    let body = doc.body();
    doc.set_attribute(body, "class", "on");
    let stats = doc.pump_timed(&mut mm);
    assert_damage_covers(stats.damage, doc.viewport_rect_of(b).unwrap());
    assert_eq!(painted_text(&doc, "Back").unwrap().0, red);
    // painted once: `<body>`'s repaint skipped it
    let n = doc
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, DrawCmd::Text { run, .. } if &*run.text == "Back"))
        .count();
    assert_eq!(n, 1);
}

/// ADR-0235: an inline element's background paints under its text, and a
/// `:hover` background on a link paints without a relayout - the link's
/// box is on its line already.
#[test]
fn an_inline_background_paints_under_its_text_and_on_hover() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} a:hover{background-color:#ff0000}</style>\
         <p>see <a id=a href=\"#x\">this</a> and <mark id=m>that</mark></p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let fills = |doc: &Document, c: rwg_value::Color| -> Vec<Rect> {
        doc.display_list()
            .cmds()
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::FillRect { rect, color, .. }
                | DrawCmd::BackgroundRect { rect, color, .. }
                    if *color == c =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect()
    };
    let yellow = rwg_value::Color::rgb(255, 255, 0);
    let red = rwg_value::Color::rgb(255, 0, 0);
    let mark = fills(&doc, yellow);
    assert_eq!(mark.len(), 1, "the mark's fill");
    let first_glyphs = doc
        .display_list()
        .cmds()
        .iter()
        .position(|c| matches!(c, DrawCmd::Glyphs { .. } | DrawCmd::Text { .. }))
        .unwrap();
    let fill_at = doc
        .display_list()
        .cmds()
        .iter()
        .position(|c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == yellow))
        .unwrap();
    assert!(fill_at < first_glyphs, "under the line's text");
    assert!(fills(&doc, red).is_empty());

    let a = doc.query("#a").unwrap();
    doc.set_state(a, StateKind::Hover, true);
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(stats.layout, std::time::Duration::ZERO, "no relayout");
    let link = fills(&doc, red);
    assert_eq!(link.len(), 1, "the hovered link's fill");
    assert!(link[0].right() <= mark[0].x, "before the mark on the line");
}

/// ADR-0235: a click on an inline element's padding is a click on it; on
/// its text, on the innermost element there.
#[test]
fn a_click_on_an_inline_elements_padding_hits_it() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} a{padding:4px 20px}</style>\
         <p id=p>go <a id=a href=\"#x\">li<b id=b>nk</b></a></p>",
    );
    doc.pump(&mut m());
    let (p, a, b) = (
        doc.query("#p").unwrap(),
        doc.query("#a").unwrap(),
        doc.query("#b").unwrap(),
    );
    let (bx, cb) = {
        let d = doc.inner.borrow();
        let il = d.layout.inline_of(p).unwrap();
        let bx = il.boxes.iter().find(|x| x.node == a).unwrap().rect;
        (bx, d.layout.get(p).unwrap().content_box)
    };
    let mid = cb.y + bx.y + bx.h / 2.0;
    // the left padding, before the text; the right one, after `nk`
    assert_eq!(doc.hit_test(Point::new(cb.x + bx.x + 5.0, mid)), Some(a));
    assert_eq!(
        doc.hit_test(Point::new(cb.x + bx.right() - 5.0, mid)),
        Some(a)
    );
    // the padding above the text, outside its line's text
    assert_eq!(
        doc.hit_test(Point::new(cb.x + bx.x + 25.0, cb.y + bx.y + 1.0)),
        Some(a)
    );
    let nk = doc.box_of(b);
    assert!(nk.is_none(), "an inline element has no box of its own");
    assert_eq!(
        doc.hit_test(Point::new(cb.x + bx.right() - 22.0, mid)),
        Some(b)
    );
}

/// ADR-0235: a hover on an inline element repaints its block, not the
/// page, and the damage covers the shadow it gets - and, on the way back,
/// the shadow it loses.
#[test]
fn hover_damage_covers_an_inline_elements_shadow() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} p{margin:40px}          a:hover{box-shadow:0 4px 12px 0 rgba(0,0,0,0.4)}</style>         <p id=p>go <a id=a href=\"#x\">there</a> now</p><p>below</p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let (p, a) = (doc.query("#p").unwrap(), doc.query("#a").unwrap());
    let link = {
        let d = doc.inner.borrow();
        let cb = d.layout.get(p).unwrap().content_box;
        let il = d.layout.inline_of(p).unwrap();
        let r = il.boxes.iter().find(|b| b.node == a).unwrap().rect;
        Rect::new(cb.x + r.x, cb.y + r.y, r.w, r.h)
    };
    let covers = |dmg: Rect| {
        dmg.x <= link.x - 10.0
            && dmg.right() >= link.right() + 10.0
            && dmg.bottom() >= link.bottom() + 14.0
    };
    doc.set_state(a, StateKind::Hover, true);
    let on = doc
        .pump_timed(&mut mm)
        .damage
        .expect("the block, not the page");
    assert!(
        covers(on),
        "damage {on:?} doesn't cover the shadow around {link:?}"
    );
    let shadows = |doc: &Document| {
        doc.display_list()
            .cmds()
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    DrawCmd::BoxShadow { .. } | DrawCmd::BackgroundShadow { .. }
                )
            })
            .count()
    };
    assert_eq!(shadows(&doc), 1, "the link's shadow");
    doc.set_state(a, StateKind::Hover, false);
    let off = doc.pump_timed(&mut mm).damage.expect("the block again");
    assert!(covers(off), "damage {off:?} doesn't clear the old shadow");
    assert_eq!(shadows(&doc), 0);
}

/// ADR-0259: a relayout re-records the whole list, and the damage is
/// where it paints differently - the box that grew and what moved after
/// it, not the window; a new viewport size is all of it.
#[test]
fn a_relayout_damages_only_what_moved() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} div{height:20px; background:#08f} \
         #a{width:50px} #b{width:300px; margin-top:200px}</style>\
         <div id=a></div><div id=b></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "style", "width:80px");
    let stats = doc.pump_timed(&mut mm);
    let damage = stats.damage.expect("a relayout is damage-bounded");
    assert_eq!(damage, Rect::new(0.0, 0.0, 80.0, 20.0));

    // the box grows taller: what's below it moves, and the page's
    // background grows with the page
    doc.set_attribute(a, "style", "width:80px; height:30px");
    let damage = doc.pump_timed(&mut mm).damage.unwrap();
    assert_eq!(damage, Rect::new(0.0, 0.0, 400.0, 250.0));

    doc.set_viewport(Size::new(500.0, 300.0));
    assert_eq!(doc.pump_timed(&mut mm).damage, None, "a new size");
}
