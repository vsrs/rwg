//! Engine tests: one lifecycle for every structural DOM mutation.

use super::*;

#[test]
fn removing_the_target_keeps_it_readable_until_window_bubbles() {
    let mut doc = Document::new();
    doc.load_html("<div id=list><div id=row><button id=b>old</button></div><i id=other></i></div>");
    doc.pump(&mut m());
    let list = doc.query("#list").unwrap();
    let row = doc.query("#row").unwrap();
    let b = doc.query("#b").unwrap();
    let other = doc.query("#other").unwrap();
    doc.on(list, EventKind::KeyDown, move |ctx, event| {
        event.prevent_default();
        ctx.d.el_set_text_content(list, "new");
        assert_eq!(ctx.dom().parent(row), None);
        assert!(ctx.dom().get(other).is_none());
    });
    doc.on_window(EventKind::KeyDown, move |ctx, event| {
        assert_eq!(event.target, b);
        assert_eq!(ctx.dom().parent(b), Some(row));
        assert_eq!(ctx.dom().get_attribute(event.target, "id"), Some("b"));
        ctx.set_attribute(list, "seen", "yes");
    });
    assert!(doc.dispatch_dom_event(b, EventKind::KeyDown));
    assert_eq!(doc.dom().get_attribute(list, "seen"), Some("yes"));
    assert!(doc.dom().get(b).is_none() && doc.dom().get(row).is_none());
}

#[test]
fn capture_replacement_keeps_the_target_until_propagation_stops() {
    let mut doc = Document::new();
    doc.load_html("<div id=list><button id=b>old</button></div>");
    doc.pump(&mut m());
    let list = doc.query("#list").unwrap();
    let b = doc.query("#b").unwrap();
    doc.add_listener(list, EventKind::Click, true, move |ctx, _| {
        ctx.d
            .el_replace_children_with_html(list, "<button id=new>new</button>");
    });
    doc.on(b, EventKind::Click, move |ctx, e| {
        assert_eq!(ctx.dom().parent(b), None);
        assert_eq!(ctx.dom().get_attribute(b, "id"), Some("b"));
        e.stop_propagation();
        ctx.post(move |doc| {
            assert!(doc.dom().get(b).is_none());
            doc.set_attribute(list, "seen", "yes");
        });
    });
    doc.on_window(EventKind::Click, |_, _| panic!("propagation stopped"));
    doc.dispatch_dom_event(b, EventKind::Click);
    assert_eq!(doc.dom().get_attribute(list, "seen"), Some("yes"));
    assert!(doc.query("#new").is_some());
}

#[test]
fn a_target_reinserted_during_dispatch_keeps_its_listeners() {
    let mut doc = Document::new();
    doc.load_html("<div id=old><button id=b>old</button></div><div id=new></div>");
    doc.pump(&mut m());
    let old = doc.query("#old").unwrap();
    let new = doc.query("#new").unwrap();
    let b = doc.query("#b").unwrap();
    doc.on(b, EventKind::Click, move |ctx, _| ctx.d.el_remove_node(b));
    doc.on(old, EventKind::Click, move |ctx, _| {
        ctx.d.el_append_child(new, b)
    });
    doc.on(b, EventKind::KeyDown, |_, e| e.prevent_default());
    doc.dispatch_dom_event(b, EventKind::Click);
    assert_eq!(doc.dom().parent(b), Some(new));
    assert!(doc.dispatch_dom_event(b, EventKind::KeyDown));
}

// --- review2 P0: one lifecycle for every structural DOM mutation --------

#[cfg(feature = "script")]
#[test]
fn js_structural_removals_drop_descendant_script_listeners() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=host><button id=b1>x</button><button id=b2>y</button></div>");
    doc.pump(&mut m());
    doc.eval_script(
        "document.querySelector('#b1').on('click', () => {});\
         document.querySelector('#b2').on('click', () => {});",
    )
    .unwrap();
    assert_eq!(doc.script_listener_count(), 2);

    // innerHTML = "" drops both descendant listeners
    doc.eval_script("document.querySelector('#host').innerHTML = ''")
        .unwrap();
    assert_eq!(doc.script_listener_count(), 0);

    // textContent = ... likewise
    doc.eval_script("document.querySelector('#host').innerHTML = '<span id=c1></span>'")
        .unwrap();
    doc.pump(&mut m());
    doc.eval_script("document.querySelector('#c1').on('click', () => {})")
        .unwrap();
    assert_eq!(doc.script_listener_count(), 1);
    doc.eval_script("document.querySelector('#host').textContent = 'gone'")
        .unwrap();
    assert_eq!(doc.script_listener_count(), 0);

    // remove() of a subtree root drops a *descendant's* listener too
    doc.eval_script("document.querySelector('#host').innerHTML = '<i id=d1><b id=d2></b></i>'")
        .unwrap();
    doc.pump(&mut m());
    doc.eval_script("document.querySelector('#d2').on('click', () => {})")
        .unwrap();
    assert_eq!(doc.script_listener_count(), 1);
    doc.eval_script("document.querySelector('#d1').remove()")
        .unwrap();
    assert_eq!(doc.script_listener_count(), 0);
}

#[cfg(feature = "script")]
#[test]
fn js_removal_evicts_ordinary_wrapper_and_listener_registrations() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=host><button id=gone>x</button></div>");
    doc.pump(&mut m());

    doc.eval_script(
        "const gone = document.querySelector('#gone');\
         globalThis.goneKey = gone.nid;\
         gone.once('click', () => {});",
    )
    .unwrap();
    assert_eq!(
        doc.eval_script("[__els.has(goneKey), __regs.has(goneKey)].join(',')")
            .unwrap(),
        "\"true,true\""
    );

    doc.eval_script("document.querySelector('#gone').remove()")
        .unwrap();
    doc.pump(&mut m());

    assert_eq!(
        doc.eval_script("[__els.has(goneKey), __regs.has(goneKey)].join(',')")
            .unwrap(),
        "\"false,false\"",
        "removing an ordinary node must release its cached wrapper and callbacks"
    );
}

#[cfg(feature = "script")]
#[test]
fn js_removal_fires_component_detached_once_per_node_and_evicts_els() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.att = 0; globalThis.det = 0;\
         class Card extends Element { attached(){ att++; } detached(){ det++; } }</script>\
         <div id=wrap><card id=x></card><card id=y></card></div>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("att").unwrap(), "2");
    assert_eq!(doc.behaviors_of(doc.query("#x").unwrap()), vec!["<card>"]);

    // innerHTML = "" -> both components detach exactly once
    doc.eval_script("document.querySelector('#wrap').innerHTML = ''")
        .unwrap();
    doc.pump(&mut m()); // detached() is posted deferred -> runs on the drain
    assert_eq!(doc.eval_script("det").unwrap(), "2");
    assert!(doc.query("#x").is_none());

    // a fresh <card> gets its **own** instance (the old ones were evicted
    // from `__els`, not reused): `attached()` runs again
    doc.eval_script("document.querySelector('#wrap').innerHTML = '<card id=z></card>'")
        .unwrap();
    doc.pump(&mut m());
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("att").unwrap(), "3");
    assert_eq!(doc.eval_script("det").unwrap(), "2");
}

#[cfg(feature = "script")]
#[test]
fn moving_a_component_between_parents_keeps_one_instance() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.ctorN = 0;\
         class Widget extends Element { constructor(n){ super(n); ctorN++; } }</script>\
         <div id=a><widget id=w></widget></div><div id=b></div>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("ctorN").unwrap(), "1");

    doc.eval_script("document.querySelector('#b').appendChild(document.querySelector('#w'))")
        .unwrap();
    doc.pump(&mut m());
    doc.pump(&mut m());
    // still one instance, still attached under the same key, now under #b
    assert_eq!(doc.eval_script("ctorN").unwrap(), "1");
    assert_eq!(doc.behaviors_of(doc.query("#w").unwrap()), vec!["<widget>"]);
    assert_eq!(
        doc.eval_script("document.querySelector('#w').parentElement.id")
            .unwrap(),
        "\"b\""
    );
}

#[cfg(feature = "script")]
#[test]
fn stale_js_wrapper_cannot_mutate_after_its_node_is_freed() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=host><span id=s>orig</span></div>");
    doc.pump(&mut m());
    doc.eval_script("globalThis.stale = document.querySelector('#s')")
        .unwrap();
    doc.eval_script("document.querySelector('#host').innerHTML = '<span id=fresh></span>'")
        .unwrap();
    doc.pump(&mut m());

    // the stale wrapper's mutations are silently ignored - no panic
    let r = doc
        .eval_script("stale.setAttribute('x','1'); stale.textContent = 'z'; stale.remove(); 'ok'")
        .unwrap();
    assert_eq!(r, "\"ok\"");
    // and the live tree is untouched
    assert!(doc.query("#fresh").is_some());
    assert_eq!(
        doc.dom().get_attribute(doc.query("#fresh").unwrap(), "x"),
        None
    );
}

#[test]
fn element_scroll_repaints_incrementally() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>body{margin:0}\
         #s{width:100px;height:60px;overflow:auto;border:1px solid #000}\
         #tall{width:40px;height:400px;background-color:#f00}\
         .sib{height:10px;background-color:#0f0}</style>\
         <div class=sib></div><div id=s><div id=tall></div></div><div class=sib></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let s = doc.query("#s").unwrap();

    assert!(doc.scroll_by(s, 0.0, 120.0).y > 0.0);
    let stats = doc.pump_timed(&mut mm);
    assert_eq!(stats.restyle, std::time::Duration::ZERO);
    assert_eq!(stats.layout, std::time::Duration::ZERO);
    let dmg = stats
        .damage
        .expect("element scroll should repaint incrementally");
    let bb = doc.box_of(s).unwrap();
    assert!(
        dmg.x <= bb.x + 0.5 && dmg.right() >= bb.right() - 0.5 && dmg.y <= bb.y + 0.5,
        "damage {dmg:?} doesn't cover scroll frame {bb:?}"
    );

    // patched list == a fresh full rebuild
    let incremental = doc.display_list().clone();
    doc.repaint_full();
    assert_eq!(
        incremental.cmds(),
        doc.display_list().cmds(),
        "incremental scroll repaint diverged from a full rebuild"
    );

    // page scroll still goes full (damage = None)
    let page = doc.document();
    if doc.scroll_by(page, 0.0, 50.0).y > 0.0 {
        let ps = doc.pump_timed(&mut mm);
        assert!(ps.damage.is_none(), "page scroll should be a full repaint");
    }
}

#[test]
fn hover_damage_inside_a_scrolled_frame_is_in_viewport_space() {
    // regression (hello): a `:hover` change on a row inside a scrolled
    // `overflow:auto` list produced a damage rect in *document* coords, so
    // the window backend `InvalidateRect`ed the wrong pixels - the row
    // never repainted and stale hover piled up on screen.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} \
         #list{width:120px;height:80px;overflow:auto} \
         .row{height:24px;background-color:#fff} .row:hover{background-color:#eef}</style>\
         <div id=list>\
         <div class=row id=r0></div><div class=row id=r1></div>\
         <div class=row id=r2></div><div class=row id=r3></div>\
         <div class=row id=r4></div><div class=row id=r5></div>\
         <div class=row id=r6></div><div class=row id=r7></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let list = doc.query("#list").unwrap();
    let list_box = doc.box_of(list).unwrap();

    doc.scroll_by(list, 0.0, 60.0); // rows 0-2 now off the top
    doc.pump_timed(&mut mm);
    // establish hover on a visible row, then move to another visible row so
    // the damage is the union of two *on-screen* rows.
    doc.pointer_moved(
        Point::new(10.0, list_box.y + 15.0),
        events::Modifiers::default(),
        0,
    );
    doc.pump_timed(&mut mm);
    doc.pointer_moved(
        Point::new(10.0, list_box.y + 55.0),
        events::Modifiers::default(),
        0,
    );

    let stats = doc.pump_timed(&mut mm);
    let dmg = stats.damage.expect("hover is an incremental repaint");
    // the bug: `damage` was in document space and sat ~60px *below* the list
    // (rows there have doc y 72..120). Scroll-corrected it lands in the
    // list's on-screen box; only the bottom edge needs asserting (a row
    // scrolled above the fold can push the top negative - harmless).
    assert!(
        dmg.y <= list_box.bottom() && dmg.bottom() <= list_box.bottom() + 1.0,
        "hover damage {dmg:?} sits below the list's on-screen box {list_box:?} \
         - not scroll-corrected"
    );
}

#[test]
fn overflow_scroll_moves_content_and_clamps() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} \
         #s{width:100px;height:60px;overflow:auto} \
         #tall{width:40px;height:400px;background-color:#f00}</style>\
         <div id=s><div id=tall></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let s = doc.query("#s").unwrap();
    assert_eq!(doc.scroll_offset(s), Point::ZERO);

    // scroll down 1000 -> clamps to (0, scroll_size - client)
    let moved = doc.scroll_by(s, 0.0, 1000.0);
    assert!(moved.y > 0.0);
    let off = doc.scroll_offset(s);
    assert!(off.y > 300.0 && off.y <= 400.0, "off.y = {}", off.y);

    // the inner box now hit-tests near the top of the scroller
    assert!(doc.pump(&mut mm));
    let tall = doc.query("#tall").unwrap();
    assert_eq!(doc.hit_test(Point::new(20.0, 10.0)), Some(tall));

    // scroll back up past 0 -> clamps
    doc.scroll_by(s, 0.0, -5000.0);
    assert_eq!(doc.scroll_offset(s), Point::ZERO);
}

#[test]
fn page_scrolls_when_content_exceeds_viewport() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} div{height:80px}</style>\
                   <div>a</div><div>b</div><div>c</div><div>d</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let page = doc.document();
    // 4x80 = 320 content, 100 viewport -> range 220
    let moved = doc.scroll_by(page, 0.0, 1000.0);
    assert!(moved.y > 0.0);
    assert!(doc.scroll_offset(page).y >= 200.0);
}

#[test]
fn reserved_gutter_keeps_content_and_hover_out_of_the_bar() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} \
         #s{width:120px;height:80px;overflow:auto;border:1px solid #000; \
            scrollbar-width:10px} \
         .row{height:24px}</style>\
         <div id=s><div class=row id=r0>0</div><div class=row>1</div>\
         <div class=row>2</div><div class=row>3</div><div class=row>4</div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let s = doc.query("#s").unwrap();

    // border-box 120 wide, border 1+1 -> padding box 118; gutter 10 reserved
    // (scrollbar-width:10px, inner/outer 0) -> content window ~108 wide.
    // A row must not extend into the gutter.
    let r0 = doc.query("#r0").unwrap();
    let sb = doc.box_of(s).unwrap();
    let rb = doc.box_of(r0).unwrap();
    assert!(
        rb.right() <= sb.right() - 1.0 - 10.0 + 0.5,
        "row right {} should stop before the gutter (box right {})",
        rb.right(),
        sb.right()
    );

    // a point in the content area (left of the gutter) is NOT a scrollbar hit
    assert!(
        doc.scrollbar_at(Point::new(sb.x + 20.0, sb.y + 20.0))
            .is_none()
    );
    // a point in the gutter IS
    let in_gutter = Point::new(sb.right() - 5.0, sb.y + 20.0);
    let part = doc
        .scrollbar_at(in_gutter)
        .expect("gutter is the scrollbar");
    assert_eq!(part.node, s);
    assert_eq!(part.axis, SbAxis::Y);

    // hit-testing a row: a point in the content area hits the row; a point in
    // the gutter hits the container, not a row
    assert_eq!(doc.hit_test(Point::new(sb.x + 20.0, sb.y + 10.0)), Some(r0));
    assert_eq!(doc.hit_test(in_gutter), Some(s));
}

#[test]
fn scrollbar_hit_and_drag() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #s{width:120px;height:100px;overflow:auto} \
         #tall{height:600px}</style><div id=s><div id=tall>x</div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let s = doc.query("#s").unwrap();

    let g = doc.scrollbar_geom(s).expect("v scrollbar");
    assert!(!g.v_track.is_empty() && g.h_track.is_empty());

    // a point on the thumb hits it
    let mid = g.v_thumb.center();
    let part = doc.scrollbar_at(mid).expect("hit thumb");
    assert_eq!(part.node, s);
    assert_eq!(part.axis, SbAxis::Y);
    assert!(part.on_thumb);

    // drag the thumb to the bottom of the track
    doc.scrollbar_drag_to(part, g.v_track.bottom());
    doc.pump(&mut mm);
    let off = doc.scroll_offset(s).y;
    assert!(off > 400.0, "expected near-max scroll, got {off}");

    // a point on the track below the thumb (not the thumb) is a track hit
    let below = Point::new(g.v_track.center().x, 5.0);
    let tp = doc.scrollbar_at(below).unwrap();
    assert!(!tp.on_thumb);
}

/// ADR-0065 fixture: a tall page of cards with a `:hover` rule.
fn tall_page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    let cards: String = (0..30)
        .map(|i| format!("<div class=card id=c{i}>card {i}</div>"))
        .collect();
    doc.load_html(&format!(
        "<style>body{{margin:0}} .card{{height:40px;background-color:#eee}} \
         .card:hover{{background-color:#f00}}</style>{cards}"
    ));
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

/// The retained list a page scroll patched must equal a fresh recording -
/// commands and spans (splices keep spans in post-order, like a recording).
fn assert_same_as_full_repaint(doc: &mut Document) {
    let patched = doc.display_list().clone();
    doc.repaint_full();
    assert_eq!(&patched, doc.display_list(), "patched list == full repaint");
}

#[test]
fn element_scroll_shell_patch_matches_a_fresh_recording() {
    for extra in [
        "",
        "scrollbar-gutter:overlay;scrollbar-reveal:always",
        "direction:rtl",
    ] {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.load_html(&format!(
            "<style>body{{margin:0}} #sc{{width:200px;height:100px;overflow:auto;{extra}}} \
             #row{{width:500px;height:600px;background:red}} #row:hover{{background:blue}}</style>\
             <div id=sc><div id=row></div></div><button id=outside>Outside</button>"
        ));
        let mut mm = m();
        doc.pump(&mut mm);
        let sc = doc.query("#sc").unwrap();
        for dy in [50.0, 100.0, -150.0] {
            doc.scroll_by(sc, 0.0, dy);
            let mut retained = doc.display_list().clone();
            assert!(
                doc.inner
                    .borrow()
                    .patch_element_scroll(&mut retained, sc)
                    .is_some()
            );
            let stats = doc.pump_timed(&mut mm);
            assert_eq!(stats.layout, std::time::Duration::ZERO);
            assert_same_as_full_repaint(&mut doc);
        }
        doc.scroll_by(sc, 0.0, 30.0);
        let row = doc.query("#row").unwrap();
        doc.set_state(row, StateKind::Hover, true);
        doc.pump(&mut mm);
        assert_same_as_full_repaint(&mut doc);
    }
}

#[test]
fn a_page_scroll_patches_the_list_instead_of_re_recording_it() {
    let mut doc = tall_page();
    let mut mm = m();
    let before = doc.display_list().len();
    doc.scroll_by(doc.document(), 0.0, 100.0);
    assert!(doc.needs_pump());
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.changed);
    assert_eq!(stats.damage, None, "everything moved");
    assert_eq!(stats.layout, std::time::Duration::ZERO);
    assert_eq!(doc.display_list().len(), before, "same commands, patched");
    assert_same_as_full_repaint(&mut doc);

    // back to the top: the transform is recorded (identity) even there
    doc.scroll_by(doc.document(), 0.0, -100.0);
    doc.pump(&mut mm);
    assert_same_as_full_repaint(&mut doc);
}

#[test]
fn page_scroll_with_a_hover_in_the_same_frame() {
    let mut doc = tall_page();
    let mut mm = m();
    let c5 = doc.query("#c5").unwrap();
    doc.scroll_by(doc.document(), 0.0, 120.0);
    doc.set_state(c5, StateKind::Hover, true); // incremental subtree + page patch
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.changed);
    assert_same_as_full_repaint(&mut doc);
    // and a later hover alone is still incremental, in viewport coords
    doc.set_state(c5, StateKind::Hover, false);
    let stats = doc.pump_timed(&mut mm);
    let dmg = stats.damage.expect("incremental after a patched scroll");
    assert_eq!(dmg.y, 5.0 * 40.0 - 120.0);
}

#[test]
fn page_scrollbar_appears_and_hits() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 120.0));
    doc.load_html(
        "<style>body{margin:0} div{height:100px}</style>\
                   <div>a</div><div>b</div><div>c</div><div>d</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let g = doc
        .scrollbar_geom(doc.document())
        .expect("page v scrollbar");
    assert!(!g.v_track.is_empty());
    let part = doc.scrollbar_at(g.v_thumb.center()).unwrap();
    assert_eq!(part.node, doc.document());
    assert!(part.on_thumb);
}

#[test]
fn page_scrollbar_reserves_width_and_reflows_content() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    // no page overflow yet: a single short block
    doc.load_html("<style>body{margin:0} #a{height:60px}</style><div id=a></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    assert_eq!(doc.box_of(a).unwrap().w, 200.0, "no page bar -> full width");
    assert!(doc.scrollbar_geom(doc.document()).is_none());

    // now overflow the page: block taller than the viewport
    doc.set_inner_html(doc.body(), "<div id=b style='height:400px'></div>");
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    // default page scrollbar gutter = 12 + inner 0 + outer 2 = 14
    assert_eq!(
        doc.box_of(b).unwrap().w,
        186.0,
        "content reflows around the 14px page gutter"
    );

    let g = doc
        .scrollbar_geom(doc.document())
        .expect("page v scrollbar");
    assert!(!g.v_track.is_empty());
    // the bar sits in the reserved strip, clear of the content
    assert!(
        g.v_track.x >= 186.0,
        "bar in the gutter, got x={}",
        g.v_track.x
    );
    assert!(g.v_track.right() <= 200.0 + 0.01);
    // a point in the strip hits the page bar
    let part = doc
        .scrollbar_at(Point::new(193.0, 40.0))
        .expect("hit page bar");
    assert_eq!(part.node, doc.document());
    assert_eq!(part.axis, SbAxis::Y);
}

#[test]
fn no_spurious_horizontal_scrollbar_from_padding() {
    // regression: taffy content_size carries start border+padding; that used
    // to trip a phantom h-scrollbar on a padded list.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} .list{height:80px;overflow:auto;padding:4px;border:1px solid #000}\
         .item{padding:6px 10px}</style>\
         <div class=list id=l><div class=item>a</div><div class=item>b</div>\
         <div class=item>c</div><div class=item>d</div><div class=item>e</div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let g = doc.scrollbar_geom(doc.query("#l").unwrap()).unwrap();
    assert!(!g.v_track.is_empty(), "want vertical bar");
    assert!(g.h_track.is_empty(), "unexpected horizontal bar");
}

#[test]
fn scrolled_container_does_not_shadow_siblings_above_it() {
    // regression: a click above a scrolled list used to hit a scrolled-in
    // row because hit_recurse applied the list's scroll offset before
    // checking containment.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} \
         #btn{width:100px;height:30px} \
         #list{height:80px;overflow:auto} .row{height:24px}</style>\
         <div id=btn></div>\
         <div id=list>\
           <div class=row>1</div><div class=row>2</div><div class=row>3</div>\
           <div class=row>4</div><div class=row>5</div><div class=row>6</div>\
         </div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let btn = doc.query("#btn").unwrap();
    let list = doc.query("#list").unwrap();
    assert_eq!(doc.hit_test(Point::new(10.0, 15.0)), Some(btn));
    doc.scroll_by(list, 0.0, 60.0);
    doc.pump(&mut mm);
    // still the button, not a row that scrolled up to y~15 in list space
    assert_eq!(doc.hit_test(Point::new(10.0, 15.0)), Some(btn));
}

#[test]
fn scroll_target_prefers_inner_then_page() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 120.0));
    doc.load_html(
        "<style>body{margin:0} div{height:60px} \
         #box{height:60px;overflow:auto} #inner{height:300px}</style>\
         <div id=box><div id=inner>x</div></div><div>pad</div><div>pad</div><div>pad</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let inner_pt = Point::new(20.0, 20.0);
    assert_eq!(doc.scroll_target_at(inner_pt, 0.0, 50.0), doc.query("#box"));
    // over the padding divs -> page
    let pad_pt = Point::new(20.0, 90.0);
    assert_eq!(
        doc.scroll_target_at(pad_pt, 0.0, 50.0),
        Some(doc.document())
    );
}

#[test]
fn viewport_resize_reflows() {
    let mut doc = Document::new();
    doc.load_html("<style>p{width:50%}</style><p>the quick brown fox jumps over the lazy dog</p>");
    doc.set_viewport(Size::new(400.0, 300.0));
    let mut mm = m();
    doc.pump(&mut mm);
    let p = doc.query("p").unwrap();
    let w1 = doc.box_of(p).unwrap().w;
    doc.set_viewport(Size::new(800.0, 300.0));
    doc.pump(&mut mm);
    let w2 = doc.box_of(p).unwrap().w;
    assert!((w1 - 200.0).abs() < 1.0, "w1={w1}");
    assert!((w2 - 400.0).abs() < 1.0, "w2={w2}");
}

#[test]
fn author_and_ua_css_and_media() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<p id=t>hi</p>");
    doc.add_author_css("#t { color: #ff0000 }");
    let mut mm = m();
    doc.pump(&mut mm);
    let t = doc.query("#t").unwrap();
    assert_eq!(
        doc.computed_style(t).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0)
    );

    // a media rule that only applies at wide viewports
    doc.add_author_css("@media (min-width: 1000px) { #t { color: #0000ff } }");
    doc.pump(&mut mm);
    assert_eq!(
        doc.computed_style(t).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0)
    );
    doc.set_media(rwg_css::cascade::MediaContext {
        viewport_w: 1200.0,
        viewport_h: 800.0,
        device_pixel_ratio: 1.0,
        dark: false,
        ..Default::default()
    });
    doc.pump(&mut mm);
    assert_eq!(
        doc.computed_style(t).unwrap().color,
        rwg_value::Color::rgb(0, 0, 255)
    );

    // set_user_agent_css replaces the built-in sheet
    doc.set_user_agent_css("p { color: #00ff00 }");
    doc.pump(&mut mm);
    // author #t still wins on specificity
    assert_eq!(
        doc.computed_style(t).unwrap().color,
        rwg_value::Color::rgb(0, 0, 255)
    );
}

#[test]
fn background_reports_body_colour_and_viewport_getter() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(123.0, 456.0));
    assert_eq!(doc.viewport(), Size::new(123.0, 456.0));
    doc.load_html("<style>body{background-color:#0a0b0c}</style>");
    doc.pump(&mut m());
    assert_eq!(doc.background(), rwg_value::Color::rgb(0x0a, 0x0b, 0x0c));
}

#[test]
fn set_inner_html_drops_old_listeners() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=host><button id=old>x</button></div>");
    doc.pump(&mut m());
    let host = doc.query("#host").unwrap();
    let old = doc.query("#old").unwrap();
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let h = hits.clone();
    doc.on(old, EventKind::Click, move |_, _| h.set(h.get() + 1));
    assert_eq!(doc.listener_count(), 1);

    doc.set_inner_html(host, "<button id=fresh>y</button>");
    doc.pump(&mut m());
    // the listener on the removed node is gone
    assert_eq!(doc.listener_count(), 0);
    assert!(doc.query("#old").is_none());
    assert!(doc.query("#fresh").is_some());
}

#[test]
fn computed_style_and_dom_accessors() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=a>x</div>");
    doc.pump(&mut m());
    let a = doc.query("#a").unwrap();
    assert!(doc.computed_style(a).is_some());
    assert_eq!(doc.dom().text_content(a), "x");
    // a bogus id has no style
    assert!(
        doc.computed_style(rwg_dom::node_from_key(9_999_999))
            .is_none()
    );
}

#[test]
#[cfg(feature = "script")]
fn unresolved_tags_lists_non_html_elements_only() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<div><user-card></user-card><span>x</span><usercard></usercard>\
         <user-card></user-card><my_widget></my_widget></div>",
    );
    // distinct, sorted, HTML tags excluded, duplicates collapsed
    assert_eq!(
        doc.unresolved_tags(),
        vec!["my_widget", "user-card", "usercard"]
    );

    // a fresh load clears the old set
    doc.load_html("<p>plain</p>");
    assert!(doc.unresolved_tags().is_empty());
}

#[test]
fn key_up_and_key_down_fire_events() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<input id=f>");
    doc.pump(&mut m());
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), true);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    for ty in [EventKind::KeyDown, EventKind::KeyUp] {
        let s = seen.clone();
        doc.on(f, ty, move |_, e| {
            s.borrow_mut().push(e.type_().to_string())
        });
    }
    doc.key_down('a', Code::KeyA, Modifiers::default(), false);
    doc.key_up('a', Code::KeyA, Modifiers::default());
    assert_eq!(*seen.borrow(), vec!["keydown", "keyup"]);
}

#[test]
fn set_value_fires_input_and_updates_attr() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<input id=f>");
    doc.pump(&mut m());
    let f = doc.query("#f").unwrap();
    let n = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = n.clone();
    doc.on(f, EventKind::Input, move |_, _| c.set(c.get() + 1));
    assert!(doc.set_value(f, "hello"));
    assert_eq!(n.get(), 1);
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("hello"));
    // setting the same value again is a no-op
    assert!(!doc.set_value(f, "hello"));
    assert_eq!(n.get(), 1);
}

#[test]
fn class_change_restyles_a_following_sibling_via_combinator() {
    // a `.row + .row` rule means removing `#x`'s class must re-cascade `#y`
    // even though `#y` is not in `#x`'s own subtree (staged invalidation
    // marks the parent subtree for id/class changes).
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>.row{color:#000} .row + .row{color:#f00}</style>\
         <div id=x class=row></div><div id=y class=row></div>",
    );
    doc.pump(&mut m());
    let (x, y) = (doc.query("#x").unwrap(), doc.query("#y").unwrap());
    assert_eq!(
        doc.computed_style(y).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0)
    );

    // drop the class on #x -> `.row + .row` no longer matches #y
    doc.set_attribute(x, "class", "");
    doc.pump(&mut m());
    assert_eq!(
        doc.computed_style(y).unwrap().color,
        rwg_value::Color::BLACK
    );
}

#[test]
fn class_and_id_edits_restyle_only_the_affected_subtree() {
    let mut doc = hit_doc(
        "<style>section{color:black} .hot,#picked{color:red}</style>\
         <div></div><section><span>child</span></section><div></div>",
    );
    let root = doc.query("section").unwrap();
    let child = doc.query("span").unwrap();
    for (attr, value) in [("CLASS", "hot"), ("id", "picked")] {
        doc.set_attribute(root, attr, value);
        assert_eq!(doc.inner.borrow().restyle_roots(), [root]);
        doc.pump(&mut m());
        assert_eq!(
            doc.computed_style(child).unwrap().color,
            rwg_value::Color::rgb(255, 0, 0)
        );
        doc.remove_attribute(root, attr);
        assert_eq!(doc.inner.borrow().restyle_roots(), [root]);
        doc.pump(&mut m());
        assert_eq!(
            doc.computed_style(child).unwrap().color,
            rwg_value::Color::BLACK
        );
    }
}

#[test]
fn sibling_combinators_do_not_widen_a_final_element_edit() {
    let mut doc = hit_doc(
        "<style>.active + div span, #selected ~ div span { color:red }
         section.active, #selected { color:blue }</style>
         <main><div>earlier</div><section><span>child</span></section>tail</main>",
    );
    let menu = doc.query("section").unwrap();
    let child = doc.query("span").unwrap();
    for (attr, value) in [("class", "active"), ("id", "selected")] {
        doc.set_attribute(menu, attr, value);
        assert_eq!(doc.inner.borrow().restyle_roots(), [menu]);
        doc.pump(&mut m());
        assert_eq!(
            doc.computed_style(child).unwrap().color,
            rwg_value::Color::rgb(0, 0, 255)
        );
        doc.remove_attribute(menu, attr);
        assert_eq!(doc.inner.borrow().restyle_roots(), [menu]);
        doc.pump(&mut m());
    }
    // A following element beyond the same text restores the wider scope.
    let parent = doc.query("main").unwrap();
    let next = doc.insert_element_before(parent, "div", None).unwrap();
    let target = doc.insert_element_before(next, "span", None).unwrap();
    doc.pump(&mut m());
    doc.set_attribute(menu, "class", "active");
    assert_eq!(doc.inner.borrow().restyle_roots(), [parent]);
    doc.pump(&mut m());
    assert_eq!(
        doc.computed_style(target).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0)
    );
}

#[test]
fn sibling_links_before_the_subject_and_sheet_replacement_change_the_scope() {
    let mut doc = hit_doc(
        "<style>span{color:black} #active ~ div span{color:red}</style>\
         <section></section><p></p><div><span>child</span></div>",
    );
    let first = doc.query("section").unwrap();
    let child = doc.query("span").unwrap();
    doc.set_attribute(first, "id", "active");
    doc.pump(&mut m());
    assert_eq!(
        doc.computed_style(child).unwrap().color,
        rwg_value::Color::rgb(255, 0, 0)
    );
    doc.remove_attribute(first, "id");
    doc.pump(&mut m());
    assert_eq!(
        doc.computed_style(child).unwrap().color,
        rwg_value::Color::BLACK
    );

    doc.load_html("<div></div><div></div>");
    doc.pump(&mut m());
    let first = doc.query("div").unwrap();
    doc.set_attribute(first, "class", "active");
    assert_eq!(doc.inner.borrow().restyle_roots(), [first]);
}

#[test]
fn reverse_class_writes_share_only_updated_sibling_styles() {
    let mut doc = hit_doc(&format!(
        "<style>.hot{{color:red}}</style>{}",
        "<div>x</div>".repeat(12)
    ));
    let rows = doc.query_all("div");
    // Both the short sort and the sibling walk must resolve the earlier
    // element first. The untouched tail must stay outside the scope.
    for count in [2, 10] {
        for &row in rows[..count].iter().rev() {
            doc.set_attribute(row, "class", "hot");
        }
        assert_eq!(doc.inner.borrow().restyle_roots(), rows[..count]);
        doc.pump(&mut m());
        for &row in &rows[..count] {
            assert_eq!(
                doc.computed_style(row).unwrap().color,
                rwg_value::Color::rgb(255, 0, 0)
            );
            doc.remove_attribute(row, "class");
        }
        doc.pump(&mut m());
    }
}

#[test]
fn sparse_sibling_restyles_follow_document_order_across_a_move() {
    let mut doc = hit_doc(&"<div></div>".repeat(1000));
    let rows = doc.query_all("div");
    let parent = doc.dom().parent(rows[0]).unwrap();
    let mut expected: Vec<_> = rows.iter().step_by(10).copied().collect();
    for moved in [false, true] {
        if moved {
            let last = expected.pop().unwrap();
            doc.inner
                .borrow_mut()
                .el_insert_before(parent, last, Some(rows[0]));
            doc.pump(&mut m());
            expected.insert(0, last);
        }
        assert_eq!(
            doc.dom()
                .node(parent)
                .flags
                .contains(NodeFlags::CHILDREN_IN_KEY_ORDER),
            !moved
        );
        for i in 0..100 {
            doc.set_attribute(
                rows[(i * 37 % 100) * 10],
                "class",
                if moved { "b" } else { "a" },
            );
        }
        {
            let mut d = doc.inner.borrow_mut();
            d.dom.clear_flags(rows[0], rwg_dom::DIRTY_FLAGS);
            d.dom.mark_restyle_subtree(rows[0]);
            assert_eq!(d.dom.dirty_nodes().len(), 101);
            assert_eq!(d.restyle_roots(), expected);
            // A dirty ancestor rules out the sibling shortcut.
            d.dom.mark_restyle_subtree(parent);
            assert_eq!(d.restyle_roots(), [parent]);
        }
        doc.pump(&mut m());
    }
}

#[test]
fn restyle_roots_are_minimal_and_scoped() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<div id=p><span id=c1></span><span id=c2></span></div>\
         <div id=q><b id=d></b></div>",
    );
    doc.pump(&mut m());
    let (p, c1, c2, d) = (
        doc.query("#p").unwrap(),
        doc.query("#c1").unwrap(),
        doc.query("#c2").unwrap(),
        doc.query("#d").unwrap(),
    );

    // dirty a parent AND one of its children AND an unrelated subtree
    doc.set_attribute(p, "data-k", "1"); // marks #p's subtree
    doc.set_attribute(c1, "data-k", "1"); // covered by #p
    doc.set_attribute(d, "data-k", "1"); // independent

    let roots = doc.inner.borrow().restyle_roots();
    // #c1 is dropped (nested under #p); the two disjoint roots remain
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&p) && roots.contains(&d));
    assert!(!roots.contains(&c1) && !roots.contains(&c2));

    // nothing dirty -> no roots
    doc.pump(&mut m());
    assert!(doc.inner.borrow().restyle_roots().is_empty());
}

#[test]
fn restyle_roots_of_a_mass_mutation_come_from_one_tree_walk() {
    // > 64 recorded dirty nodes: the DFS fallback (ADR-0069) - same answer
    // as the per-node ancestor check, in document order
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    let mut html = String::from("<div id=outer><b id=inner></b></div>");
    for i in 0..80 {
        html.push_str(&format!("<i id=n{i}></i>"));
    }
    doc.load_html(&html);
    doc.pump(&mut m());
    let ids: Vec<NodeId> = (0..80)
        .map(|i| doc.query(&format!("#n{i}")).unwrap())
        .collect();
    // dirty them back to front, plus a parent and its child
    for &n in ids.iter().rev() {
        doc.set_attribute(n, "data-k", "1");
    }
    let (outer, inner) = (doc.query("#outer").unwrap(), doc.query("#inner").unwrap());
    doc.set_attribute(inner, "data-k", "1");
    doc.set_attribute(outer, "data-k", "1");
    assert!(doc.dom().dirty_nodes().len() > 64, "takes the walk");

    let roots = doc.inner.borrow().restyle_roots();
    let mut want = vec![outer];
    want.extend(&ids);
    assert_eq!(roots, want, "#inner is covered by #outer; document order");
}

#[test]
fn a_full_restyle_classifies_geometry_and_element_set_changes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>#d{display:block;width:40px;height:10px}         @media (prefers-color-scheme: dark){#d{width:80px}}</style>         <div id=d></div><div id=box><span id=s></span></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let d = doc.query("#d").unwrap();
    assert_eq!(doc.box_of(d).unwrap().w, 40.0);
    // a media flip that moves geometry: classified Layout
    doc.set_dark_mode(true);
    doc.pump(&mut mm);
    assert_eq!(doc.box_of(d).unwrap().w, 80.0);
    // the same number of styled elements, but a different set (one
    // replaced in the same frame as a full restyle)
    let bx = doc.query("#box").unwrap();
    doc.set_inner_html(bx, "<em id=e style=\"display:block;height:12px\"></em>");
    doc.set_dark_mode(false);
    doc.pump(&mut mm);
    let e = doc.query("#e").unwrap();
    assert_eq!(doc.box_of(e).unwrap().h, 12.0);
    assert_eq!(doc.box_of(d).unwrap().w, 40.0);
}

#[test]
fn resource_starts_loading_then_becomes_ready_after_a_pump() {
    use rwg_resources::testing::StaticSchemeHandler;

    let handler = StaticSchemeHandler::new(["app"]).with(
        "app:///a.png",
        b"\x89PNG".to_vec(),
        Some("image/png"),
    );
    crate::host::register_scheme(handler);
    let mut doc = Document::new();

    let url = Url::parse("app:///a.png").unwrap();
    // first ask: dispatched but not back yet
    assert!(matches!(doc.resource(&url), ResourceState::Loading));

    // wait for the worker thread to deliver the result, then let a pump
    // pick it up (mirrors what `pump_once` does every frame, ADR-0041).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let mut mm = m();
        doc.pump(&mut mm);
        if doc.resource(&url).ready().is_some() || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::yield_now();
    }
    let state = doc.resource(&url);
    let resp = state.ready().expect("resource should be Ready by now");
    assert_eq!(resp.bytes, b"\x89PNG");
}

#[test]
fn background_image_resolves_and_paints_once_the_resource_is_ready() {
    use rwg_gfx::DrawCmd;
    use rwg_resources::testing::StaticSchemeHandler;

    // a throwaway 2x2 PNG - same construction as rwg-image's own test.
    let pixels: Vec<u8> = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let rgba = image::RgbaImage::from_raw(2, 2, pixels).unwrap();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();

    let handler = StaticSchemeHandler::new(["app"]).with("app:///bg.png", png, Some("image/png"));
    crate::host::register_scheme(handler);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html(
        "<style>body{margin:0}#x{width:10px;height:10px;background-image:url(app:///bg.png)}</style>\
         <div id=x></div>",
    );

    let has_image = |doc: &Document| {
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let painted = doc.pump_timed(&mut m());
        if has_image(&doc) {
            assert_eq!(painted.layout, std::time::Duration::ZERO);
        }
        if has_image(&doc) || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::yield_now();
    }
    assert!(
        has_image(&doc),
        "background-image never made it into the display list"
    );
    let (count, _) = crate::host::resource_stats();
    doc.remove(doc.query("#x").unwrap());
    doc.pump(&mut m());
    crate::host::purge_unused_resources();
    assert!(crate::host::resource_stats().0 < count);
}

#[test]
fn img_with_no_size_gets_its_natural_size_and_paints_once_ready() {
    use rwg_gfx::DrawCmd;
    use rwg_resources::testing::StaticSchemeHandler;
    use rwg_resources::{LoadError, Response, SchemeHandler};
    use std::sync::{Mutex, mpsc};

    struct Held {
        inner: StaticSchemeHandler,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl SchemeHandler for Held {
        fn schemes(&self) -> &[&str] {
            &["app"]
        }
        fn get(&self, url: &Url) -> Result<Response, LoadError> {
            let _ = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5));
            self.inner.get(url)
        }
    }

    // a throwaway 4x2 PNG (2:1 aspect ratio) - same construction as
    // rwg-image's own test.
    let pixels: Vec<u8> = vec![255u8; 4 * 2 * 4];
    let rgba = image::RgbaImage::from_raw(4, 2, pixels).unwrap();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();

    let handler = StaticSchemeHandler::new(["app"]).with("app:///a.png", png, Some("image/png"));
    let (release, held) = mpsc::channel();
    crate::host::register_scheme(Held {
        inner: handler,
        release: Mutex::new(held),
    });
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html("<style>body{margin:0}</style><img id=x src=app:///a.png>");
    let x = doc.query("#x").unwrap();

    // Hold the prefetched resource until after the first pump: no intrinsic
    // size yet - width stretches to the container like any other block-level
    // `auto` box (rwg-layout's own default for a replaced element with
    // nothing to size from), height hugs empty content (0).
    doc.pump(&mut m());
    assert_eq!(doc.box_of(x), Some(Rect::new(0.0, 0.0, 100.0, 0.0)));
    release.send(()).unwrap();

    let is_sized = |doc: &Document| doc.box_of(x) == Some(Rect::new(0.0, 0.0, 4.0, 2.0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !is_sized(&doc) && std::time::Instant::now() < deadline {
        doc.pump(&mut m());
        std::thread::yield_now();
    }
    assert!(
        is_sized(&doc),
        "img never took its decoded natural size (4x2)"
    );
    assert!(
        doc.display_list().cmds().iter().any(|c| matches!(
            c,
            DrawCmd::Image { tile: false, .. } | DrawCmd::BackgroundImage { tile: false, .. }
        )),
        "img never painted (stretched, not tiled)"
    );
}

#[test]
fn the_host_waker_fires_when_a_resource_completes() {
    use rwg_resources::testing::StaticSchemeHandler;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let handler = StaticSchemeHandler::new(["app"]).with("app:///a.png", b"x".to_vec(), None);
    let woken = Arc::new(AtomicBool::new(false));
    let woken_in_waker = Arc::clone(&woken);
    crate::host::register_scheme(handler);
    crate::host::set_waker(move || woken_in_waker.store(true, Ordering::SeqCst));
    let doc = Document::new();

    doc.resource(&Url::parse("app:///a.png").unwrap());

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !woken.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(woken.load(Ordering::SeqCst), "waker was never called");
}

#[test]
fn documents_share_the_hosts_loads_and_a_purge_frees_what_none_uses() {
    use rwg_resources::testing::StaticSchemeHandler;

    let handler = StaticSchemeHandler::new(["app"])
        .with("app:///a", b"aaaa".to_vec(), None)
        .with("app:///b", b"bb".to_vec(), None);
    crate::host::register_scheme(handler);
    let (a, b) = (
        Url::parse("app:///a").unwrap(),
        Url::parse("app:///b").unwrap(),
    );
    let mut one = Document::new();
    let mut two = Document::new();
    one.pump(&mut m());
    two.pump(&mut m());
    assert!(!two.needs_pump());
    one.resource(&a);
    two.resource(&a);
    two.resource(&b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (one.resource(&a).ready().is_none() || two.resource(&b).ready().is_none())
        && std::time::Instant::now() < deadline
    {
        one.pump(&mut m());
        std::thread::yield_now();
    }
    // one entry per URL, whichever documents asked
    assert_eq!(crate::host::resource_stats(), (2, 6));
    // the second document is told too, though only the first pumped
    assert!(two.needs_pump());

    // `two` goes: what only it used is purged, what `one` uses stays
    drop(two);
    crate::host::purge_unused_resources();
    assert_eq!(crate::host::resource_stats(), (1, 4));
    // a new page releases the old one's
    one.load_html("<p>x</p>");
    crate::host::purge_unused_resources();
    assert_eq!(crate::host::resource_stats(), (0, 0));
}

// --- the focused element leaves the document (ADR-0274) ---------------------

/// Removing the focused element leaves nothing focused: no reader sees a
/// freed node (the host asks `caret_blink` right after a pump; it panicked
/// on one), and the ancestors still there lose `:focus-within`.
#[test]
fn removing_the_focused_element_leaves_nothing_focused() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=box><input id=field><button id=b>x</button></div>");
    doc.pump(&mut m());
    let (field, boxed) = (doc.query("#field").unwrap(), doc.query("#box").unwrap());
    doc.set_focus(Some(field), true);
    doc.pump(&mut m());
    assert!(doc.caret_blink().is_some(), "a focused field blinks");
    assert!(doc.dom().has_state(boxed, StateKind::FocusWithin));

    doc.remove(field);
    // before the next pump: no panic, no caret
    assert_eq!(doc.caret_blink(), None);
    doc.pump(&mut m());
    assert_eq!(doc.focused(), None);
    assert_eq!(doc.caret_blink(), None);
    assert!(!doc.dom().has_state(boxed, StateKind::FocusWithin));

    // a button: the same, and Tab starts over from the top
    let b = doc.query("#b").unwrap();
    doc.set_focus(Some(b), false);
    doc.pump(&mut m());
    doc.set_inner_html(boxed, "<button id=c>y</button>");
    doc.pump(&mut m());
    assert_eq!(doc.focused(), None);
    assert!(!doc.dom().has_state(boxed, StateKind::FocusWithin));
    doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(doc.focused(), doc.query("#c"));
}

/// A component's render that drops the focused button - the calculator's
/// Clear, gone with the list it cleared - leaves nothing focused in the
/// same pump.
#[cfg(feature = "script")]
#[test]
fn a_render_that_drops_the_focused_button_leaves_nothing_focused() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<item-list id=l></item-list><script>
         class ItemList extends Element {
           items = [1, 2];
           render() {
             return this.items.length ? <button class=\"clear\">Clear</button> : <span>empty</span>;
           }
           ['on click at button.clear']() { this.componentUpdate({ items: [] }); }
         }
         </script>",
    );
    doc.pump(&mut m());
    let clear = doc.query("button.clear").unwrap();
    let b = doc.box_of(clear).unwrap();
    let p = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    assert_eq!(doc.focused(), Some(clear), "a click focuses the button");
    doc.pump(&mut m());
    assert!(doc.query("button.clear").is_none(), "the render dropped it");
    assert_eq!(doc.focused(), None);
    assert_eq!(doc.caret_blink(), None);
}

/// A close handler can remove its own focused button and queue focus into
/// the next document. Both operations settle in the same pump.
#[cfg(feature = "script")]
#[test]
fn focus_transfer_after_component_removes_its_focused_button() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<focus-transfer id=tabs></focus-transfer><input id=editor><script>
         class FocusTransfer extends Element {
           render() {
             return this.closed ? <span>Closed</span> :
               <div id=\"old-group\"><button id=\"close\">Close</button></div>;
           }
           async ['on click at button']() {
             await Promise.resolve();
             this.componentUpdate({closed:true});
             document.querySelector('#editor').focus();
           }
         }
         </script>",
    );
    doc.pump(&mut m());
    let button = doc.query("#close").unwrap();
    let old_group = doc.query("#old-group").unwrap();
    let tabs = doc.query("#tabs").unwrap();
    let editor = doc.query("#editor").unwrap();
    let b = doc.box_of(button).unwrap();
    let point = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_down(point, MouseButton::Left, Modifiers::default());
    doc.pointer_up(point, MouseButton::Left, Modifiers::default());
    assert_eq!(doc.focused(), Some(button));

    doc.pump(&mut m());

    assert!(doc.dom().get(button).is_none());
    assert!(doc.dom().get(old_group).is_none());
    assert_eq!(doc.focused(), Some(editor));
    assert!(doc.dom().has_state(editor, StateKind::Focus));
    assert!(!doc.dom().has_state(tabs, StateKind::FocusWithin));
}
