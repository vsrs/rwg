//! The calculator's page headless: the components mount, keys and the
//! keyboard reach `<calc-app>`, the field edits at its caret, Rust
//! evaluates and defines, the result line, the history, the legend and
//! `<plot-view>` follow, and the keypad takes the window's room.

use rwg::events::{Code, Key, Modifiers, MouseButton, NamedKey};
use rwg::{Document, Point, Size};
use rwg_example_calculator::{PAGE, expose, install};

fn settle(doc: &mut Document) {
    for _ in 0..6 {
        doc.pump(&mut rwg::CrudeText);
    }
}

fn page_at(w: f32, h: f32) -> Document {
    expose();
    let mut doc = Document::new();
    // text comes as a window's does: the key, then its character
    doc.set_host_text_input(true);
    doc.set_viewport(Size::new(w, h));
    install(&mut doc);
    doc.load_html(PAGE);
    settle(&mut doc);
    assert!(
        doc.component_failures().is_empty(),
        "{:?}",
        doc.component_failures()
    );
    doc
}

fn page() -> Document {
    page_at(1000.0, 680.0)
}

fn text(doc: &Document, sel: &str) -> String {
    let n = doc.query(sel).unwrap_or_else(|| panic!("no {sel}"));
    doc.dom()
        .text_content(n)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the expression field holds.
fn expr(doc: &Document) -> String {
    let f = doc.query("#expr").unwrap();
    doc.dom()
        .get_attribute(f, "value")
        .unwrap_or_default()
        .to_owned()
}

fn result(doc: &Document) -> String {
    text(doc, "calc-result")
}

/// A click at the middle of `sel`'s box, and the pumps after it; then
/// what the Windows host asks after every pump.
fn click_on(doc: &mut Document, sel: &str) {
    let n = doc.query(sel).unwrap_or_else(|| panic!("no {sel}"));
    let b = doc.box_of(n).unwrap();
    let p = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
    settle(doc);
    let _ = doc.caret_blink();
}

/// A click on the keypad's key that types `key`.
fn click(doc: &mut Document, key: &str) {
    click_on(doc, &format!("calc-keypad button[data-key=\"{key}\"]"));
}

/// Keys as a host sends them: the key, then its character unless the
/// page cancelled the key.
fn type_keys(doc: &mut Document, keys: &str) {
    for c in keys.chars() {
        doc.key_down(
            Key::from(c),
            Code::Unidentified,
            Modifiers::default(),
            false,
        );
        if !doc.last_key_default_prevented() {
            doc.text_input(&c.to_string());
        }
        settle(doc);
    }
}

fn named(doc: &mut Document, key: NamedKey, code: Code) {
    doc.key_down(key, code, Modifiers::default(), false);
    settle(doc);
}

fn enter(doc: &mut Document) {
    named(doc, NamedKey::Enter, Code::Enter);
}

fn escape(doc: &mut Document) {
    named(doc, NamedKey::Escape, Code::Escape);
}

#[test]
fn the_page_calculates_with_clicks_and_keys() {
    let mut doc = page();
    assert_eq!(doc.focused(), doc.query("#expr"), "the field has the focus");
    assert_eq!(expr(&doc), "");

    // clicks: 7 x 6 shows a preview, = commits it
    for k in ["7", "\u{d7}", "6"] {
        click(&mut doc, k);
    }
    assert_eq!(expr(&doc), "7\u{d7}6");
    assert_eq!(result(&doc), "= 42");
    assert_eq!(
        doc.focused(),
        doc.query("#expr"),
        "a key gives the focus back"
    );
    click(&mut doc, "=");
    assert!(doc.query("calc-result .line.final").is_some());
    assert_eq!(text(&doc, "calc-history .entry .v"), "= 42");

    // an operator goes on from the result, a digit starts over
    type_keys(&mut doc, "+8");
    assert_eq!(expr(&doc), "42+8");
    enter(&mut doc);
    assert_eq!(result(&doc), "= 50");
    type_keys(&mut doc, "2");
    assert_eq!(expr(&doc), "2");

    // typed signs show as the display's
    type_keys(&mut doc, "*3-1/2");
    assert_eq!(expr(&doc), "2\u{d7}3\u{2212}1\u{f7}2");
    assert_eq!(result(&doc), "= 5.5");

    // Rust's error, shown
    escape(&mut doc);
    type_keys(&mut doc, "2/0");
    enter(&mut doc);
    assert!(doc.query("calc-result .line.error").is_some());
    assert_eq!(result(&doc), "Can't divide by zero");

    // backspace takes a function's name with its bracket; Esc clears
    escape(&mut doc);
    click(&mut doc, "sqrt(");
    assert_eq!(expr(&doc), "sqrt(");
    click(&mut doc, "back");
    assert_eq!(expr(&doc), "");
}

/// The field edits at its caret: a key types there, over a selection.
#[test]
fn keys_type_at_the_caret() {
    let mut doc = page();
    type_keys(&mut doc, "12+34");
    let f = doc.query("#expr").unwrap();
    let range = |doc: &mut Document, a: i32, b: i32| {
        doc.invoke(
            f,
            "setSelectionRange",
            &[rwg::Value::Int(a), rwg::Value::Int(b)],
        )
        .unwrap()
        .unwrap();
    };
    // the caret after "12"
    range(&mut doc, 2, 2);
    click(&mut doc, "\u{d7}");
    assert_eq!(expr(&doc), "12\u{d7}+34");
    // "+34" selected, replaced
    range(&mut doc, 3, 6);
    click(&mut doc, "5");
    assert_eq!(expr(&doc), "12\u{d7}5");
    assert_eq!(result(&doc), "= 60");
    // the keypad's backspace at the caret, after the sign
    range(&mut doc, 3, 3);
    click(&mut doc, "back");
    assert_eq!(expr(&doc), "125");
}

#[test]
fn brackets_left_open_close_on_equals() {
    let mut doc = page();
    type_keys(&mut doc, "2*(3+4");
    enter(&mut doc);
    assert_eq!(expr(&doc), "2\u{d7}(3+4)");
    assert_eq!(result(&doc), "= 14");

    escape(&mut doc);
    type_keys(&mut doc, "sin(x/(2");
    enter(&mut doc);
    assert_eq!(expr(&doc), "sin(x\u{f7}(2))");
    assert_eq!(text(&doc, "plot-legend .chip"), "y = sin(x\u{f7}(2))");
    assert_eq!(text(&doc, "calc-history .entry .e"), "sin(x\u{f7}(2))");
}

#[test]
fn a_function_of_x_is_plotted() {
    let mut doc = page();
    let plot = doc.query("#plot").unwrap();
    type_keys(&mut doc, "x^2");
    assert_eq!(text(&doc, "calc-status .mode"), "Function of x");
    enter(&mut doc);
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(1)));
    assert_eq!(text(&doc, "plot-legend .chip"), "y = x^2");
    assert_eq!(text(&doc, "calc-history .entry .v"), "plotted");

    // up to three curves, the newest first; Clear empties the plot
    for f in ["sin(x)", "2x+1", "1/x"] {
        escape(&mut doc);
        type_keys(&mut doc, f);
        enter(&mut doc);
    }
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(3)));
    assert_eq!(doc.query_all("plot-legend .chip").len(), 3);
    assert_eq!(text(&doc, "plot-legend .chip.c1"), "y = 1\u{f7}x");
    click_on(&mut doc, "plot-legend button.clear");
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(0)));
    assert!(doc.query("plot-legend .hint").is_some());

    // arrow up brings the last entry back
    named(&mut doc, NamedKey::ArrowUp, Code::ArrowUp);
    assert_eq!(expr(&doc), "1\u{f7}x");
}

/// The Clear buttons go with what they clear - the focus with them - and
/// nothing falls over.
#[test]
fn the_clear_buttons_clear() {
    let mut doc = page();
    type_keys(&mut doc, "x+1");
    enter(&mut doc);
    click_on(&mut doc, "calc-history .head button.clear");
    assert!(doc.query("calc-history .entry").is_none());
    assert!(doc.query("calc-history .head button.clear").is_none());
    click_on(&mut doc, "plot-legend button.clear");
    assert!(doc.query("plot-legend .hint").is_some());
}

/// `a = 2` and `f(x) = a*x^2` define names; the function is drawn; a new
/// `a` redraws it; `f` turned into a number takes its curve away.
#[test]
fn names_are_defined_and_plots_follow_them() {
    let mut doc = page();
    let plot = doc.query("#plot").unwrap();
    type_keys(&mut doc, "a=2");
    assert_eq!(expr(&doc), "a=2", "= after a name types");
    assert_eq!(text(&doc, "calc-status .mode"), "Variable");
    enter(&mut doc);
    assert_eq!(result(&doc), "a = 2");

    escape(&mut doc);
    type_keys(&mut doc, "f(x)=a*x^2");
    enter(&mut doc);
    assert_eq!(result(&doc), "f(x) defined");
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(1)));
    assert_eq!(text(&doc, "plot-legend .chip"), "f(x)=a\u{d7}x^2");

    escape(&mut doc);
    type_keys(&mut doc, "f(3)=");
    assert_eq!(result(&doc), "= 18", "= after an expression calculates");

    escape(&mut doc);
    type_keys(&mut doc, "f=5");
    enter(&mut doc);
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(0)));
    assert!(doc.query("plot-legend .chip").is_none());

    // a refused definition says why
    escape(&mut doc);
    type_keys(&mut doc, "g(x)=g(x)");
    enter(&mut doc);
    assert_eq!(result(&doc), "g would call itself");
}

/// The keys don't grow with the window: more of them come. In a small
/// window the functions without a key are in a list in ln's place; in a
/// big one ln has its key and there's no list.
#[test]
fn the_keypad_takes_the_windows_room() {
    let keys = |doc: &Document| doc.query_all("calc-keypad button.key.x").len();
    let small = page_at(760.0, 520.0);
    let big = page_at(1600.0, 1000.0);
    assert!(
        keys(&small) < keys(&big),
        "{} vs {}",
        keys(&small),
        keys(&big)
    );
    assert!(small.query("calc-keypad select.more").is_some());
    assert!(
        small
            .query("calc-keypad button[data-key=\"ln(\"]")
            .is_none()
    );
    assert!(big.query("calc-keypad select.more").is_none());
    assert!(big.query("calc-keypad button[data-key=\"ln(\"]").is_some());
    for doc in [&small, &big] {
        for k in doc.query_all("calc-keypad button.key") {
            let b = doc.box_of(k).unwrap();
            let wide = doc.dom().get_attribute(k, "data-key") == Some("0");
            assert!(
                b.w <= if wide { 114.0 } else { 54.0 } && b.h <= 42.0,
                "{b:?}"
            );
        }
    }

    // a pick from the list types its function
    let mut doc = page_at(760.0, 520.0);
    doc.eval_script(
        "const l = document.querySelector('select.more');
         l.value = 'ln(';
         l.dispatchEvent(new Event('change'));",
    )
    .unwrap();
    settle(&mut doc);
    assert_eq!(expr(&doc), "ln(");
}
