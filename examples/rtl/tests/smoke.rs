//! Headless smoke test for `src/page.html`: the window is right to left,
//! its parts mirror, and "LTR <-> RTL" flips it - keeps the live demo
//! working.

use rwg::events::{Modifiers, MouseButton};
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(900.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    doc
}

fn x(doc: &Document, sel: &str) -> f32 {
    let n = doc.query(sel).unwrap_or_else(|| panic!("no {sel}"));
    doc.box_of(n)
        .unwrap_or_else(|| panic!("{sel} has no box"))
        .x
}

#[test]
fn the_window_runs_right_to_left_and_flips() {
    let mut doc = page();
    let html = doc.query("html").unwrap();
    assert_eq!(
        doc.computed_value(html, "direction").as_deref(),
        Some("rtl")
    );
    // the side menu is the grid's first column: on the right
    assert!(x(&doc, "nav") > x(&doc, "main"), "nav on the right");
    // a list's items are indented from the right
    let li = doc.query("ol li").unwrap();
    let ol = doc.query("ol").unwrap();
    assert!(doc.box_of(li).unwrap().right() < doc.box_of(ol).unwrap().right() - 20.0);
    // the scroller starts at its right
    let scroll = doc.query("#scroll").unwrap();
    assert_eq!(doc.scroll_offset(scroll).x, 0.0);
    assert!(
        doc.scroll_by(scroll, -40.0, 0.0).x < 0.0,
        "it scrolls left from 0"
    );

    // flip to left to right
    let flip = doc.query("#flip").unwrap();
    let b = doc.box_of(flip).unwrap();
    let p = b.center();
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(
        doc.computed_value(html, "direction").as_deref(),
        Some("ltr")
    );
    assert!(x(&doc, "nav") < x(&doc, "main"), "nav on the left");
    // the page's script flipped it; the scroller, left to right now, is
    // back at 0 and said so
    assert_eq!(doc.dom().get_attribute(html, "dir"), Some("ltr"));
    let status = doc.dom().text_content(doc.query("#status").unwrap());
    assert_eq!(status, "scrollLeft = 0");
}
