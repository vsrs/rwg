//! Headless smoke test for `src/page.html`: the shell's panes take their
//! tracks, and a drag and a key move a divider and update the status bar -
//! keeps the live demo working.

use rwg::events::{Code, Modifiers, MouseButton, NamedKey};
use rwg::{Document, Point, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1100.0, 720.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    doc
}

#[test]
fn the_shell_takes_its_tracks_and_its_dividers_move() {
    let mut doc = page();
    let w = |doc: &Document, s: &str| doc.box_of(doc.query(s).unwrap()).unwrap().w;
    let h = |doc: &Document, s: &str| doc.box_of(doc.query(s).unwrap()).unwrap().h;
    assert_eq!((w(&doc, "#tree"), w(&doc, "#props")), (220.0, 240.0));
    assert_eq!(h(&doc, "#output"), 160.0);

    // drag the left divider 80px right
    let s = doc
        .viewport_rect_of(doc.query("#s-left").unwrap())
        .unwrap()
        .center();
    doc.pointer_down(s, MouseButton::Left, Modifiers::default());
    doc.pointer_moved(Point::new(s.x + 80.0, s.y), Modifiers::default(), 1);
    doc.pointer_up(
        Point::new(s.x + 80.0, s.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(w(&doc, "#tree"), 300.0);
    let status = |doc: &Document| doc.dom().text_content(doc.query("#status").unwrap());
    assert!(
        status(&doc).contains("cols=\"300px, *, 240px\""),
        "{}",
        status(&doc)
    );
    // past the tree's max-width: held at 400
    let s = doc
        .viewport_rect_of(doc.query("#s-left").unwrap())
        .unwrap()
        .center();
    doc.pointer_down(s, MouseButton::Left, Modifiers::default());
    doc.pointer_moved(Point::new(s.x + 500.0, s.y), Modifiers::default(), 1);
    doc.pointer_up(
        Point::new(s.x + 500.0, s.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(w(&doc, "#tree"), 400.0);

    // the bottom divider from the keyboard
    let sb = doc.query("#s-bottom").unwrap();
    doc.set_focus(Some(sb), true);
    doc.key_down(
        NamedKey::ArrowUp,
        Code::ArrowUp,
        Modifiers::default(),
        false,
    );
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(h(&doc, "#output"), 170.0);
    assert!(
        status(&doc).contains("rows=\"*, 170px\""),
        "{}",
        status(&doc)
    );
}

#[test]
fn the_editor_keeps_its_focus_through_a_drag() {
    let mut doc = page();
    let code = doc.query("#code").unwrap();
    doc.set_focus(Some(code), false);
    doc.eval_script("$('#code').selectionStart = 30; $('#code').selectionEnd = 30")
        .unwrap();
    doc.pump(&mut rwg::CrudeText);
    let s = doc
        .viewport_rect_of(doc.query("#s-left").unwrap())
        .unwrap()
        .center();
    doc.pointer_down(s, MouseButton::Left, Modifiers::default());
    doc.pointer_moved(Point::new(s.x + 60.0, s.y), Modifiers::default(), 1);
    doc.pointer_up(
        Point::new(s.x + 60.0, s.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.focused(), Some(code));
    assert_eq!(doc.eval_script("$('#code').selectionStart").unwrap(), "30");
    // the editor fills its pane
    let pane = doc.box_of(doc.query("#editor").unwrap()).unwrap();
    let ta = doc.box_of(code).unwrap();
    assert_eq!((ta.w, ta.right()), (pane.w, pane.right()));
}
