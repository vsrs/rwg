//! Headless smoke test for `src/page.html`: each kind of sticky box ends up
//! where it's drawn after a scroll - keeps the live demo working.

use rwg::{Document, Point, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    doc
}

fn tag(doc: &Document, p: Point) -> String {
    let n = doc.hit_test(p).expect("something under the point");
    let dom = doc.dom();
    dom.node(n)
        .as_element()
        .map(|e| e.name.to_string())
        .unwrap_or_default()
}

#[test]
fn headings_stick_in_the_contact_list() {
    let mut doc = page();
    let box_ = doc.query("#contacts").unwrap();
    let top = doc.viewport_rect_of(box_).unwrap();
    doc.scroll_by(box_, 0.0, 300.0);
    doc.pump(&mut rwg::CrudeText);
    // a letter heading, not a contact, at the list's top
    assert_eq!(tag(&doc, Point::new(top.x + 20.0, top.y + 6.0)), "h3");
    let a = doc.query("#ha").unwrap();
    assert!(
        doc.viewport_rect_of(a).unwrap().bottom() <= top.y + 1.0,
        "A has gone"
    );
}

#[test]
fn the_table_keeps_its_header_row_and_first_column() {
    let mut doc = page();
    let grid = doc.query("#grid").unwrap();
    let corner = doc.query("#corner").unwrap();
    let first = doc.query("#first").unwrap();
    let at = doc.viewport_rect_of(corner).unwrap();
    let first_x = doc.viewport_rect_of(first).unwrap().x;
    doc.scroll_by(grid, 200.0, 120.0);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.viewport_rect_of(corner).unwrap(), at, "stuck both ways");
    assert_eq!(
        doc.viewport_rect_of(first).unwrap().x,
        first_x,
        "stuck left"
    );
    assert_eq!(doc.hit_test(at.center()), Some(corner));
}

#[test]
fn the_form_buttons_stick_to_its_bottom() {
    let doc = page();
    let form = doc.query("#form").unwrap();
    let actions = doc.query("#actions").unwrap();
    let port = doc.viewport_rect_of(form).unwrap();
    let bottom = doc.viewport_rect_of(actions).unwrap().bottom();
    assert!(
        bottom <= port.bottom() && bottom > port.bottom() - 4.0,
        "{bottom} vs {port:?}"
    );
}

#[test]
fn the_toolbar_and_titles_follow_the_page() {
    let mut doc = page();
    doc.scroll_by(doc.document(), 0.0, 500.0);
    doc.pump(&mut rwg::CrudeText);
    let bar = doc.query("#bar").unwrap();
    assert_eq!(doc.viewport_rect_of(bar).unwrap().y, 0.0);
    let back = doc.query("#back").unwrap();
    let r = doc.viewport_rect_of(back).unwrap();
    assert!(r.y > 0.0 && r.y < 20.0, "{r:?}");
    assert_eq!(
        doc.hit_test(r.center()),
        Some(back),
        "the bar, not the page under it"
    );
    let t1 = doc.query("#t1").unwrap();
    let ch1 = doc.viewport_rect_of(doc.query("#ch1").unwrap()).unwrap();
    let t = doc.viewport_rect_of(t1).unwrap();
    assert!(
        t.y == 56.0 || t.bottom() <= ch1.bottom() - 13.0,
        "{t:?} in {ch1:?}"
    );
}
