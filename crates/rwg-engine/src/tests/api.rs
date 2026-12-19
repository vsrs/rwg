//! Engine tests: the `Document` API: `DocumentRemote`, event paths, coverage rounds.

use super::*;

// --- removing nodes ------------------------------------------------

#[test]
fn remove_takes_a_node_and_its_subtree_and_its_behaviors() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html("<div id=a><input type=checkbox id=c><b>x</b></div><p id=p>y</p>");
    doc.pump(&mut m());
    let (a, c, p) = (
        doc.query("#a").unwrap(),
        doc.query("#c").unwrap(),
        doc.query("#p").unwrap(),
    );
    assert_eq!(doc.behaviors_of(c), ["checkbox"]);
    let below = doc.box_of(p).unwrap().y;
    doc.remove(a);
    assert!(doc.dom().get(a).is_none() && doc.dom().get(c).is_none());
    assert!(doc.behaviors_of(c).is_empty(), "its behaviors went with it");
    doc.pump(&mut m());
    assert!(doc.box_of(p).unwrap().y < below, "what followed moves up");
    // a freed id, or the document itself, is refused
    assert_eq!(doc.try_remove(a), Err(DocumentError::NoSuchNode(a)));
    let root = doc.document();
    assert!(doc.try_remove(root).is_err());
    assert!(doc.dom().get(root).is_some());
}

// --- DocumentRemote (ADR-0061) ------------------------------------

#[test]
fn remote_post_from_another_thread_wakes_and_runs_in_order_on_pump() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let wakes = Arc::new(AtomicUsize::new(0));
    let w = Arc::clone(&wakes);
    crate::host::set_waker(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html("<div id=a></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    assert!(!doc.needs_pump());

    let remote = doc.remote();
    std::thread::spawn(move || {
        for i in 0..3 {
            assert!(remote.post(move |d: &mut Document| {
                let a = d.query("#a").unwrap();
                let prev = d.dom().get_attribute(a, "log").unwrap_or("").to_string();
                d.set_attribute(a, "log", &format!("{prev}{i}"));
            }));
        }
    })
    .join()
    .unwrap();

    assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake for a batch");
    assert!(doc.needs_pump(), "queued tasks make the document dirty");
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    assert_eq!(
        doc.dom().get_attribute(a, "log"),
        Some("012"),
        "posting order"
    );
    assert!(!doc.needs_pump());
}

#[test]
fn remote_posts_during_a_drain_wake_the_next_batch() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut doc = Document::new();
    doc.pump(&mut m());
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    crate::host::set_waker(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let r = doc.remote();
    r.post(|doc| {
        for _ in 0..100 {
            assert!(doc.remote().post(|_| {}));
        }
    });
    doc.pump(&mut m());
    assert!(doc.needs_pump());
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    doc.pump(&mut m());
    assert!(!doc.needs_pump());
}

#[test]
fn behavior_frames_reuse_the_root_buffer_without_leaking_paint_roots() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(&"<button>b</button>".repeat(128));
    doc.pump(&mut m());
    let capacity = doc.inner.borrow().repaint_buf.capacity();
    assert!(capacity >= 128);
    for _ in 0..3 {
        assert!(!doc.pump(&mut m()));
        let d = doc.inner.borrow();
        assert_eq!(d.repaint_buf.capacity(), capacity);
        assert!(d.repaint_buf.is_empty());
    }
}

#[test]
fn queued_subtree_paint_survives_a_cleared_wake_flag() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100., 100.));
    doc.load_html("<div>paint me</div>");
    doc.pump(&mut m());
    let node = doc.query("div").unwrap();
    doc.request_paint(node);
    // The host wake flag is cleared at the end of a bounded pump.
    doc.dirty_flag.set(false);
    assert!(doc.has_pending_work());
    assert!(doc.needs_pump());
    let stats = doc.pump_timed(&mut m());
    assert!(stats.changed);
    assert!(stats.layout.is_zero());
    assert!(!doc.has_pending_work());
    assert!(!doc.needs_pump());
}

#[test]
fn remote_task_request_paint_lands_in_the_same_frame() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html("<style>body{margin:0} #a{height:20px}</style><div id=a></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    doc.remote()
        .post(move |d: &mut Document| d.request_paint(a));
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.changed, "repainted in the pump that ran the task");
    assert_eq!(stats.layout, std::time::Duration::ZERO, "paint only");
    let dmg = stats
        .damage
        .expect("a subtree-scoped (incremental) repaint");
    assert_eq!(dmg, doc.box_of(a).unwrap());
}

#[test]
fn remote_refuses_posts_once_the_document_is_gone() {
    let doc = Document::new();
    let remote = doc.remote();
    assert!(remote.is_alive());
    drop(doc);
    assert!(!remote.is_alive());
    assert!(!remote.post(|_| unreachable!("never runs")));
}

// --- coverage round 2026-10-11 (ADR-0074) ------------------------------------

#[test]
fn request_paint_repaints_just_that_node_and_ignores_a_freed_one() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<style>body{margin:0} #a{display:block;width:50px;height:20px}</style><div id=a></div><div id=b></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let a = doc.query("#a").unwrap();
    let ab = doc.box_of(a).unwrap();
    doc.request_paint(a);
    assert!(doc.needs_pump());
    assert_damage_covers(doc.pump_timed(&mut mm).damage, ab);
    // a freed node: nothing to do
    let b = doc.query("#b").unwrap();
    let body = doc.body();
    doc.set_inner_html(body, "");
    doc.pump(&mut mm);
    doc.request_paint(b);
    assert!(!doc.needs_pump());
}

#[test]
fn background_falls_back_to_the_html_colour_then_white() {
    let bg = |css: &str| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(100.0, 100.0));
        doc.load_html(&format!("<style>{css}</style><p>x</p>"));
        doc.pump(&mut m());
        doc.background()
    };
    assert_eq!(bg(""), rwg_value::Color::WHITE, "UA body white");
    assert_eq!(
        bg("body{background-color:#102030}"),
        rwg_value::Color::rgb(0x10, 0x20, 0x30)
    );
    // a transparent body shows the root's colour (styled since ADR-0073)
    assert_eq!(
        bg("body{background-color:transparent} html{background-color:#405060}"),
        rwg_value::Color::rgb(0x40, 0x50, 0x60)
    );
    assert_eq!(
        bg("body{background-color:transparent}"),
        rwg_value::Color::WHITE
    );
}

#[test]
fn queries_and_set_text_reject_what_they_cannot_handle() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html("<p id=p>x<!--c--></p>");
    doc.pump(&mut m());
    assert!(doc.query_all("p[").is_empty(), "invalid selector");
    assert_eq!(doc.query_all("p").len(), 1);
    let p = doc.query("#p").unwrap();
    let comment = doc.dom().children(p).nth(1).unwrap();
    doc.set_text(comment, "nope"); // neither text nor element: ignored
    assert_eq!(doc.dom().text_content(p), "x");
}

#[test]
fn a_fragment_finds_ids_legacy_names_and_quotes_untrusted_text() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} div{display:block;height:300px}</style>\
         <div></div><a id=byid></a><div></div><a name=old></a>\
         <div></div><a name='q&quot;b\\c'></a><div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let root = doc.document();
    assert!(doc.scroll_to_fragment("byid"));
    let y1 = doc.scroll_offset(root).y;
    assert!(doc.scroll_to_fragment("old"), "legacy <a name>");
    let y2 = doc.scroll_offset(root).y;
    assert!(y2 > y1);
    // a name with a quote and a backslash: escaped, not a broken selector
    assert!(doc.scroll_to_fragment("q\"b\\c"));
    assert!(doc.scroll_offset(root).y > y2);
    assert!(!doc.scroll_to_fragment("missing"));
    assert!(doc.scroll_to_fragment("top"));
    assert_eq!(doc.scroll_offset(root).y, 0.0);
}

#[test]
fn a_horizontal_scrollbar_is_hit_and_dragged() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #s{display:block;width:200px;height:100px;overflow-x:scroll;overflow-y:hidden}\
         #w{display:block;width:800px;height:40px}</style><div id=s><div id=w></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let s = doc.query("#s").unwrap();
    let g = doc.scrollbar_geom(s).expect("a horizontal bar");
    assert!(!g.h_track.is_empty());
    let p = Point::new(g.h_thumb.x + 2.0, g.h_thumb.y + g.h_thumb.h / 2.0);
    let part = doc.scrollbar_at(p).expect("hit");
    assert_eq!(part.axis, SbAxis::X);
    assert!(part.on_thumb);
    // drag the thumb to the far end: scrolled to the end of the range
    doc.scrollbar_drag_to(part, g.h_track.right());
    let range = 800.0 - 200.0;
    assert!(
        (doc.scroll_offset(s).x - range).abs() < 1.0,
        "{:?}",
        doc.scroll_offset(s)
    );
    doc.scrollbar_drag_to(part, g.h_track.x - 50.0);
    assert_eq!(doc.scroll_offset(s).x, 0.0, "clamped at the start");
}

#[test]
fn css_cursor_keywords_map_to_icons() {
    use CursorIcon::*;
    for (kw, icon) in [
        ("pointer", Pointer),
        ("text", Text),
        ("vertical-text", Text),
        ("wait", Wait),
        ("progress", Progress),
        ("help", Help),
        ("crosshair", Crosshair),
        ("cell", Crosshair),
        ("move", Move),
        ("grab", Move),
        ("grabbing", Move),
        ("all-scroll", Move),
        ("not-allowed", NotAllowed),
        ("no-drop", NotAllowed),
        ("ew-resize", EwResize),
        ("col-resize", EwResize),
        ("e-resize", EwResize),
        ("w-resize", EwResize),
        ("ns-resize", NsResize),
        ("row-resize", NsResize),
        ("n-resize", NsResize),
        ("s-resize", NsResize),
        ("nesw-resize", NeswResize),
        ("ne-resize", NeswResize),
        ("sw-resize", NeswResize),
        ("nwse-resize", NwseResize),
        ("nw-resize", NwseResize),
        ("se-resize", NwseResize),
        ("none", Hidden),
        ("default", Default),
        ("auto", Default),
        ("zoom-in", Default),
    ] {
        assert_eq!(CursorIcon::from_css(kw), icon, "{kw}");
    }
}

#[test]
fn scroll_padding_shorthand_forms_shape_scroll_into_view() {
    // the target is scrolled so it sits `scroll-padding-top` below the top
    let top_after = |pad: &str| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(200.0, 100.0));
        doc.load_html(&format!(
            "<style>body{{margin:0}} #s{{display:block;height:100px;overflow-y:scroll;scroll-padding:{pad}}}\
             .f{{display:block;height:300px}} #t{{display:block;height:10px}}</style>\
             <div id=s><div class=f></div><div id=t></div><div class=f></div></div>"
        ));
        let mut mm = m();
        doc.pump(&mut mm);
        let t = doc.query("#t").unwrap();
        doc.scroll_into_view(t);
        let s = doc.query("#s").unwrap();
        doc.scroll_offset(s).y
    };
    // 300 = the target's top; it lands `padding-top` below the scrollport top
    assert_eq!(
        top_after("0"),
        300.0 - 90.0,
        "no padding: aligned to the bottom edge"
    );
    assert_eq!(
        top_after("20px 5px"),
        300.0 - 20.0 - (100.0 - 20.0 - 20.0 - 10.0),
        "2 values"
    );
    assert_eq!(top_after("auto"), 300.0 - 90.0, "auto = 0");
}

// --- event paths and document order (ADR-0129) --------------------------------

/// An event bubbles through every ancestor of a deep target (deeper than
/// the path buffer's inline 8), in order.
#[test]
fn deep_event_path_bubbles_through_every_ancestor() {
    let mut html = String::new();
    for i in 0..40 {
        html.push_str(&format!("<div id=d{i}>"));
    }
    html.push('x');
    for _ in 0..40 {
        html.push_str("</div>");
    }
    let mut doc = transition_doc("", &html);
    let seen = Rc::new(RefCell::new(Vec::new()));
    for i in 0..40 {
        let n = doc.query(&format!("#d{i}")).unwrap();
        let s = seen.clone();
        doc.on(n, EventType::parse("ping"), move |_, _| {
            s.borrow_mut().push(i)
        });
    }
    let target = doc.query("#d39").unwrap();
    doc.dispatch_event(Event::new(EventType::parse("ping"), target));
    let got = seen.borrow().clone();
    assert_eq!(got, (0..40).rev().collect::<Vec<_>>());
}
