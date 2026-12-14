//! Headless smoke test for `src/page.html`: a divider drag beside a
//! focused editor keeps its focus and its caret's character, and the caret
//! is drawn where a fresh layout at the new width draws it - keeps the
//! live demo working.

use rwg::events::{Modifiers, MouseButton};
use rwg::gfx::DrawCmd;
use rwg::{Color, Document, Point, Rect, Size};

const PAGE: &str = include_str!("../src/page.html");

fn page(cols: Option<&str>) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1100.0, 720.0));
    let html = match cols {
        Some(c) => PAGE.replace("cols=\"*, 360px\"", &format!("cols=\"{c}\"")),
        None => PAGE.to_string(),
    };
    doc.load_html(&html);
    doc.pump(&mut rwg::CrudeText);
    doc
}

/// The caret: the last fill in the caret colour.
fn caret(doc: &Document) -> Option<Rect> {
    let red = Color::rgb(0xcf, 0x22, 0x2e);
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRect { rect, color, .. } | DrawCmd::BackgroundRect { rect, color, .. }
                if *color == red =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .next_back()
}

fn put_caret(doc: &mut Document, at: usize) {
    doc.eval_script(&format!(
        "$('#wrap').selectionStart = {at}; $('#wrap').selectionEnd = {at}"
    ))
    .unwrap();
    doc.pump(&mut rwg::CrudeText);
}

#[test]
fn a_divider_drag_keeps_the_editor_s_focus_and_its_caret() {
    let mut doc = page(None);
    let wrap = doc.query("#wrap").unwrap();
    assert_eq!(doc.focused(), Some(wrap), "the page focuses it");
    put_caret(&mut doc, 200);
    let before = caret(&doc).expect("a caret");

    // drag the main divider 300px left: the editor narrows, its lines rewrap
    let s = doc
        .viewport_rect_of(doc.query("#s-main").unwrap())
        .unwrap()
        .center();
    doc.pointer_down(s, MouseButton::Left, Modifiers::default());
    for dx in [-50.0, -150.0, -300.0] {
        doc.pointer_moved(Point::new(s.x + dx, s.y), Modifiers::default(), 1);
        doc.pump(&mut rwg::CrudeText);
        assert_eq!(doc.focused(), Some(wrap), "focus stays during the drag");
        assert!(caret(&doc).is_some(), "the caret is drawn during the drag");
    }
    doc.pointer_up(
        Point::new(s.x - 300.0, s.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.focused(), Some(wrap));
    assert_eq!(doc.eval_script("$('#wrap').selectionStart").unwrap(), "200");
    let after = caret(&doc).expect("a caret");
    assert!(
        after.y > before.y,
        "the narrower pane wraps it lower: {before:?} -> {after:?}"
    );

    // where a fresh layout at that width puts it
    let cols = doc
        .dom()
        .get_attribute(doc.query("#main").unwrap(), "cols")
        .unwrap()
        .to_string();
    let mut fresh = page(Some(&cols));
    put_caret(&mut fresh, 200);
    assert_eq!(caret(&fresh), Some(after), "cols={cols}");
}
