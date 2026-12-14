//! Headless smoke test for `src/page.html`: the page's premise holds - a
//! hover changes row 1's computed colour, and `R` toggles the strip that
//! relays the page out.

use rwg::events::{Code, EventKind, Modifiers};
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

#[test]
fn hover_changes_the_computed_colour_and_r_relays_out() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let colour = |doc: &mut Document| {
        doc.eval_script("getComputedStyle(document.querySelector('#c1')).color")
            .unwrap()
    };
    let c1 = doc.query("#c1").unwrap();
    let at = doc.viewport_rect_of(c1).unwrap().center();
    assert_eq!(colour(&mut doc), "\"rgb(27, 31, 35)\"");
    doc.pointer_moved(at, Modifiers::default(), 0);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(
        colour(&mut doc),
        "\"rgb(9, 105, 218)\"",
        "the JSON of the colour"
    );

    // a click toggles `on` and keeps the box's own class
    let c10 = doc.query("#c10").unwrap();
    for want in ["t on", "t"] {
        doc.dispatch_event(rwg::events::Event::new(EventKind::Click, c10));
        doc.pump(&mut rwg::CrudeText);
        assert_eq!(doc.dom().get_attribute(c10, "class"), Some(want));
    }

    let kick = doc.query("#kick").unwrap();
    doc.key_down('r', Code::KeyR, Modifiers::default(), false);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.dom().get_attribute(kick, "class"), Some("on"));
}
