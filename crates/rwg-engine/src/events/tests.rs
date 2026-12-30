//! Tests of event dispatch and input synthesis.

use super::*;
use crate::Document;
use std::cell::RefCell;
use std::rc::Rc;

fn doc() -> (Document, Vec<NodeId>) {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<div id=a><div id=b><div id=c></div></div></div>");
    d.pump(&mut crate::CrudeText);
    let ids = ["#a", "#b", "#c"]
        .iter()
        .map(|s| d.query(s).unwrap())
        .collect();
    (d, ids)
}

#[test]
fn capture_target_bubble_order() {
    let (mut d, n) = doc();
    let (a, b, c) = (n[0], n[1], n[2]);
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    for (node, name) in [(a, "a"), (b, "b"), (c, "c")] {
        let l = log.clone();
        d.add_listener(node, EventKind::Click, true, move |_, e| {
            l.borrow_mut().push(format!("cap-{name}-{:?}", e.phase));
        });
        let l = log.clone();
        d.on(node, EventKind::Click, move |_, e| {
            l.borrow_mut().push(format!("bub-{name}-{:?}", e.phase));
        });
    }
    d.dispatch_event(Event::new(EventKind::Click, c));
    assert_eq!(
        *log.borrow(),
        vec![
            "cap-a-Capturing",
            "cap-b-Capturing",
            "cap-c-AtTarget",
            "bub-c-AtTarget",
            "bub-b-Bubbling",
            "bub-a-Bubbling",
        ]
    );
}

#[test]
fn window_is_the_outermost_propagation_stop() {
    let (mut d, n) = doc();
    let c = n[2];
    let log = Rc::new(RefCell::new(Vec::<String>::new()));

    let l = log.clone();
    d.add_window_listener(EventKind::Click, true, move |_, e| {
        l.borrow_mut().push(format!("win-cap-{}", e.at_window));
    });
    let l = log.clone();
    d.on_window(EventKind::Click, move |_, e| {
        l.borrow_mut().push(format!("win-bub-{}", e.at_window));
    });
    let l = log.clone();
    d.add_listener(c, EventKind::Click, true, move |_, _| {
        l.borrow_mut().push("c-cap".into())
    });
    let l = log.clone();
    d.on(c, EventKind::Click, move |_, _| {
        l.borrow_mut().push("c-bub".into())
    });

    d.dispatch_event(Event::new(EventKind::Click, c));
    assert_eq!(
        *log.borrow(),
        vec!["win-cap-true", "c-cap", "c-bub", "win-bub-true"]
    );
    // Native container hooks survive; old page-node subscriptions do not.
    assert_eq!(d.listener_count(), 4);
    d.load_html("<div id=x></div>");
    assert_eq!(
        d.listener_count(),
        2,
        "native container hooks survive page replacement"
    );
    log.borrow_mut().clear();
    d.dispatch_event(Event::new(EventKind::Click, d.query("#x").unwrap()));
    assert_eq!(*log.borrow(), ["win-cap-true", "win-bub-true"]);
}

#[test]
fn stop_propagation_before_the_document_keeps_it_from_the_window() {
    let (mut d, n) = doc();
    let (a, c) = (n[0], n[2]);
    let hits = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let h = hits.clone();
    d.on(c, EventKind::Click, move |_, _| h.borrow_mut().push("c"));
    let h = hits.clone();
    d.on(a, EventKind::Click, move |_, e| {
        h.borrow_mut().push("a");
        e.stop_propagation();
    });
    let h = hits.clone();
    d.on_window(EventKind::Click, move |_, _| h.borrow_mut().push("window"));
    d.dispatch_event(Event::new(EventKind::Click, c));
    assert_eq!(*hits.borrow(), vec!["c", "a"]); // window never reached
}

#[test]
fn non_bubbling_event_reaches_window_on_capture_only() {
    let (mut d, n) = doc();
    let c = n[2];
    let seen = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let s = seen.clone();
    d.add_window_listener(EventKind::Focus, true, move |_, _| {
        s.borrow_mut().push("cap")
    });
    let s = seen.clone();
    d.on_window(EventKind::Focus, move |_, _| s.borrow_mut().push("bub"));
    d.dispatch_event(Event::new(EventKind::Focus, c).no_bubble());
    assert_eq!(*seen.borrow(), vec!["cap"]);
}

#[test]
fn window_listener_can_prevent_default_for_a_bubbled_event() {
    let (mut d, n) = doc();
    let c = n[2];
    d.on_window(EventKind::Navigate, |_, e| e.prevent_default());
    assert!(d.dispatch_event(Event::new(EventKind::Navigate, c)));
}

#[test]
fn stop_propagation_halts_after_current_node() {
    let (mut d, n) = doc();
    let (a, b, c) = (n[0], n[1], n[2]);
    let hits = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let h = hits.clone();
    d.on(c, EventKind::Click, move |_, _| h.borrow_mut().push("c"));
    let h = hits.clone();
    d.on(b, EventKind::Click, move |_, e| {
        h.borrow_mut().push("b");
        e.stop_propagation();
    });
    let h = hits.clone();
    d.on(a, EventKind::Click, move |_, _| h.borrow_mut().push("a"));
    d.dispatch_event(Event::new(EventKind::Click, c));
    assert_eq!(*hits.borrow(), vec!["c", "b"]); // a never reached
}

#[test]
fn stop_immediate_skips_rest_of_same_node() {
    let (mut d, n) = doc();
    let c = n[2];
    let hits = Rc::new(RefCell::new(0u32));
    let h = hits.clone();
    d.on(c, EventKind::Click, move |_, e| {
        *h.borrow_mut() += 1;
        e.stop_immediate_propagation();
    });
    let h = hits.clone();
    d.on(c, EventKind::Click, move |_, _| *h.borrow_mut() += 1);
    d.dispatch_event(Event::new(EventKind::Click, c));
    assert_eq!(*hits.borrow(), 1);
}

#[test]
fn non_bubbling_event_skips_bubble_phase() {
    let (mut d, n) = doc();
    let (a, c) = (n[0], n[2]);
    let hits = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let h = hits.clone();
    d.add_listener(a, EventKind::Focus, true, move |_, _| {
        h.borrow_mut().push("a-cap")
    });
    let h = hits.clone();
    d.on(a, EventKind::Focus, move |_, _| {
        h.borrow_mut().push("a-bub")
    });
    d.dispatch_event(Event::new(EventKind::Focus, c).no_bubble());
    assert_eq!(*hits.borrow(), vec!["a-cap"]); // capture ran, bubble did not
}

#[test]
fn prevent_default_reported_and_once_removed() {
    let (mut d, n) = doc();
    let c = n[2];
    d.add_listener_once(c, EventKind::Click, false, |_, e| e.prevent_default());
    assert!(d.dispatch_event(Event::new(EventKind::Click, c)));
    assert_eq!(d.listener_count(), 0);
    assert!(!d.dispatch_event(Event::new(EventKind::Click, c))); // gone
}

#[test]
fn listener_mutates_via_ctx() {
    let (mut d, n) = doc();
    let c = n[2];
    d.on(c, EventKind::Click, |ctx, e| {
        ctx.set_state(e.target, StateKind::Checked, true)
    });
    d.dispatch_event(Event::new(EventKind::Click, c));
    assert!(d.inner.borrow().dom.has_state(c, StateKind::Checked));
}

// --- input synthesis --------------------------------------------

fn input_doc() -> (Document, NodeId, NodeId) {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>#outer{width:120px;height:120px} #inner{width:60px;height:60px}</style>\
         <div id=outer><div id=inner></div></div>",
    );
    d.pump(&mut crate::CrudeText);
    let outer = d.query("#outer").unwrap();
    let inner = d.query("#inner").unwrap();
    (d, outer, inner)
}

#[test]
fn pointer_move_sets_hover_chain_and_fires_events() {
    let (mut d, outer, inner) = input_doc();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for (n, tag) in [(outer, "outer"), (inner, "inner")] {
        let s = seen.clone();
        d.on(n, EventKind::MouseEnter, move |_, _| {
            s.borrow_mut().push(format!("enter-{tag}"))
        });
    }
    d.pointer_moved(Point::new(20.0, 20.0), Modifiers::default(), 0);
    // pointer over #inner => :hover on inner AND outer
    assert!(d.inner.borrow().dom.has_state(inner, StateKind::Hover));
    assert!(d.inner.borrow().dom.has_state(outer, StateKind::Hover));
    // mouseenter doesn't bubble, but fires on every element newly entered
    // along the chain, outermost first (ADR-0030 follow-up).
    assert_eq!(*seen.borrow(), vec!["enter-outer", "enter-inner"]);

    // move off everything
    d.pointer_moved(Point::new(190.0, 190.0), Modifiers::default(), 0);
    assert!(!d.inner.borrow().dom.has_state(inner, StateKind::Hover));
    assert!(!d.inner.borrow().dom.has_state(outer, StateKind::Hover));
}

#[test]
fn press_release_same_element_synthesises_click() {
    let (mut d, _outer, inner) = input_doc();
    let clicks = Rc::new(RefCell::new(0u32));
    let c = clicks.clone();
    d.on(inner, EventKind::Click, move |_, _| *c.borrow_mut() += 1);

    d.pointer_down(
        Point::new(20.0, 20.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(d.inner.borrow().dom.has_state(inner, StateKind::Active));
    d.pointer_up(
        Point::new(22.0, 21.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(*clicks.borrow(), 1);
    assert!(!d.inner.borrow().dom.has_state(inner, StateKind::Active));

    // press on inner, release elsewhere -> no click
    d.pointer_down(
        Point::new(20.0, 20.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(190.0, 190.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(*clicks.borrow(), 1);
}

#[test]
fn cursor_follows_the_hovered_element() {
    use crate::CursorIcon;
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>body{margin:0} #a{width:50px;height:50px} \
         #b{width:50px;height:50px;cursor:crosshair}</style>\
         <a id=a href='#x'>go</a><div id=b></div>",
    );
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.cursor(), CursorIcon::Default); // nothing hovered

    d.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    assert_eq!(d.cursor(), CursorIcon::Pointer); // UA `a { cursor: pointer }`

    d.pointer_moved(Point::new(10.0, 70.0), Modifiers::default(), 0);
    assert_eq!(d.cursor(), CursorIcon::Crosshair);

    d.pointer_left();
    assert_eq!(d.cursor(), CursorIcon::Default);
}

#[test]
fn middle_press_release_synthesises_auxclick_not_click() {
    let (mut d, _outer, inner) = input_doc();
    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let l = log.clone();
    d.on(inner, EventKind::Click, move |_, _| {
        l.borrow_mut().push("click")
    });
    let l = log.clone();
    d.on(inner, EventKind::AuxClick, move |_, e| {
        l.borrow_mut().push(
            if e.mouse().map(|m| m.button) == Some(MouseButton::Middle) {
                "aux-middle"
            } else {
                "aux-other"
            },
        )
    });
    d.pointer_down(
        Point::new(20.0, 20.0),
        MouseButton::Middle,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(20.0, 20.0),
        MouseButton::Middle,
        Modifiers::default(),
    );
    assert_eq!(*log.borrow(), vec!["aux-middle"]);
    // middle press does not set :active
    assert!(!d.inner.borrow().dom.has_state(inner, StateKind::Active));
}

#[test]
fn wheel_scrolls_unless_prevented() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>body{margin:0}#s{width:100px;height:60px;overflow:auto}\
         #tall{width:40px;height:400px}</style>\
         <div id=s><div id=tall></div></div>",
    );
    d.pump(&mut crate::CrudeText);
    let s = d.query("#s").unwrap();

    d.wheel(Point::new(30.0, 30.0), 0.0, 50.0, Modifiers::default());
    assert!(d.scroll_offset(s).y > 0.0);

    // a listener that prevents default stops the scroll
    d.on(s, EventKind::Wheel, |_, e| e.prevent_default());
    let before = d.scroll_offset(s).y;
    d.wheel(Point::new(30.0, 30.0), 0.0, 50.0, Modifiers::default());
    assert_eq!(d.scroll_offset(s).y, before);
}

#[test]
fn hover_follows_content_scrolled_under_a_still_pointer() {
    // regression: `.item:hover` in a scroll list stopped working after a
    // wheel scroll because `:hover` stuck to the row that slid away.
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>body{margin:0} #list{width:100px;height:40px;overflow:auto}\
         .item{height:20px}</style>\
         <div id=list><div class=item id=i0></div><div class=item id=i1></div>\
         <div class=item id=i2></div><div class=item id=i3></div></div>",
    );
    d.pump(&mut crate::CrudeText);
    let (i0, i2) = (d.query("#i0").unwrap(), d.query("#i2").unwrap());

    // pointer rests over the first row
    d.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    assert!(d.dom().has_state(i0, StateKind::Hover));
    assert!(!d.dom().has_state(i2, StateKind::Hover));

    // wheel the list down 40px without moving the pointer -> row i2 is now
    // under the cursor
    d.wheel(Point::new(10.0, 10.0), 0.0, 40.0, Modifiers::default());
    assert!(
        !d.dom().has_state(i0, StateKind::Hover),
        ":hover stuck on scrolled-away row"
    );
    assert!(
        d.dom().has_state(i2, StateKind::Hover),
        ":hover did not follow the scroll"
    );
}

#[test]
fn hover_updates_on_mouse_move_after_scrolling_a_list_of_text_rows() {
    // hello-like: rows carry text (so each establishes an inline context).
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>body{margin:0} #list{width:120px;height:60px;overflow:auto} \
         .item{height:20px}</style>\
         <div id=list>\
         <div class=item id=i0>Row 0</div><div class=item id=i1>Row 1</div>\
         <div class=item id=i2>Row 2</div><div class=item id=i3>Row 3</div>\
         <div class=item id=i4>Row 4</div><div class=item id=i5>Row 5</div></div>",
    );
    d.pump(&mut crate::CrudeText);
    let ids: Vec<_> = (0..6)
        .map(|k| d.query(&format!("#i{k}")).unwrap())
        .collect();

    d.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    assert!(d.dom().has_state(ids[0], StateKind::Hover));

    // scroll the list down 40px, then MOVE the mouse to a new row
    d.wheel(Point::new(10.0, 10.0), 0.0, 40.0, Modifiers::default());
    d.pointer_moved(Point::new(10.0, 50.0), Modifiers::default(), 0);
    // list scrolled 40 -> visible rows are 2..5; screen y=50 is in row 4
    // (doc y 80..100, on screen 40..60).
    assert!(
        d.dom().has_state(ids[4], StateKind::Hover),
        "hover did not land on the row under the cursor after scroll+move; \
         chain leaf = {:?}",
        d.interaction.hover_chain.first()
    );
    assert!(!d.dom().has_state(ids[0], StateKind::Hover));

    // move again within the scrolled list -> hover follows
    d.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    assert!(
        d.dom().has_state(ids[2], StateKind::Hover),
        "hover stuck after 2nd move"
    );
}

#[test]
fn click_focuses_focusable_ancestor_and_fires_focus_events() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>#btn{width:80px;height:30px} #lbl{width:40px;height:20px}</style>\
         <button id=btn><span id=lbl>go</span></button><div id=blank></div>",
    );
    d.pump(&mut crate::CrudeText);
    let btn = d.query("#btn").unwrap();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for t in [
        EventKind::Focus,
        EventKind::FocusIn,
        EventKind::Blur,
        EventKind::FocusOut,
    ] {
        let s = seen.clone();
        d.on(btn, t, move |_, e| {
            s.borrow_mut().push(format!("{t}@{:?}", e.phase))
        });
    }
    // click on the inner <span> => focus bubbles up to <button>
    d.pointer_down(
        Point::new(10.0, 10.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(10.0, 10.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(d.focused(), Some(btn));
    assert!(d.inner.borrow().dom.has_state(btn, StateKind::Focus));
    assert!(!d.inner.borrow().dom.has_state(btn, StateKind::FocusVisible)); // pointer, not keyboard
    assert_eq!(*seen.borrow(), vec!["focus@AtTarget", "focusin@AtTarget"]);

    // click on blank space => blur
    d.pointer_down(
        Point::new(150.0, 60.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(150.0, 60.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(d.focused(), None);
    assert!(seen.borrow().contains(&"blur@AtTarget".to_string()));
}

#[test]
fn tab_moves_focus_and_sets_focus_visible() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<button id=a>a</button><input id=b><a id=c>x</a>\
         <button id=skip tabindex=-1>s</button><button id=e>e</button>",
    );
    d.pump(&mut crate::CrudeText);
    let (a, b, e) = (
        d.query("#a").unwrap(),
        d.query("#b").unwrap(),
        d.query("#e").unwrap(),
    );
    // #c is <a> with no href -> not focusable; #skip is tabindex=-1 -> skipped
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(a));
    assert!(d.inner.borrow().dom.has_state(a, StateKind::FocusVisible));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(b));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(e)); // c and skip skipped
    // Shift-Tab back
    d.key_down(
        NamedKey::Tab,
        Code::Tab,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        false,
    );
    assert_eq!(d.focused(), Some(b));
}

#[test]
fn tab_scrolls_the_newly_focused_control_into_view() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 150.0));
    d.load_html(
        "<style>body{margin:0}\
         #box{height:120px;overflow:auto;border:0}\
         .pad{height:400px}\
         input{display:block}</style>\
         <div id=box>\
           <input id=top>\
           <div class=pad></div>\
           <input id=bot>\
         </div>",
    );
    d.pump(&mut crate::CrudeText);
    let (box_, bot) = (d.query("#box").unwrap(), d.query("#bot").unwrap());
    assert_eq!(d.scroll_offset(box_).y, 0.0);

    // Tab to #top (visible) -> no scroll
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(d.query("#top").unwrap()));
    assert_eq!(d.scroll_offset(box_).y, 0.0);

    // Tab to #bot (below the 120px port, ~440px down) -> the box scrolls
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(bot));
    let sy = d.scroll_offset(box_).y;
    assert!(sy > 300.0, "#bot scrolled into view (scroll y = {sy})");
    // and it is now within the visible port
    let port_bottom = d.box_of(box_).unwrap().y + 120.0 + sy;
    let bot_bottom = d.box_of(bot).unwrap().y + d.box_of(bot).unwrap().h;
    assert!(bot_bottom <= port_bottom + 1.0, "fully visible now");
}

#[test]
fn tab_into_view_stacks_scroll_padding_and_scroll_margin() {
    // page `scroll-padding-top` (on <body>) + target `scroll-margin-top`
    // add - a Shift+Tab up to `#up` leaves 20 + 30 = 50px above it.
    // (`#up` has 400px above so the page has room to make the gap.)
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
    d.load_html(
        "<style>body{margin:0;scroll-padding-top:20px}\
         .pad{height:400px}\
         #up{scroll-margin-top:30px;display:block}\
         #down{display:block}</style>\
         <div class=pad></div><input id=up><div class=pad></div><input id=down>",
    );
    d.pump(&mut crate::CrudeText);
    let (up, down) = (d.query("#up").unwrap(), d.query("#down").unwrap());

    d.set_focus(Some(down), true);
    d.scroll_into_view(down);
    d.key_down(
        NamedKey::Tab,
        Code::Tab,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        false,
    );
    assert_eq!(d.focused(), Some(up));

    let page_y = d.scroll_offset(d.document()).y;
    let up_top_screen = d.box_of(up).unwrap().y - page_y;
    assert!(
        (up_top_screen - 50.0).abs() < 1.5,
        "#up top at {up_top_screen} (want ~50 = 20 scroll-padding + 30 scroll-margin)"
    );

    // `scroll-padding: auto` (the initial) on the page -> the body's own
    // `padding` is the inset; `scroll-padding: 0` -> flush.
    let case = |body_css: &str| -> f32 {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
        d.load_html(&format!(
            "<style>body{{margin:0;{body_css}}}.pad{{height:400px}}input{{display:block}}</style>\
             <div class=pad></div><input id=a><div class=pad></div><input id=b>",
        ));
        d.pump(&mut crate::CrudeText);
        let (a, b) = (d.query("#a").unwrap(), d.query("#b").unwrap());
        d.set_focus(Some(b), true);
        d.scroll_into_view(b);
        d.key_down(
            NamedKey::Tab,
            Code::Tab,
            Modifiers {
                shift: true,
                ..Default::default()
            },
            false,
        );
        d.box_of(a).unwrap().y - d.scroll_offset(d.document()).y
    };
    // padding, scroll-padding left `auto` -> gap = body padding
    assert!(
        (case("padding:24px") - 24.0).abs() < 1.5,
        "auto -> body padding"
    );
    // explicit 0 -> flush
    assert!(
        case("padding:24px;scroll-padding:0").abs() < 1.5,
        "explicit 0 -> flush"
    );
    // explicit length wins over the padding
    assert!(
        (case("padding:24px;scroll-padding-top:8px") - 8.0).abs() < 1.5,
        "explicit wins"
    );
}

#[test]
fn focus_within_tracks_the_ancestor_chain() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<div id=card><div id=row><input id=f></div></div>");
    d.pump(&mut crate::CrudeText);
    let (card, f) = (d.query("#card").unwrap(), d.query("#f").unwrap());
    d.set_focus(Some(f), true);
    assert!(d.inner.borrow().dom.has_state(card, StateKind::FocusWithin));
    assert!(d.inner.borrow().dom.has_state(f, StateKind::FocusWithin));
    d.set_focus(None, false);
    assert!(!d.inner.borrow().dom.has_state(card, StateKind::FocusWithin));
}

#[test]
fn a_focus_move_leaves_the_shared_ancestors_alone() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<div id=card><input id=a><input id=b></div>");
    let (card, a, b) = (
        d.query("#card").unwrap(),
        d.query("#a").unwrap(),
        d.query("#b").unwrap(),
    );
    d.set_focus(Some(a), true);
    d.pump(&mut crate::CrudeText);
    d.set_focus(Some(b), true);
    let dom = &d.inner.borrow().dom;
    assert!(dom.has_state(card, StateKind::FocusWithin));
    assert!(dom.has_state(b, StateKind::FocusWithin));
    assert!(!dom.has_state(a, StateKind::FocusWithin));
    // only the two inputs changed: `html` / `body` / `#card` aren't
    // restyled (they used to be, and with them the whole document)
    let mut dirty = dom.dirty_nodes().to_vec();
    dirty.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(dirty, want);
}

#[test]
fn pointer_leave_fires_mouseleave_on_whole_chain() {
    let (mut d, outer, inner) = input_doc();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for (n, tag) in [(outer, "outer"), (inner, "inner")] {
        let s = seen.clone();
        d.on(n, EventKind::MouseLeave, move |_, _| {
            s.borrow_mut().push(format!("leave-{tag}"))
        });
    }
    d.pointer_moved(Point::new(20.0, 20.0), Modifiers::default(), 0);
    d.pointer_left();
    assert!(!d.inner.borrow().dom.has_state(inner, StateKind::Hover));
    assert!(!d.inner.borrow().dom.has_state(outer, StateKind::Hover));
    // mouseleave doesn't bubble but fires on every element left, innermost first.
    assert_eq!(*seen.borrow(), vec!["leave-inner", "leave-outer"]);
}

#[test]
fn pointer_capture_routes_events_and_fires_got_lost() {
    let (mut d, outer, inner) = input_doc();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for t in [
        EventKind::GotPointerCapture,
        EventKind::LostPointerCapture,
        EventKind::MouseMove,
    ] {
        let s = seen.clone();
        d.on(outer, t, move |_, _| s.borrow_mut().push(t.to_string()));
    }
    assert!(d.set_pointer_capture(outer));
    assert_eq!(d.pointer_capture_element(), Some(outer));

    // pointer physically over #inner, but capture routes the event to #outer
    let hits = Rc::new(RefCell::new(0u32));
    let h = hits.clone();
    d.on(inner, EventKind::MouseMove, move |_, _| {
        *h.borrow_mut() += 1
    });
    d.pointer_moved(Point::new(20.0, 20.0), Modifiers::default(), 0);
    assert_eq!(*hits.borrow(), 0, "#inner must not see the captured move");
    assert!(seen.borrow().contains(&"mousemove".to_string()));

    assert!(d.release_pointer_capture(outer));
    assert_eq!(d.pointer_capture_element(), None);
    assert_eq!(
        *seen.borrow().last().unwrap(),
        "lostpointercapture".to_string()
    );
    assert!(seen.borrow().contains(&"gotpointercapture".to_string()));
}

#[test]
fn checkbox_click_toggles_checked_and_fires_change() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<input id=c type=checkbox style='width:20px;height:20px'>");
    d.pump(&mut crate::CrudeText);
    let c = d.query("#c").unwrap();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for t in [EventKind::Input, EventKind::Change] {
        let s = seen.clone();
        d.on(c, t, move |_, _| s.borrow_mut().push(t.to_string()));
    }
    d.pointer_down(
        Point::new(8.0, 8.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(8.0, 8.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(d.inner.borrow().dom.has_state(c, StateKind::Checked));
    assert_eq!(*seen.borrow(), vec!["input", "change"]);

    d.pointer_down(
        Point::new(8.0, 8.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pointer_up(
        Point::new(8.0, 8.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert!(!d.inner.borrow().dom.has_state(c, StateKind::Checked));
}

#[test]
fn radio_click_is_exclusive_within_group() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<input id=x type=radio name=g style='width:20px;height:20px'>\
         <input id=y type=radio name=g style='width:20px;height:20px'>",
    );
    d.pump(&mut crate::CrudeText);
    let (x, y) = (d.query("#x").unwrap(), d.query("#y").unwrap());
    d.set_checked(x, true);
    assert!(d.inner.borrow().dom.has_state(x, StateKind::Checked));
    d.set_checked(y, true);
    assert!(d.inner.borrow().dom.has_state(y, StateKind::Checked));
    assert!(!d.inner.borrow().dom.has_state(x, StateKind::Checked));
}

#[test]
fn positive_tabindex_comes_before_dom_order_zeroes() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<button id=a>a</button>\
         <button id=b tabindex=1>b</button>\
         <button id=c>c</button>",
    );
    d.pump(&mut crate::CrudeText);
    let (a, b) = (d.query("#a").unwrap(), d.query("#b").unwrap());
    // #b has an explicit positive tabindex => it is reached first.
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(b));
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), Some(a)); // then the tabindex=0 elements in DOM order
}

#[test]
fn pointer_left_clears_the_whole_hover_chain() {
    let (mut d, outer, inner) = input_doc();
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    for (n, tag) in [(outer, "o"), (inner, "i")] {
        let s = seen.clone();
        d.on(n, EventKind::MouseLeave, move |_, _| {
            s.borrow_mut().push(tag.into())
        });
    }
    d.pointer_moved(Point::new(20.0, 20.0), Modifiers::default(), 0);
    assert!(d.inner.borrow().dom.has_state(inner, StateKind::Hover));
    d.pointer_left();
    assert!(!d.inner.borrow().dom.has_state(inner, StateKind::Hover));
    assert!(!d.inner.borrow().dom.has_state(outer, StateKind::Hover));
    assert_eq!(*seen.borrow(), vec!["i", "o"]); // innermost first
    // a second pointer_left fires nothing more
    d.pointer_left();
    assert_eq!(seen.borrow().len(), 2);
}

#[test]
fn tab_with_no_focusable_elements_is_a_noop() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(100.0, 100.0));
    d.load_html("<div>plain</div><span>text</span>");
    d.pump(&mut crate::CrudeText);
    d.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(d.focused(), None);
}

#[test]
fn keyboard_scroll_moves_the_container_under_the_pointer() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html(
        "<style>body{margin:0} #s{width:100px;height:60px;overflow:auto}\
         #tall{height:400px}</style><div id=s><div id=tall></div></div>",
    );
    d.pump(&mut crate::CrudeText);
    let s = d.query("#s").unwrap();
    // pointer over the container so scroll routing picks it
    d.pointer_moved(Point::new(30.0, 30.0), Modifiers::default(), 0);
    d.key_down(
        NamedKey::PageDown,
        Code::PageDown,
        Modifiers::default(),
        false,
    );
    assert!(d.scroll_offset(s).y > 0.0);
    // Home scrolls back to the top
    d.key_down(NamedKey::Home, Code::Home, Modifiers::default(), false);
    assert_eq!(d.scroll_offset(s).y, 0.0);
}

#[test]
fn pointer_capture_survives_a_hit_outside_and_releases_on_up() {
    let (mut d, outer, inner) = input_doc();
    assert!(d.set_pointer_capture(outer));
    // a down over #inner still targets #outer
    let seen = Rc::new(RefCell::new(0u32));
    let s = seen.clone();
    d.on(outer, EventKind::MouseDown, move |_, _| {
        *s.borrow_mut() += 1
    });
    let s2 = seen.clone();
    d.on(inner, EventKind::MouseDown, move |_, _| {
        *s2.borrow_mut() += 1
    });
    d.pointer_down(
        Point::new(20.0, 20.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(*seen.borrow(), 1); // only #outer's listener ran
    d.pointer_up(
        Point::new(20.0, 20.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(d.pointer_capture_element(), None); // released on button up
}

#[test]
fn external_capture_cancel_ends_routing_without_a_button_up() {
    // models WM_CAPTURECHANGED / WM_CANCELMODE: capture is lost mid-drag
    // and the app calls `release_pointer_capture` - no `pointer_up` comes.
    let (mut d, outer, inner) = input_doc();
    assert!(d.set_pointer_capture(outer));
    let lost = Rc::new(RefCell::new(0u32));
    let l = lost.clone();
    d.on(outer, EventKind::LostPointerCapture, move |_, _| {
        *l.borrow_mut() += 1
    });

    assert!(d.release_pointer_capture(outer));
    assert_eq!(*lost.borrow(), 1);
    assert_eq!(d.pointer_capture_element(), None);

    // subsequent events route by hit-test again (a move over #inner reaches it)
    let hit = Rc::new(RefCell::new(0u32));
    let h = hit.clone();
    d.on(inner, EventKind::MouseMove, move |_, _| {
        *h.borrow_mut() += 1
    });
    d.pointer_moved(Point::new(20.0, 20.0), Modifiers::default(), 0);
    assert_eq!(*hit.borrow(), 1);
}

#[test]
fn nested_hover_selectors_on_ancestors_keep_descendants_current() {
    for selector in [
        "#outer:is(:hover)",
        ".parent:where(:hover)",
        ":not(:not(:hover))",
    ] {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(&format!(
            "<style>body{{margin:0}} #outer{{width:120px;height:120px}} #inner{{height:20px}}\
             {selector} > #inner{{height:40px}}</style>\
             <div id=outer class=parent><div id=inner></div></div>"
        ));
        d.pump(&mut crate::CrudeText);
        let inner = d.query("#inner").unwrap();
        for (x, height) in [(150., 20.), (50., 40.), (150., 20.)] {
            d.pointer_moved(Point::new(x, 80.), Modifiers::default(), 0);
            d.pump(&mut crate::CrudeText);
            assert_eq!(d.box_of(inner).unwrap().h, height, "{selector}");
        }
    }
}
