//! Engine tests: composite controls, access keys, labels, container checkboxes, dialogs.

use super::*;

// --- composite controls (ADR-0134) -------------------------------------------

fn composite_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(
        "<style>body{margin:0} label,input,button,x-field{display:block;height:20px;margin:0 0 4px 0}\
         x-field{height:auto} label{width:200px}</style>\
         <label id=l for=h accesskey=n>Name</label>\
         <x-field id=h><button id=clr>Clear</button><input id=i><span id=s>t</span>\
           <x-field id=inner><button id=ib>x</button></x-field></x-field>\
         <label id=w>Wrapped <x-field id=h2><button id=c2>Clear</button><input id=i2></x-field></label>\
         <fieldset disabled><x-field id=fh><button id=fb>x</button></x-field></fieldset>\
         <div id=plain disabled><button id=pb>x</button></div>",
    );
    doc.pump(&mut m());
    doc
}

/// ADR-0134: a disabled scope host's `disabled` reaches the form controls
/// inside it (nested hosts too), at once, like a `<fieldset disabled>`;
/// other elements, and controls disabled on their own, are untouched.
#[test]
fn a_disabled_scope_disables_its_controls_like_a_fieldset() {
    let mut doc = composite_doc();
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let (h, clr, i, s, inner, ib) = (
        q(&doc, "#h"),
        q(&doc, "#clr"),
        q(&doc, "#i"),
        q(&doc, "#s"),
        q(&doc, "#inner"),
        q(&doc, "#ib"),
    );
    doc.set_disabled_scope(h, true);
    doc.set_disabled_scope(inner, true);
    let disabled = |doc: &Document, n: NodeId| doc.dom().is_disabled(n);
    let matches = |doc: &Document, sel: &str| doc.query(sel).is_some();
    assert!(!disabled(&doc, clr) && !disabled(&doc, i));

    doc.set_attribute(h, "disabled", "");
    for n in [h, clr, i, inner, ib] {
        assert!(disabled(&doc, n));
    }
    assert!(!disabled(&doc, s), "not a form control");
    // `:disabled` agrees, before any pump
    assert!(matches(&doc, "#clr:disabled") && matches(&doc, "#ib:disabled"));
    assert!(matches(&doc, "#h:disabled"), "the host itself");
    assert!(!matches(&doc, "#s:disabled"));
    doc.pump(&mut m());
    assert!(doc.computed_style(clr).is_some());

    // one disabled on its own stays so when the host is enabled
    doc.set_attribute(clr, "disabled", "");
    doc.remove_attribute(h, "disabled");
    assert!(disabled(&doc, clr) && !disabled(&doc, i) && !disabled(&doc, ib));

    // a scope inside a disabled fieldset; a plain element is no scope
    let (fh, fb, pb) = (q(&doc, "#fh"), q(&doc, "#fb"), q(&doc, "#pb"));
    doc.set_disabled_scope(fh, true);
    assert!(disabled(&doc, fh) && disabled(&doc, fb));
    assert!(
        !disabled(&doc, pb),
        "a <div disabled> disables nothing inside"
    );
    assert!(matches(&doc, "#fh:disabled"));
}

/// ADR-0134: no click or keyboard press reaches a disabled control, a
/// press pending when it became disabled included.
#[test]
fn disabled_controls_get_no_clicks_or_key_presses() {
    let mut doc = composite_doc();
    let (h, clr) = (doc.query("#h").unwrap(), doc.query("#clr").unwrap());
    doc.set_disabled_scope(h, true);
    let clicks = Rc::new(Cell::new(0));
    let c = clicks.clone();
    doc.on(clr, EventKind::Click, move |_, _| c.set(c.get() + 1));
    let b = doc.box_of(clr).unwrap();
    let p = Point::new(b.x + 4.0, b.y + 4.0);

    doc.set_attribute(h, "disabled", "");
    doc.pump(&mut m());
    click_at(&mut doc, p);
    assert_eq!(clicks.get(), 0);
    doc.remove_attribute(h, "disabled");
    doc.pump(&mut m());
    click_at(&mut doc, p);
    assert_eq!(clicks.get(), 1);

    // pressed, then disabled before the release: no click
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.set_attribute(h, "disabled", "");
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    assert_eq!(clicks.get(), 1);

    // focused, then disabled: Space doesn't press it
    doc.remove_attribute(h, "disabled");
    doc.set_focus(Some(clr), true);
    doc.set_attribute(h, "disabled", "");
    doc.key_down(' ', Code::Space, Modifiers::default(), false);
    assert_eq!(clicks.get(), 1);
    doc.remove_attribute(h, "disabled");
    doc.key_down(' ', Code::Space, Modifiers::default(), false);
    assert_eq!(clicks.get(), 2, "enabled again, it presses");
}

/// ADR-0134: a control target takes the host's focus, a `<label for>`
/// naming the host (its activation and access key too), and a wrapping
/// label even when other controls come first; the link alone disables
/// nothing.
#[test]
fn a_control_target_takes_the_hosts_focus_and_labels() {
    let mut doc = composite_doc();
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let (h, i, clr, h2, i2) = (
        q(&doc, "#h"),
        q(&doc, "#i"),
        q(&doc, "#clr"),
        q(&doc, "#h2"),
        q(&doc, "#i2"),
    );
    // the target must be inside the host
    assert!(!doc.set_control_target(h, Some(i2)));
    assert!(doc.set_control_target(h, Some(i)));
    assert!(doc.set_control_target(h2, Some(i2)));
    assert_eq!(doc.control_target(h), Some(i));

    doc.set_focus(Some(h), true);
    assert_eq!(doc.focused(), Some(i));
    doc.set_focus(None, false);
    let p = label_point(&doc, "#l");
    click_at(&mut doc, p);
    assert_eq!(doc.focused(), Some(i), "<label for=host>");
    doc.set_focus(None, false);
    assert!(press(&mut doc, 'n', Code::KeyN, alt()));
    assert_eq!(doc.focused(), Some(i), "its access key");
    // a wrapping label: the host's target, not the Clear button before it
    doc.set_focus(None, false);
    let pw = label_point(&doc, "#w");
    click_at(&mut doc, pw);
    assert_eq!(doc.focused(), Some(i2));

    // the link doesn't disable: a host's `disabled` without a scope
    doc.set_attribute(h, "disabled", "");
    assert!(!doc.dom().is_disabled(i));
    // with a scope it does, and the label leaves it alone
    doc.set_disabled_scope(h, true);
    doc.set_focus(None, false);
    click_at(&mut doc, p);
    assert_eq!(doc.focused(), None);
    assert!(
        !press(&mut doc, 'n', Code::KeyN, alt()),
        "nor its access key"
    );
    doc.remove_attribute(h, "disabled");

    // a nested host's own target is followed
    doc.set_control_target(h, Some(q(&doc, "#inner")));
    doc.set_control_target(q(&doc, "#inner"), Some(q(&doc, "#ib")));
    assert_eq!(doc.control_target(h), Some(q(&doc, "#ib")));
    // a target that is freed is no target
    doc.set_control_target(h, Some(clr));
    doc.set_inner_html(h, "<b>gone</b>");
    assert_eq!(doc.control_target(h), None);
    assert!(doc.set_control_target(h, None));
}

/// ADR-0134 from script: `static disabledScope = true`, the `controlTarget`
/// JSX marker (followed across re-renders, dropped when gone, the first of
/// two kept), `el.controlTarget`, and `:disabled` live before a re-render.
#[cfg(feature = "script")]
#[test]
fn jsx_control_target_and_a_static_disabled_scope() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<script>\
         class Field extends Element {\
           static disabledScope = true;\
           render() {\
             const t = this.which || 'input';\
             return [\
               <input key='i' id='xi' controlTarget={t === 'input' || t === 'both'} />,\
               <button key='c' id='xc' controlTarget={t === 'button' || t === 'both'}>Clear</button>\
             ];\
           }\
         }\
         </script>\
         <label id=l for=f>Name</label><field id=f></field>",
    );
    doc.pump(&mut m());
    let js = |doc: &mut Document, src: &str| doc.eval_script(src).unwrap();
    let f = doc.query("#f").unwrap();
    let xi = doc.query("#xi").unwrap();
    assert_eq!(doc.control_target(f), Some(xi));
    assert_eq!(
        js(&mut doc, "document.querySelector('#f').disabledScope"),
        "true"
    );
    assert_eq!(
        js(&mut doc, "document.querySelector('#f').controlTarget.id"),
        "\"xi\""
    );

    // `:disabled` follows the host at once, before the next render
    assert_eq!(
        js(
            &mut doc,
            "(() => { const f = document.querySelector('#f'); \
             f.setAttribute('disabled', ''); \
             return document.querySelector('#xc').matches(':disabled'); })()"
        ),
        "true"
    );
    js(
        &mut doc,
        "document.querySelector('#f').removeAttribute('disabled')",
    );

    // the marker moves with the render; gone, the link goes
    js(
        &mut doc,
        "document.querySelector('#f').componentUpdate({ which: 'button' })",
    );
    doc.pump(&mut m());
    assert_eq!(doc.control_target(f), doc.query("#xc"));
    js(
        &mut doc,
        "document.querySelector('#f').componentUpdate({ which: 'none' })",
    );
    doc.pump(&mut m());
    assert_eq!(doc.control_target(f), None);
    // two: the first is used
    js(
        &mut doc,
        "document.querySelector('#f').componentUpdate({ which: 'both' })",
    );
    doc.pump(&mut m());
    assert_eq!(doc.control_target(f), Some(xi));
    // the marker is no attribute
    assert_eq!(doc.dom().get_attribute(xi, "controltarget"), None);
    assert_eq!(doc.dom().get_attribute(xi, "controlTarget"), None);
}

// --- access keys (ADR-0133) -------------------------------------------------

fn access_key_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 800.0));
    doc.load_html(
        "<style>body{margin:0} label,input,button{display:block;height:20px;margin:0 0 4px 0}\
         .gone{display:none} .hid{visibility:hidden}</style>\
         <input id=t><label id=lt for=t accesskey=n>name</label>\
         <label id=lw accesskey=w><input type=checkbox id=wc> wrapped</label>\
         <input type=checkbox id=c><label for=c accesskey=c>ship</label>\
         <input type=radio name=g id=r1><label for=r1 accesskey=1>one</label>\
         <input type=radio name=g id=r2><label for=r2 accesskey=2>two</label>\
         <button id=b accesskey=b>go</button>\
         <input id=f1 accesskey=f><input id=f2 accesskey='F x'>\
         <button id=dis accesskey=d disabled>x</button>\
         <button class=gone accesskey=g>x</button>\
         <button class=hid accesskey=h>x</button>\
         <input type=checkbox id=hc style=display:none><label for=hc accesskey=k>styled</label>\
         <label for=dc accesskey=e>dead</label><input type=checkbox id=dc disabled>\
         <button id=ru accesskey=ж>ru</button>",
    );
    doc.pump(&mut m());
    doc
}

/// The physical key of a named key, for tests that press one: the keys
/// whose `code` has their name.
#[cfg(any(feature = "script", feature = "textarea"))]
fn code_of(k: NamedKey) -> Code {
    Code::parse(k.as_str()).unwrap_or(Code::Unidentified)
}

#[test]
fn an_access_key_focuses_a_field_and_activates_controls_through_labels() {
    let mut doc = access_key_doc();
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let (t, wc, c, r1, r2, b) = (
        q(&doc, "#t"),
        q(&doc, "#wc"),
        q(&doc, "#c"),
        q(&doc, "#r1"),
        q(&doc, "#r2"),
        q(&doc, "#b"),
    );
    let clicks = Rc::new(Cell::new(0));
    let cl = clicks.clone();
    doc.on(b, EventKind::Click, move |_, _| cl.set(cl.get() + 1));

    // a `for` label of a text field: focus, with the keyboard ring
    assert!(press(&mut doc, 'n', Code::KeyN, alt()));
    assert_eq!(doc.focused(), Some(t));
    assert!(doc.dom().has_state(t, StateKind::FocusVisible));
    // a wrapping label toggles its checkbox; a `for` label too
    assert!(press(&mut doc, 'w', Code::KeyW, alt()));
    assert!(doc.dom().has_state(wc, StateKind::Checked));
    assert!(press(&mut doc, 'c', Code::KeyC, alt()));
    assert!(doc.dom().has_state(c, StateKind::Checked));
    // case doesn't matter (Shift+Alt+C)
    let shift_alt = Modifiers {
        shift: true,
        ..alt()
    };
    assert!(press(&mut doc, 'C', Code::KeyC, shift_alt));
    assert!(!doc.dom().has_state(c, StateKind::Checked));
    // radios select within their group
    assert!(press(&mut doc, '1', Code::Digit1, alt()));
    assert!(press(&mut doc, '2', Code::Digit2, alt()));
    assert!(doc.dom().has_state(r2, StateKind::Checked));
    assert!(!doc.dom().has_state(r1, StateKind::Checked));
    // a button is pressed and focused
    assert!(press(&mut doc, 'b', Code::KeyB, alt()));
    assert_eq!(clicks.get(), 1);
    assert_eq!(doc.focused(), Some(b));
    // a hidden control drawn by its label still toggles
    let hc = q(&doc, "#hc");
    assert!(press(&mut doc, 'k', Code::KeyK, alt()));
    assert!(doc.dom().has_state(hc, StateKind::Checked));
}

#[test]
fn shared_access_keys_cycle_focus_without_activating() {
    let mut doc = access_key_doc();
    let (f1, f2) = (doc.query("#f1").unwrap(), doc.query("#f2").unwrap());
    assert!(press(&mut doc, 'f', Code::KeyF, alt()));
    assert_eq!(doc.focused(), Some(f1));
    assert!(press(&mut doc, 'f', Code::KeyF, alt()));
    assert_eq!(doc.focused(), Some(f2), "`F x`: the first one-char token");
    assert!(press(&mut doc, 'f', Code::KeyF, alt()));
    assert_eq!(doc.focused(), Some(f1), "wraps");
}

#[test]
fn disabled_hidden_and_unlabelled_access_keys_are_skipped() {
    let mut doc = access_key_doc();
    // disabled, display:none, visibility:hidden, a label of a disabled
    // control
    for k in ['d', 'g', 'h', 'e'] {
        let code = Code::ALL
            .iter()
            .copied()
            .find(|c| c.letter() == Some(k))
            .unwrap();
        assert!(!press(&mut doc, k, code, alt()), "{k}");
        assert_eq!(doc.focused(), None, "{k}");
    }
    // no such key
    assert!(!press(&mut doc, 'z', Code::KeyZ, alt()));
}

#[test]
fn access_keys_on_other_layouts_altgr_ime_and_cancelled_keys() {
    let mut doc = access_key_doc();
    let (t, ru) = (doc.query("#t").unwrap(), doc.query("#ru").unwrap());
    // a Cyrillic access key by its character
    assert!(press(&mut doc, 'ж', Code::Semicolon, alt()));
    assert_eq!(doc.focused(), Some(ru));
    // a Latin access key from a Cyrillic layout, by the physical key
    assert!(press(&mut doc, 'т', Code::KeyN, alt()));
    assert_eq!(doc.focused(), Some(t));
    doc.set_focus(None, false);

    // AltGr (Ctrl+Alt) types; it is no access key
    let altgr = Modifiers {
        ctrl: true,
        ..alt()
    };
    assert!(!press(&mut doc, 'n', Code::KeyN, altgr));
    // nor while an IME composes
    doc.composition(Composition::Start);
    assert!(!press(&mut doc, 'n', Code::KeyN, alt()));
    doc.composition(Composition::End);
    // nor a keydown a listener cancelled
    let body = doc.body();
    doc.on(body, EventKind::KeyDown, |_, e| e.prevent_default());
    doc.key_down('n', Code::KeyN, alt(), false);
    assert_eq!(doc.focused(), None);
}

#[test]
fn holding_alt_shows_access_keys_until_it_is_released() {
    let mut doc = access_key_doc();
    // no rule tests `:accesskeys`: the state (and its document-wide
    // restyle) is skipped
    let body = doc.body();
    doc.key_down(NamedKey::Alt, Code::AltLeft, alt(), false);
    assert!(!doc.dom().has_state(body, StateKind::AccessKeys));
    assert!(!doc.needs_pump());
    doc.key_up(NamedKey::Alt, Code::AltLeft, Modifiers::default());
    doc.load_html(
        "<style>u{text-decoration:none} :accesskeys u{text-decoration:underline}</style>\
         <label accesskey=n><u>N</u>ame <input></label>",
    );
    doc.pump(&mut m());
    let u = doc.query("u").unwrap();
    let underlined = |doc: &Document| {
        doc.computed_style(u)
            .unwrap()
            .raw_get("text-decoration")
            .is_some_and(|v| v.contains("underline"))
    };
    assert!(!underlined(&doc));
    doc.key_down(NamedKey::Alt, Code::AltLeft, alt(), false);
    doc.pump(&mut m());
    let body = doc.body();
    assert!(doc.dom().has_state(body, StateKind::AccessKeys));
    assert!(underlined(&doc));
    doc.key_up(NamedKey::Alt, Code::AltLeft, Modifiers::default());
    doc.pump(&mut m());
    assert!(!underlined(&doc));
    // the window losing focus mid-hold hides them too
    doc.key_down(NamedKey::Alt, Code::AltLeft, alt(), false);
    doc.set_window_active(false);
    doc.pump(&mut m());
    assert!(!doc.dom().has_state(body, StateKind::AccessKeys));
}

// --- <label> (ADR-0071) ----------------------------------------------------

fn label_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} label,input{display:block;height:20px;margin:0 0 4px 0}\
         label{width:200px} input{width:16px}</style>\
         <input type=checkbox id=c><label id=lc for=c>ship it</label>\
         <input type=radio name=g id=r1><label id=l1 for=r1>one</label>\
         <input type=radio name=g id=r2><label id=l2 for=r2>two</label>\
         <label id=w><input type=checkbox id=wc></label>\
         <label id=lk><input type=checkbox id=kc><a id=lnk href=\"#top\" style=\"display:block;height:20px\">x</a></label>\
         <input id=t><label id=lt for=t>name</label>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

/// A point inside `sel`'s box, past its left 40px (off a nested checkbox).
fn label_point(doc: &Document, sel: &str) -> Point {
    let b = doc.box_of(doc.query(sel).unwrap()).unwrap();
    Point::new(b.x + 60.0, b.y + b.h / 2.0)
}

#[test]
fn clicking_a_for_label_toggles_its_checkbox_and_selects_its_radio() {
    let mut doc = label_doc();
    let (c, r1, r2) = (
        doc.query("#c").unwrap(),
        doc.query("#r1").unwrap(),
        doc.query("#r2").unwrap(),
    );
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    doc.on(c, EventKind::Change, move |_, _| ch.set(ch.get() + 1));

    let p = label_point(&doc, "#lc");
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(c, StateKind::Checked));
    assert_eq!(changes.get(), 1, "the checkbox's own change fires");
    click_at(&mut doc, p);
    assert!(!doc.dom().has_state(c, StateKind::Checked));

    let p1 = label_point(&doc, "#l1");
    click_at(&mut doc, p1);
    assert!(doc.dom().has_state(r1, StateKind::Checked));
    let p2 = label_point(&doc, "#l2");
    click_at(&mut doc, p2);
    assert!(doc.dom().has_state(r2, StateKind::Checked));
    assert!(
        !doc.dom().has_state(r1, StateKind::Checked),
        "one of the group"
    );
}

#[test]
fn a_wrapping_label_toggles_once_whether_its_text_or_its_control_is_clicked() {
    let mut doc = label_doc();
    let wc = doc.query("#wc").unwrap();
    // on the label, off the checkbox
    let p = label_point(&doc, "#w");
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(wc, StateKind::Checked));
    // on the checkbox itself: its own click toggles; the label doesn't add
    // a second one
    let cb = doc.box_of(wc).unwrap();
    click_at(&mut doc, Point::new(cb.x + 4.0, cb.y + 4.0));
    assert!(
        !doc.dom().has_state(wc, StateKind::Checked),
        "toggled exactly once"
    );
}

#[test]
fn a_label_click_is_cancelable_and_ignores_interactive_content() {
    let mut doc = label_doc();
    let c = doc.query("#c").unwrap();
    let lc = doc.query("#lc").unwrap();
    doc.on(lc, EventKind::Click, |_, e| e.prevent_default());
    let p = label_point(&doc, "#lc");
    click_at(&mut doc, p);
    assert!(
        !doc.dom().has_state(c, StateKind::Checked),
        "preventDefault cancels"
    );

    // a link inside the label handles its own click
    let kc = doc.query("#kc").unwrap();
    let lb = doc.box_of(doc.query("#lnk").unwrap()).unwrap();
    click_at(&mut doc, Point::new(lb.x + 4.0, lb.y + 4.0));
    assert!(!doc.dom().has_state(kc, StateKind::Checked));
}

#[test]
fn a_hovered_or_pressed_label_hovers_and_activates_its_control() {
    let mut doc = label_doc();
    let c = doc.query("#c").unwrap();
    let enters = Rc::new(Cell::new(0));
    let en = enters.clone();
    doc.on(c, EventKind::MouseEnter, move |_, _| en.set(en.get() + 1));

    let p = label_point(&doc, "#lc");
    doc.pointer_moved(p, Modifiers::default(), 0);
    assert!(doc.dom().has_state(c, StateKind::Hover));
    assert_eq!(enters.get(), 0, "no mouseenter on the control (HTML)");
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    assert!(doc.dom().has_state(c, StateKind::Active));
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    assert!(!doc.dom().has_state(c, StateKind::Active));
    // off the label: the control loses :hover
    doc.pointer_moved(Point::new(380.0, 380.0), Modifiers::default(), 0);
    assert!(!doc.dom().has_state(c, StateKind::Hover));
}

#[test]
fn a_text_field_label_focuses_the_field_without_a_ring_and_keeps_a_keyboard_ring() {
    let mut doc = label_doc();
    let t = doc.query("#t").unwrap();
    let p = label_point(&doc, "#lt");
    click_at(&mut doc, p);
    assert_eq!(doc.focused(), Some(t));
    assert!(
        !doc.dom().has_state(t, StateKind::FocusVisible),
        "a mouse focus"
    );
    // keyboard-focused field: clicking its label keeps the ring (focus
    // stays on the same element, ADR-0056)
    doc.set_focus(Some(t), true);
    click_at(&mut doc, p);
    assert_eq!(doc.focused(), Some(t));
    assert!(doc.dom().has_state(t, StateKind::FocusVisible));
}

// --- container checkbox / radio: <button type=checkbox> (ADR-0072) ---------

fn container_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} button{display:block;width:240px;height:24px;margin:0 0 4px 0}\
         input{display:block;width:16px;height:16px}</style>\
         <button type=checkbox id=cb>Ship <b id=bold>it</b> now</button>\
         <button type=radio name=g id=ra>alpha</button>\
         <button type=radio name=g id=rb>beta</button>\
         <input type=radio name=g id=ri>\
         <button type=checkbox id=lk><a id=lnk href=\"#top\" style=\"display:block;width:80px;height:18px\">terms</a></button>\
         <label id=lab for=lbl style=\"display:block;width:100px;height:20px\">x</label>\
         <button type=checkbox id=lbl>labelled</button>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

#[test]
fn a_container_checkbox_toggles_from_anywhere_in_its_content_and_on_space() {
    let mut doc = container_doc();
    let cb = doc.query("#cb").unwrap();
    assert_eq!(doc.behaviors_of(cb), vec!["checkbox"]);
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    doc.on(cb, EventKind::Change, move |_, _| ch.set(ch.get() + 1));

    // the caption text, the indicator area, empty space on the right
    for dx in [60.0, 8.0, 200.0] {
        let before = doc.dom().has_state(cb, StateKind::Checked);
        let p = at(&doc, "#cb", dx);
        click_at(&mut doc, p);
        assert_ne!(
            doc.dom().has_state(cb, StateKind::Checked),
            before,
            "click at +{dx}"
        );
    }
    assert_eq!(changes.get(), 3);
    // focused (the click focused it, as any button): Space toggles too
    assert_eq!(doc.focused(), Some(cb));
    let before = doc.dom().has_state(cb, StateKind::Checked);
    doc.key_down(' ', Code::Space, Modifiers::default(), false);
    assert_ne!(doc.dom().has_state(cb, StateKind::Checked), before);
}

#[test]
fn container_radios_form_one_group_with_input_radios() {
    let mut doc = container_doc();
    let (ra, rb, ri) = (
        doc.query("#ra").unwrap(),
        doc.query("#rb").unwrap(),
        doc.query("#ri").unwrap(),
    );
    let p = at(&doc, "#ra", 60.0);
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(ra, StateKind::Checked));
    let p = at(&doc, "#rb", 60.0);
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(rb, StateKind::Checked));
    assert!(!doc.dom().has_state(ra, StateKind::Checked));
    let p = at(&doc, "#ri", 4.0);
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(ri, StateKind::Checked));
    assert!(
        !doc.dom().has_state(rb, StateKind::Checked),
        "one group across both forms"
    );
}

#[test]
fn a_link_in_a_container_caption_keeps_its_click_and_a_label_works() {
    let mut doc = container_doc();
    let lk = doc.query("#lk").unwrap();
    let lb = doc.viewport_rect_of(doc.query("#lnk").unwrap()).unwrap();
    click_at(&mut doc, Point::new(lb.x + 2.0, lb.y + lb.h / 2.0));
    assert!(
        !doc.dom().has_state(lk, StateKind::Checked),
        "the link's click"
    );

    // <label for> a container checkbox (a button is labelable)
    let lbl = doc.query("#lbl").unwrap();
    let p = at(&doc, "#lab", 50.0);
    click_at(&mut doc, p);
    assert!(doc.dom().has_state(lbl, StateKind::Checked));
}

#[test]
fn the_container_indicator_paints_in_the_left_padding_and_repaints_on_toggle() {
    let mut doc = container_doc();
    let cb = doc.query("#cb").unwrap();
    let bb = doc.box_of(cb).unwrap();
    let accent = rwg_value::Color::rgb(0x0a, 0x58, 0xca);
    // the indicator box: `--rwg-check-size` (13px) content + a 1px border
    // around it = 15px, like the `input` form; at the start of the left
    // padding (ADR-0192), its middle 0.35em - the capitals' middle - above
    // the caption's baseline (ADR-0193)
    let baseline = {
        let d = doc.inner.borrow();
        d.layout.first_baseline(&d.dom, cb).unwrap()
    };
    let fs = doc.computed_style(cb).unwrap().font_size;
    let ind = Rect::new(bb.x, baseline - 0.35 * fs - 7.5, 15.0, 15.0);
    let accent_fill_in_ind = |doc: &Document| {
        doc.display_list().cmds().iter().any(|c| {
            matches!(c, DrawCmd::FillRoundRect { rect, color, .. } | DrawCmd::BackgroundRoundRect { rect, color, .. }
                if *color == accent
                    && (rect.x - ind.x).abs() < 0.5
                    && (rect.y - ind.y).abs() < 0.5
                    && (rect.w - 15.0).abs() < 0.5)
        })
    };
    assert!(!accent_fill_in_ind(&doc), "unchecked: white indicator");

    let mut mm = m();
    // settle: no repaint request may be left over from the first frames
    doc.pump(&mut mm);
    doc.pump(&mut mm);
    doc.set_checked(cb, true);
    let dmg = doc.pump_timed(&mut mm).damage;
    assert!(accent_fill_in_ind(&doc), "checked: accent indicator");
    // the container's own style didn't change - the part's did; the repaint
    // is still incremental and covers it
    assert_damage_covers(dmg, ind);
}

#[test]
fn the_container_caption_starts_one_check_gap_after_the_indicator() {
    // (the indicator's left edge, its width, the caption's left edge)
    let geometry = |css: &str| {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 400.0));
        doc.load_html(&format!(
            "<style>body{{margin:0}} {css}</style><button type=checkbox id=b>caption</button>"
        ));
        let b = doc.query("#b").unwrap();
        doc.set_checked(b, true);
        let mut mm = m();
        doc.pump(&mut mm);
        let accent = rwg_value::Color::rgb(0x0a, 0x58, 0xca);
        let ind = doc
            .display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                DrawCmd::FillRoundRect { rect, color, .. }
                | DrawCmd::BackgroundRoundRect { rect, color, .. }
                    if *color == accent =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("the checked indicator");
        let content = doc.inner.borrow().layout.get(b).unwrap().content_box;
        let bb = doc.box_of(b).unwrap();
        (ind.x - bb.x, ind.w, content.x - (ind.x + ind.w))
    };
    let close = |(x, w, gap): (f32, f32, f32), want: (f32, f32, f32)| {
        (x - want.0).abs() < 0.5 && (w - want.1).abs() < 0.5 && (gap - want.2).abs() < 0.5
    };
    let g = geometry("");
    assert!(close(g, (0.0, 15.0, 6.0)), "UA default: {g:?}");
    // a bigger box doesn't eat the gap: the padding grows with it
    let g = geometry(":root { --rwg-check-size: 16px; --rwg-check-gap: 10px }");
    assert!(close(g, (0.0, 18.0, 10.0)), "author sizes: {g:?}");
}

#[test]
fn the_container_indicator_sits_on_the_first_line_of_its_caption() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} button{display:block;width:120px;font-size:10px;line-height:20px}</style>         <button type=checkbox id=b>one two three four five six seven eight nine ten</button>",
    );
    let b = doc.query("#b").unwrap();
    doc.set_checked(b, true);
    let mut mm = m();
    doc.pump(&mut mm);
    let accent = rwg_value::Color::rgb(0x0a, 0x58, 0xca);
    let ind = doc
        .display_list()
        .cmds()
        .iter()
        .find_map(|c| match c {
            DrawCmd::FillRoundRect { rect, color, .. }
            | DrawCmd::BackgroundRoundRect { rect, color, .. }
                if *color == accent =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("the checked indicator");
    let (content, first) = {
        let d = doc.inner.borrow();
        let il = d.layout.inline_of(b).unwrap();
        assert!(il.last_baseline > il.first_baseline, "the caption wraps");
        (
            d.layout.get(b).unwrap().content_box,
            il.first_baseline.unwrap(),
        )
    };
    // its middle on the capitals' middle, 0.35em (3.5px) above the first
    // line's baseline, not centred on the whole caption
    let mid = ind.y + ind.h / 2.0;
    assert!(
        (mid - (content.y + first - 3.5)).abs() < 0.5,
        "{ind:?} {content:?} {first}"
    );
}

#[test]
fn an_input_radio_on_a_line_centres_on_its_captions_capitals() {
    // with the UA's own styles: its `vertical-align` is the baseline, which
    // its layout puts 0.35em below its middle (ADR-0193) - `middle` would
    // centre it on the lowercase letters, a pixel or two low
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} p{font-size:10px;line-height:20px}</style>         <p id=p><label><input type=radio id=r> Free</label></p>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let r = doc.box_of(doc.query("#r").unwrap()).unwrap();
    let baseline = {
        let d = doc.inner.borrow();
        d.layout
            .first_baseline(&d.dom, doc.query("#p").unwrap())
            .unwrap()
    };
    // (boxes round to whole px)
    let mid = r.y + r.h / 2.0;
    assert!((mid - (baseline - 3.5)).abs() <= 0.5, "{r:?} {baseline}");
}

/// A text field's baseline is its text's (ADR-0269), not its bottom edge:
/// in a baseline-aligned flex row its caption lines up with the value.
#[test]
fn a_text_field_lines_up_with_its_caption_on_the_baseline() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} label{display:flex;align-items:baseline;\
         font-size:10px;line-height:20px} input{height:40px}</style>\
         <label id=l>Name <input id=i value=Ada></label>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let (content, baseline) = {
        let d = doc.inner.borrow();
        let i = doc.query("#i").unwrap();
        (
            d.layout.get(i).unwrap().content_box,
            d.layout
                .first_baseline(&d.dom, doc.query("#l").unwrap())
                .unwrap(),
        )
    };
    // the value's line box is centred in the content box: its baseline is
    // the ascent (crude 0.8em) below the line's top
    let text = content.y + (content.h - 20.0) / 2.0 + 8.0;
    assert!(
        (text - baseline).abs() <= 0.5,
        "{content:?} {baseline} {text}"
    );
}

#[test]
fn a_keyboard_focused_container_rings_the_whole_element() {
    let mut doc = container_doc();
    let cb = doc.query("#cb").unwrap();
    doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
    assert_eq!(doc.focused(), Some(cb));
    let mut mm = m();
    doc.pump(&mut mm);
    let bb = doc.box_of(cb).unwrap();
    // the UA ring (2px at a 2px offset) around the border box
    let ring = doc.display_list().cmds().iter().any(|c| {
        matches!(c, DrawCmd::Border { outer, .. }
            if (outer.x - (bb.x - 4.0)).abs() < 0.5 && (outer.w - (bb.w + 8.0)).abs() < 0.5)
    });
    assert!(ring, "outline around the whole container");
}

/// `inert` and `<dialog>` (ADR-0185): an inert subtree takes no Tab, no
/// `focus()` and no hits; `showModal()` focuses into the dialog (its
/// `autofocus` element), makes the rest inert (Tab stays inside, a click
/// outside hits nothing), and `document.activeElement` follows; Esc fires
/// a cancelable `cancel`, then closes and hands focus back, with `close`;
/// `close(value)` sets `returnValue`; a second modal stacks; `show()` isn't
/// modal.
#[cfg(feature = "script")]
#[test]
fn inert_content_and_modal_dialogs() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(600.0, 400.0));
    doc.load_html(
        "<style>body{margin:0} button{display:block;width:100px;height:20px}</style>         <button id=opener>open</button><div inert><button id=dead>dead</button></div>         <button id=after>after</button>         <dialog id=d><input id=name><button id=ok autofocus>ok</button></dialog>         <dialog id=d2><button id=inner>inner</button></dialog>         <script>globalThis.log = [];           for (const id of ['#d', '#d2']) {             const d = document.querySelector(id);             d.on('close', () => log.push(id + ' close ' + d.returnValue));             d.on('cancel', e => { log.push(id + ' cancel'); if (window.keep) e.preventDefault(); });           }</script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    let tab = |doc: &mut Document, mm: &mut dyn TextMeasure| {
        doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
        doc.pump(mm);
        doc.focused()
    };
    let key = |doc: &mut Document, k: NamedKey, mm: &mut dyn TextMeasure| {
        doc.key_down(k, code_of(k), Modifiers::default(), false);
        doc.pump(mm);
    };

    // inert: Tab skips it, focus() refuses it, a click passes through
    let (opener, dead, after) = (id(&doc, "#opener"), id(&doc, "#dead"), id(&doc, "#after"));
    assert_eq!(tab(&mut doc, &mut mm), Some(opener));
    assert_eq!(tab(&mut doc, &mut mm), Some(after), "past the inert one");
    eval(&mut doc, "$('#dead').focus()");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(after));
    let r = doc.viewport_rect_of(dead).unwrap();
    assert_ne!(doc.hit_test(r.center()), Some(dead));
    assert_eq!(eval(&mut doc, "document.activeElement.id"), "\"after\"");

    // a modal dialog: focus into it, the rest inert, Tab stays inside
    doc.set_focus(Some(opener), true);
    eval(
        &mut doc,
        "$('#d').showModal(); globalThis.wasOpen = $('#d').open",
    );
    doc.pump(&mut mm);
    assert_eq!(eval(&mut doc, "wasOpen"), "true", "open at once");
    let (name, ok) = (id(&doc, "#name"), id(&doc, "#ok"));
    assert_eq!(doc.focused(), Some(ok), "its autofocus element");
    assert_eq!(eval(&mut doc, "document.activeElement.id"), "\"ok\"");
    for want in [name, ok, name] {
        assert_eq!(
            tab(&mut doc, &mut mm),
            Some(want),
            "Tab stays in the dialog"
        );
    }
    let r = doc.viewport_rect_of(opener).unwrap();
    assert_eq!(doc.hit_test(r.center()), None, "the page under it is inert");
    // a press there keeps the dialog's focus
    let before = doc.focused();
    doc.pointer_down(r.center(), MouseButton::Left, Modifiers::default());
    doc.pointer_up(r.center(), MouseButton::Left, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), before);
    // Esc: `cancel`, which can keep it open
    eval(&mut doc, "window.keep = true");
    key(&mut doc, NamedKey::Escape, &mut mm);
    assert!(doc.dom().get_attribute(id(&doc, "#d"), "open").is_some());
    eval(&mut doc, "window.keep = false");
    // a second modal on top: the first is inert under it
    eval(&mut doc, "$('#d2').showModal()");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(id(&doc, "#inner")));
    assert_eq!(
        tab(&mut doc, &mut mm),
        Some(id(&doc, "#inner")),
        "only the top one"
    );
    key(&mut doc, NamedKey::Escape, &mut mm);
    assert_eq!(doc.focused(), Some(name), "back where it was in the first");
    // close(value): returnValue, focus back to the opener, `close`
    eval(&mut doc, "$('#d').close('done')");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(opener));
    assert_eq!(eval(&mut doc, "$('#d').open"), "false");
    assert_eq!(
        eval(&mut doc, "log.join(', ')"),
        "\"#d cancel, #d2 cancel, #d2 close , #d close done\""
    );
    assert_eq!(
        tab(&mut doc, &mut mm),
        Some(after),
        "the page is live again"
    );
    // `open` removed from outside a modal one: the page is live again
    eval(&mut doc, "$('#d2').showModal()");
    doc.pump(&mut mm);
    assert_eq!(doc.hit_test(r.center()), None);
    eval(&mut doc, "$('#d2').removeAttribute('open')");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(after), "focus back");
    assert_eq!(doc.hit_test(r.center()), Some(opener));
    // show(): not modal, nothing inert
    eval(&mut doc, "$('#d').show()");
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(after));
    assert_eq!(doc.hit_test(r.center()), Some(opener));
}

/// A dialog in a window of its own (ADR-0188): `showModal({ window: true })`
/// asks the host for a window titled by the `title` attribute (or the
/// option), the dialog is laid out at that window's size from its origin
/// and painted into its own list, not the page's; the page under it is
/// inert, the window's pointer events hit the dialog; a change in it
/// repaints the view, not the page; the window's close button cancels,
/// then closes, and the host is asked to close it. A host that makes no
/// windows gets the dialog in the page.
#[cfg(feature = "script")]
#[test]
fn a_dialog_in_a_window_of_its_own() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(600.0, 400.0));
    doc.set_window_views(true);
    doc.load_html(
        "<style>body{margin:0} button{display:block;width:100px;height:20px} .hot{background-color:#f00}</style>         <button id=opener>open</button><div style=height:2000px></div>         <div id=wrap style=height:60px;overflow:auto><div style=height:300px></div>         <dialog id=d title=Settings><input id=name><button id=ok autofocus>ok</button>         <div id=list style=height:40px;overflow-y:scroll><div style=height:400px></div></div></dialog></div>         <script>globalThis.log = [];           const d = document.querySelector('#d');           d.on('close', () => log.push('close ' + d.returnValue));           d.on('cancel', e => { log.push('cancel'); if (window.keep) e.preventDefault(); });</script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    let (opener, d, ok) = (id(&doc, "#opener"), id(&doc, "#d"), id(&doc, "#ok"));
    let in_list = |list: &rwg_gfx::DisplayList, n: NodeId| {
        list.spans().iter().any(|s| s.owner == rwg_dom::node_key(n))
    };

    doc.set_focus(Some(opener), true);
    eval(&mut doc, "$('#d').showModal({ window: true })");
    doc.pump(&mut mm);
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Open {
            root: d,
            title: "Settings".into(),
            modal: true
        }]
    );
    assert_eq!(doc.views(), vec![d]);
    assert_eq!(doc.focused(), Some(ok), "focus into it");

    // the host sizes the window to the dialog
    let size = doc.view_content_size(&mut mm, d, Size::new(1000.0, 800.0));
    assert!(size.w > 100.0 && size.w < 400.0, "{size:?}");
    assert!(size.h > 20.0 && size.h < 200.0, "{size:?}");
    doc.set_view_size(d, size);
    doc.pump(&mut mm);
    let b = doc.box_of(d).unwrap();
    // the modal dialog's limits don't apply in a window
    let cs = doc.computed_style(d).unwrap();
    assert_eq!(cs.position, rwg_css::properties::Position::Static);
    assert_eq!(cs.max_height, rwg_css::values::LengthValue::Auto);
    assert_eq!((b.x, b.y, b.w), (0.0, 0.0, size.w), "fills its window");
    assert!((b.h - size.h).abs() < 0.5, "{b:?} {size:?}");
    let view = doc.view_display_list(d).unwrap();
    assert!(in_list(view, ok), "painted in its own list");
    assert!(!in_list(doc.display_list(), d), "not in the page's");
    assert!(in_list(doc.display_list(), opener));

    // the page under it is inert; the window's pointer hits the dialog
    let r = doc.viewport_rect_of(opener).unwrap();
    assert_eq!(doc.hit_test(r.center()), None);
    let okb = doc.box_of(ok).unwrap();
    assert_ne!(doc.hit_test(okb.center()), Some(ok), "not from the page");
    doc.set_pointer_view(Some(d));
    assert_eq!(doc.hit_test(okb.center()), Some(ok));
    // its `title` is its window's, not a hover tip
    doc.pointer_moved(okb.center(), Modifiers::default(), 0);
    assert_eq!(doc.tooltip(), None);
    doc.set_pointer_view(None);

    // keys from its window scroll in it, never the page under the pointer
    let page_scroll = |doc: &Document| doc.inner.borrow().scroll_at(doc.inner.borrow().root);
    doc.pointer_moved(r.center(), Modifiers::default(), 0);
    doc.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
    doc.pump(&mut mm);
    assert_eq!(page_scroll(&doc), Point::ZERO);
    doc.set_pointer_view(Some(d));
    doc.wheel(okb.center(), 0.0, 400.0, Modifiers::default());
    doc.pump(&mut mm);
    assert_eq!(page_scroll(&doc), Point::ZERO, "nor the wheel in it");
    doc.set_pointer_view(None);

    // what's outside it doesn't scroll it: its boxes are where its window
    // shows them (the caret the IME gets, a `<select>`'s popup)
    let wrap = id(&doc, "#wrap");
    doc.scroll_by(wrap, 0.0, 30.0);
    doc.pump(&mut mm);
    assert_eq!(doc.viewport_rect_of(ok), doc.box_of(ok));
    // its own scrollbar is hit in its window; the page's isn't there
    let list = id(&doc, "#list");
    let lb = doc.box_of(list).unwrap();
    let on_bar = Point::new(lb.right() - 3.0, lb.y + 10.0);
    let page_bar = Point::new(597.0, 10.0);
    doc.scroll_by(doc.document(), 0.0, 10.0);
    doc.pump(&mut mm);
    doc.set_pointer_view(Some(d));
    assert_eq!(doc.scrollbar_at(on_bar).map(|p| p.node), Some(list));
    assert!(doc.scrollbar_at(page_bar).is_none(), "not the page's bar");
    doc.set_pointer_view(None);
    assert_eq!(
        doc.scrollbar_at(page_bar).map(|p| p.node),
        Some(doc.document()),
        "the page's, from its window"
    );
    doc.scroll_by(doc.document(), 0.0, -10.0);
    doc.pump(&mut mm);

    // a change in it repaints the view alone
    eval(&mut doc, "$('#ok').classList.add('hot')");
    let stats = doc.pump_timed(&mut mm);
    assert!(stats.views, "the view repainted");
    assert_eq!(stats.damage.map(|r| r.is_empty()), Some(true), "{stats:?}");

    // the close button: `cancel` may keep it open
    eval(&mut doc, "window.keep = true");
    doc.view_close_requested(d);
    doc.pump(&mut mm);
    assert_eq!(doc.views(), vec![d]);
    assert!(doc.take_view_requests().is_empty());
    eval(&mut doc, "window.keep = false");
    doc.view_close_requested(d);
    doc.pump(&mut mm);
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Close { root: d }]
    );
    assert!(doc.views().is_empty());
    assert!(doc.view_display_list(d).is_none());
    assert_eq!(doc.focused(), Some(opener), "focus back");
    assert_eq!(doc.hit_test(r.center()), Some(opener), "the page is live");
    assert_eq!(
        eval(&mut doc, "log.join(', ')"),
        "\"cancel, cancel, close \""
    );

    // the title option; close(value) from the script closes the window
    eval(
        &mut doc,
        "$('#d').showModal({ window: true, title: 'Other' })",
    );
    doc.pump(&mut mm);
    assert!(matches!(
        &doc.take_view_requests()[..],
        [ViewRequest::Open { title, .. }] if title == "Other"
    ));
    eval(&mut doc, "$('#d').close('done')");
    doc.pump(&mut mm);
    assert_eq!(
        doc.take_view_requests(),
        vec![ViewRequest::Close { root: d }]
    );
    assert_eq!(eval(&mut doc, "$('#d').returnValue"), "\"done\"");
    // in the page again, laid out there
    eval(&mut doc, "$('#d').show()");
    doc.pump(&mut mm);
    assert!(in_list(doc.display_list(), d));

    // a host without windows: in the page, modal
    eval(&mut doc, "$('#d').close()");
    doc.set_window_views(false);
    eval(&mut doc, "$('#d').showModal({ window: true })");
    doc.pump(&mut mm);
    assert!(doc.take_view_requests().is_empty());
    assert!(doc.views().is_empty());
    assert!(in_list(doc.display_list(), d));
    assert_eq!(doc.hit_test(r.center()), None, "modal in the page");
}

#[test]
fn resizing_a_picker_retains_the_page_unless_page_geometry_is_dirty() {
    let mut doc = Document::new();
    doc.set_window_views(true);
    doc.set_viewport(Size::new(600.0, 400.0));
    doc.load_html("<div id=page style='height:40px'>main</div><select><option>All teams</option><option>North</option></select>");
    doc.pump(&mut m());
    let page = doc.query("#page").unwrap();
    doc.open_select_picker(doc.query("select").unwrap(), false);
    doc.pump(&mut m());
    let (_, root) = doc.select_picker().unwrap();
    let before = doc.display_list().cmds().as_ptr();
    doc.set_view_surface_size(root, Size::new(235.0, 100.0));
    assert!(doc.needs_pump());
    let stats = doc.pump_timed(&mut m());
    assert!(stats.views);
    assert_eq!(doc.box_of(root).unwrap().w, 235.0);
    assert_eq!(doc.display_list().cmds().as_ptr(), before);
    doc.set_attribute(page, "style", "height:75px");
    doc.set_view_surface_size(root, Size::new(190.0, 80.0));
    doc.pump(&mut m());
    assert_eq!(doc.box_of(page).unwrap().h, 75.0);
    assert_eq!(doc.box_of(root).unwrap().w, 190.0);
}

/// Intrinsic native-view sizing pumps queued worker completions too. A worker
/// may close/remove the very dialog that the host is about to measure.
#[cfg(feature = "script")]
#[test]
fn view_measurement_survives_its_root_removed_by_a_remote_completion() {
    for second_pump in [false, true] {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(600.0, 400.0));
        doc.set_window_views(true);
        doc.load_html("<button id=back>open</button><dialog id=d style='width:300px;padding:20px'><input><button>Done</button></dialog>");
        doc.pump(&mut m());
        doc.eval_script(
            "$('#d').on('close', () => $('#d').remove()); $('#d').showModal({window:true})",
        )
        .unwrap();
        doc.pump(&mut m());
        let root = doc.query("#d").unwrap();
        doc.take_view_requests();
        let remove = |doc: &mut Document| {
            doc.eval_script("$('#d').close()").unwrap();
        };
        if second_pump {
            assert!(doc.remote().post(move |doc| {
                assert!(doc.remote().post(remove));
            }));
        } else {
            assert!(doc.remote().post(remove));
        }
        let size = doc.view_content_size(&mut m(), root, Size::new(800.0, 600.0));
        assert_eq!(size, Size::new(0.0, 0.0));
        assert!(doc.dom().get(root).is_none());
        assert!(doc.query("#back").is_some());
    }
}

/// A `<select>` in a dialog in its own window: its dropdown is painted in
/// the dropdown's window, not the dialog's (it is in the dialog's subtree).
#[cfg(feature = "script")]
#[test]
fn a_dialogs_dropdown_is_painted_in_its_own_window_only() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(600.0, 400.0));
    doc.set_window_views(true);
    doc.load_html(
        "<dialog id=d title=D><select id=s><option>A</option><option>B</option></select></dialog>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc.eval_script("$('#d').showModal({ window: true })")
        .unwrap();
    doc.pump(&mut mm);
    let (d, s) = (doc.query("#d").unwrap(), doc.query("#s").unwrap());
    let size = doc.view_content_size(&mut mm, d, Size::new(1000.0, 800.0));
    doc.set_view_size(d, size);
    doc.set_focus(Some(s), true);
    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    doc.pump(&mut mm);
    let (_, picker) = doc.select_picker().expect("open");
    let size = doc.view_content_size(&mut mm, picker, Size::new(1000.0, 800.0));
    doc.set_view_size(picker, size);
    doc.pump(&mut mm);
    let in_list = |list: &rwg_gfx::DisplayList, n: NodeId| {
        list.spans().iter().any(|s| s.owner == rwg_dom::node_key(n))
    };
    assert!(in_list(doc.view_display_list(picker).unwrap(), picker));
    assert!(in_list(doc.view_display_list(d).unwrap(), s));
    assert!(
        !in_list(doc.view_display_list(d).unwrap(), picker),
        "not over the dialog"
    );
}

/// A dialog as an implicit form (ADR-0189), the same in the page and in a
/// window of its own (`windowed`): `value` reads and fills its named fields -
/// not a nested `<form>`'s, nor nameless ones; Enter presses
/// `role=default`, which closes it with the JSON of its fields and
/// `$action`; any other button closes it too unless it's `type=button` or
/// a listener prevents it; Esc presses `role=cancel`, which cancels it;
/// in a `<form>` in it Enter and Esc stay in the form; on the page they
/// press the page's own default / cancel buttons.
#[cfg(feature = "textarea")]
fn dialog_as_implicit_form(windowed: bool) {
    use rwg_value::Value;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.set_window_views(windowed);
    doc.load_html(
        "<style>body{margin:0} dialog{width:400px}</style>\
         <input id=page><button id=page-ok role=default>ok</button><button id=page-esc role=cancel>esc</button>\
         <dialog id=d>\
           <input id=first name=first value=Ann>\
           <input type=number name=age value=42>\
           <input type=checkbox name=subscribe checked>\
           <input type=checkbox name=terms value=yes>\
           <label><input type=radio name=size value=s></label><label><input type=radio name=size value=m checked></label>\
           <select name=color><option>red</option><option selected>blue</option></select>\
           <textarea name=notes>hi</textarea>\
           <div name=address><input name=city value=Riga></div>\
           <form><input id=inform name=inform value=x><button id=fbtn>in form</button><button id=fcancel role=cancel>c</button></form>\
           <input value=nameless>\
           <button id=more type=button>more</button>\
           <input id=sub type=submit value=Send>\
           <button id=no>No</button>\
           <button id=save role=default>Save</button>\
           <button id=cancel role=cancel>Cancel</button>\
         </dialog>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let d = id(&doc, "#d");
    let open = |doc: &mut Document, mm: &mut dyn TextMeasure| {
        let opts = Value::Map(vec![(Value::string("window"), Value::Bool(windowed))]);
        doc.invoke(d, "showModal", &[opts]).unwrap().unwrap();
        doc.pump(mm);
        assert!(doc.dom().get_attribute(d, "open").is_some());
        assert_eq!(doc.views().len(), usize::from(windowed));
        if windowed {
            doc.set_view_size(d, Size::new(400.0, 500.0));
            doc.pump(mm);
        }
    };
    let is_open = |doc: &Document| doc.dom().get_attribute(d, "open").is_some();
    let prop = |doc: &mut Document, p: &str| doc.get_property(d, p).unwrap();
    let click = |doc: &mut Document, s: &str, mm: &mut dyn TextMeasure| {
        let n = doc.query(s).unwrap();
        doc.dispatch_event(Event::new(EventKind::Click, n));
        doc.pump(mm);
    };
    let key = |doc: &mut Document, k: NamedKey, mm: &mut dyn TextMeasure| {
        doc.key_down(k, code_of(k), Modifiers::default(), false);
        doc.pump(mm);
    };

    open(&mut doc, &mut mm);
    // its value: named fields, nested by a named element; not the nested
    // form's, nor the nameless field
    assert_eq!(
        prop(&mut doc, "value").to_json(),
        r#"{"first":"Ann","age":42,"subscribe":true,"terms":false,"size":"m","color":"blue","notes":"hi","address":{"city":"Riga"}}"#
    );
    // filled back
    let fill = Value::Map(vec![
        (Value::string("first"), Value::string("Bob")),
        (Value::string("terms"), Value::string("yes")),
        (Value::string("size"), Value::string("s")),
        (Value::string("notes"), Value::string("yo")),
        (
            Value::string("address"),
            Value::Map(vec![(Value::string("city"), Value::string("Oslo"))]),
        ),
    ]);
    doc.set_property(d, "value", &fill).unwrap().unwrap();
    doc.pump(&mut mm);
    assert_eq!(
        prop(&mut doc, "value").to_json(),
        r#"{"first":"Bob","age":42,"subscribe":true,"terms":"yes","size":"s","color":"blue","notes":"yo","address":{"city":"Oslo"}}"#
    );

    // Enter in a field presses the default button: closed with the value
    doc.set_focus(Some(id(&doc, "#first")), true);
    key(&mut doc, NamedKey::Enter, &mut mm);
    assert!(!is_open(&doc));
    assert_eq!(doc.views().len(), 0);
    let rv = prop(&mut doc, "returnValue").as_str().unwrap().to_string();
    assert!(
        rv.starts_with(r#"{"first":"Bob""#) && rv.ends_with(r#","$action":"save"}"#),
        "{rv}"
    );
    assert_eq!(prop(&mut doc, "closeReason").as_str(), Some("default"));

    // any other button closes it, with its id
    open(&mut doc, &mut mm);
    click(&mut doc, "#no", &mut mm);
    assert!(!is_open(&doc));
    let rv = prop(&mut doc, "returnValue").as_str().unwrap().to_string();
    assert!(rv.ends_with(r#""$action":"no"}"#), "{rv}");
    open(&mut doc, &mut mm);
    click(&mut doc, "#sub", &mut mm);
    let rv = prop(&mut doc, "returnValue").as_str().unwrap().to_string();
    assert!(rv.ends_with(r#""$action":"sub"}"#), "{rv}");
    // but not a `type=button` one, nor one whose click is prevented
    open(&mut doc, &mut mm);
    click(&mut doc, "#more", &mut mm);
    assert!(is_open(&doc));
    let no = id(&doc, "#no");
    let keep = doc.on(no, EventKind::Click, |_, e| e.prevent_default());
    click(&mut doc, "#no", &mut mm);
    assert!(is_open(&doc), "prevented");
    doc.remove_listener(keep);

    // Esc presses the cancel button: cancelled, `returnValue` kept
    let before = prop(&mut doc, "returnValue").to_json();
    doc.set_focus(Some(id(&doc, "#first")), true);
    key(&mut doc, NamedKey::Escape, &mut mm);
    assert!(!is_open(&doc));
    assert_eq!(prop(&mut doc, "closeReason").as_str(), Some("cancel"));
    assert_eq!(prop(&mut doc, "returnValue").to_json(), before);

    // its window's close button is Esc: its cancel button is pressed
    open(&mut doc, &mut mm);
    let pressed = Rc::new(Cell::new(false));
    let p2 = pressed.clone();
    let cancel = id(&doc, "#cancel");
    let l = doc.on(cancel, EventKind::Click, move |_, _| p2.set(true));
    doc.view_close_requested(d);
    doc.pump(&mut mm);
    assert!(pressed.get() && !is_open(&doc));
    assert_eq!(prop(&mut doc, "closeReason").as_str(), Some("cancel"));
    doc.remove_listener(l);

    // in a form in it, Enter and Esc and its buttons stay in the form
    open(&mut doc, &mut mm);
    doc.set_focus(Some(id(&doc, "#inform")), true);
    key(&mut doc, NamedKey::Enter, &mut mm);
    key(&mut doc, NamedKey::Escape, &mut mm);
    click(&mut doc, "#fbtn", &mut mm);
    click(&mut doc, "#fcancel", &mut mm);
    assert!(is_open(&doc), "a form's keys and buttons don't close it");
    click(&mut doc, "#cancel", &mut mm);
    assert!(!is_open(&doc));

    // on the page: its own default and cancel buttons
    let hits = Rc::new(RefCell::new(Vec::<&str>::new()));
    for (s, name) in [("#page-ok", "ok"), ("#page-esc", "esc")] {
        let h = hits.clone();
        let n = id(&doc, s);
        doc.on(n, EventKind::Click, move |_, _| h.borrow_mut().push(name));
    }
    doc.set_focus(Some(id(&doc, "#page")), true);
    key(&mut doc, NamedKey::Enter, &mut mm);
    key(&mut doc, NamedKey::Escape, &mut mm);
    assert_eq!(*hits.borrow(), vec!["ok", "esc"]);
}

#[cfg(feature = "textarea")]
#[test]
fn a_dialog_is_an_implicit_form_in_the_page() {
    dialog_as_implicit_form(false);
}

#[cfg(feature = "textarea")]
#[test]
fn a_dialog_is_an_implicit_form_in_its_own_window() {
    dialog_as_implicit_form(true);
}

/// `window.showModal(content, options)` (ADR-0189): a dialog made for
/// markup, its fields filled from `value`, opened modal (in a window of
/// its own when asked), a promise of the fields with `$action`, the dialog
/// removed after; an element as content goes back where it was; a
/// cancelled one is `null`.
#[cfg(feature = "script")]
#[test]
fn window_show_modal_makes_a_dialog_for_content() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.set_window_views(true);
    doc.load_html(
        "<div id=home><p id=before>a</p><div id=form1><input id=a name=a value=1></div><p id=after>b</p></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    let settle = |doc: &mut Document, mm: &mut dyn TextMeasure| {
        for _ in 0..3 {
            doc.pump(mm);
        }
    };

    eval(
        &mut doc,
        "globalThis.r = 'pending';\
         window.showModal('<input id=q name=first><button id=ok role=default>OK</button>',\
           { window: true, title: 'Name', value: { first: 'Ann' }, id: 'dyn' })\
           .then(v => { globalThis.r = v; })",
    );
    settle(&mut doc, &mut mm);
    let dyn_ = doc.query("#dyn").expect("made");
    assert!(doc.dom().get_attribute(dyn_, "open").is_some());
    assert!(matches!(
        &doc.take_view_requests()[..],
        [ViewRequest::Open { title, modal: true, .. }] if title == "Name"
    ));
    let q = doc.query("#q").unwrap();
    assert_eq!(doc.dom().get_attribute(q, "value"), Some("Ann"), "filled");
    assert_eq!(doc.focused(), Some(q), "focus in");
    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    settle(&mut doc, &mut mm);
    assert_eq!(
        eval(&mut doc, "JSON.stringify(r)"),
        r#""{\"first\":\"Ann\",\"$action\":\"ok\"}""#
    );
    assert!(doc.query("#dyn").is_none(), "removed");

    // an element: moved in, back after; Esc cancels: null
    eval(
        &mut doc,
        "globalThis.r = 'pending';\
         window.showModal(document.querySelector('#form1')).then(v => { globalThis.r = v; })",
    );
    settle(&mut doc, &mut mm);
    let a = doc.query("#a").unwrap();
    assert_eq!(doc.focused(), Some(a));
    let form1 = doc.query("#form1").unwrap();
    assert_ne!(doc.dom().parent(form1), doc.query("#home"), "in the dialog");
    doc.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
    settle(&mut doc, &mut mm);
    assert_eq!(eval(&mut doc, "JSON.stringify(r)"), r#""null""#);
    let home = doc.query("#home").unwrap();
    let kids: Vec<_> = doc
        .dom()
        .children(home)
        .filter(|&c| doc.dom().node(c).is_element())
        .collect();
    assert_eq!(
        kids,
        vec![
            doc.query("#before").unwrap(),
            form1,
            doc.query("#after").unwrap()
        ],
        "back where it was"
    );
}

/// Promise cleanup frees a dynamic dialog while its parent view still
/// exists. Pending focus/caret repaints must not walk those freed nodes.
#[cfg(feature = "script")]
#[test]
fn nested_dynamic_window_dialogs_close_and_reopen() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.set_window_views(true);
    doc.load_html("<input id=home value=home>");
    let mut mm = m();
    let settle = |doc: &mut Document, mm: &mut dyn TextMeasure| {
        for _ in 0..3 {
            doc.pump(mm);
        }
    };
    settle(&mut doc, &mut mm);
    let home = doc.query("#home").unwrap();
    doc.set_focus(Some(home), true);
    doc.eval_script(
        "window.showModal('<input id=outer-field autofocus value=retained>',\
         {window:true,id:'outer'}).then(v => globalThis.outerResult = v)",
    )
    .unwrap();
    settle(&mut doc, &mut mm);
    let outer = doc.query("#outer").unwrap();
    let field = doc.query("#outer-field").unwrap();
    assert_eq!(doc.focused(), Some(field));
    doc.take_view_requests();

    for close in ["escape", "native", "submit", "script"] {
        doc.eval_script(
            "globalThis.innerResult = 'pending';\
             window.showModal('<input id=inner-field name=answer autofocus value=yes>\
               <button id=accept role=default>OK</button>',\
               {window:true,id:'inner'}).then(v => globalThis.innerResult = v)",
        )
        .unwrap();
        settle(&mut doc, &mut mm);
        let inner = doc.query("#inner").unwrap();
        let inner_field = doc.query("#inner-field").unwrap();
        assert_eq!(doc.views(), vec![outer, inner]);
        assert_eq!(doc.focused(), Some(inner_field));
        assert!(matches!(
            &doc.take_view_requests()[..],
            [ViewRequest::Open { root, modal: true, .. }] if *root == inner
        ));
        match close {
            "escape" => {
                doc.key_down(NamedKey::Escape, Code::Escape, Modifiers::default(), false);
            }
            "native" => doc.view_close_requested(inner),
            "submit" => {
                doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
            }
            "script" => {
                doc.eval_script("$('#inner').close()").unwrap();
            }
            _ => unreachable!(),
        }
        settle(&mut doc, &mut mm);
        assert!(doc.dom().get(inner).is_none(), "root freed: {close}");
        assert!(doc.dom().get(inner_field).is_none(), "child freed: {close}");
        assert_eq!(doc.views(), vec![outer]);
        assert_eq!(
            doc.take_view_requests(),
            vec![ViewRequest::Close { root: inner }]
        );
        assert!(doc.view_display_list(inner).is_none());
        assert!(
            doc.view_display_list(outer)
                .unwrap()
                .spans()
                .iter()
                .any(|s| s.owner == rwg_dom::node_key(field))
        );
        assert_eq!(doc.focused(), Some(field), "parent focus restored: {close}");
        assert_eq!(doc.dom().get_attribute(field, "value"), Some("retained"));
        assert_eq!(
            doc.eval_script("innerResult === null").unwrap(),
            if close == "escape" || close == "native" {
                "true"
            } else {
                "false"
            }
        );
        if close == "submit" {
            assert_eq!(doc.eval_script("innerResult.answer").unwrap(), "\"yes\"");
        }
    }
    doc.view_close_requested(outer);
    settle(&mut doc, &mut mm);
    assert!(doc.views().is_empty());
    assert!(doc.query("#outer").is_none());
    assert_eq!(doc.focused(), Some(home));
    assert_eq!(doc.eval_script("outerResult === null").unwrap(), "true");
}

/// A dialog's methods from Rust (ADR-0189): `showModal()` on one open
/// already, not modal, is an `InvalidStateError`; `close(v)` writes a
/// number or a boolean into `returnValue` as text, the reason `close`.
#[test]
fn a_dialogs_methods_from_rust() {
    use rwg_value::Value;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<dialog id=d><button>ok</button></dialog>");
    doc.pump(&mut m());
    let d = doc.query("#d").unwrap();
    assert_eq!(doc.get_property(d, "closeReason"), Some(Value::string("")));
    doc.invoke(d, "show", &[]).unwrap().unwrap();
    doc.pump(&mut m());
    let err = doc.invoke(d, "showModal", &[]).unwrap().unwrap_err();
    assert!(err.starts_with("InvalidStateError"), "{err}");
    for (v, text) in [
        (Value::Int(5), "5"),
        (Value::Bool(true), "true"),
        (Value::Float(2.5), "2.5"),
        (Value::Int64(1 << 40), "1099511627776"),
    ] {
        doc.invoke(d, "show", &[]).unwrap().unwrap();
        doc.invoke(d, "close", &[v]).unwrap().unwrap();
        doc.pump(&mut m());
        assert_eq!(
            doc.get_property(d, "returnValue"),
            Some(Value::string(text))
        );
        assert_eq!(
            doc.get_property(d, "closeReason"),
            Some(Value::string("close"))
        );
    }
    assert_eq!(doc.invoke(d, "noSuchMethod", &[]), None);
}

// --- the mark's colour (ADR-0268) ---------------------------------------------

/// The fills painted in `color` (a check mark's legs, a radio's dot).
fn fills_in(doc: &Document, color: rwg_value::Color) -> usize {
    doc.display_list()
        .cmds()
        .iter()
        .filter(|c| {
            matches!(c, DrawCmd::FillRect { color: k, .. } | DrawCmd::BackgroundRect { color: k, .. } | DrawCmd::FillRoundRect { color: k, .. } | DrawCmd::BackgroundRoundRect { color: k, .. }
                if *k == color)
        })
        .count()
}

/// A checkbox's mark and a radio's dot are in the box's `color`, in both
/// forms. The theme's disabled mark isn't the enabled one's colour, so a
/// disabled checked control still shows that it's checked.
#[test]
fn a_mark_is_in_its_boxs_colour() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>input, button indicator { color: #ff0000 } \
         input:disabled, button:disabled indicator { color: #0000ff }</style>\
         <input type=checkbox checked><input type=radio checked>\
         <button type=checkbox checked>a</button>\
         <fieldset disabled><input type=checkbox checked><input type=radio name=r checked>\
         <button type=radio checked>b</button></fieldset>",
    );
    doc.pump(&mut m());
    // a mark is two legs, a dot one fill
    assert_eq!(fills_in(&doc, RED), 5, "enabled: two marks and a dot");
    assert_eq!(fills_in(&doc, BLUE), 4, "disabled: a mark and two dots");

    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html("<input id=a type=radio checked><input id=b type=radio name=r checked disabled>");
    doc.pump(&mut m());
    let dot = |id: &str| {
        let b = doc.box_of(doc.query(id).unwrap()).unwrap();
        doc.display_list()
            .cmds()
            .iter()
            .rev()
            .find_map(|c| match c {
                DrawCmd::FillRoundRect { rect, color, .. }
                | DrawCmd::BackgroundRoundRect { rect, color, .. }
                    if rect.w < b.w / 2.0 && b.contains(rect.origin()) =>
                {
                    Some(*color)
                }
                _ => None,
            })
            .unwrap()
    };
    let (on, off) = (dot("#a"), dot("#b"));
    assert_ne!(on, off, "the disabled dot is muted");
    assert_ne!(
        off,
        rwg_value::Color::WHITE,
        "not lost on the disabled fill"
    );
}

// --- details (ADR-0264) ------------------------------------------------------

fn details_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(
        "<style>body{margin:0} summary,p{height:20px;margin:0} a{display:inline-block}</style>\
         <details id=d><summary id=s>More <a id=a href='#x'>link</a></summary>\
         loose text<p id=p>inside</p></details><p id=after>after</p>",
    );
    doc.pump(&mut m());
    doc
}

/// A closed `<details>` lays out its summary only - its loose text too has
/// no box; a click on the summary opens it and lays the rest out, with a
/// `toggle` at the element; another click closes it. The summary's marker
/// turns.
#[test]
fn a_details_opens_and_closes_from_its_summary() {
    let mut doc = details_doc();
    let q = |doc: &Document, s: &str| doc.query(s).unwrap();
    let toggles = Rc::new(RefCell::new(Vec::new()));
    let t = toggles.clone();
    let d = q(&doc, "#d");
    doc.add_listener(d, EventKind::Toggle, false, move |ctx, e| {
        assert!(!e.bubbles);
        t.borrow_mut()
            .push(ctx.dom().get_attribute(e.target, "open").is_some());
    });
    let marker = |doc: &Document| {
        let s = doc.query("#s").unwrap();
        doc.inner
            .borrow()
            .layout
            .marker_of(s)
            .map(|m| m.text.clone())
    };
    assert_eq!(doc.behaviors_of(d), vec!["details"]);
    assert!(doc.box_of(q(&doc, "#p")).is_none(), "closed: no box inside");
    assert_eq!(
        doc.box_of(q(&doc, "#after")).unwrap().y,
        20.0,
        "just the summary"
    );
    assert_eq!(marker(&doc).as_deref(), Some("\u{25B8}"));

    click(&mut doc, "#s");
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(d, "open").is_some());
    assert_eq!(*toggles.borrow(), [true]);
    assert!(
        doc.box_of(q(&doc, "#p")).is_some(),
        "open: the content is laid out"
    );
    assert!(
        doc.box_of(q(&doc, "#after")).unwrap().y >= 60.0,
        "the text and the p below"
    );
    assert_eq!(marker(&doc).as_deref(), Some("\u{25BE}"));

    // a click inside the open content doesn't close it; on the summary does
    click(&mut doc, "#p");
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(d, "open").is_some());
    click(&mut doc, "#s");
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(d, "open").is_none());
    assert_eq!(*toggles.borrow(), [true, false]);
    assert!(doc.box_of(q(&doc, "#p")).is_none());
}

/// The summary takes focus, Tab included; Enter or Space on it toggles,
/// and Space doesn't scroll the page. A link inside the summary, and a
/// `preventDefault()` on the click, leave it as it is; so does a summary
/// that isn't the first.
#[test]
fn a_details_summary_is_focusable_and_owns_its_keys() {
    let mut doc = details_doc();
    let d = doc.query("#d").unwrap();
    let s = doc.query("#s").unwrap();
    let open = |doc: &Document| doc.dom().get_attribute(d, "open").is_some();
    press(&mut doc, NamedKey::Tab, Code::Tab, Modifiers::default());
    assert_eq!(
        doc.focused(),
        Some(s),
        "the summary is first in the Tab order"
    );
    assert!(press(
        &mut doc,
        NamedKey::Enter,
        Code::Enter,
        Modifiers::default()
    ));
    assert!(open(&doc), "Enter opens");
    assert!(press(&mut doc, ' ', Code::Space, Modifiers::default()));
    assert!(!open(&doc), "Space closes, its default prevented");

    click(&mut doc, "#a");
    assert!(!open(&doc), "a link in the summary owns its click");

    let l = doc.add_listener(s, EventKind::Click, false, |_, e| e.prevent_default());
    click(&mut doc, "#s");
    assert!(!open(&doc), "prevented");
    doc.remove_listener(l);

    let mut two = Document::new();
    two.set_viewport(Size::new(400.0, 600.0));
    two.load_html("<details id=d><summary>a</summary><summary id=s2>b</summary></details>");
    two.pump(&mut m());
    assert!(
        two.box_of(two.query("#s2").unwrap()).is_none(),
        "a second summary is content"
    );
}

/// `el.open` and the attribute both open it, a `toggle` each time; the
/// page lays out again without a style change on the details itself.
#[test]
fn a_details_opened_from_outside_lays_out_again() {
    let mut doc = details_doc();
    let d = doc.query("#d").unwrap();
    let toggles = Rc::new(RefCell::new(0));
    let t = toggles.clone();
    doc.add_listener(d, EventKind::Toggle, false, move |_, _| {
        *t.borrow_mut() += 1
    });
    doc.set_property(d, "open", &rwg_value::Value::Bool(true))
        .unwrap()
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.get_property(d, "open"),
        Some(rwg_value::Value::Bool(true))
    );
    assert!(doc.box_of(doc.query("#p").unwrap()).is_some());
    doc.remove_attribute(d, "open");
    doc.pump(&mut m());
    assert!(doc.box_of(doc.query("#p").unwrap()).is_none());
    assert_eq!(*toggles.borrow(), 2);
}

// --- progress and meter (ADR-0265) -------------------------------------------

/// The fills painted with `color` (the `bar` part's background).
pub(super) fn bars(doc: &Document, color: rwg_value::Color) -> Vec<Rect> {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRoundRect { rect, color: c, .. }
            | DrawCmd::BackgroundRoundRect { rect, color: c, .. }
                if *c == color =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .collect()
}

pub(super) fn gauge_doc(body: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 600.0));
    doc.load_html(&format!(
        "<style>body{{margin:0}} progress,meter{{display:block;width:200px;height:10px;\
         border:0;padding:0;margin:0 0 10px}} bar{{background-color:#ff0000}} \
         bar.suboptimum{{background-color:#00ff00}} bar.even-less-good{{background-color:#0000ff}}\
         </style>{body}"
    ));
    doc.pump(&mut m());
    doc
}

pub(super) const RED: rwg_value::Color = rwg_value::Color::rgb(255, 0, 0);
const GREEN: rwg_value::Color = rwg_value::Color::rgb(0, 255, 0);
const BLUE: rwg_value::Color = rwg_value::Color::rgb(0, 0, 255);

/// A progress fills its value's share of its content box from the start;
/// without a value it's indeterminate: no bar, `:indeterminate`. Its
/// fallback text has no box. The bar follows a new value, from the
/// attribute or `el.value`.
#[test]
fn a_progress_fills_its_value() {
    let mut doc = gauge_doc(
        "<progress id=a value=0.25>25%</progress><progress id=b value=3 max=4></progress>\
         <progress id=c></progress><progress id=d value=7 max=-1></progress>",
    );
    let fills = bars(&doc, RED);
    assert!(
        fills.contains(&Rect::new(0.0, 0.0, 50.0, 10.0)),
        "{fills:?}"
    );
    assert!(
        fills.contains(&Rect::new(0.0, 20.0, 150.0, 10.0)),
        "{fills:?}"
    );
    assert!(
        fills.contains(&Rect::new(0.0, 60.0, 200.0, 10.0)),
        "max <= 0 is 1, value clamped"
    );
    assert_eq!(fills.len(), 3, "the indeterminate one has none");
    let c = doc.query("#c").unwrap();
    assert!(doc.dom().has_state(c, StateKind::Indeterminate));
    assert!(doc.query("progress:indeterminate").is_some());
    assert!(
        painted_text(&doc, "25%").is_none(),
        "fallback content isn't drawn"
    );

    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "value", "0.5");
    doc.pump(&mut m());
    assert!(bars(&doc, RED).contains(&Rect::new(0.0, 0.0, 100.0, 10.0)));
    doc.set_property(a, "value", &rwg_value::Value::Float(1.0))
        .unwrap()
        .unwrap();
    doc.pump(&mut m());
    assert!(bars(&doc, RED).contains(&Rect::new(0.0, 0.0, 200.0, 10.0)));
    assert_eq!(
        doc.get_property(a, "position"),
        Some(rwg_value::Value::Float(1.0))
    );
    assert_eq!(
        doc.get_property(c, "position"),
        Some(rwg_value::Value::Float(-1.0))
    );
    assert_eq!(doc.get_property(c, "min"), None, "a progress has no min");
    assert!(
        doc.set_property(a, "max", &rwg_value::Value::string("x"))
            .unwrap()
            .is_err(),
        "not a number"
    );
}

#[test]
fn an_opt_in_indeterminate_progress_moves_and_stays_in_its_track() {
    let mut doc = Document::new();
    doc.set_animation_time(0.0);
    doc.load_html("<style>progress{width:200px;height:10px;padding:0;border:0} progress bar{background:#ff0000}</style><progress type=indeterminate></progress>");
    frame(&mut doc, 350.0);
    assert!(doc.animating());
    frame(&mut doc, 700.0);
    let first = bars(&doc, RED)[0];
    frame(&mut doc, 1050.0);
    let next = bars(&doc, RED)[0];
    assert!(next.x > first.x);
    let node = doc.query("progress").unwrap();
    let track = doc.box_of(node).unwrap();
    for bar in [first, next] {
        assert!(bar.x >= track.x && bar.right() <= track.right());
    }
    assert_eq!(
        doc.get_property(node, "position"),
        Some(rwg_value::Value::Float(-1.0))
    );
    doc.set_attribute(node, "dir", "rtl");
    frame(&mut doc, 1050.0);
    assert!(doc.animating());
    let mirrored = bars(&doc, RED)[0];
    assert!((next.x - track.x + mirrored.right() - track.x - track.w).abs() < 0.01);
}

#[test]
fn indeterminate_progress_stops_when_hidden_determinate_reduced_or_removed() {
    let mut doc = Document::new();
    doc.set_animation_time(0.0);
    doc.load_html("<div id=parent><progress type=indeterminate></progress></div>");
    frame(&mut doc, 0.0);
    assert!(doc.animating());
    let node = doc.query("progress").unwrap();
    let parent = doc.query("#parent").unwrap();
    doc.set_attribute(parent, "style", "display:none");
    frame(&mut doc, 100.0);
    assert!(!doc.animating());
    doc.remove_attribute(parent, "style");
    frame(&mut doc, 200.0);
    assert!(doc.animating());
    doc.set_attribute(node, "value", "0.5");
    frame(&mut doc, 300.0);
    assert!(!doc.animating());
    doc.remove_attribute(node, "value");
    doc.set_reduced_motion(true);
    frame(&mut doc, 400.0);
    assert!(!doc.animating());
    doc.set_reduced_motion(false);
    frame(&mut doc, 500.0);
    assert!(doc.animating());
    doc.set_attribute(parent, "style", "visibility:hidden");
    frame(&mut doc, 600.0);
    assert!(!doc.animating());
    doc.remove_attribute(parent, "style");
    frame(&mut doc, 700.0);
    assert!(doc.animating());
    doc.remove(node);
    frame(&mut doc, 800.0);
    assert!(!doc.animating());
}

#[cfg(feature = "script")]
#[test]
fn an_indeterminate_progress_in_a_native_view_stops_after_dialog_close() {
    let mut doc = Document::new();
    doc.set_window_views(true);
    doc.set_animation_time(0.0);
    doc.load_html("<dialog id=d><progress type=indeterminate></progress></dialog>");
    frame(&mut doc, 0.0);
    assert!(!doc.animating());
    doc.eval_script("document.querySelector('#d').showModal({window:true})")
        .unwrap();
    frame(&mut doc, 100.0);
    assert!(doc.animating());
    assert_eq!(doc.views().len(), 1);
    doc.eval_script("document.querySelector('#d').close()")
        .unwrap();
    frame(&mut doc, 200.0);
    assert!(!doc.animating());
    assert!(doc.views().is_empty());
}

/// A meter's bar has the class of its value's region, as HTML has it:
/// with the optimum between low and high, inside is optimum and outside
/// suboptimum; with it below low (lower is better) or above high, one
/// region further from it is even-less-good.
#[test]
fn a_meter_colours_its_region() {
    let mut doc = gauge_doc(
        "<meter value=0.5></meter>\
         <meter value=95 max=100 low=20 high=80></meter>\
         <meter value=50 max=100 low=20 high=80 optimum=10></meter>\
         <meter value=90 max=100 low=20 high=80 optimum=10></meter>\
         <meter value=10 max=100 low=20 high=80 optimum=90></meter>\
         <meter value=5 min=10 max=20></meter>",
    );
    let at = |c, y: f32, w: f32| bars(&doc, c).contains(&Rect::new(0.0, y, w, 10.0));
    assert!(at(RED, 0.0, 100.0), "optimum in the middle: inside");
    assert!(at(GREEN, 20.0, 190.0), "outside: suboptimum");
    assert!(
        at(GREEN, 40.0, 100.0),
        "lower is better, between: suboptimum"
    );
    assert!(at(BLUE, 60.0, 180.0), "lower is better, above high");
    assert!(at(BLUE, 80.0, 20.0), "higher is better, below low");
    assert!(
        !bars(&doc, RED).iter().any(|r| r.y == 100.0 && r.w > 0.0),
        "clamped to min: empty"
    );
    let m = doc.query("meter").unwrap();
    assert_eq!(
        doc.get_property(m, "high"),
        Some(rwg_value::Value::Float(1.0))
    );
    assert_eq!(
        doc.get_property(m, "optimum"),
        Some(rwg_value::Value::Float(0.5))
    );
}

// --- an <input>'s selection from script (ADR-0275) ---------------------------

/// An `<input>` has a `<textarea>`'s selection API: offsets in UTF-16
/// units, `setSelectionRange` / `select`, and `setRangeText` as one
/// undoable edit written to `value`.
#[test]
fn an_input_has_the_selection_api() {
    use rwg_value::Value;
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    // an emoji is two UTF-16 units
    doc.load_html("<input id=f value='a\u{1F600}bcd'>");
    doc.pump(&mut m());
    let f = doc.query("#f").unwrap();
    let num = |doc: &mut Document, p: &str| doc.get_property(f, p).and_then(|v| v.as_f64());

    doc.invoke(f, "setSelectionRange", &[Value::Int(3), Value::Int(5)])
        .unwrap()
        .unwrap();
    assert_eq!(num(&mut doc, "selectionStart"), Some(3.0));
    assert_eq!(num(&mut doc, "selectionEnd"), Some(5.0));
    assert_eq!(
        doc.get_property(f, "selectionDirection"),
        Some(Value::string("forward"))
    );
    // "bc" becomes "XY"
    doc.invoke(f, "setRangeText", &[Value::string("XY")])
        .unwrap()
        .unwrap();
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("a\u{1F600}XYd"));
    assert_eq!(
        num(&mut doc, "selectionStart"),
        Some(5.0),
        "the caret after it"
    );
    // at given offsets, a line break dropped
    doc.invoke(
        f,
        "setRangeText",
        &[Value::string("-\n-"), Value::Int(0), Value::Int(1)],
    )
    .unwrap()
    .unwrap();
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("--\u{1F600}XYd"));
    // the property's other end follows
    doc.set_property(f, "selectionEnd", &Value::Int(1))
        .unwrap()
        .unwrap();
    assert_eq!(num(&mut doc, "selectionStart"), Some(1.0));
    doc.invoke(f, "select", &[]).unwrap().unwrap();
    assert_eq!(num(&mut doc, "selectionEnd"), Some(7.0));

    // each setRangeText is a step Ctrl+Z takes back
    doc.set_focus(Some(f), false);
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    doc.key_down(Key::from('z'), Code::KeyZ, ctrl, false);
    doc.pump(&mut m());
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("a\u{1F600}XYd"));
    doc.key_down(Key::from('z'), Code::KeyZ, ctrl, false);
    doc.pump(&mut m());
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("a\u{1F600}bcd"));
}

/// The same from script: the names are the element's own.
#[cfg(feature = "script")]
#[test]
fn an_inputs_selection_from_script() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html("<input id=f value='12+34'>");
    doc.pump(&mut m());
    let r = doc
        .eval_script(
            "const f = document.querySelector('#f');
             f.setSelectionRange(2, 3);
             f.setRangeText('*');
             f.selectionStart = 0;
             [f.value, f.selectionStart, f.selectionEnd, f.selectionDirection].join(' ')",
        )
        .unwrap();
    assert_eq!(r, "\"12*34 0 3 forward\"");
}
