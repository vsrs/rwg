//! Engine tests: scrollbars, smooth scrolling, the wheel, scroll events.

use super::*;

// --- overlay scrollbar auto-hide (ADR-0100) -----------------------------------

/// An overlay scrollbar shows after a scroll, holds, fades, and is gone -
/// for an element and for the page; the host is told when to wake.
#[test]
fn overlay_scrollbars_show_on_scroll_and_fade() {
    let mut doc = transition_doc(
        "html { scrollbar-gutter: overlay } body { margin: 0 }          #o { width: 200px; height: 50px; overflow: auto; scrollbar-gutter: overlay }          .tall { height: 500px }",
        "<div id=o><div class=tall></div></div><div class=tall></div>",
    );
    let o = doc.query("#o").unwrap();
    let pill = |doc: &Document| {
        doc.display_list()
            .cmds()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::FillRoundRect { color, .. }
                | DrawCmd::BackgroundRoundRect { color, .. }
                    if color.r == 0 && color.a > 0 =>
                {
                    Some(color.a)
                }
                _ => None,
            })
            .collect::<Vec<u8>>()
    };
    assert!(pill(&doc).is_empty(), "both hidden at first");

    doc.scroll_by(o, 0.0, 10.0);
    frame(&mut doc, 0.0);
    assert_eq!(pill(&doc), [110], "the element's pill");
    assert!(!doc.animating(), "holding needs no frames");
    assert_eq!(
        doc.next_timer_in(),
        Some(1000.0),
        "wake when the fade starts"
    );
    frame(&mut doc, 1150.0);
    assert_eq!(pill(&doc), [55], "half-way through the fade");
    assert!(doc.animating());
    frame(&mut doc, 1300.0);
    assert!(pill(&doc).is_empty(), "faded out");
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in(), None);

    // the page
    let root = doc.document();
    doc.set_animation_time(1400.0);
    doc.scroll_by(root, 0.0, 20.0);
    frame(&mut doc, 1400.0);
    assert_eq!(pill(&doc), [100], "the page's pill");
    frame(&mut doc, 2550.0);
    assert_eq!(pill(&doc), [50]);
    frame(&mut doc, 2700.0);
    assert!(pill(&doc).is_empty());
}

// --- scrollbar-reveal (ADR-0105) -----------------------------------------------

/// A 200x50 overlay scroller `#o` with `css` added, in a page whose own
/// bar is overlay too; the overlay pills' alphas painted now (110 an
/// element's, 100 the page's); the centre of `#o`'s vertical bar strip.
fn reveal_doc(css: &str) -> (Document, NodeId, Point) {
    let doc = transition_doc(
        &format!(
            "html {{ scrollbar-gutter: overlay }} body {{ margin: 0 }}              #o {{ width: 200px; height: 50px; overflow: auto; scrollbar-gutter: overlay }}              .tall {{ height: 500px }} {css}"
        ),
        "<div id=o><div class=tall></div></div><div class=tall></div>",
    );
    let o = doc.query("#o").unwrap();
    let t = doc.scrollbar_geom(o).unwrap().v_track;
    (doc, o, Point::new(t.x + t.w / 2.0, t.y + t.h / 2.0))
}

fn pills(doc: &Document) -> Vec<u8> {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRoundRect { color, .. } | DrawCmd::BackgroundRoundRect { color, .. }
                if color.r == 0 && color.a > 0 =>
            {
                Some(color.a)
            }
            _ => None,
        })
        .collect()
}

fn move_at(doc: &mut Document, ms: f64, p: Point, held: u8) -> bool {
    doc.set_animation_time(ms);
    doc.pointer_moved(p, Modifiers::default(), held)
}

#[test]
fn thumb_capture_leaves_content_once_and_restores_hover_at_release() {
    let (mut doc, port, _) = reveal_doc("#o { scrollbar-reveal: always }");
    let child = doc.query("#o .tall").unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    for kind in [
        EventKind::MouseLeave,
        EventKind::MouseEnter,
        EventKind::MouseMove,
    ] {
        let seen = events.clone();
        doc.on(child, kind, move |_, _| seen.borrow_mut().push(kind));
    }
    let p = doc.scrollbar_geom(port).unwrap().v_thumb.center();
    move_at(&mut doc, 0.0, p, 0);
    frame(&mut doc, 150.0);
    assert!(doc.dom().has_state(child, StateKind::Hover));
    events.borrow_mut().clear();
    let part = doc.scrollbar_at(p).unwrap();
    doc.scrollbar_drag_start(part, p);
    assert!(!doc.dom().has_state(child, StateKind::Hover));
    assert!(doc.dom().has_state(port, StateKind::Hover));
    for i in 1..=3 {
        doc.scrollbar_drag_to(part, part.thumb_start + i as f32 * 5.0);
        move_at(
            &mut doc,
            200.0,
            Point::new(30.0, 20.0),
            crate::events::buttons::LEFT,
        );
        doc.refresh_hover();
        frame(&mut doc, 200.0);
        assert!(!doc.dom().has_state(child, StateKind::Hover));
    }
    assert!(doc.scroll_offset(port).y > 0.0);
    assert_eq!(*events.borrow(), [EventKind::MouseLeave]);
    doc.scrollbar_drag_end();
    assert!(doc.dom().has_state(child, StateKind::Hover));
    assert_eq!(
        *events.borrow(),
        [EventKind::MouseLeave, EventKind::MouseEnter]
    );
}

#[test]
fn page_thumb_capture_survives_leave_and_ends_outside_the_window() {
    let (mut doc, _, _) = reveal_doc("body { scrollbar-reveal: always }");
    let page = doc.document();
    let p = doc.scrollbar_geom(page).unwrap().v_thumb.center();
    move_at(&mut doc, 0.0, p, 0);
    let part = doc.scrollbar_at(p).unwrap();
    assert_eq!(part.node, page);
    doc.scrollbar_drag_start(part, p);
    doc.pointer_left();
    frame(&mut doc, 2000.0);
    assert_eq!(doc.inner.borrow().animations.bar_held, Some(page));
    let inside = Point::new(30.0, 20.0);
    move_at(&mut doc, 2100.0, inside, crate::events::buttons::LEFT);
    assert!(doc.interaction.hover_chain.is_empty());
    doc.scrollbar_drag_end_at(Point::new(30.0, 220.0));
    assert!(doc.interaction.hover_chain.is_empty());
    assert_eq!(doc.inner.borrow().animations.bar_held, None);
    move_at(&mut doc, 2200.0, inside, 0);
    assert!(!doc.interaction.hover_chain.is_empty());
}

/// `edge` (the default): the bar shows when the pointer comes onto its
/// strip, not over the content; it stays while the pointer is on it or
/// drags it, with no frames or wakes; let go, it holds and fades as after
/// a scroll.
#[test]
fn overlay_bar_shows_at_its_edge_and_stays_under_the_pointer() {
    let (mut doc, _, strip) = reveal_doc("");
    let content = Point::new(50.0, 25.0);
    move_at(&mut doc, 0.0, content, 0);
    frame(&mut doc, 0.0);
    assert!(pills(&doc).is_empty(), "over the content: hidden");

    assert!(move_at(&mut doc, 0.0, strip, 0), "showing it needs a pump");
    frame(&mut doc, 0.0);
    assert_eq!(pills(&doc), [110]);
    assert!(
        doc.scrollbar_at(strip).is_some(),
        "and it takes the pointer"
    );
    assert!(doc.animating(), "widening (ADR-0112)");
    frame(&mut doc, 150.0);
    assert!(!doc.animating(), "wide and held: no frames");
    assert_eq!(doc.next_timer_in(), None, "held: no fade to wake for");
    frame(&mut doc, 5000.0);
    assert_eq!(pills(&doc), [110], "still held");

    assert!(
        move_at(&mut doc, 5000.0, content, 0),
        "letting go re-arms the wake"
    );
    assert_eq!(doc.next_timer_in(), Some(1000.0));
    frame(&mut doc, 6150.0);
    assert_eq!(pills(&doc), [55]);
    frame(&mut doc, 6300.0);
    assert!(pills(&doc).is_empty());

    // a drag: the pointer leaves the strip with the button down
    move_at(&mut doc, 7000.0, strip, 0);
    move_at(&mut doc, 7000.0, content, crate::events::buttons::LEFT);
    frame(&mut doc, 9000.0);
    assert_eq!(pills(&doc), [110], "held while dragging");
    assert!(doc.scrollbar_drag_end(), "the drag ends off the bar");
    assert_eq!(doc.next_timer_in(), Some(1000.0));
    frame(&mut doc, 10300.0);
    assert!(pills(&doc).is_empty());

    // leaving the window lets go too
    move_at(&mut doc, 11000.0, strip, 0);
    doc.pointer_left();
    assert_eq!(doc.next_timer_in(), Some(1000.0));

    // the page's own bar, at the viewport's right edge
    let page = doc.scrollbar_geom(doc.document()).unwrap().v_track;
    move_at(
        &mut doc,
        20000.0,
        Point::new(page.x + page.w / 2.0, 100.0),
        0,
    );
    frame(&mut doc, 20000.0);
    assert_eq!(pills(&doc), [100]);
}

/// The overlay pills' widths painted now, element ones (alpha 110) and
/// the page's (alpha 100) apart.
fn pill_widths(doc: &Document) -> (Vec<f32>, Vec<f32>) {
    let (mut el, mut page) = (Vec::new(), Vec::new());
    for c in doc.display_list().cmds() {
        if let DrawCmd::FillRoundRect { rect, color, .. }
        | DrawCmd::BackgroundRoundRect { rect, color, .. } = c
            && color.r == 0
            && color.a > 0
        {
            if color.a == 100 { &mut page } else { &mut el }.push(rect.w);
        }
    }
    (el, page)
}

/// Shown by a scroll the thumb is thin; under the pointer it widens over
/// 150 ms to its full thickness, and narrows again when the pointer leaves
/// (ADR-0112) - the page's bar too.
#[test]
fn overlay_bar_widens_under_the_pointer() {
    let (mut doc, o, strip) = reveal_doc("");
    doc.scroll_by(o, 0.0, 10.0);
    frame(&mut doc, 0.0);
    let thin = pill_widths(&doc).0[0];
    let full = doc.scrollbar_geom(o).unwrap().v_thumb.w;
    assert!(thin < full / 2.0, "thin after a scroll: {thin} of {full}");

    move_at(&mut doc, 100.0, strip, 0);
    frame(&mut doc, 100.0);
    frame(&mut doc, 175.0);
    let mid = pill_widths(&doc).0[0];
    assert!(mid > thin && mid < full, "widening: {mid}");
    frame(&mut doc, 250.0);
    assert_eq!(pill_widths(&doc).0, [full], "full under the pointer");
    assert!(!doc.animating(), "settled: no more frames");

    move_at(&mut doc, 300.0, Point::new(50.0, 25.0), 0);
    frame(&mut doc, 300.0);
    frame(&mut doc, 450.0);
    assert_eq!(pill_widths(&doc).0, [thin], "thin again, still shown");

    // the page's
    let page = doc.scrollbar_geom(doc.document()).unwrap();
    let p = Point::new(page.v_track.x + page.v_track.w / 2.0, 150.0);
    move_at(&mut doc, 1000.0, p, 0);
    frame(&mut doc, 1000.0);
    frame(&mut doc, 1150.0);
    assert_eq!(pill_widths(&doc).1, [page.v_thumb.w]);
}

/// `hover` shows the bar on any move over the scroller (each move restarts
/// the hold); `scroll` only on a scroll, then holds it under the pointer;
/// `always` never hides it.
#[test]
fn scrollbar_reveal_modes() {
    let content = Point::new(50.0, 25.0);
    let outside = Point::new(50.0, 150.0);

    let (mut doc, _, _) = reveal_doc("#o { scrollbar-reveal: hover }");
    move_at(&mut doc, 0.0, outside, 0);
    frame(&mut doc, 0.0);
    assert!(pills(&doc).is_empty());
    assert!(move_at(&mut doc, 0.0, content, 0));
    frame(&mut doc, 0.0);
    assert_eq!(pills(&doc), [110]);
    assert_eq!(doc.next_timer_in(), Some(1000.0), "not held: it fades");
    move_at(&mut doc, 800.0, content, 0);
    frame(&mut doc, 800.0);
    assert_eq!(
        doc.next_timer_in(),
        Some(1000.0),
        "a move restarts the hold"
    );
    frame(&mut doc, 2100.0);
    assert!(pills(&doc).is_empty());

    let (mut doc, o, strip) = reveal_doc("#o { scrollbar-reveal: scroll }");
    move_at(&mut doc, 0.0, strip, 0);
    frame(&mut doc, 0.0);
    assert!(pills(&doc).is_empty(), "the strip doesn't show it");
    assert!(doc.scrollbar_at(strip).is_none());
    doc.scroll_by(o, 0.0, 10.0);
    frame(&mut doc, 0.0);
    move_at(&mut doc, 500.0, content, 0);
    move_at(&mut doc, 500.0, strip, 0);
    frame(&mut doc, 3000.0);
    assert_eq!(pills(&doc), [110], "shown, then held under the pointer");

    let (mut doc, _, strip) = reveal_doc(":root { scrollbar-reveal: always }");
    assert_eq!(
        pills(&doc),
        [110, 100],
        "both, untouched, inherited from :root"
    );
    assert!(doc.scrollbar_at(strip).is_some());
    frame(&mut doc, 60000.0);
    assert_eq!(pills(&doc), [110, 100]);
    assert!(!doc.animating());
    assert_eq!(doc.next_timer_in(), None);
}

// --- smooth scrolling (ADR-0101) ------------------------------------------------

// --- smooth wheel (ADR-0111) ---------------------------------------------------

/// 24px rows with a `:hover` background in a 100px scroll box, the pointer
/// over its first row.
fn wheel_doc() -> (Document, NodeId, Point) {
    let mut rows = String::new();
    for k in 0..30 {
        rows.push_str(&format!("<div class=r id=r{k}>row {k}</div>"));
    }
    let doc = transition_doc(
        "body { margin: 0 } #w { width: 200px; height: 100px; overflow: auto } \
         .r { height: 24px } .r:hover { background-color: red }",
        &format!("<div id=w>{rows}</div>"),
    );
    let w = doc.query("#w").unwrap();
    (doc, w, Point::new(50.0, 12.0))
}

/// A notch scrolls over 150 ms, not at once; a second notch mid-way adds
/// to where the first is headed; `scrollend` comes when it arrives.
#[test]
fn a_wheel_notch_scrolls_smoothly_and_notches_add_up() {
    let (mut doc, w, p) = wheel_doc();
    let log = scroll_log(&mut doc, w);
    doc.wheel_notched(p, 0.0, 48.0, Modifiers::default());
    assert_eq!(doc.scroll_offset(w).y, 0.0, "not at once");
    frame(&mut doc, 0.0);
    frame(&mut doc, 75.0);
    let mid = doc.scroll_offset(w).y;
    assert!(mid > 24.0 && mid < 48.0, "ease-out, part-way: {mid}");
    doc.wheel_notched(p, 0.0, 48.0, Modifiers::default());
    frame(&mut doc, 150.0);
    assert!(
        doc.scroll_offset(w).y < 96.0,
        "the second notch restarted the 150 ms"
    );
    frame(&mut doc, 225.0);
    assert_eq!(doc.scroll_offset(w).y, 96.0, "both notches");
    assert_eq!(
        log.borrow().last().map(String::as_str),
        Some("scrollend@225")
    );
}

/// Off (the system's animation effects off), or a touchpad's fine steps
/// through `wheel`: at once.
#[test]
fn wheel_at_once_when_smooth_is_off_or_steps_are_fine() {
    let (mut doc, w, p) = wheel_doc();
    doc.wheel(p, 0.0, 10.0, Modifiers::default());
    assert_eq!(doc.scroll_offset(w).y, 10.0, "a touchpad step");
    doc.set_smooth_wheel(false);
    doc.wheel_notched(p, 0.0, 48.0, Modifiers::default());
    assert_eq!(doc.scroll_offset(w).y, 58.0, "smooth off");
}

/// While content slides under a pointer that doesn't move, `:hover`
/// follows it frame by frame (keyboard and script smooth scrolls too).
#[test]
fn hover_follows_a_smooth_scroll_under_a_still_pointer() {
    let (mut doc, _, p) = wheel_doc();
    doc.pointer_moved(p, Modifiers::default(), 0);
    frame(&mut doc, 0.0);
    let r0 = doc.query("#r0").unwrap();
    let r2 = doc.query("#r2").unwrap();
    assert!(doc.dom().has_state(r0, StateKind::Hover));
    assert!(!doc.hover_scrolling());
    doc.wheel_notched(p, 0.0, 48.0, Modifiers::default());
    frame(&mut doc, 0.0);
    assert!(doc.hover_scrolling());
    frame(&mut doc, 150.0);
    assert!(!doc.hover_scrolling());
    assert!(!doc.dom().has_state(r0, StateKind::Hover));
    assert!(
        doc.dom().has_state(r2, StateKind::Hover),
        "the row now under the pointer"
    );
}

// --- horizontal wheel (ADR-0120) ----------------------------------------------

/// A horizontal delta scrolls sideways (smoothly for a notch); Shift turns
/// a vertical wheel sideways.
#[test]
fn horizontal_wheel_and_shift_wheel_scroll_sideways() {
    let (mut doc, _, _) = wheel_doc();
    let mut doc2 = transition_doc(
        "body { margin: 0 } #h { width: 100px; height: 50px; overflow: auto }          .w { width: 500px; height: 20px }",
        "<div id=h><div class=w></div></div>",
    );
    let h = doc2.query("#h").unwrap();
    let p = Point::new(50.0, 10.0);
    doc2.wheel(p, 30.0, 0.0, Modifiers::default());
    assert_eq!(doc2.scroll_offset(h), Point::new(30.0, 0.0));
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    doc2.wheel(p, 0.0, 20.0, shift);
    assert_eq!(
        doc2.scroll_offset(h),
        Point::new(50.0, 0.0),
        "Shift: sideways"
    );
    doc2.wheel_notched(p, 48.0, 0.0, Modifiers::default());
    frame(&mut doc2, 0.0);
    frame(&mut doc2, 150.0);
    assert_eq!(doc2.scroll_offset(h).x, 98.0, "a tilted notch, smoothly");
    // a vertical-only scroller ignores a sideways delta
    let (w, before) = (
        doc.query("#w").unwrap(),
        doc.scroll_offset(doc.query("#w").unwrap()),
    );
    doc.wheel(Point::new(50.0, 12.0), 30.0, 0.0, Modifiers::default());
    assert_eq!(doc.scroll_offset(w), before);
}

// --- scroll / scrollend (ADR-0110) ----------------------------------------------

/// Records `scroll` / `scrollend` as `"<type>@<ms>"` from `node`'s
/// listeners.
fn scroll_log(doc: &mut Document, node: NodeId) -> Rc<RefCell<Vec<String>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    for ty in [EventKind::Scroll, EventKind::ScrollEnd] {
        let l = log.clone();
        doc.on(node, ty, move |ctx, e| {
            let t = ctx.d.animations.now_or_clock();
            l.borrow_mut().push(format!("{}@{t}", e.type_()));
        });
    }
    log
}

/// An element: one `scroll` per frame however many moves, no bubbling;
/// `scrollend` once it has been still for 100 ms, with a wake for it.
#[test]
fn element_scroll_and_scrollend() {
    let mut doc = smooth_doc();
    let i = doc.query("#i").unwrap();
    let log = scroll_log(&mut doc, i);
    let body = doc.body();
    let bubbled = scroll_log(&mut doc, body);
    doc.scroll_by(i, 0.0, 10.0);
    doc.scroll_by(i, 0.0, 10.0);
    frame(&mut doc, 0.0);
    assert_eq!(*log.borrow(), ["scroll@0"]);
    assert_eq!(doc.next_timer_in(), Some(100.0), "wake for the scrollend");
    doc.set_animation_time(60.0);
    doc.scroll_by(i, 0.0, 10.0);
    frame(&mut doc, 60.0);
    frame(&mut doc, 120.0);
    assert_eq!(
        *log.borrow(),
        ["scroll@0", "scroll@60"],
        "moved again: not yet"
    );
    frame(&mut doc, 160.0);
    assert_eq!(*log.borrow(), ["scroll@0", "scroll@60", "scrollend@160"]);
    frame(&mut doc, 300.0);
    assert_eq!(log.borrow().len(), 3, "once");
    assert!(bubbled.borrow().is_empty(), "an element's don't bubble");
    assert_eq!(doc.next_timer_in(), None);
}

/// The page's go to `<html>` and bubble: `<html>`, the document node and
/// the window all hear them.
#[test]
fn page_scroll_reaches_html_document_and_window() {
    let mut doc = transition_doc(
        "body { margin: 0 } .tall { height: 2000px }",
        "<div class=tall></div>",
    );
    let html = doc.inner.borrow().html_element().unwrap();
    let root = doc.document();
    let at_html = scroll_log(&mut doc, html);
    let at_doc = scroll_log(&mut doc, root);
    let win = Rc::new(RefCell::new(0));
    let w = win.clone();
    doc.on_window(EventKind::Scroll, move |_, _| *w.borrow_mut() += 1);
    doc.scroll_by(root, 0.0, 50.0);
    frame(&mut doc, 0.0);
    frame(&mut doc, 100.0);
    assert_eq!(*at_html.borrow(), ["scroll@0", "scrollend@100"]);
    assert_eq!(*at_doc.borrow(), ["scroll@0", "scrollend@100"]);
    assert_eq!(*win.borrow(), 1);
}

/// A smooth scroll: `scroll` every frame it moves, `scrollend` the frame it
/// arrives - no quiet wait. A thumb drag: no `scrollend` however long it
/// rests, until the drag ends.
#[test]
fn smooth_scroll_and_drag_end_their_scroll() {
    let mut doc = smooth_doc();
    let (s, sm) = (doc.query("#s").unwrap(), doc.query("#sm").unwrap());
    let log = scroll_log(&mut doc, s);
    doc.scroll_into_view(sm);
    frame(&mut doc, 0.0);
    frame(&mut doc, 100.0);
    frame(&mut doc, 250.0);
    assert_eq!(
        *log.borrow(),
        ["scroll@100", "scroll@250", "scrollend@250"],
        "{:?}",
        log.borrow()
    );

    log.borrow_mut().clear();
    let i = doc.query("#i").unwrap();
    let log = scroll_log(&mut doc, i);
    let g = doc.scrollbar_geom(i).unwrap();
    let part = ScrollbarPart {
        node: i,
        axis: SbAxis::Y,
        on_thumb: true,
        thumb_start: g.v_thumb.y,
    };
    doc.set_animation_time(1000.0);
    doc.scrollbar_drag_to(part, g.v_thumb.y + 20.0);
    frame(&mut doc, 1000.0);
    frame(&mut doc, 1500.0);
    assert_eq!(*log.borrow(), ["scroll@1000"], "resting mid-drag");
    assert!(doc.scrollbar_drag_end());
    frame(&mut doc, 1500.0);
    assert_eq!(*log.borrow(), ["scroll@1000", "scrollend@1500"]);
}

/// From a script: `el.addEventListener('scroll' / 'scrollend')`.
#[cfg(feature = "script")]
#[test]
fn script_hears_scroll_and_scrollend() {
    let mut doc = transition_doc(
        "#b { height: 50px; overflow: auto } .tall { height: 500px }",
        "<div id=b><div class=tall></div></div><div id=log></div>\
         <script>
           const b = document.querySelector('#b');
           const log = s => document.querySelector('#log').textContent += s + ';';
           b.addEventListener('scroll', () => log('scroll ' + b.scrollTop));
           b.addEventListener('scrollend', () => log('end'));
         </script>",
    );
    let b = doc.query("#b").unwrap();
    doc.scroll_by(b, 0.0, 30.0);
    frame(&mut doc, 0.0);
    frame(&mut doc, 100.0);
    frame(&mut doc, 100.0);
    let log = doc.dom().text_content(doc.query("#log").unwrap());
    assert_eq!(log, "scroll 30;end;");
}

/// A scroll box with `scroll-behavior: smooth` (`#s`) and one without
/// (`#i`), each 400px of content in a 100px port.
fn smooth_doc() -> Document {
    transition_doc(
        "body { margin: 0 } .box { width: 200px; height: 100px; overflow: auto } \
         #s { scroll-behavior: smooth } .tall { height: 400px } .mark { height: 10px }",
        "<div class=box id=s><div style='height: 300px'></div><div class=mark id=sm></div>\
         <div class=tall></div></div>\
         <div class=box id=i><div style='height: 300px'></div><div class=mark id=im></div>\
         <div class=tall></div></div>",
    )
}

/// `scroll-behavior: smooth` makes `scroll_into_view` (anchors, keyboard,
/// scripts) animate over 250 ms; without it the jump is immediate.
#[test]
fn scroll_into_view_is_smooth_where_asked() {
    let mut doc = smooth_doc();
    let (s, i) = (doc.query("#s").unwrap(), doc.query("#i").unwrap());
    let sm = doc.query("#sm").unwrap();
    let im = doc.query("#im").unwrap();
    doc.scroll_into_view(sm);
    doc.scroll_into_view(im);
    assert_eq!(
        doc.scroll_offset(i).y,
        210.0,
        "instant: the mark's bottom at the port's"
    );
    assert_eq!(doc.scroll_offset(s).y, 0.0, "smooth: not yet");
    assert!(doc.animating());
    frame(&mut doc, 125.0);
    let mid = doc.scroll_offset(s).y;
    assert!(
        mid > 105.0 && mid < 210.0,
        "ease-out: past half-way at half time ({mid})"
    );
    frame(&mut doc, 250.0);
    assert_eq!(doc.scroll_offset(s).y, 210.0);
    assert!(!doc.animating());
}

/// Smooth requests add up from where the scroll is headed; an immediate
/// scroll (the wheel) stops one in flight.
#[test]
fn smooth_scrolls_add_up_and_yield_to_the_wheel() {
    let mut doc = smooth_doc();
    let s = doc.query("#s").unwrap();
    assert_eq!(doc.scroll_by_smooth(s, 0.0, 50.0), Point::new(0.0, 50.0));
    frame(&mut doc, 100.0);
    assert_eq!(
        doc.scroll_by_smooth(s, 0.0, 50.0).y,
        100.0 - doc.scroll_offset(s).y,
        "the second one heads to 100"
    );
    frame(&mut doc, 350.0);
    assert_eq!(doc.scroll_offset(s).y, 100.0);
    // clamped to the range
    doc.scroll_by_smooth(s, 0.0, 10_000.0);
    frame(&mut doc, 400.0);
    let at = doc.scroll_offset(s).y;
    doc.scroll_by(s, 0.0, -5.0);
    let after_wheel = doc.scroll_offset(s).y;
    assert_eq!(after_wheel, at - 5.0);
    frame(&mut doc, 700.0);
    assert_eq!(doc.scroll_offset(s).y, after_wheel, "the wheel stopped it");
}

/// Scripts: `scrollTop` reads and sets, `scrollTo({ top, behavior })`,
/// `scrollBy`, `scrollIntoView({ behavior })`, `window.scrollTo`.
#[cfg(feature = "script")]
#[test]
fn a_script_scrolls() {
    let mut doc = smooth_doc();
    doc.eval_script(
        "const i = document.querySelector('#i');
         i.scrollTop = 40;
         globalThis.read = i.scrollTop;
         document.querySelector('#s').scrollTo({ top: 120, behavior: 'smooth' });
         i.scrollBy(0, 10);",
    )
    .unwrap();
    let (s, i) = (doc.query("#s").unwrap(), doc.query("#i").unwrap());
    assert_eq!(doc.eval_script("read").unwrap(), "40");
    assert_eq!(doc.scroll_offset(i).y, 50.0);
    frame(&mut doc, 250.0);
    assert_eq!(doc.scroll_offset(s).y, 120.0);
    doc.eval_script("document.querySelector('#im').scrollIntoView({ behavior: 'instant' });")
        .unwrap();
    frame(&mut doc, 260.0);
    assert_eq!(doc.scroll_offset(i).y, 210.0);
}

// --- the page's horizontal scroll (ADR-0218) -----------------------------------

/// A page `w` x `h` px of content in a 400 x 300 viewport, a 12px bar.
fn wide_doc(w: u32, h: u32) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(&format!(
        "<style>body {{ margin: 0; scrollbar-width: 12px }} \
         #x {{ width: {w}px; height: {h}px }}</style><div id=x>x</div>"
    ));
    doc.pump(&mut m());
    doc
}

/// The room each page bar takes: (right, bottom).
fn page_room(doc: &Document) -> (f32, f32) {
    let d = doc.inner.borrow();
    (d.page_sb, d.page_sb_h)
}

/// A page wider than the viewport takes a horizontal bar's room off the
/// bottom and scrolls sideways: Shift+wheel, the arrow keys, its thumb.
#[test]
fn a_wide_page_scrolls_sideways() {
    let mut doc = wide_doc(1000, 50);
    let root = doc.document();
    let (v, g) = page_room(&doc);
    assert_eq!(v, 0.0, "it fits the height");
    assert!(g >= 12.0, "room for the bar: {g}");
    assert_eq!(
        doc.inner.borrow().scroll_range(root),
        Point::new(600.0, 0.0)
    );
    let geom = doc.scrollbar_geom(root).expect("a bar");
    assert!(geom.v_track.is_empty());
    assert!(
        geom.h_track.y >= 300.0 - g && geom.h_track.bottom() <= 300.0,
        "in the room at the bottom: {:?}",
        geom.h_track
    );

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    doc.wheel(Point::new(100.0, 100.0), 0.0, 50.0, shift);
    doc.pump(&mut m());
    assert_eq!(
        doc.scroll_offset(root),
        Point::new(50.0, 0.0),
        "Shift+wheel"
    );
    doc.key_down(
        NamedKey::ArrowRight,
        Code::ArrowRight,
        Modifiers::default(),
        false,
    );
    doc.pump(&mut m());
    assert!(doc.scroll_offset(root).x > 50.0, "ArrowRight");

    let p = Point::new(geom.h_thumb.x + 2.0, geom.h_thumb.y + geom.h_thumb.h / 2.0);
    let part = doc.scrollbar_at(p).expect("the thumb");
    assert_eq!(part.axis, SbAxis::X);
    doc.scrollbar_drag_to(part, 1000.0);
    assert_eq!(doc.scroll_offset(root).x, 600.0, "dragged to the end");

    // the content stops at the bar
    let clip = doc.display_list().cmds().iter().find_map(|c| match c {
        DrawCmd::PushClip { rect, .. } => Some(*rect),
        _ => None,
    });
    assert_eq!(clip.map(|r| r.bottom()), Some(300.0 - g));
}

/// Wide and tall: both bars, each range less the other's room; a page
/// that fits takes neither; widening the viewport drops the bar again.
#[test]
fn page_bars_on_both_axes_and_neither() {
    let doc = wide_doc(1000, 1000);
    let (v, g) = page_room(&doc);
    assert!(v > 0.0 && g > 0.0, "{v} {g}");
    assert_eq!(
        doc.inner.borrow().scroll_range(doc.document()),
        Point::new(1000.0 - (400.0 - v), 1000.0 - (300.0 - g))
    );
    // the content under the bottom bar's room isn't hit
    let x = doc.query("#x");
    assert_eq!(doc.inner.borrow().hit_viewport(Point::new(100.0, 100.0)), x);
    let under = Point::new(100.0, 300.0 - g / 2.0);
    assert_eq!(doc.inner.borrow().hit_viewport(under), None);

    // a tall page whose height alone takes the right bar: no bottom one
    let doc = wide_doc(100, 1000);
    assert_eq!(page_room(&doc).1, 0.0);
    let doc = wide_doc(100, 50);
    assert_eq!(page_room(&doc), (0.0, 0.0));
    assert!(doc.scrollbar_geom(doc.document()).is_none());

    let mut doc = wide_doc(1000, 50);
    doc.set_viewport(Size::new(1200.0, 300.0));
    doc.pump(&mut m());
    assert_eq!(page_room(&doc), (0.0, 0.0), "wide enough now");
    assert_eq!(doc.inner.borrow().scroll_range(doc.document()), Point::ZERO);
}

/// A fixed box is placed in what the page bars leave of the viewport: at
/// `bottom: 0` it sits over the horizontal bar's room, not under it.
#[test]
fn a_fixed_box_stays_clear_of_the_bottom_bar() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body { margin: 0; scrollbar-width: 12px } #x { width: 1000px; height: 50px } \
         #f { position: fixed; bottom: 0; left: 0; width: 50px; height: 20px }</style>\
         <div id=x>x</div><div id=f>f</div>",
    );
    doc.pump(&mut m());
    let g = page_room(&doc).1;
    assert!(g > 0.0);
    let f = doc.box_of(doc.query("#f").unwrap()).unwrap();
    assert_eq!(f.bottom(), 300.0 - g);
}
