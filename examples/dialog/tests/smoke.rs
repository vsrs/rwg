//! Headless smoke test for `src/page.html`: the dialogs open modal, hold
//! focus and give it back, and the inert panel can't be reached - keeps
//! the live demo working.

use rwg::events::{Code, EventKind, Modifiers, NamedKey};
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

fn key(doc: &mut Document, k: NamedKey) {
    let code = match k {
        NamedKey::Tab => Code::Tab,
        NamedKey::Escape => Code::Escape,
        NamedKey::Enter => Code::Enter,
        _ => Code::Unidentified,
    };
    doc.key_down(k, code, Modifiers::default(), false);
    doc.pump(&mut rwg::CrudeText);
}

#[test]
fn dialogs_hold_focus_and_give_it_back() {
    let mut doc = page();
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let bar = |doc: &Document| doc.dom().text_content(doc.query("#bar").unwrap());

    let delete = q(&doc, "#delete");
    doc.set_focus(Some(delete), true);
    click(&mut doc, "#delete");
    assert_eq!(doc.focused(), Some(q(&doc, "#no")), "its autofocus button");
    assert!(bar(&doc).contains("activeElement: #no"), "{}", bar(&doc));
    key(&mut doc, NamedKey::Tab);
    key(&mut doc, NamedKey::Tab);
    assert_eq!(doc.focused(), Some(q(&doc, "#no")), "Tab wraps inside");
    click(&mut doc, "#yes");
    assert_eq!(doc.focused(), Some(delete), "back to the opener");
    assert!(
        bar(&doc).contains("#confirm -> \"delete\""),
        "{}",
        bar(&doc)
    );

    // settings, a dialog on it, Esc twice
    let settings = q(&doc, "#settings");
    doc.set_focus(Some(settings), true);
    click(&mut doc, "#settings");
    // a real click focuses the button it lands on; a dispatched one doesn't
    let more = q(&doc, "#open-more");
    doc.set_focus(Some(more), true);
    click(&mut doc, "#open-more");
    assert_eq!(doc.focused(), Some(q(&doc, "#close-more")));
    key(&mut doc, NamedKey::Escape);
    assert_eq!(
        doc.focused(),
        Some(q(&doc, "#open-more")),
        "back into the settings"
    );
    key(&mut doc, NamedKey::Escape);
    assert_eq!(doc.focused(), Some(settings));

    // the inert panel: Tab never stops in it
    click(&mut doc, "#lock");
    let (pname, pbtn) = (q(&doc, "#pname"), q(&doc, "#pbtn"));
    for _ in 0..8 {
        key(&mut doc, NamedKey::Tab);
        assert!(![Some(pname), Some(pbtn)].contains(&doc.focused()));
    }
}

#[test]
fn dialogs_open_in_windows_of_their_own() {
    use rwg::ViewRequest;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(900.0, 640.0));
    // a host that makes the windows (`rwg::win` says so)
    doc.set_window_views(true);
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let bar = |doc: &Document| doc.dom().text_content(doc.query("#bar").unwrap());
    let open = q(&doc, "#open-export");
    doc.set_focus(Some(open), true);

    // Export: titled by its attribute, sized to its content
    click(&mut doc, "#open-export");
    let export = q(&doc, "#export");
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Open {
            root: export,
            title: "Export report".into(),
            modal: true
        }]
    );
    assert_eq!(doc.focused(), Some(q(&doc, "#do-export")));
    let size = doc.view_content_size(&mut rwg::CrudeText, export, Size::new(1600.0, 1000.0));
    assert!((340.0..400.0).contains(&size.w), "{size:?}");
    doc.set_view_size(export, size);
    doc.pump(&mut rwg::CrudeText);
    let b = doc.box_of(q(&doc, "#do-export")).unwrap();
    assert!(
        b.right() <= size.w && b.bottom() <= size.h,
        "{b:?} in {size:?}"
    );

    // Advanced over it, then back
    doc.set_focus(Some(q(&doc, "#open-advanced")), true);
    click(&mut doc, "#open-advanced");
    assert!(matches!(
        &doc.take_view_requests()[..],
        [ViewRequest::Open { title, modal: true, .. }] if title == "Advanced"
    ));
    click(&mut doc, "#close-advanced");
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Close {
            root: q(&doc, "#advanced")
        }]
    );
    assert_eq!(doc.focused(), Some(q(&doc, "#open-advanced")));

    // the window's close button cancels it
    doc.view_close_requested(export);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Close { root: export }]
    );
    assert_eq!(doc.focused(), Some(open), "back to the opener");

    // Rename: titled by the script, renames the panel's file
    click(&mut doc, "#open-rename");
    assert!(matches!(
        &doc.take_view_requests()[..],
        [ViewRequest::Open { title, .. }] if title == "Rename report.txt"
    ));
    doc.eval_script("document.querySelector('#new-name').value = 'notes.txt'")
        .unwrap();
    click(&mut doc, "#do-rename");
    assert!(
        bar(&doc).contains("#rename -> \"notes.txt\""),
        "{}",
        bar(&doc)
    );
    assert!(doc.views().is_empty());
}

#[test]
fn dialogs_are_forms_and_window_show_modal_makes_one() {
    use rwg::ViewRequest;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(900.0, 640.0));
    doc.set_window_views(true);
    doc.load_html(PAGE);
    doc.pump(&mut rwg::CrudeText);
    let bar = |doc: &Document| doc.dom().text_content(doc.query("#bar").unwrap());
    let settle = |doc: &mut Document| {
        for _ in 0..3 {
            doc.pump(&mut rwg::CrudeText);
        }
    };

    // Export: Enter presses its default button, the fields come back as JSON
    click(&mut doc, "#open-export");
    doc.take_view_requests();
    key(&mut doc, NamedKey::Enter);
    settle(&mut doc);
    assert!(
        bar(&doc).contains(r#"#export -> "{"format":"PDF","notes":true,"$action":"do-export"}""#),
        "{}",
        bar(&doc)
    );
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Close {
            root: doc.query("#export").unwrap()
        }]
    );

    // New contact: no `<dialog>` in the page; its `value` option filled
    click(&mut doc, "#new-contact");
    settle(&mut doc);
    assert!(matches!(
        &doc.take_view_requests()[..],
        [ViewRequest::Open { title, modal: true, .. }] if title == "New contact"
    ));
    let group = doc.query("select[name=group]").unwrap();
    assert_eq!(doc.dom().get_attribute(group, "value"), Some("Work"));
    let name = doc.query("input[name=name]").unwrap();
    doc.set_focus(Some(name), true);
    doc.set_value(name, "Ann");
    key(&mut doc, NamedKey::Enter);
    settle(&mut doc);
    assert!(
        bar(&doc).contains(
            r#"window.showModal -> {"name":"Ann","email":"","group":"Work","favorite":false,"$action":"add"}"#
        ),
        "{}",
        bar(&doc)
    );
    assert!(doc.query("dialog.contact").is_none(), "removed");

    // another button closes it too; Esc cancels
    click(&mut doc, "#new-contact");
    settle(&mut doc);
    click(&mut doc, "#add-later");
    settle(&mut doc);
    assert!(
        bar(&doc).contains(r#""$action":"add-later"}"#),
        "{}",
        bar(&doc)
    );
    click(&mut doc, "#new-contact");
    settle(&mut doc);
    key(&mut doc, NamedKey::Escape);
    settle(&mut doc);
    assert!(bar(&doc).contains("null (cancelled)"), "{}", bar(&doc));
}

/// A button alone in a paragraph starts at the paragraph's start (its
/// own `text-align: center` is for its label, ADR-0139).
#[test]
fn a_button_alone_in_a_paragraph_starts_at_its_start() {
    let doc = page();
    let b = doc.box_of(doc.query("#pbtn").unwrap()).unwrap();
    let p = doc
        .box_of(doc.dom().parent(doc.query("#pbtn").unwrap()).unwrap())
        .unwrap();
    assert_eq!(b.x, p.x, "button {b:?} in paragraph {p:?}");
}
