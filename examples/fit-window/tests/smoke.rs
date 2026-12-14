//! Headless smoke test for `src/page.html`: the page asks for a window
//! that fits it - keeps the live demo working.

use rwg::{ContentSize, Document, Size};

const PAGE: &str = include_str!("../src/page.html");

#[test]
fn the_page_asks_for_a_window_that_fits_it() {
    let mut doc = Document::new();
    doc.load_html(PAGE);
    let limits = Size::new(1600.0, 1000.0);
    let asked: ContentSize = doc.content_size(&mut rwg::CrudeText, limits);
    let (w, h) = (asked.width.unwrap(), asked.height.unwrap());
    assert!((320.0..600.0).contains(&w), "fits the form: {w}");
    assert!((200.0..600.0).contains(&h), "{h}");
    // laid out at that size, everything shows: the page doesn't scroll
    doc.set_viewport(Size::new(w, h));
    doc.pump(&mut rwg::CrudeText);
    let ok = doc.box_of(doc.query("#ok").unwrap()).unwrap();
    assert!(ok.right() <= w && ok.bottom() <= h, "{ok:?} in {w}x{h}");
}
