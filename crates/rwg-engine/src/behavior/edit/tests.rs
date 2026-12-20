//! Tests of the `edit` behavior.

use super::*;
use crate::{Code, Document};
use std::cell::RefCell;

// --- <input> text editing (ADR-0038) -------------------------------------

/// A focused text `<input>` gets the `edit` behavior; typing rewrites
/// `value` and fires `input` on every keystroke; `change` comes when
/// the value is committed - Enter or blur - and only if it was edited
/// since (ADR-0157).
#[test]
fn edit_typing_fires_input_and_change_on_commit() {
    use crate::events::Modifiers;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    assert_eq!(d.behaviors_of(f), vec!["edit"]);

    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    for ev in [EventKind::Input, EventKind::Change] {
        let l = log.clone();
        d.on(f, ev, move |_, e| {
            l.borrow_mut().push(e.type_().to_string())
        });
    }

    d.set_focus(Some(f), true);
    for ch in ['h', 'i', '!'] {
        d.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }

    assert_eq!(d.dom().get_attribute(f, "value"), Some("hi!"));
    assert_eq!(*log.borrow(), ["input", "input", "input"]);
    let take = |log: &Rc<RefCell<Vec<String>>>| std::mem::take(&mut *log.borrow_mut());
    take(&log);

    // Enter commits; a second Enter has nothing new to report
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    assert_eq!(take(&log), ["change"]);
    // an edit, then blur
    d.key_down('x', Code::Unidentified, Modifiers::default(), false);
    d.set_focus(None, false);
    assert_eq!(take(&log), ["input", "change"]);
    // focus and blur without an edit: nothing
    d.set_focus(Some(f), true);
    d.set_focus(None, false);
    assert!(take(&log).is_empty());
    // a value set from outside isn't reported
    d.set_focus(Some(f), true);
    d.key_down('y', Code::Unidentified, Modifiers::default(), false);
    d.set_attribute(f, "value", "set");
    d.set_focus(None, false);
    assert_eq!(take(&log), ["input"]);
}

/// The `value` string is verbatim - leading, interior and trailing runs of
/// spaces are all kept (an `<input>` is `white-space: pre`; nothing here
/// collapses). A `white-space: normal` element *displaying* `value` will
/// collapse them, but that's the display element's CSS, not the field.
#[test]
fn edit_value_keeps_every_space_it_is_given() {
    use crate::events::Modifiers;
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 120.0));
    d.load_html("<input id=f style='font-size:16px;width:340px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);

    //  "  a   b   " - 2 leading, 3 interior, 3 trailing
    for ch in [' ', ' ', 'a', ' ', ' ', ' ', 'b', ' ', ' ', ' '] {
        d.key_down(ch, Code::Unidentified, m, false);
    }
    assert_eq!(d.dom().get_attribute(f, "value"), Some("  a   b   "));

    // and the caret sits past all of them (crude: 10 clusters x 0.52*16)
    d.pump(&mut crate::CrudeText);
    let caret_x = d
        .display_list()
        .iter()
        .find_map(|c| match c {
            rwg_gfx::DrawCmd::FillRect { rect, .. }
            | rwg_gfx::DrawCmd::BackgroundRect { rect, .. }
                if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0 =>
            {
                Some(rect.x)
            }
            _ => None,
        })
        .unwrap();
    let content_left = d.box_of(f).unwrap().x + 7.0; // border + padding
    assert!(
        caret_x - content_left > 9.0 * 16.0 * 0.52,
        "caret past 10 chars incl every space: {}",
        caret_x - content_left
    );
}

/// Backspace, Delete, and caret movement (Home / arrows) edit at the
/// right offset; a Backspace with a live selection clears it.
#[test]
fn edit_caret_movement_backspace_and_delete() {
    use crate::events::Modifiers;
    let m = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='abcd'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);

    // caret seeded at end -> Backspace drops 'd'
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("abc"));

    // Home, then Delete removes the leading 'a'
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("bc"));

    // caret at 0 -> ArrowRight, type -> "bXc"
    d.key_down(NamedKey::ArrowRight, Code::Unidentified, m, false);
    d.key_down('X', Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("bXc"));

    // Home, Shift+End = select-all, then Backspace clears the selection
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.key_down(NamedKey::End, Code::Unidentified, shift, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some(""));
}

/// Ctrl+Z / Ctrl+Y: typing merges into one step, a caret move or a
/// different kind of edit starts a new one, paste and an IME commit are
/// steps of their own; a value set from outside forgets the history
/// (ADR-0084).
#[test]
fn undo_redo_steps_through_edits() {
    use crate::events::{Composition, CompositionData, Modifiers};
    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='a'><input id=r readonly value='ro'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);
    let z = |d: &mut Document| d.key_down('z', Code::KeyZ, ctrl, false);

    for c in ['b', 'c', 'd'] {
        d.key_down(c, Code::Unidentified, none, false);
    }
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    assert_eq!(value(&d).as_deref(), Some("ab"));
    // a caret move breaks the run: these two are a step of their own
    d.key_down(NamedKey::Home, Code::Unidentified, none, false);
    d.key_down('x', Code::Unidentified, none, false);
    d.key_down('y', Code::Unidentified, none, false);
    assert_eq!(value(&d).as_deref(), Some("xyab"));
    // paste: its own step
    d.with_clipboard(|c| c.set_text("P").unwrap());
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("xyPab"));

    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("xyab"), "undo the paste");
    z(&mut d);
    assert_eq!(
        value(&d).as_deref(),
        Some("ab"),
        "undo the typed run at Home"
    );
    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("abcd"), "undo the deletions");
    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("a"), "undo the typing");
    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("a"), "nothing left");

    d.key_down('y', Code::KeyY, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("abcd"), "redo (Ctrl+Y)");
    d.key_down('z', Code::KeyZ, ctrl_shift, false);
    assert_eq!(value(&d).as_deref(), Some("ab"), "redo (Ctrl+Shift+Z)");
    // a new edit drops what could be redone
    d.key_down(NamedKey::End, Code::Unidentified, none, false);
    d.key_down('!', Code::Unidentified, none, false);
    d.key_down('y', Code::KeyY, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("ab!"));

    // an IME commit is one step, even right after typing
    d.set_host_text_input(true);
    d.text_input("q");
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "に".into(),
        caret: 3,
        target: None,
    }));
    d.text_input("日");
    d.composition(Composition::End);
    assert_eq!(value(&d).as_deref(), Some("ab!q日"));
    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("ab!q"));

    // set from outside: nothing to undo
    d.set_attribute(f, "value", "fresh");
    z(&mut d);
    assert_eq!(value(&d).as_deref(), Some("fresh"));

    // read-only: no undo either (and nothing changed anyway)
    let r = d.query("#r").unwrap();
    d.set_focus(Some(r), true);
    z(&mut d);
    assert_eq!(d.dom().get_attribute(r, "value"), Some("ro"));
}

/// Ctrl+Delete deletes to the next word start; Delete over a selection
/// deletes it; a read-only field ignores entered and composed text; an
/// empty commit or a composition with nothing focused changes nothing.
#[test]
fn word_delete_forward_and_text_into_a_read_only_field() {
    use crate::events::{Composition, CompositionData, Modifiers};
    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='foo  bar baz'><input id=r readonly value='ro'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    let r = d.query("#r").unwrap();
    let value = |d: &Document, n| d.dom().get_attribute(n, "value").map(str::to_string);

    // nothing focused: no-ops
    d.composition(Composition::Start);
    d.text_input("");
    assert_eq!(value(&d, f).as_deref(), Some("foo  bar baz"));

    d.set_focus(Some(f), true);
    d.key_down(NamedKey::Home, Code::Unidentified, none, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, ctrl, false);
    assert_eq!(
        value(&d, f).as_deref(),
        Some("bar baz"),
        "the word and its spaces"
    );
    // select "bar", Delete
    d.key_down(NamedKey::End, Code::Unidentified, shift, false);
    d.key_down(NamedKey::Home, Code::Unidentified, none, false);
    for _ in 0..3 {
        d.key_down(NamedKey::ArrowRight, Code::Unidentified, shift, false);
    }
    d.key_down(NamedKey::Delete, Code::Unidentified, none, false);
    assert_eq!(value(&d, f).as_deref(), Some(" baz"));
    // at the end, Ctrl+Delete has nothing to delete
    d.key_down(NamedKey::End, Code::Unidentified, none, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, ctrl, false);
    assert_eq!(value(&d, f).as_deref(), Some(" baz"));

    d.set_focus(Some(r), true);
    d.set_host_text_input(true);
    d.text_input("x");
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "に".into(),
        caret: 3,
        target: None,
    }));
    d.pump(&mut crate::CrudeText);
    let shows_preedit = d
        .display_list()
        .cmds()
        .iter()
        .any(|c| matches!(c, rwg_gfx::DrawCmd::Text { run, .. } if run.text.contains('に')));
    assert!(!shows_preedit, "no composition in a read-only field");
    d.composition(Composition::End);
    assert_eq!(value(&d, r).as_deref(), Some("ro"));
}

/// A `beforeinput` listener refuses text - a digits-only mask - and the
/// field never sees it (ADR-0085).
#[test]
fn beforeinput_can_refuse_text() {
    use crate::events::Modifiers;
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.on(f, EventKind::BeforeInput, |_, e| {
        if e.text()
            .is_some_and(|t| !t.chars().all(|c| c.is_ascii_digit()))
        {
            e.prevent_default();
        }
    });
    for k in ['1', 'a', '2', '-'] {
        d.key_down(k, Code::Unidentified, Modifiers::default(), false);
    }
    d.text_input("34");
    d.text_input("5x");
    assert_eq!(d.dom().get_attribute(f, "value"), Some("1234"));
}

/// A paste goes through `beforeinput` too: a digits-only filter refuses
/// pasted letters, lets pasted digits in (ADR-0085).
#[test]
fn a_beforeinput_filter_also_gates_paste() {
    use crate::events::Modifiers;
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.on(f, EventKind::BeforeInput, |_, e| {
        if e.text()
            .is_some_and(|t| !t.chars().all(|c| c.is_ascii_digit()))
        {
            e.prevent_default();
        }
    });
    d.with_clipboard(|c| c.set_text("abc").unwrap());
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(d.dom().get_attribute(f, "value"), None, "letters refused");
    d.with_clipboard(|c| c.set_text("42").unwrap());
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("42"));
    // typed after a refused paste: still its own step
    d.key_down('7', Code::Digit7, Modifiers::default(), false);
    d.key_down('z', Code::KeyZ, ctrl, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("42"));
}

/// Every edit is announced: `beforeinput` before it and `input` after,
/// both with its `inputType` and the text it inserts (ADR-0091).
#[test]
fn every_edit_announces_its_input_type() {
    use crate::events::{Composition, CompositionData, Modifiers};
    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='one two'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    for ty in [EventKind::BeforeInput, EventKind::Input] {
        let l = log.clone();
        d.on(f, ty, move |_, e| {
            let i = e.input().expect("an inputType");
            let data = i.data.as_deref().map_or("-".into(), |t| format!("{t:?}"));
            l.borrow_mut()
                .push(format!("{} {} {data}", e.type_(), i.input_type.as_str()));
        });
    }
    let take = || std::mem::take(&mut *log.borrow_mut());

    d.key_down('!', Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, ctrl, false);
    assert_eq!(
        take(),
        [
            "beforeinput insertText \"!\"",
            "input insertText \"!\"",
            "beforeinput deleteContentBackward -",
            "input deleteContentBackward -",
            "beforeinput deleteWordBackward -",
            "input deleteWordBackward -",
        ]
    );
    assert_eq!(d.dom().get_attribute(f, "value"), Some("one "));
    d.key_down(NamedKey::Home, Code::Unidentified, none, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, none, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, ctrl, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some(""));
    // nothing left to delete: no events at all
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, none, false);
    assert_eq!(
        take(),
        [
            "beforeinput deleteContentForward -",
            "input deleteContentForward -",
            "beforeinput deleteWordForward -",
            "input deleteWordForward -",
        ]
    );

    d.with_clipboard(|c| c.set_text("ab").unwrap());
    d.key_down('v', Code::KeyV, ctrl, false);
    d.key_down(NamedKey::End, Code::Unidentified, shift, false); // nothing: already at the end
    d.key_down(NamedKey::Home, Code::Unidentified, shift, false);
    d.key_down('x', Code::KeyX, ctrl, false);
    d.key_down('z', Code::KeyZ, ctrl, false);
    d.key_down('y', Code::KeyY, ctrl, false);
    assert_eq!(
        take(),
        [
            "beforeinput insertFromPaste \"ab\"",
            "input insertFromPaste \"ab\"",
            "beforeinput deleteByCut -",
            "input deleteByCut -",
            "beforeinput historyUndo -",
            "input historyUndo -",
            "beforeinput historyRedo -",
            "input historyRedo -",
        ]
    );

    d.set_host_text_input(true);
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "に".into(),
        caret: 3,
        target: None,
    }));
    d.text_input("日");
    d.composition(Composition::End);
    d.text_input("😀");
    assert_eq!(
        take(),
        [
            "beforeinput insertCompositionText \"日\"",
            "input insertCompositionText \"日\"",
            "beforeinput insertText \"😀\"",
            "input insertText \"😀\"",
        ]
    );
}

/// `beforeinput` refuses deletions and undo too - here a prefix that
/// can't be deleted - and a cancelled `keydown` stops an edit before
/// it's announced (ADR-0091).
#[test]
fn beforeinput_refuses_deletions_and_a_cancelled_keydown_stops_edits() {
    use crate::events::Modifiers;
    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='+7 '>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);
    // the prefix "+7 " stays: a deletion that would reach into it is refused
    d.on(f, EventKind::BeforeInput, |ctx, e| {
        let deleting = e
            .input()
            .is_some_and(|i| i.input_type.as_str().starts_with("delete"));
        let v = ctx.dom().get_attribute(e.target, "value").unwrap_or("");
        if deleting && v.chars().count() <= 3 {
            e.prevent_default();
        }
    });
    d.key_down('9', Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    assert_eq!(value(&d).as_deref(), Some("+7 "));
    d.key_down(NamedKey::Backspace, Code::Unidentified, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("+7 "));

    // undo refused
    d.key_down('1', Code::Unidentified, none, false);
    d.on(f, EventKind::BeforeInput, |_, e| {
        if e.input()
            .is_some_and(|i| i.input_type == InputType::HistoryUndo)
        {
            e.prevent_default();
        }
    });
    d.key_down('z', Code::KeyZ, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("+7 1"));

    // a cancelled keydown: no beforeinput, no edit
    let seen = Rc::new(std::cell::Cell::new(0));
    let s = seen.clone();
    d.on(f, EventKind::BeforeInput, move |_, _| s.set(s.get() + 1));
    d.on(f, EventKind::KeyDown, |_, e| e.prevent_default());
    d.with_clipboard(|c| c.set_text("x").unwrap());
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down('v', Code::KeyV, ctrl, false);
    d.key_down('z', Code::KeyZ, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("+7 1"));
    assert_eq!(seen.get(), 0);
}

/// `copy` / `cut` / `paste` come first and can take over (ADR-0091): a
/// copy listener supplies its own text, a cancelled cut deletes
/// nothing, a paste listener reads the clipboard and can refuse it.
#[test]
fn clipboard_events_come_first_and_can_take_over() {
    use crate::events::Modifiers;
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
    d.load_html("<input id=f value='1 234 567'><input id=p type=password value='s'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);
    let clip = |d: &mut Document| d.with_clipboard(|c| c.text().unwrap());
    let order = Rc::new(RefCell::new(Vec::<String>::new()));
    for ty in [
        EventKind::Copy,
        EventKind::Cut,
        EventKind::Paste,
        EventKind::BeforeInput,
    ] {
        let o = order.clone();
        d.on(f, ty, move |_, e| {
            o.borrow_mut().push(e.type_().to_string())
        });
    }

    // not cancelled: the selection, as before
    d.key_down('a', Code::KeyA, ctrl, false);
    d.key_down('c', Code::KeyC, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("1 234 567"));
    // a copy listener copies the number without its spaces
    let l = d.on(f, EventKind::Copy, |ctx, e| {
        let v = ctx.dom().get_attribute(e.target, "value").unwrap_or("");
        let digits: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        e.set_clipboard_text(digits);
        e.prevent_default();
    });
    d.key_down('c', Code::KeyC, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("1234567"));
    d.remove_listener(l);
    // set without cancelling: ignored, the selection is copied
    let l = d.on(f, EventKind::Copy, |_, e| e.set_clipboard_text("ignored"));
    d.key_down('c', Code::KeyC, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("1 234 567"));
    d.remove_listener(l);

    // a cancelled cut: nothing deleted, the listener's text copied
    let l = d.on(f, EventKind::Cut, |_, e| {
        e.set_clipboard_text("mine");
        e.prevent_default();
    });
    d.key_down('x', Code::KeyX, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("1 234 567"));
    assert_eq!(clip(&mut d).as_deref(), Some("mine"));
    d.remove_listener(l);

    // a paste listener sees the clipboard's text and refuses it
    order.borrow_mut().clear();
    d.with_clipboard(|c| c.set_text("8 9").unwrap());
    let seen = Rc::new(RefCell::new(String::new()));
    let s = seen.clone();
    let l = d.on(f, EventKind::Paste, move |_, e| {
        *s.borrow_mut() = e.clipboard_text().unwrap_or("").to_string();
        e.prevent_default();
    });
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(*seen.borrow(), "8 9");
    assert_eq!(value(&d).as_deref(), Some("1 234 567"));
    assert_eq!(*order.borrow(), ["paste"], "cancelled: no beforeinput");
    d.remove_listener(l);
    // not cancelled: paste, then beforeinput, then the text replaces
    // the selection
    order.borrow_mut().clear();
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("8 9"));
    assert_eq!(*order.borrow(), ["paste", "beforeinput"]);

    // a password: no copy or cut event, nothing leaves
    let p = d.query("#p").unwrap();
    d.set_focus(Some(p), true);
    let fired = Rc::new(std::cell::Cell::new(false));
    for ty in [EventKind::Copy, EventKind::Cut] {
        let f2 = fired.clone();
        d.on(p, ty, move |_, e| {
            e.set_clipboard_text("leak");
            e.prevent_default();
            f2.set(true);
        });
    }
    d.key_down('a', Code::KeyA, ctrl, false);
    d.key_down('c', Code::KeyC, ctrl, false);
    d.key_down('x', Code::KeyX, ctrl, false);
    assert!(!fired.get());
    assert_eq!(clip(&mut d).as_deref(), Some("8 9"));
}

/// A host with its own text channel (`WM_CHAR`, IME): keydown no longer
/// types, `text_input` does - once (ADR-0083).
#[test]
fn host_text_input_is_the_only_typing_path_once_enabled() {
    use crate::events::Modifiers;
    let none = Modifiers::default();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='ab' maxlength=6>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);

    // headless default: keydown types
    d.key_down('c', Code::KeyC, none, false);
    assert_eq!(value(&d).as_deref(), Some("abc"));

    d.set_host_text_input(true);
    d.key_down('d', Code::KeyD, none, false);
    assert_eq!(
        value(&d).as_deref(),
        Some("abc"),
        "keydown alone types nothing"
    );
    d.text_input("d\u{1}\r");
    assert_eq!(
        value(&d).as_deref(),
        Some("abcd"),
        "control characters dropped"
    );
    // maxlength cuts a long commit
    d.text_input("😀xyz");
    assert_eq!(value(&d).as_deref(), Some("abcd😀x"));
}

/// Composition: shown inline, not in the value; the commit lands once;
/// a cancelled composition leaves the value alone.
#[test]
fn composition_shows_inline_and_commits_once() {
    use crate::events::{Composition, CompositionData};
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='ab'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.set_host_text_input(true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);
    let drawn = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, rwg_gfx::DrawCmd::Text { run, .. } if &*run.text == "abにほ"))
    };

    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "にほ".into(),
        caret: "にほ".len(),
        target: Some((0, "に".len())),
    }));
    d.pump(&mut crate::CrudeText);
    assert_eq!(value(&d).as_deref(), Some("ab"), "not in the value yet");
    assert!(drawn(&d), "shown inline");

    // the IME's result, then the end of the composition
    d.text_input("日本");
    d.composition(Composition::End);
    d.pump(&mut crate::CrudeText);
    assert_eq!(value(&d).as_deref(), Some("ab日本"));
    assert!(!drawn(&d));

    // cancelled: Escape in the IME - no result, just the end
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "か".into(),
        caret: "か".len(),
        target: None,
    }));
    d.composition(Composition::End);
    d.pump(&mut crate::CrudeText);
    assert_eq!(value(&d).as_deref(), Some("ab日本"));
}

/// What a host needs for the IME: a focused editable field's caret, in
/// viewport coordinates, and whether it's a password; nothing for a
/// read-only field or a button.
#[test]
fn text_input_state_reports_the_focused_field() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
    d.load_html(
        "<style>input { display: block }</style>\
         <input id=t value='x'><input id=p type=password><input id=r readonly>\
         <button id=b>b</button>",
    );
    d.pump(&mut crate::CrudeText);
    let q = |d: &Document, id: &str| d.query(id).unwrap();
    assert!(d.text_input_state().is_none(), "nothing focused");

    let t = q(&d, "#t");
    d.set_focus(Some(t), true);
    d.pump(&mut crate::CrudeText);
    let s = d.text_input_state().expect("a text field");
    assert_eq!(s.node, t);
    assert!(!s.password);
    let field = d.viewport_rect_of(t).unwrap();
    let caret = s.caret.expect("laid out");
    assert!(field.contains(caret.origin()), "{caret:?} inside {field:?}");

    let p = q(&d, "#p");
    d.set_focus(Some(p), true);
    assert!(d.text_input_state().unwrap().password);
    let r = q(&d, "#r");
    d.set_focus(Some(r), true);
    assert!(d.text_input_state().is_none(), "read-only takes no text");
    let b = q(&d, "#b");
    d.set_focus(Some(b), true);
    assert!(d.text_input_state().is_none());
}

/// A listener cancelling `keydown` stops the character (as in
/// browsers), and Space in a field doesn't scroll the page.
#[test]
fn a_cancelled_keydown_types_nothing_and_space_doesnt_scroll() {
    use crate::events::Modifiers;
    let none = Modifiers::default();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.load_html("<input id=f><div style='height:2000px'></div>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.on(f, EventKind::KeyDown, |_, e| {
        if e.key().is_some_and(|k| k.key.ch() == Some('x')) {
            e.prevent_default();
        }
    });
    d.key_down('x', Code::KeyX, none, false);
    assert!(d.last_key_default_prevented());
    d.key_down(' ', Code::Space, none, false);
    assert!(!d.last_key_default_prevented());
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.dom().get_attribute(f, "value"), Some(" "));
    assert_eq!(d.scroll_offset(d.document()).y, 0.0, "the page stayed");
}

/// Ctrl+C / X / V and the Windows Ctrl+Insert / Shift+Delete /
/// Shift+Insert move text through the document's clipboard (ADR-0081).
#[test]
fn edit_copy_cut_paste_go_through_the_clipboard() {
    use crate::events::Modifiers;
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let none = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
    d.load_html(
        "<input id=f value='hello world'><input id=g value='ab' maxlength=5>\
         <input id=p type=password value='secret'><input id=r readonly value='ro'>",
    );
    d.pump(&mut crate::CrudeText);
    let q = |d: &Document, id: &str| d.query(id).unwrap();
    let value = |d: &Document, id: &str| {
        d.dom()
            .get_attribute(d.query(id).unwrap(), "value")
            .map(str::to_string)
    };
    let clip = |d: &mut Document| d.with_clipboard(|c| c.text().unwrap());

    // copy: nothing selected copies nothing
    let f = q(&d, "#f");
    d.set_focus(Some(f), true);
    d.key_down('c', Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d), None);
    // select all, copy
    d.key_down('a', Code::Unidentified, ctrl, false);
    d.key_down('c', Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("hello world"));
    // cut the last word (Shift+Ctrl+Left selects it)
    d.key_down(NamedKey::End, Code::Unidentified, none, false);
    d.key_down(
        NamedKey::ArrowLeft,
        Code::Unidentified,
        Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        },
        false,
    );
    d.key_down('x', Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("world"));
    assert_eq!(value(&d, "#f").as_deref(), Some("hello "));
    // paste it back twice: Ctrl+V and Shift+Insert
    d.key_down('v', Code::Unidentified, ctrl, false);
    d.key_down(NamedKey::Insert, Code::Unidentified, shift, false);
    assert_eq!(value(&d, "#f").as_deref(), Some("hello worldworld"));
    // Shift+Delete cuts, Ctrl+Insert copies
    d.key_down(NamedKey::Home, Code::Unidentified, none, false);
    d.key_down(NamedKey::End, Code::Unidentified, shift, false);
    d.key_down(NamedKey::Insert, Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("hello worldworld"));
    d.key_down(NamedKey::Delete, Code::Unidentified, shift, false);
    assert_eq!(value(&d, "#f").as_deref(), Some(""));

    // line breaks dropped, `maxlength` honoured
    d.with_clipboard(|c| c.set_text("1\r\n2\n345678").unwrap());
    let g = q(&d, "#g");
    d.set_focus(Some(g), true);
    d.key_down(NamedKey::End, Code::Unidentified, none, false);
    d.key_down('v', Code::Unidentified, ctrl, false);
    assert_eq!(value(&d, "#g").as_deref(), Some("ab123"));

    // a password never leaves its field; a readonly one doesn't change
    d.with_clipboard(|c| c.set_text("kept").unwrap());
    let p = q(&d, "#p");
    d.set_focus(Some(p), true);
    d.key_down('a', Code::Unidentified, ctrl, false);
    d.key_down('c', Code::Unidentified, ctrl, false);
    d.key_down('x', Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("kept"));
    assert_eq!(value(&d, "#p").as_deref(), Some("secret"));
    let r = q(&d, "#r");
    d.set_focus(Some(r), true);
    d.key_down('a', Code::Unidentified, ctrl, false);
    d.key_down('v', Code::Unidentified, ctrl, false);
    d.key_down('x', Code::Unidentified, ctrl, false);
    assert_eq!(value(&d, "#r").as_deref(), Some("ro"));
    // ...but can be copied from
    d.key_down('c', Code::Unidentified, ctrl, false);
    assert_eq!(clip(&mut d).as_deref(), Some("ro"));
}

/// Setting the `value` attribute from outside (`element.value = ...` in
/// script routes here) re-syncs the edit buffer, so the next keystroke
/// appends to the new text, not the stale one.
#[test]
fn edit_external_value_change_resyncs_the_buffer() {
    use crate::events::Modifiers;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='one'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);

    d.set_attribute(f, "value", "two");
    d.key_down('!', Code::Unidentified, Modifiers::default(), false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("two!"));
}

/// A native listener changing `value` through its `EventCtx` reaches
/// the field too - the same mutation path as `Document::set_attribute`
/// (ADR-0032 section A). Here a paste listener inserts the clipboard text
/// without its spaces itself, and a key listener clears the field.
#[test]
fn a_native_listener_setting_value_resyncs_the_field() {
    use crate::events::Modifiers;
    let none = Modifiers::default();
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 120.0));
    d.load_html("<input id=f value='1 2'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let value = |d: &Document| d.dom().get_attribute(f, "value").map(str::to_string);

    d.on(f, EventKind::Paste, |ctx, e| {
        let t: String = e
            .clipboard_text()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        e.prevent_default();
        ctx.set_attribute(e.target, "value", &t);
    });
    d.with_clipboard(|c| c.set_text("8 9").unwrap());
    d.key_down('a', Code::KeyA, ctrl, false);
    d.key_down('v', Code::KeyV, ctrl, false);
    assert_eq!(value(&d).as_deref(), Some("89"));
    // the buffer took it: typing appends, Backspace edits the new text
    d.key_down('!', Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, none, false);
    assert_eq!(value(&d).as_deref(), Some("8"));

    // removed by a listener: the field is empty
    d.on(f, EventKind::KeyDown, |ctx, e| {
        if e.key().is_some_and(|k| k.key.is(NamedKey::Escape)) {
            ctx.remove_attribute(e.target, "value");
        }
    });
    d.key_down(NamedKey::Escape, Code::Escape, none, false);
    d.key_down('x', Code::Unidentified, none, false);
    assert_eq!(value(&d).as_deref(), Some("x"));
}

/// A `checkbox` / `radio` input keeps its own behavior - the broad
/// `input { behavior: edit }` rule loses to the `[type=...]` selector; a
/// `type=button` one is a button (ADR-0189).
#[test]
fn edit_does_not_capture_checkbox_or_button_inputs() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<input id=c type=checkbox><input id=r type=radio><input id=b type=button>");
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.behaviors_of(d.query("#c").unwrap()), vec!["checkbox"]);
    assert_eq!(d.behaviors_of(d.query("#r").unwrap()), vec!["radio"]);
    assert_eq!(d.behaviors_of(d.query("#b").unwrap()), vec!["button"]);
}

/// A focused text field paints a 1px caret into the display list, and the
/// caret advances as you type.
#[test]
fn edit_focused_field_paints_a_caret_that_advances() {
    use crate::events::Modifiers;
    use rwg_gfx::DrawCmd;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.load_html("<input id=f style='font-size:16px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();

    // no caret until it's focused
    let caret_x = |d: &Document| -> Option<f32> {
        d.display_list().iter().find_map(|c| match c {
            DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. }
                if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0 =>
            {
                Some(rect.x)
            }
            _ => None,
        })
    };
    assert!(caret_x(&d).is_none(), "no caret while unfocused");

    d.set_focus(Some(f), true);
    d.pump(&mut crate::CrudeText);
    let x0 = caret_x(&d).expect("caret painted once focused");

    for ch in ['a', 'b', 'c'] {
        d.key_down(ch, Code::Unidentified, Modifiers::default(), false);
    }
    d.pump(&mut crate::CrudeText);
    let x1 = caret_x(&d).expect("caret still painted");
    assert!(x1 > x0 + 5.0, "caret advanced with the text ({x0} -> {x1})");

    // Home brings it back to the field's left edge
    d.key_down(
        NamedKey::Home,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    d.pump(&mut crate::CrudeText);
    let x2 = caret_x(&d).unwrap();
    assert!(x2 < x0 + 0.5, "Home returned the caret to the start ({x2})");
}

/// A drag held past the right edge keeps scrolling and selecting with
/// the pointer still (ADR-0149); the press lands where the unfocused
/// field showed its start, and the anchor stays there.
#[test]
fn edit_drag_held_past_the_right_edge_keeps_selecting() {
    use crate::events::{Modifiers, MouseButton};
    use rwg_geom::Point;
    let m = Modifiers::default();
    let value: String = ('a'..='z').cycle().take(60).collect();
    // drag from the start to 50px past the right edge, hold for `ms`,
    // release, type: the selection is what got replaced
    let left_after = |ms: f64| {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
        d.set_animation_time(0.0);
        d.load_html(&format!(
            "<input id=f value='{value}' style='font-size:16px;width:100px'>"
        ));
        d.pump(&mut crate::CrudeText);
        let f = d.query("#f").unwrap();
        let bb = d.box_of(f).unwrap();
        let y = bb.y + bb.h / 2.0;
        d.pointer_moved(Point::new(bb.x + 3.0, y), m, 1);
        d.pointer_down(Point::new(bb.x + 3.0, y), MouseButton::Left, m);
        d.pump(&mut crate::CrudeText);
        let out = Point::new(bb.right() + 50.0, y);
        d.pointer_moved(out, m, 1);
        d.pump(&mut crate::CrudeText);
        let mut t = 0.0;
        while t < ms {
            t += 100.0;
            d.set_animation_time(t);
            d.pump(&mut crate::CrudeText);
            assert!(d.animating(), "a held drag wants frames");
        }
        d.pointer_up(out, MouseButton::Left, m);
        d.pump(&mut crate::CrudeText);
        d.key_down('Q', Code::Unidentified, m, false);
        d.pump(&mut crate::CrudeText);
        let v = d.dom().get_attribute(f, "value").unwrap().to_string();
        assert!(v.starts_with('Q'), "the anchor stayed at the start: {v}");
        v.len() - 1
    };
    let moved_once = left_after(0.0);
    let held = left_after(1000.0);
    assert!(moved_once > 40, "only about the visible part: {moved_once}");
    assert_eq!(held, 0, "held a second: to the end");
}

/// A click inside a text field places the caret at the pixel; Shift+click
/// and a left-drag extend the selection.
#[test]
fn edit_pointer_places_caret_and_drag_selects() {
    use crate::events::{Modifiers, MouseButton};
    use rwg_geom::Point;
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html("<input id=f value='hello world' style='font-size:16px;width:300px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    let bb = d.box_of(f).unwrap();
    let midy = bb.y + bb.h / 2.0;

    // click near the left edge -> caret at the start; typing prepends
    d.pointer_down(Point::new(bb.x + 3.0, midy), MouseButton::Left, m);
    d.pointer_up(Point::new(bb.x + 3.0, midy), MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);
    d.key_down('X', Code::Unidentified, m, false);
    assert!(
        d.dom()
            .get_attribute(f, "value")
            .unwrap()
            .starts_with("Xhello"),
        "left click -> caret at start: {:?}",
        d.dom().get_attribute(f, "value")
    );

    // click well past the text -> caret at the end; typing appends
    d.pointer_down(Point::new(bb.x + bb.w - 3.0, midy), MouseButton::Left, m);
    d.pointer_up(Point::new(bb.x + bb.w - 3.0, midy), MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);
    d.key_down('Z', Code::Unidentified, m, false);
    assert!(
        d.dom()
            .get_attribute(f, "value")
            .unwrap()
            .ends_with("worldZ"),
        "right click -> caret at end: {:?}",
        d.dom().get_attribute(f, "value")
    );

    // a left-drag from left edge to far right selects, then Backspace clears
    d.pointer_down(Point::new(bb.x + 3.0, midy), MouseButton::Left, m);
    d.pointer_moved(
        Point::new(bb.x + bb.w - 3.0, midy),
        m,
        crate::events::buttons::LEFT,
    );
    d.pointer_up(Point::new(bb.x + bb.w - 3.0, midy), MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(
        d.dom().get_attribute(f, "value"),
        Some(""),
        "drag selected the whole value, Backspace cleared it"
    );
}

/// Ctrl+A selects the whole value; Ctrl+Backspace deletes the previous word.
#[test]
fn edit_ctrl_shortcuts_select_all_and_delete_word() {
    use crate::events::Modifiers;
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.load_html("<input id=f value='one two three'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);

    // caret is at the end -> Ctrl+Backspace drops "three"
    d.key_down(NamedKey::Backspace, Code::Unidentified, ctrl, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("one two "));

    // Ctrl+A then a keystroke replaces everything
    d.key_down('a', Code::Unidentified, ctrl, false);
    d.key_down('x', Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("x"));
}

/// With the Mac's bindings (ADR-0243) an `<input>` moves by words with
/// Option, to its ends with Command, and copies with Command+C, not
/// Control+C.
#[test]
fn edit_mac_bindings() {
    use crate::events::Modifiers;
    let m = |ctrl, alt, meta| Modifiers {
        ctrl,
        alt,
        meta,
        ..Modifiers::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.set_key_bindings(crate::KeyBindings::Mac);
    d.load_html("<input id=f value='one two three'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    // caret at the end: Option+Backspace drops "three"
    d.key_down(
        NamedKey::Backspace,
        Code::Unidentified,
        m(false, true, false),
        false,
    );
    assert_eq!(d.dom().get_attribute(f, "value"), Some("one two "));
    // Command+Left, then a letter: typed at the start
    d.key_down(
        NamedKey::ArrowLeft,
        Code::Unidentified,
        m(false, false, true),
        false,
    );
    d.key_down('x', Code::Unidentified, Modifiers::default(), false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("xone two "));
    // Control+C copies nothing; Command+A, Command+C copy everything
    let clip = |d: &mut Document| d.with_clipboard(|c| c.text()).unwrap().unwrap_or_default();
    d.key_down('a', Code::Unidentified, m(false, false, true), false);
    d.key_down('c', Code::Unidentified, m(true, false, false), false);
    d.pump(&mut crate::CrudeText);
    assert_eq!(clip(&mut d), "");
    d.key_down('c', Code::Unidentified, m(false, false, true), false);
    d.pump(&mut crate::CrudeText);
    assert_eq!(clip(&mut d), "xone two ");
}

/// A double-click selects the word under the pointer (engine multi-click
/// `detail` -> `EditHitMode::Word`).
#[test]
fn edit_double_click_selects_a_word() {
    use crate::events::{Modifiers, MouseButton};
    use rwg_geom::Point;
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html("<input id=f value='one two three' style='font-size:16px;width:300px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    let bb = d.box_of(f).unwrap();
    let p = Point::new(bb.x + 10.0, bb.y + bb.h / 2.0); // over "one"

    // two quick press/release pairs -> the 2nd mousedown carries detail = 2
    d.pointer_down(p, MouseButton::Left, m);
    d.pointer_up(p, MouseButton::Left, m);
    d.pointer_down(p, MouseButton::Left, m);
    d.pointer_up(p, MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);

    // the selected word is gone, the rest stays
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some(" two three"));
}

/// `readonly` blocks mutation but keeps caret navigation; `maxlength` caps
/// the character count.
#[test]
fn edit_readonly_and_maxlength() {
    use crate::events::Modifiers;
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.load_html("<input id=ro value='abc' readonly><input id=ml maxlength='3'>");
    d.pump(&mut crate::CrudeText);

    // readonly: typing and Backspace do nothing to the value
    let ro = d.query("#ro").unwrap();
    d.set_focus(Some(ro), true);
    d.key_down('x', Code::Unidentified, m, false);
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(ro, "value"), Some("abc"));

    // maxlength=3: only the first three characters land
    let ml = d.query("#ml").unwrap();
    d.set_focus(Some(ml), true);
    for ch in ['a', 'b', 'c', 'd', 'e'] {
        d.key_down(ch, Code::Unidentified, m, false);
    }
    assert_eq!(d.dom().get_attribute(ml, "value"), Some("abc"));
    // deleting frees room again
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    d.key_down('Z', Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(ml, "value"), Some("abZ"));
}

/// The blink toggles the painted caret; it's a no-op with nothing focused.
#[test]
fn edit_caret_blink_toggles_visibility() {
    use rwg_gfx::DrawCmd;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 80.0));
    d.load_html("<input id=f style='font-size:16px'>");
    d.pump(&mut crate::CrudeText);
    let has_caret = |d: &Document| {
        d.display_list().iter().any(|c| {
            matches!(c,
            DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0)
        })
    };

    // nothing focused -> blink does nothing
    assert!(!d.blink_caret());

    d.set_focus(Some(d.query("#f").unwrap()), true);
    d.pump(&mut crate::CrudeText);
    assert!(has_caret(&d), "caret shown on focus");

    assert!(d.blink_caret(), "blink acts while a field is focused");
    d.pump(&mut crate::CrudeText);
    assert!(!has_caret(&d), "caret hidden on the off phase");

    d.blink_caret();
    d.pump(&mut crate::CrudeText);
    assert!(has_caret(&d), "caret back on the next phase");
}

#[test]
fn inactive_windows_hide_the_caret_and_suspend_blinking() {
    use rwg_gfx::DrawCmd;
    let visible = |doc: &Document| {
        doc.display_list().iter().any(|cmd| {
            matches!(cmd, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. }
                if *color == rwg_value::Color::rgb(0x12, 0x34, 0x56))
        })
    };
    for tag in ["input", "textarea"] {
        if tag == "textarea" && !cfg!(feature = "textarea") {
            continue;
        }
        let mut doc = Document::new();
        doc.set_viewport(rwg_geom::Size::new(300.0, 180.0));
        doc.load_html(&format!(
            "<style>{tag} {{caret-color:#123456}}</style><{tag}>"
        ));
        doc.pump(&mut crate::CrudeText);
        let field = doc.query(tag).unwrap();
        doc.set_focus(Some(field), true);
        doc.text_input("abc");
        doc.pump(&mut crate::CrudeText);
        let position = doc.text_input_state().unwrap().caret.unwrap();
        let blink = doc.caret_blink().unwrap();
        assert!(visible(&doc));

        doc.set_window_active(false);
        doc.pump(&mut crate::CrudeText);
        assert!(!visible(&doc));
        assert!(doc.caret_blink().is_none());
        assert!(!doc.blink_caret(), "ignore a pending timer tick");
        assert_eq!(doc.focused(), Some(field));

        doc.set_window_active(true);
        doc.pump(&mut crate::CrudeText);
        assert!(visible(&doc));
        assert_eq!(doc.text_input_state().unwrap().caret, Some(position));
        assert_ne!(doc.caret_blink().unwrap(), blink);

        // Deactivate during the off phase, with no intervening timer tick.
        assert!(doc.blink_caret());
        doc.pump(&mut crate::CrudeText);
        assert!(!visible(&doc));
        doc.set_window_active(false);
        doc.pump(&mut crate::CrudeText);
        doc.set_window_active(true);
        doc.pump(&mut crate::CrudeText);
        assert!(visible(&doc));

        doc.set_attribute(field, "style", "caret-animation:manual");
        doc.pump(&mut crate::CrudeText);
        assert!(visible(&doc) && doc.caret_blink().is_none());
        doc.set_window_active(false);
        doc.pump(&mut crate::CrudeText);
        assert!(!visible(&doc));
        doc.set_window_active(true);
        doc.pump(&mut crate::CrudeText);
        assert!(visible(&doc) && doc.caret_blink().is_none());
    }
}

/// Focused before its behavior attached: no `focus` event reaches it,
/// the caret shows anyway.
#[test]
fn edit_focused_before_attaching_shows_the_caret() {
    use rwg_gfx::DrawCmd;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 80.0));
    d.load_html("<input id=f value=abc style='font-size:16px'>");
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), false);
    d.pump(&mut crate::CrudeText);
    assert!(d.display_list().iter().any(|c| matches!(c,
        DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0)));
}

/// Insert makes an `<input>` type over its text with a block caret -
/// a full `maxlength` field too, since nothing grows.
#[test]
fn edit_insert_overwrites() {
    use rwg_gfx::DrawCmd;

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 80.0));
    d.load_html("<input id=f value=abc maxlength=3 style='font-size:16px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let m = Modifiers::default();
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.key_down(NamedKey::Insert, Code::Unidentified, m, false);
    d.pump(&mut crate::CrudeText);
    assert!(d.dom().has_state(f, StateKind::Overwrite));
    let caret_w = |d: &Document| {
        d.display_list()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. }
                    if rect.h > 4.0 && rect.w < 20.0 =>
                {
                    Some(rect.w)
                }
                _ => None,
            })
            .next_back()
    };
    assert!(caret_w(&d).unwrap() > 4.0, "a block");
    // the character under it drawn again in the field's background
    // (ADR-0146)
    let bg = d
        .computed_style(f)
        .unwrap()
        .background_color
        .with_alpha(255);
    let cmds = d.display_list().cmds();
    let at = cmds
        .iter()
        .rposition(|c| matches!(c, DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if rect.h > 4.0 && rect.w < 20.0))
        .unwrap();
    let under = cmds[at..].iter().find_map(|c| match c {
        DrawCmd::Text { run, .. } => Some(run.color),
        DrawCmd::Glyphs { color, .. } => Some(*color),
        _ => None,
    });
    assert_eq!(under, Some(bg));
    d.key_down('x', Code::Unidentified, m, false);
    d.key_down('y', Code::Unidentified, m, false);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("xyc"));
    // back to inserting: the full field takes nothing more
    d.key_down(NamedKey::Insert, Code::Unidentified, m, false);
    d.key_down('z', Code::Unidentified, m, false);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("xyc"));
    assert!(caret_w(&d).unwrap() <= 1.0, "a bar");
}

/// Regression: a trailing space left the caret glued to the previous glyph
/// (the text measurer trims trailing whitespace), and the caret could not
/// be placed between two spaces.
#[test]
fn edit_caret_advances_over_trailing_and_repeated_spaces() {
    use crate::events::Modifiers;
    use rwg_gfx::DrawCmd;
    let m = Modifiers::default();

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html("<input id=f style='font-size:16px;width:300px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    let caret_x = |d: &Document| {
        d.display_list()
            .iter()
            .find_map(|c| match c {
                DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. }
                    if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0 =>
                {
                    Some(rect.x)
                }
                _ => None,
            })
            .unwrap()
    };

    d.pump(&mut crate::CrudeText);
    let x0 = caret_x(&d); // caret at the field's left edge
    let mut xs = Vec::new();
    // leading spaces count too, then a char, then trailing spaces
    for ch in [' ', ' ', 'a', ' ', ' '] {
        d.key_down(ch, Code::Unidentified, m, false);
        d.pump(&mut crate::CrudeText);
        xs.push(caret_x(&d));
    }
    assert_eq!(d.dom().get_attribute(f, "value"), Some("  a  "));
    assert!(
        xs[0] > x0 + 1.0,
        "a leading space advanced the caret: {xs:?}"
    );
    for pair in xs.windows(2) {
        assert!(
            pair[1] > pair[0] + 1.0,
            "caret must advance for every char, spaces included: {xs:?}"
        );
    }

    // caret can land between two spaces: Home then one -> is after the
    // first leading space; typing there splits them
    for k in [
        Key::from(NamedKey::Home),
        Key::from(NamedKey::ArrowRight),
        Key::char('X'),
    ] {
        d.key_down(k, Code::Unidentified, m, false);
    }
    assert_eq!(d.dom().get_attribute(f, "value"), Some(" X a  "));
}

/// Arrow keys and Backspace / Delete step one **grapheme cluster**, not one
/// Unicode scalar: a base + combining mark, a ZWJ emoji sequence and a
/// regional-indicator flag each move / delete as a single unit.
#[test]
fn edit_caret_steps_whole_graphemes() {
    use crate::events::Modifiers;
    let m = Modifiers::default();
    let setup = |html: &str| {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
        d.load_html(html);
        d.pump(&mut crate::CrudeText);
        let f = d.query("#f").unwrap();
        d.set_focus(Some(f), true);
        (d, f)
    };

    // NFD "café" = c a f e + U+0301 - one Backspace removes the whole "é",
    // not just the accent (scalar stepping would leave "cafe").
    let (mut d, f) = setup("<input id=f value='cafe\u{301}'>");
    d.key_down(NamedKey::Backspace, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("caf"));

    // ZWJ family emoji: ArrowRight past "a" then past the whole 7-scalar
    // sequence lands the caret before "b"; a keystroke there splits a|family|b.
    let (mut d, f) = setup(
        "<input id=f value='a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}b'>",
    );
    for k in [
        Key::from(NamedKey::Home),
        Key::from(NamedKey::ArrowRight),
        Key::from(NamedKey::ArrowRight),
        Key::char('!'),
    ] {
        d.key_down(k, Code::Unidentified, m, false);
    }
    assert_eq!(
        d.dom().get_attribute(f, "value"),
        Some("a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}!b")
    );

    // Regional-indicator flag pair: Delete after "x" removes 🇺🇦 whole.
    let (mut d, f) = setup("<input id=f value='x\u{1F1FA}\u{1F1E6}y'>");
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.key_down(NamedKey::ArrowRight, Code::Unidentified, m, false);
    d.key_down(NamedKey::Delete, Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("xy"));
}

/// A shaper that also emits (fake) glyph runs, so `Edit::paint` takes the
/// `DrawCmd::Glyphs` path (ADR-0040); `CrudeText` leaves `runs` empty.
#[derive(Default)]
struct FakeGlyphs {
    shapes: usize,
}

impl rwg_layout::FontMetricsProvider for FakeGlyphs {
    fn font_metrics(&mut self, s: &ComputedStyle) -> rwg_layout::FontMetrics {
        rwg_layout::crude_font_metrics(s)
    }
}

impl rwg_layout::TextShaper for FakeGlyphs {
    fn shape(&mut self, text: &str, s: &ComputedStyle) -> rwg_layout::Shaped {
        self.shapes += 1;
        let mut sh = rwg_layout::CrudeText.shape(text, s);
        if !text.is_empty() {
            let glyphs = text
                .char_indices()
                .map(|(i, _)| rwg_gfx::Glyph {
                    id: 1,
                    advance: s.font_size * 0.5,
                    dx: 0.0,
                    dy: 0.0,
                    cluster: i as u32,
                })
                .collect();
            sh.runs = vec![rwg_gfx::GlyphRun {
                face: rwg_gfx::FontFace(std::sync::Arc::new(())),
                em: s.font_size,
                glyphs,
            }];
        }
        sh
    }
}

impl rwg_layout::TextMeasure for FakeGlyphs {
    fn measure(&mut self, text: &str, s: &ComputedStyle, a: Option<f32>) -> rwg_geom::Size {
        rwg_layout::crude_text_measure(text, s, a)
    }
}

/// `Edit::paint` draws the value as a glyph run when the shaper supplies one
/// (ADR-0040 - so colour emoji / complex scripts render), and every edit
/// field is measured each pump, not just the focused one.
#[test]
fn edit_paints_glyph_runs_when_the_shaper_provides_them() {
    use rwg_gfx::DrawCmd;
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 80.0));
    d.load_html("<input id=f value='hi' style='font-size:16px'>");
    let mut measure = FakeGlyphs::default();
    d.pump(&mut measure);
    d.pump(&mut measure);

    // never focused, yet its text was shaped and painted as glyphs
    assert!(
        d.display_list()
            .iter()
            .any(|c| matches!(c, DrawCmd::Glyphs { .. })),
        "unfocused edit field painted a glyph run"
    );
    assert!(
        !d.display_list().iter().any(|c| matches!(
            c,
            DrawCmd::Text { run, .. } if run.text.contains("hi")
        )),
        "the value went through the glyph path, not draw_text"
    );
}

/// The host can learn the native caption height after the first layout.
/// This moves the field without changing its width, style or value.
#[test]
fn edit_caret_follows_late_caption_metrics_without_reshaping() {
    let mut doc = Document::new();
    doc.set_viewport(rwg_geom::Size::new(360.0, 180.0));
    doc.load_html(
        "<title type=system><div style='height:18px'></div></title>\
                   <input placeholder=0 style='text-align:right;width:200px'>",
    );
    let mut measure = FakeGlyphs::default();
    doc.pump(&mut measure);
    let field = doc.query("input").unwrap();
    doc.set_focus(Some(field), true);
    doc.pump(&mut measure);
    let caret = |d: &Document| d.text_input_state().unwrap().caret.unwrap();
    let first = caret(&doc);
    let count = measure.shapes;
    assert!(count > 0);
    doc.set_chrome_min_height(30.0);
    doc.pump(&mut measure);
    assert_eq!(caret(&doc).y, first.y + 12.0);
    assert_eq!(measure.shapes, count);
    let moved = caret(&doc);
    doc.text_input("0");
    doc.pump(&mut measure);
    assert_eq!(caret(&doc).y, moved.y);
    assert!(measure.shapes > count);
}

#[test]
fn edit_height_change_recenters_the_caret() {
    let mut doc = Document::new();
    doc.set_viewport(rwg_geom::Size::new(360.0, 180.0));
    doc.load_html(
        "<div style='height:40px'><input style='height:100%;width:200px;line-height:20px'></div>",
    );
    let mut measure = FakeGlyphs::default();
    doc.pump(&mut measure);
    let field = doc.query("input").unwrap();
    let parent = doc.query("div").unwrap();
    doc.set_focus(Some(field), true);
    doc.pump(&mut measure);
    let caret = |d: &Document| d.text_input_state().unwrap().caret.unwrap();
    let first = caret(&doc);
    doc.set_attribute(parent, "style", "height:60px");
    doc.pump(&mut measure);
    assert_eq!(caret(&doc).y, first.y + 10.0);
}

#[test]
fn edit_selection_and_composition_follow_a_moving_field() {
    use crate::events::{Composition, CompositionData, Modifiers};
    use rwg_gfx::DrawCmd;
    let mut doc = Document::new();
    doc.set_viewport(rwg_geom::Size::new(400.0, 200.0));
    doc.load_html(
        "<style>input::selection {background-color:#ff0000}</style>\
                   <div><input value=abc style='width:180px'></div>",
    );
    let mut measure = FakeGlyphs::default();
    doc.pump(&mut measure);
    let field = doc.query("input").unwrap();
    let parent = doc.query("div").unwrap();
    doc.set_focus(Some(field), true);
    doc.key_down(
        'a',
        Code::Unidentified,
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        false,
    );
    doc.pump(&mut measure);
    let selection = |d: &Document| {
        d.display_list()
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::FillRect { rect, color } if *color == rwg_value::Color::rgb(255, 0, 0) => {
                    Some(*rect)
                }
                _ => None,
            })
            .unwrap()
    };
    let before = selection(&doc);
    doc.set_attribute(parent, "style", "padding:10px 0 0 20px");
    doc.pump(&mut measure);
    assert_eq!(
        selection(&doc),
        before.translate(rwg_geom::Point::new(20.0, 10.0))
    );
    doc.composition(Composition::Start);
    doc.composition(Composition::Update(CompositionData {
        text: "preedit".into(),
        caret: 3,
        target: Some((0, 3)),
    }));
    doc.pump(&mut measure);
    let caret = |d: &Document| d.text_input_state().unwrap().caret.unwrap();
    let before = caret(&doc);
    doc.remove_attribute(parent, "style");
    doc.pump(&mut measure);
    assert_eq!(
        before,
        caret(&doc).translate(rwg_geom::Point::new(20.0, 10.0))
    );
}

/// Selecting text (Shift+End) paints a highlight rect wider than the caret.
#[test]
fn edit_selection_paints_a_highlight() {
    use crate::events::Modifiers;
    use rwg_gfx::DrawCmd;
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
    d.load_html("<input id=f value='hello world' style='font-size:16px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.key_down(
        NamedKey::Home,
        Code::Unidentified,
        Modifiers::default(),
        false,
    );
    d.key_down(NamedKey::End, Code::Unidentified, shift, false); // select the whole value

    d.pump(&mut crate::CrudeText);
    let wide = d.display_list().iter().any(|c| {
        matches!(c,
        DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if rect.w > 20.0 && rect.h > 4.0 && rect.h < 40.0)
    });
    assert!(wide, "a selection highlight rect was painted");
}

#[test]
fn the_selection_takes_its_colour_from_the_selection_pseudo_element() {
    // ADR-0194: `::selection { background-color }`, in both text controls;
    // the UA's for a field no rule names
    use crate::events::Modifiers;
    use rwg_gfx::DrawCmd;
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let painted = |d: &Document, c: rwg_value::Color| {
        d.display_list()
            .iter()
            .any(|cmd| matches!(cmd, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == c))
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 300.0));
    d.load_html(
        "<style>#a::selection { background-color: #ff0000 } \
         textarea::selection { background-color: #00ff00 }</style>\
         <input id=a value='hello'><input id=b value='hello'>\
         <textarea id=t>one\ntwo</textarea>",
    );
    d.pump(&mut crate::CrudeText);
    #[allow(unused_mut)]
    let mut cases = vec![
        ("#a", rwg_value::Color::rgb(0xff, 0, 0)),
        ("#b", rwg_value::Color::rgba(0x0a, 0x58, 0xca, 0x55)),
    ];
    #[cfg(feature = "textarea")]
    cases.push(("#t", rwg_value::Color::rgb(0, 0xff, 0)));
    for (sel, colour) in cases {
        let n = d.query(sel).unwrap();
        d.set_focus(Some(n), true);
        d.key_down('a', Code::Unidentified, ctrl, false);
        d.pump(&mut crate::CrudeText);
        assert!(painted(&d, colour), "{sel}: {colour:?}");
    }
}

/// The selection turns grey while the window is inactive and back when it
/// is active again (`body:window-inactive ::selection` in the UA sheet),
/// in both text controls; an author's own `::selection` still wins.
#[test]
fn the_selection_is_grey_in_an_inactive_window() {
    use crate::events::Modifiers;
    use rwg_gfx::DrawCmd;
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let painted = |d: &Document, c: rwg_value::Color| {
        d.display_list()
            .iter()
            .any(|cmd| matches!(cmd, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == c))
    };
    let blue = rwg_value::Color::rgba(0x0a, 0x58, 0xca, 0x55);
    let grey = rwg_value::Color::rgba(0x7f, 0x7f, 0x7f, 0x40);
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 300.0));
    d.load_html(
        "<style>#own::selection { background-color: #ff0000 }</style>\
         <input id=a value='hello'><textarea id=t>one\ntwo</textarea>\
         <input id=own value='hello'>",
    );
    d.pump(&mut crate::CrudeText);
    #[allow(unused_mut)]
    let mut fields = vec!["#a"];
    #[cfg(feature = "textarea")]
    fields.push("#t");
    for sel in fields {
        let n = d.query(sel).unwrap();
        d.set_focus(Some(n), true);
        d.key_down('a', Code::Unidentified, ctrl, false);
        d.pump(&mut crate::CrudeText);
        assert!(painted(&d, blue), "{sel}: active");
        d.set_window_active(false);
        d.pump(&mut crate::CrudeText);
        assert!(painted(&d, grey) && !painted(&d, blue), "{sel}: inactive");
        d.set_window_active(true);
        d.pump(&mut crate::CrudeText);
        assert!(
            painted(&d, blue) && !painted(&d, grey),
            "{sel}: active again"
        );
    }
    let own = d.query("#own").unwrap();
    d.set_focus(Some(own), true);
    d.key_down('a', Code::Unidentified, ctrl, false);
    d.set_window_active(false);
    d.pump(&mut crate::CrudeText);
    assert!(
        painted(&d, rwg_value::Color::rgb(0xff, 0, 0)),
        "an author's rule wins"
    );
}

/// The painted caret's x, if any (a 1px bar).
fn bar_x(d: &Document) -> Option<f32> {
    d.display_list().iter().find_map(|c| match c {
        rwg_gfx::DrawCmd::FillRect { rect, .. } | rwg_gfx::DrawCmd::BackgroundRect { rect, .. }
            if (rect.w - 1.0).abs() < 0.01 && rect.h > 4.0 =>
        {
            Some(rect.x)
        }
        _ => None,
    })
}

/// ADR-0202 stage 3: a right-to-left field sets its text against its
/// right edge; its caret starts at the right and moves left as the text
/// grows; the arrows swap - the right one goes back to the start; a click
/// lands on the character under it.
#[cfg(feature = "rtl")]
#[test]
fn a_right_to_left_field_runs_from_the_right() {
    use crate::events::{Modifiers, MouseButton};
    let m = Modifiers::default();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html("<input id=f dir=rtl style='font-size:16px;width:300px;padding:0;border:0'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    let bb = d.box_of(f).unwrap();
    d.set_focus(Some(f), true);
    d.pump(&mut crate::CrudeText);
    let empty = bar_x(&d).expect("a caret");
    assert!(
        empty > bb.right() - 3.0,
        "an empty field's caret at its right: {empty}"
    );

    for ch in ['\u{05D0}', '\u{05D1}', '\u{05D2}'] {
        d.key_down(ch, Code::Unidentified, m, false);
    }
    d.pump(&mut crate::CrudeText);
    let adv = 16.0 * 0.52;
    let typed = bar_x(&d).unwrap();
    assert!(
        (typed - (empty - 3.0 * adv)).abs() < 1.0,
        "the caret moved left: {typed}"
    );

    // the right arrow goes back towards the start: one letter right
    d.key_down(NamedKey::ArrowRight, Code::Unidentified, m, false);
    d.pump(&mut crate::CrudeText);
    let back = bar_x(&d).unwrap();
    assert!((back - (typed + adv)).abs() < 1.0, "{typed} -> {back}");
    // Home: the start, the right edge
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.pump(&mut crate::CrudeText);
    assert!((bar_x(&d).unwrap() - empty).abs() < 1.0);

    // a click on the leftmost letter's left half: after it, the end
    let midy = bb.y + bb.h / 2.0;
    let x = empty - 3.0 * adv + 1.0;
    d.pointer_down(rwg_geom::Point::new(x, midy), MouseButton::Left, m);
    d.pointer_up(rwg_geom::Point::new(x, midy), MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);
    d.key_down('\u{05D3}', Code::Unidentified, m, false);
    assert_eq!(
        d.dom().get_attribute(f, "value"),
        Some("\u{05D0}\u{05D1}\u{05D2}\u{05D3}"),
        "typed at the end"
    );
}

/// A selection across a change of direction is highlighted in pieces.
#[cfg(feature = "bidi")]
#[test]
fn a_bidi_selection_paints_in_pieces() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html("<input id=f value='ab \u{05D0}\u{05D1}' style='font-size:16px;width:300px'>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.pump(&mut crate::CrudeText);
    // select "b \u{05D0}": shift+arrows from after "a"
    let m = crate::events::Modifiers::default();
    d.key_down(NamedKey::Home, Code::Unidentified, m, false);
    d.key_down(NamedKey::ArrowRight, Code::Unidentified, m, false);
    let shift = crate::events::Modifiers { shift: true, ..m };
    for _ in 0..3 {
        d.key_down(NamedKey::ArrowRight, Code::Unidentified, shift, false);
    }
    d.pump(&mut crate::CrudeText);
    let fills = d
        .display_list()
        .iter()
        .filter(|c| matches!(c, rwg_gfx::DrawCmd::FillRect { rect, .. } | rwg_gfx::DrawCmd::BackgroundRect { rect, .. } if rect.w > 2.0 && rect.h > 4.0 && rect.h < 40.0))
        .count();
    assert!(fills >= 2, "the selection in two pieces ({fills})");
}

/// In mixed text the arrows move the way they point, one character on
/// screen at a time (ADR-0225), in a left-to-right field and a
/// right-to-left one: from one edge to the other and back, every step one
/// advance, none skipped where the direction changes; past the edge the
/// caret stays. Shift extends the selection the same way.
#[cfg(feature = "rtl")]
#[test]
fn the_arrows_move_visually_in_mixed_text() {
    let m = crate::events::Modifiers::default();
    let adv = 16.0 * 0.52;
    for dir in ["ltr", "rtl"] {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
        d.load_html(&format!(
            "<input id=f dir={dir} value='ab \u{05D0}\u{05D1} cd' \
             style='font-size:16px;width:300px;padding:0;border:0'>"
        ));
        d.pump(&mut crate::CrudeText);
        let f = d.query("#f").unwrap();
        d.set_focus(Some(f), true);
        d.pump(&mut crate::CrudeText);
        let key = |d: &mut Document, k: NamedKey, mods| {
            d.key_down(k, Code::Unidentified, mods, false);
            d.pump(&mut crate::CrudeText);
            bar_x(d).unwrap()
        };
        // to the left edge: Home in a left-to-right field, End in a
        // right-to-left one
        let start = if dir == "ltr" {
            NamedKey::Home
        } else {
            NamedKey::End
        };
        let mut x = key(&mut d, start, m);
        let left = x;
        for i in 0..8 {
            let nx = key(&mut d, NamedKey::ArrowRight, m);
            assert!((nx - x - adv).abs() < 0.6, "{dir} right {i}: {x} -> {nx}");
            x = nx;
        }
        assert_eq!(
            key(&mut d, NamedKey::ArrowRight, m),
            x,
            "{dir}: stays at the edge"
        );
        for i in 0..8 {
            let nx = key(&mut d, NamedKey::ArrowLeft, m);
            assert!((x - nx - adv).abs() < 0.6, "{dir} left {i}: {x} -> {nx}");
            x = nx;
        }
        assert!((x - left).abs() < 0.6, "{dir}: back at the left edge");
        // Shift+Right twice from the left edge selects the two leftmost
        // characters on screen
        let shift = crate::events::Modifiers { shift: true, ..m };
        key(&mut d, NamedKey::ArrowRight, shift);
        key(&mut d, NamedKey::ArrowRight, shift);
        let picked: f32 = d
            .display_list()
            .iter()
            .filter_map(|c| match c {
                // the highlight: not the caret, nor the field's background
                rwg_gfx::DrawCmd::FillRect { rect, .. }
                | rwg_gfx::DrawCmd::BackgroundRect { rect, .. }
                    if rect.w > 2.0 && rect.w < 100.0 && rect.h > 4.0 && rect.h < 40.0 =>
                {
                    Some(rect.w)
                }
                _ => None,
            })
            .sum();
        assert!(
            (picked - 2.0 * adv).abs() < 1.0,
            "{dir}: two characters selected ({picked})"
        );
    }
}

/// ADR-0276: a field's `text-align` places its text, as in browsers -
/// right and end against its right edge, center in the middle - and the
/// caret and a click follow it; text wider than the field starts at the
/// left as before.
#[test]
fn a_field_aligns_its_text() {
    use crate::events::{Modifiers, MouseButton};
    let m = Modifiers::default();
    for (align, at_right) in [
        ("right", true),
        ("end", true),
        ("left", false),
        ("start", false),
    ] {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
        d.load_html(&format!(
            "<input id=f value=abc style='text-align:{align};font-size:16px;width:300px;padding:0;border:0'>"
        ));
        d.pump(&mut crate::CrudeText);
        let f = d.query("#f").unwrap();
        let bb = d.box_of(f).unwrap();
        d.set_focus(Some(f), true);
        d.pump(&mut crate::CrudeText);
        // the caret at the end of the value
        let end = bar_x(&d).expect("a caret");
        if at_right {
            assert!(end > bb.right() - 3.0, "{align}: {end}");
        } else {
            assert!(
                (end - (bb.x + 3.0 * 16.0 * 0.52)).abs() < 1.5,
                "{align}: {end}"
            );
        }
    }

    // centred, and a click on the first letter's left half lands before it
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(400.0, 100.0));
    d.load_html(
        "<input id=f value=abc style='text-align:center;font-size:16px;width:300px;padding:0;border:0'>",
    );
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    let bb = d.box_of(f).unwrap();
    let adv = 16.0 * 0.52;
    let start = bb.x + (300.0 - 1.0 - 3.0 * adv) / 2.0;
    let p = rwg_geom::Point::new(start + 1.0, bb.y + bb.h / 2.0);
    d.pointer_down(p, MouseButton::Left, m);
    d.pointer_up(p, MouseButton::Left, m);
    d.pump(&mut crate::CrudeText);
    assert!((bar_x(&d).unwrap() - start).abs() < 1.5, "{start}");
    d.key_down('X', Code::Unidentified, m, false);
    assert_eq!(d.dom().get_attribute(f, "value"), Some("Xabc"));

    // a field that changes width places its text again
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(500.0, 100.0));
    d.load_html(
        "<input id=f value=abc style='text-align:right;font-size:16px;width:300px;padding:0;border:0'>",
    );
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.pump(&mut crate::CrudeText);
    d.set_attribute(
        f,
        "style",
        "text-align:right;font-size:16px;width:400px;padding:0;border:0",
    );
    d.pump(&mut crate::CrudeText);
    let bb = d.box_of(f).unwrap();
    assert_eq!(bb.w, 400.0);
    let end = bar_x(&d).unwrap();
    assert!(end > bb.right() - 3.0, "at the new right edge: {end}");
}

#[test]
fn primary_selection_is_cancellable_and_never_exposes_passwords() {
    let ctrl = crate::Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(300.0, 160.0));
    d.load_html("<input id=f value=abc><input id=p type=password value=secret>");
    d.pump(&mut crate::CrudeText);
    let f = d.query("#f").unwrap();
    d.set_focus(Some(f), true);
    d.key_down('a', Code::KeyA, ctrl, false);
    assert_eq!(d.primary_selection().as_deref(), Some("abc"));
    let rect = d.viewport_rect_of(f).unwrap();
    let pos = rwg_geom::Point::new(rect.x + 3., rect.y + 3.);
    let press = |d: &mut Document| {
        d.pointer_down(pos, crate::MouseButton::Middle, Default::default());
    };
    let listener = d.on(f, EventKind::AuxClick, |_, e| e.prevent_default());
    press(&mut d);
    d.middle_paste(pos, Default::default(), || {
        panic!("cancelled click read PRIMARY")
    });
    d.remove_listener(listener);
    let listener = d.on(f, EventKind::Paste, |_, e| e.prevent_default());
    press(&mut d);
    d.middle_paste(pos, Default::default(), || Some("refused".into()));
    assert_eq!(d.primary_selection().as_deref(), Some("abc"));
    d.remove_listener(listener);
    press(&mut d);
    d.middle_paste(pos, Default::default(), || Some("hello".into()));
    assert_eq!(d.dom().get_attribute(f, "value"), Some("hello"));
    d.set_focus(d.query("#p"), true);
    d.key_down('a', Code::KeyA, ctrl, false);
    assert_eq!(d.primary_selection(), None);
}
