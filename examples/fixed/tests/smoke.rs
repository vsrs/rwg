//! Headless smoke test for `src/page.html`: the fixed boxes stay where they
//! are drawn while the page scrolls, and their buttons work - keeps the
//! live demo working.

use rwg::events::EventKind;
use rwg::{Document, Point, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    doc
}

#[test]
fn the_fixed_boxes_stay_put_while_the_page_scrolls() {
    let mut doc = page();
    let at = |doc: &Document, s: &str| doc.viewport_rect_of(doc.query(s).unwrap()).unwrap();
    let before: Vec<_> = ["#top", "#toc", "#up", "#toast", "#badge"]
        .iter()
        .map(|s| at(&doc, s))
        .collect();
    assert_eq!(before[0].y, 0.0, "the header at the top");
    assert_eq!(before[2].bottom(), 760.0 - 20.0, "the button at the bottom");

    doc.scroll_by(doc.document(), 0.0, 1200.0);
    doc.pump(&mut rwg::CrudeText);
    assert!(
        doc.scroll_offset(doc.document()).y > 1000.0,
        "the page scrolled"
    );
    for (s, b) in ["#top", "#toc", "#up", "#toast", "#badge"]
        .iter()
        .zip(&before)
    {
        assert_eq!(at(&doc, s), *b, "{s} didn't move");
    }
    // hit where they're drawn
    let up = doc.query("#up").unwrap();
    assert_eq!(doc.hit_test(before[2].center()), Some(up));
    let top = doc.query("#top").unwrap();
    assert_eq!(
        doc.hit_test(Point::new(before[0].right() - 10.0, 24.0)),
        Some(top)
    );
}

#[test]
fn the_badge_is_fixed_to_the_window_not_its_card() {
    let doc = page();
    let card = doc.viewport_rect_of(doc.query(".card").unwrap()).unwrap();
    let badge = doc.viewport_rect_of(doc.query("#badge").unwrap()).unwrap();
    assert_eq!((badge.x, badge.bottom()), (24.0, 760.0 - 84.0));
    assert!(!card.intersects(badge), "{card:?} / {badge:?}");
}

#[test]
fn the_toast_button_shows_the_toast() {
    let mut doc = page();
    let show = doc.query("#show").unwrap();
    doc.dispatch_event(rwg::events::Event::new(EventKind::Click, show));
    doc.pump(&mut rwg::CrudeText);
    let toast = doc.query("#toast").unwrap();
    assert_eq!(doc.dom().get_attribute(toast, "class"), Some("show"));
}

#[test]
fn the_panel_s_close_button_rides_in_with_it() {
    let mut doc = page();
    let at = |doc: &Document, s: &str| doc.viewport_rect_of(doc.query(s).unwrap()).unwrap();
    let (drawer, close) = (at(&doc, "#drawer"), at(&doc, "#close"));
    // in the panel's corner, not the window's
    assert_eq!(
        (close.right(), close.y),
        (drawer.right() - 10.0, drawer.y + 10.0)
    );
    let open = doc.query("#open").unwrap();
    doc.dispatch_event(rwg::events::Event::new(EventKind::Click, open));
    doc.pump(&mut rwg::CrudeText);
    let d = doc.query("#drawer").unwrap();
    assert_eq!(doc.dom().get_attribute(d, "class"), Some("open"));
    let close_n = doc.query("#close").unwrap();
    doc.dispatch_event(rwg::events::Event::new(EventKind::Click, close_n));
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.dom().get_attribute(d, "class"), Some(""));
}

#[test]
fn the_panel_opens_and_closes_from_the_keyboard() {
    use rwg::events::{Code, Key, Modifiers, NamedKey};
    let mut doc = page();
    let d = doc.query("#drawer").unwrap();
    let (open, close) = (doc.query("#open").unwrap(), doc.query("#close").unwrap());
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let key = |doc: &mut Document, k: Key, code: Code, m: Modifiers| {
        doc.key_down(k.clone(), code, m, false);
        doc.key_up(k, code, m);
        doc.pump(&mut rwg::CrudeText);
    };
    // Tab reaches the Panel button, not the hidden panel's close button
    let mut seen = Vec::new();
    for _ in 0..60 {
        key(
            &mut doc,
            NamedKey::Tab.into(),
            Code::Tab,
            Modifiers::default(),
        );
        seen.extend(doc.focused());
    }
    assert!(seen.contains(&open), "Tab reaches Panel");
    assert!(!seen.contains(&close), "not the closed panel's button");

    // Ctrl+B opens it and focus goes in; Esc closes it and focus comes back
    key(&mut doc, Key::char('b'), Code::KeyB, ctrl);
    assert_eq!(doc.dom().get_attribute(d, "class"), Some("open"));
    assert_eq!(doc.focused(), Some(close));
    key(
        &mut doc,
        NamedKey::Escape.into(),
        Code::Escape,
        Modifiers::default(),
    );
    assert_eq!(doc.dom().get_attribute(d, "class"), Some(""));
    assert_eq!(doc.focused(), Some(open));
    // Enter on the focused Panel button opens it, Ctrl+B closes it
    key(
        &mut doc,
        NamedKey::Enter.into(),
        Code::Enter,
        Modifiers::default(),
    );
    assert_eq!(doc.dom().get_attribute(d, "class"), Some("open"));
    key(&mut doc, Key::char('b'), Code::KeyB, ctrl);
    assert_eq!(doc.dom().get_attribute(d, "class"), Some(""));
}
