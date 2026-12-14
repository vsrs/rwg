//! Headless smoke test for `src/page.html`: drive a synthetic composition
//! and commit into its fields, the way `rwg-win` does from IMM32, and check
//! the page's panel and log follow - keeps the manual test bench working.

use rwg::events::{Code, Composition, CompositionData, Modifiers, NamedKey};
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

fn settle(doc: &mut Document) {
    for _ in 0..5 {
        doc.pump(&mut rwg::CrudeText);
    }
}

fn text(doc: &Document, sel: &str) -> String {
    doc.dom()
        .text_content(doc.query(sel).unwrap())
        .trim()
        .to_string()
}

#[test]
fn ime_page_shows_compositions_and_commits() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1200.0, 860.0));
    doc.set_host_text_input(true);
    doc.load_html(PAGE);
    settle(&mut doc);

    let plain = doc.query("#plain").unwrap();
    doc.set_focus(Some(plain), true);
    settle(&mut doc);
    assert_eq!(text(&doc, "#s-field"), "#plain");

    // "にほんご" converting: caret at the end, the first clause targeted
    doc.composition(Composition::Start);
    doc.composition(Composition::Update(CompositionData {
        text: "にほんご".into(),
        caret: "にほんご".len(),
        target: Some((0, "にほ".len())),
    }));
    settle(&mut doc);
    assert_eq!(text(&doc, "#s-comp"), "yes");
    assert_eq!(text(&doc, "#s-pre"), "[にほ]んご|");
    assert_eq!(text(&doc, "#s-ct"), "caret 4, target 0..2");

    doc.text_input("日本語");
    doc.composition(Composition::End);
    settle(&mut doc);
    assert_eq!(text(&doc, "#s-comp"), "no");
    assert_eq!(text(&doc, "#s-commit"), "\"日本語\"");
    assert_eq!(text(&doc, "#s-value"), "\"日本語\"");
    assert_eq!(doc.dom().get_attribute(plain, "value"), Some("日本語"));

    // keys reach the log with their names
    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    settle(&mut doc);
    assert!(text(&doc, "#log").contains("keydown  \"Enter\" Enter"));

    // the digits-only field refuses a non-digit commit
    let dig = doc.query("#dig").unwrap();
    doc.set_focus(Some(dig), true);
    doc.text_input("一二");
    doc.text_input("12");
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(dig, "value"), Some("12"));
    assert!(text(&doc, "#log").contains("dig  refused  \"一二\""));

    // a password field takes no IME; a read-only one takes no text
    let pw = doc.query("#pw").unwrap();
    doc.set_focus(Some(pw), true);
    assert!(doc.text_input_state().is_some_and(|s| s.password));
    let ro = doc.query("#ro").unwrap();
    doc.set_focus(Some(ro), true);
    assert!(doc.text_input_state().is_none());
}
