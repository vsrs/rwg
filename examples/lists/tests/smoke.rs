//! Headless smoke test for `src/page.html`: the markers of every kind are
//! painted - keeps the live demo working.

use rwg::dom::StateKind;
use rwg::gfx::DrawCmd;
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

#[test]
fn every_kind_of_marker_is_painted() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let texts: Vec<String> = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run.text.to_string()),
            _ => None,
        })
        .collect();
    for want in [
        "1.",
        "01.",
        "a.",
        "B.",
        "vii.",
        "MCMXCVIII.",
        "5.",
        "10.",
        "11.",
        "C.",
    ] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
    // bullets are shapes: filled discs and squares, stroked circles
    let shapes = doc
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, DrawCmd::FillRoundRect { .. }))
        .count();
    assert!(shapes > 10, "{shapes} bullets");
}

#[test]
fn an_inside_marker_is_in_its_item() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let li = doc.query("#inside").unwrap();
    let b = doc.box_of(li).unwrap();
    let painted_in = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::FillRoundRect { rect, .. }
            if rect.x >= b.x && rect.right() < b.x + 20.0 && rect.y > b.y && rect.y < b.y + 20.0)
    });
    assert!(painted_in, "a disc at the start of {b:?}");
}

/// Over an item the pointer is a hand, the marker lights up, the text
/// doesn't.
#[test]
fn a_hovered_item_lights_up_its_marker_only() {
    use rwg::Color;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let text = |doc: &Document, t: &str| {
        doc.display_list().cmds().iter().find_map(|c| match c {
            DrawCmd::Text { run, .. } if &*run.text == t => Some((run.color, run.font_weight)),
            _ => None,
        })
    };
    let dark = Color::rgb(0x1b, 0x1f, 0x23);
    let red = Color::rgb(0xcf, 0x22, 0x2e);
    let blue = Color::rgb(0x09, 0x69, 0xda);

    // the bullet: a filled disc in the item's colour, under a hand
    let mk1 = doc.query("#mk1").unwrap();
    let b = doc.box_of(mk1).unwrap();
    doc.pointer_moved(b.center(), rwg::events::Modifiers::default(), 0);
    doc.pump(&mut rwg::CrudeText);
    assert!(doc.dom().has_state(mk1, StateKind::Hover));
    assert_eq!(doc.cursor(), rwg::CursorIcon::Pointer, "a hand");
    let disc = doc.display_list().cmds().iter().find_map(|c| match c {
        DrawCmd::FillRoundRect { rect, color, .. }
            if rect.right() < b.x && rect.y > b.y && rect.y < b.bottom() =>
        {
            Some(*color)
        }
        _ => None,
    });
    assert_eq!(disc, Some(red), "the bullet");
    assert_eq!(
        text(&doc, "hover: the bullet turns red").unwrap().0,
        dark,
        "not the text"
    );

    // the number: its own text, blue and bold
    let mk2 = doc.query("#mk2").unwrap();
    doc.set_state(mk2, StateKind::Hover, true);
    doc.pump(&mut rwg::CrudeText);
    let b = doc.box_of(mk2).unwrap();
    let number = doc.display_list().cmds().iter().find_map(|c| match c {
        DrawCmd::Text { run, origin, .. }
            if &*run.text == "1."
                && origin.x < b.x
                && origin.y >= b.y - 1.0
                && origin.y < b.bottom() =>
        {
            Some((run.color, run.font_weight))
        }
        _ => None,
    });
    assert_eq!(number, Some((blue, 700)), "the number");
    assert_eq!(
        text(&doc, "hover: the number turns blue and bold").unwrap(),
        (dark, 400),
        "not the text"
    );

    // the second item's text has a hover colour of its own
    let mk3 = doc.query("#mk3").unwrap();
    let t = "a second item: its text turns orange";
    assert_eq!(text(&doc, t).unwrap().0, dark);
    doc.set_state(mk3, StateKind::Hover, true);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(
        text(&doc, t).unwrap().0,
        Color::rgb(0xe3, 0x62, 0x09),
        "orange"
    );
}
