//! Headless smoke test for `src/page.html`: the generated boxes are there
//! and follow the clicks - keeps the live demo working.

use rwg::events::EventKind;

use rwg::dom::Pseudo;
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(900.0, 640.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    doc
}

fn click(doc: &mut Document, sel: &str) {
    let n = doc.query(sel).unwrap();
    doc.dispatch_event(rwg::events::Event::new(EventKind::Click, n));
    doc.pump(&mut rwg::CrudeText);
}

#[test]
fn the_tab_underline_follows_the_click() {
    let mut doc = page();
    let under = |doc: &Document, s: &str| doc.dom().pseudo(doc.query(s).unwrap(), Pseudo::After);
    assert!(under(&doc, "#t1").is_some());
    assert!(under(&doc, "#t2").is_none());
    click(&mut doc, "#t2");
    assert!(under(&doc, "#t1").is_none());
    let bar = doc.box_of(under(&doc, "#t2").unwrap()).unwrap();
    let tab = doc.box_of(doc.query("#t2").unwrap()).unwrap();
    assert_eq!(
        (bar.x, bar.w, bar.h),
        (tab.x, tab.w, 3.0),
        "under the whole tab"
    );
}

#[test]
fn the_badge_counts_from_its_attribute() {
    let mut doc = page();
    let badge = |doc: &Document| {
        doc.dom()
            .pseudo(doc.query("#inbox").unwrap(), Pseudo::After)
            .map(|b| doc.dom().text_content(b))
    };
    assert_eq!(badge(&doc).as_deref(), Some("3"));
    click(&mut doc, "#more");
    assert_eq!(badge(&doc).as_deref(), Some("4"));
    click(&mut doc, "#clear");
    assert_eq!(badge(&doc), None, "content: none at zero");
}

#[test]
fn quotes_and_stars_are_generated() {
    let doc = page();
    let q = doc.query("#quote").unwrap();
    let before = doc.dom().pseudo(q, Pseudo::Before).unwrap();
    assert_eq!(doc.dom().text_content(before), "\u{201C}");
    assert_eq!(
        doc.dom().text_content(q),
        "Simplicity is prerequisite for reliability."
    );
    let star = doc
        .dom()
        .pseudo(doc.query("label.req").unwrap(), Pseudo::After)
        .unwrap();
    assert_eq!(doc.dom().text_content(star), " *");
}
