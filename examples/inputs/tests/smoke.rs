//! Headless smoke test for `src/page.html` - mount the controls page and drive
//! each control the way the window would (keys, clicks), checking the DOM and
//! the on-page event log react. Keeps the windowed example honest without a
//! display.

use rwg::dom::StateKind;
use rwg::events::{Code, Modifiers, MouseButton, NamedKey};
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

fn click(doc: &mut Document, sel: &str) {
    let n = doc.query(sel).unwrap();
    let b = doc.box_of(n).expect("control has a layout box");
    let hit = rwg::Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_moved(hit, Modifiers::default(), 0);
    doc.pointer_down(hit, MouseButton::Left, Modifiers::default());
    doc.pointer_up(hit, MouseButton::Left, Modifiers::default());
    settle(doc);
}

#[test]
fn inputs_page_controls_react() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(720.0, 640.0));
    doc.load_html(PAGE);
    settle(&mut doc);

    assert!(
        doc.component_failures().is_empty(),
        "failures on mount: {:?}",
        doc.component_failures()
    );

    // the log starts with the "ready" line
    assert_eq!(text(&doc, "#log .logline"), "001  ready");
    let log_rows = |d: &Document| d.dom().children(d.query("#log").unwrap()).count();
    let rows0 = log_rows(&doc);

    // --- text <input>: typing updates value + mirrors into #t1v -----------
    // `#t1` is a scratch field the windowed example carries demo text in; pin a
    // known short value so the caret-geometry assertions below are stable.
    let t1 = doc.query("#t1").unwrap();
    doc.set_attribute(t1, "value", "kitten");
    settle(&mut doc);
    doc.set_focus(Some(t1), true);
    for ch in ['!', 's'] {
        doc.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t1, "value"), Some("kitten!s"));
    assert_eq!(text(&doc, "#t1v"), "kitten!s");
    assert!(
        log_rows(&doc) > rows0,
        "keystrokes logged input/change lines"
    );

    // Backspace shortens it
    doc.key_down(
        NamedKey::Backspace,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t1, "value"), Some("kitten!"));

    // a click near the left edge drops the caret at the start; typing prepends
    let bb = doc.box_of(t1).unwrap();
    let midy = bb.y + bb.h / 2.0;
    doc.pointer_down(
        rwg::Point::new(bb.x + 3.0, midy),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pointer_up(
        rwg::Point::new(bb.x + 3.0, midy),
        MouseButton::Left,
        Modifiers::default(),
    );
    settle(&mut doc);
    doc.key_down('Q', Code::Unidentified, Modifiers::default(), false);
    settle(&mut doc);
    assert!(
        doc.dom()
            .get_attribute(t1, "value")
            .unwrap()
            .starts_with("Qkitten"),
        "click placed the caret at the start: {:?}",
        doc.dom().get_attribute(t1, "value")
    );
    // Ctrl+A then a keystroke replaces the whole field
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    doc.key_down('a', Code::Unidentified, ctrl, false);
    doc.key_down('z', Code::Unidentified, Modifiers::default(), false);
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t1, "value"), Some("z"));
    // restore for later assertions
    doc.set_attribute(t1, "value", "kitten!");
    settle(&mut doc);

    // a beforeinput listener lets only digits through (ADR-0085)
    let t6 = doc.query("#t6").unwrap();
    doc.set_focus(Some(t6), true);
    for ch in ['1', 'a', '2', ' ', '3'] {
        doc.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t6, "value"), Some("123"));
    // ...and a deletion (`e.data === null`, ADR-0091) isn't refused
    doc.key_down(
        NamedKey::Backspace,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t6, "value"), Some("12"));

    // maxlength=6 caps the field; readonly refuses edits
    let t4 = doc.query("#t4").unwrap();
    doc.set_focus(Some(t4), true);
    for ch in ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'] {
        doc.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(t4, "value"), Some("abcdef"));

    let t5 = doc.query("#t5").unwrap();
    let ro_before = doc.dom().get_attribute(t5, "value").unwrap().to_string();
    doc.set_focus(Some(t5), true);
    doc.key_down('x', Code::Unidentified, Modifiers::default(), false);
    doc.key_down(
        NamedKey::Backspace,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    settle(&mut doc);
    assert_eq!(
        doc.dom().get_attribute(t5, "value"),
        Some(ro_before.as_str())
    );

    // --- grapheme-stress fields: value is kept verbatim, edits still fire --
    // each field carries a grapheme that spans several Unicode scalars - a
    // combining mark, a ZWJ sequence, a regional-indicator pair or an Indic
    // conjunct - the case ADR-0039's grapheme-caret follow-up is about.
    let multi_scalar = |c: char| {
        matches!(c,
            '\u{0300}'..='\u{036F}'          // combining diacritics
            | '\u{200D}'                     // zero-width joiner
            | '\u{1F1E6}'..='\u{1F1FF}'      // regional indicators (flags)
            | '\u{1F3FB}'..='\u{1F3FF}'      // skin-tone modifiers
            | '\u{094D}' | '\u{093F}'        // Devanagari virama / vowel sign I
            | '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}' // Thai marks above/below
        )
    };
    for id in ["#g1", "#g2", "#g3", "#g4", "#g5", "#g6"] {
        let g = doc.query(id).unwrap();
        let v = doc
            .dom()
            .get_attribute(g, "value")
            .unwrap_or("")
            .to_string();
        assert!(!v.is_empty(), "{id} mounted with a value");
        assert!(
            v.chars().any(multi_scalar),
            "{id} carries a multi-scalar grapheme: {v:?}"
        );
    }
    // the family field: focus, append " x", value keeps the whole ZWJ run
    let g3 = doc.query("#g3").unwrap();
    let g3_before = doc.dom().get_attribute(g3, "value").unwrap().to_string();
    doc.set_focus(Some(g3), true);
    settle(&mut doc);
    for ch in ['!', '?'] {
        doc.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }
    settle(&mut doc);
    assert_eq!(
        doc.dom().get_attribute(g3, "value"),
        Some(format!("{g3_before}!?").as_str())
    );
    assert!(
        doc.dom()
            .get_attribute(g3, "value")
            .unwrap()
            .contains('\u{200D}'),
        "ZWJ joiners survived editing"
    );

    // --- checkbox: a click toggles :checked and #c1v --------------------
    assert_eq!(text(&doc, "#c1v"), "false");
    click(&mut doc, "#c1");
    assert_eq!(text(&doc, "#c1v"), "true");
    click(&mut doc, "#c1");
    assert_eq!(text(&doc, "#c1v"), "false");

    // --- radio group: picking one reports it, exclusively --------------
    assert_eq!(text(&doc, "#rv"), "\u{2014}"); // em dash placeholder
    click(&mut doc, "#r2");
    assert_eq!(text(&doc, "#rv"), "r2");
    click(&mut doc, "#r3");
    assert_eq!(text(&doc, "#rv"), "r3");

    // --- tri-state checkbox: starts indeterminate, a click always clears it
    let c2 = doc.query("#c2").unwrap();
    assert!(
        doc.dom().has_state(c2, StateKind::Indeterminate),
        "c2 starts indeterminate"
    );
    assert!(!doc.dom().has_state(c2, StateKind::Checked));
    click(&mut doc, "#c2");
    assert!(
        !doc.dom().has_state(c2, StateKind::Indeterminate),
        "a click always resolves it"
    );
    assert!(doc.dom().has_state(c2, StateKind::Checked));

    // --- select: default value, arrow-key cycling, and the popup-request
    //     data flow (rwg-win shows the real popup; headlessly this checks
    //     exactly what it consumes and hands back, ADR-0057) ------------
    let lang = doc.query("#lang").unwrap();
    assert_eq!(
        doc.dom().get_attribute(lang, "value"),
        Some("ts"),
        "<option selected> wins"
    );
    assert_eq!(text(&doc, "#langv"), "TypeScript");

    doc.set_focus(Some(lang), true);
    doc.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers::default(),
        false,
    );
    settle(&mut doc);
    assert_eq!(
        doc.dom().get_attribute(lang, "value"),
        Some("py"),
        "closed select cycles on arrow keys"
    );
    // `#langv` mirrors `.value` (the option's `value` attribute), same
    // convention every other control's log/mirror span uses (raw value, not
    // a friendlier display label).
    assert_eq!(text(&doc, "#langv"), "py");
    doc.key_down(
        NamedKey::ArrowUp,
        Code::ArrowUp,
        Modifiers::default(),
        false,
    );
    settle(&mut doc);
    assert_eq!(doc.dom().get_attribute(lang, "value"), Some("ts"));

    assert!(doc.take_pending_select_popup().is_none());
    click(&mut doc, "#lang");
    let req = doc
        .take_pending_select_popup()
        .expect("click requests the popup");
    assert_eq!(req.anchor, lang);
    assert_eq!(req.options.len(), 4);
    // headless, without window views, the dropdown is a request as data
    // (ADR-0057): pick the last row, as such a host's popup would
    let last = req.options.len() - 1;
    assert!(doc.resolve_select_popup(&req, Some(last)));
    settle(&mut doc);
    assert_eq!(
        doc.dom().get_attribute(lang, "value"),
        Some(req.options[last].value.as_str())
    );
    assert_eq!(text(&doc, "#langv"), "cpp");
    // dismissal (Escape / click-outside in the real popup) leaves it alone
    assert!(!doc.resolve_select_popup(&req, None));
    assert_eq!(text(&doc, "#langv"), "cpp");

    // --- button: click count -----------------------------------------
    assert_eq!(text(&doc, "#b1v"), "0");
    click(&mut doc, "#b1");
    click(&mut doc, "#b1");
    assert_eq!(text(&doc, "#b1v"), "2");

    // --- <a href="#far">: click scrolls the page down ----------------
    let before = doc.scroll_offset(doc.document()).y;
    click(&mut doc, "#a1");
    let after = doc.scroll_offset(doc.document()).y;
    assert!(
        after > before + 100.0,
        "#far anchor scrolled the page ({before} -> {after})"
    );
}
