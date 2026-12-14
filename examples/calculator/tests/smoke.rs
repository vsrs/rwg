//! The calculator's page headless: the components mount, keys and the
//! keyboard reach `<calc-app>`, the field edits at its caret, Rust
//! evaluates and defines, the result line, the history, the legend and
//! `<plot-view>` follow, and resizing gives the graph more room.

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
fn caption_offsets_the_icon_and_label_without_moving_the_app() {
    let mut doc = page();
    doc.set_chrome_reserved(0.0, 140.0);
    doc.set_chrome_min_height(30.0);
    settle(&mut doc);
    let bounds = |doc: &Document, selector| doc.box_of(doc.query(selector).unwrap()).unwrap();
    let icon = bounds(&doc, ".titlebar img");
    let label = bounds(&doc, ".titlebar [role=label]");
    assert_eq!(icon.center().y, 17.0);
    assert!((label.center().y - icon.center().y).abs() <= 1.0);
    assert_eq!(bounds(&doc, "calc-app").y, 30.0);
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

    // New curves go on the right. Repeating the first leaves it in place.
    for f in ["sin(x)", "2x+1", "x^2"] {
        escape(&mut doc);
        type_keys(&mut doc, f);
        enter(&mut doc);
    }
    assert_eq!(doc.get_property(plot, "count"), Some(rwg::Value::Int(3)));
    assert_eq!(doc.query_all("plot-legend .chip").len(), 3);
    assert_eq!(text(&doc, "plot-legend .chip"), "y = x^2");
    assert!(doc.query("dialog[open]").is_none());
    type_keys(&mut doc, "1/x");
    enter(&mut doc);
    assert_eq!(text(&doc, "dialog[open] .choice.c2"), "y = sin(x)");
    escape(&mut doc);
    assert!(doc.query("dialog[open]").is_none());
    assert_eq!(expr(&doc), "1\u{f7}x");
    assert_eq!(text(&doc, "calc-history .entry .e"), "x^2");
    assert_eq!(text(&doc, "plot-legend .c2"), "y = sin(x)");
    enter(&mut doc);
    click_on(&mut doc, "dialog .choice.c2");
    assert_eq!(text(&doc, "plot-legend .c1"), "y = x^2");
    assert_eq!(text(&doc, "plot-legend .c3"), "y = 2x+1");
    assert_eq!(text(&doc, "plot-legend .c2"), "y = 1\u{f7}x");
    assert_eq!(
        doc.query_all("plot-legend .chip")[2],
        doc.query("plot-legend .c2").unwrap()
    );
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

#[test]
fn resizing_expands_the_plot_and_keeps_a_five_by_six_keypad() {
    let mut doc = page_at(760.0, 520.0);
    let bounds = |doc: &Document, selector| doc.box_of(doc.query(selector).unwrap()).unwrap();
    let plot = bounds(&doc, "#plot");
    let keypad = bounds(&doc, "calc-keypad");
    for (width, height) in [(760.0, 520.0), (1000.0, 680.0), (1600.0, 1000.0)] {
        doc.set_viewport(Size::new(width, height));
        settle(&mut doc);
        let keys = doc.query_all("calc-keypad button.key");
        assert_eq!(keys.len(), 29);
        let menu = bounds(&doc, "calc-keypad button.more");
        let pad = bounds(&doc, "calc-keypad");
        let history = bounds(&doc, "calc-history");
        let graph = bounds(&doc, "#plot");
        let app = bounds(&doc, "calc-app");
        let panel = bounds(&doc, ".graph");
        let margin = panel.y - app.y;
        assert_eq!(margin, pad.x - app.x);
        assert_eq!(margin, app.x + app.w - panel.x - panel.w);
        assert_eq!(margin, app.y + app.h - panel.y - panel.h);
        assert_eq!(pad.w, keypad.w);
        assert!(history.y >= pad.y + pad.h && history.y + history.h <= height);
        assert!(graph.x >= pad.x + pad.w && graph.y + graph.h <= height);
        if width > 760.0 {
            assert!(graph.w > plot.w && graph.h > plot.h);
        }
        let first = bounds(&doc, "button[data-key=\"sin(\"]");
        let last = bounds(&doc, "button[data-key=\"+\"]");
        assert_eq!(menu.y, first.y);
        assert_eq!(menu.x, last.x);
        assert!(first.w > 0.0 && first.h > 0.0);
        for key in keys {
            let b = doc.box_of(key).unwrap();
            assert!(
                b.x >= pad.x && b.x + b.w <= pad.x + pad.w,
                "{b:?} in {pad:?}"
            );
            assert!(
                b.y >= pad.y && b.y + b.h <= pad.y + pad.h,
                "{b:?} in {pad:?}"
            );
        }
    }
}

#[test]
fn function_panel_contains_twelve_keys_and_six_previews() {
    let mut doc = page();
    click(&mut doc, "log10(");
    assert_eq!(expr(&doc), "log10(");
    click(&mut doc, "clear");
    let (root, serial) = open_panel(&mut doc);
    let bounds = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    assert_eq!(doc.query_all("function-panel button[data-key]").len(), 12);
    assert_eq!(doc.query_all("function-panel .thumbnail").len(), 6);
    assert_eq!(doc.query_all("plot-preview").len(), 10);
    assert!(bounds("plot-preview").w > 0.0 && bounds("plot-preview").h > 0.0);
    assert_eq!(
        bounds("button[data-key='abs(']").y,
        bounds("button[data-key='!']").y
    );
    assert!(bounds("button[data-key='ln(']").y > bounds("button[data-key='!']").y);
    assert_eq!(bounds("[data-art='0']").y, bounds("[data-art='2']").y);
    assert!(bounds("[data-art='3']").y > bounds("[data-art='0']").y);
    escape(&mut doc);
    assert!(doc.popup().is_none());
    doc.popup_closed(root, serial);
    choose(&mut doc, "abs(");
    assert_eq!(expr(&doc), "abs(");
}

fn open_panel(doc: &mut Document) -> (rwg::dom::NodeId, u64) {
    doc.set_window_views(true);
    click_on(doc, "#more");
    show_popup(doc)
}

fn show_popup(doc: &mut Document) -> (rwg::dom::NodeId, u64) {
    let (_, root, serial) = doc.popup().expect("f(x) opens the panel");
    let size = doc.view_content_size(&mut rwg::CrudeText, root, Size::new(900.0, 650.0));
    doc.set_view_size(root, size);
    settle(doc);
    assert!(doc.popup_opened(root, serial));
    (root, serial)
}

fn choose(doc: &mut Document, item: &str) {
    let (root, serial) = open_panel(doc);
    let selector = match item.strip_prefix("art-") {
        Some(i) => format!("[data-art='{i}'] plot-preview"),
        None => format!("function-panel button[data-key='{item}']"),
    };
    doc.set_pointer_view(Some(root));
    click_on(doc, &selector);
    doc.set_pointer_view(None);
    assert!(doc.popup().is_none(), "{item} closes the panel");
    doc.popup_closed(root, serial);
    settle(doc);
}

#[test]
fn keyboard_moves_between_the_function_and_art_grids() {
    let mut doc = page();
    doc.set_window_views(true);
    doc.set_focus(doc.query("#more"), true);
    enter(&mut doc);
    let (root, serial) = show_popup(&mut doc);
    assert_eq!(doc.focused(), doc.query("function-panel button"));
    named(&mut doc, NamedKey::ArrowRight, Code::ArrowRight);
    for _ in 0..3 {
        named(&mut doc, NamedKey::ArrowDown, Code::ArrowDown);
    }
    assert_eq!(doc.focused(), doc.query("[data-art='1']"));
    enter(&mut doc);
    assert!(doc.popup().is_none());
    doc.popup_closed(root, serial);
    settle(&mut doc);
    assert_eq!(doc.query_all("plot-legend .chip").len(), 2);
    assert_eq!(doc.focused(), doc.query("#expr"));
}

#[test]
fn function_keys_use_the_first_argument_or_previous_result() {
    let mut doc = page();
    type_keys(&mut doc, "27");
    choose(&mut doc, "root");
    type_keys(&mut doc, "3");
    enter(&mut doc);
    assert_eq!(result(&doc), "= 3");
    choose(&mut doc, "!");
    enter(&mut doc);
    assert_eq!(result(&doc), "= 6");
    type_keys(&mut doc, "8");
    choose(&mut doc, "log");
    type_keys(&mut doc, "2");
    enter(&mut doc);
    assert_eq!(result(&doc), "= 3");
}

#[test]
fn art_preserves_input_and_history_and_asks_before_replacing_custom_curves() {
    let mut doc = page();
    assert_eq!(doc.query_all("function-panel .art button").len(), 6);
    type_keys(&mut doc, "x^2");
    enter(&mut doc);
    type_keys(&mut doc, "12+");
    choose(&mut doc, "art-1");
    click_on(&mut doc, "dialog[open] button[role=cancel]");
    assert_eq!(text(&doc, "plot-legend .chip"), "y = x^2");
    choose(&mut doc, "art-0");
    click_on(&mut doc, "dialog[open] .replace");
    for (i, count) in [3, 2, 1, 1, 1, 2].into_iter().enumerate() {
        choose(&mut doc, &format!("art-{i}"));
        assert!(doc.query("dialog[open]").is_none());
        assert_eq!(doc.query_all("plot-legend .chip").len(), count);
        assert_eq!(expr(&doc), "12+");
        assert_eq!(text(&doc, "calc-history .entry .e"), "x^2");
    }
    escape(&mut doc);
    type_keys(&mut doc, "x^3");
    enter(&mut doc);
    choose(&mut doc, "art-4");
    assert!(doc.query("dialog[open]").is_some());
    escape(&mut doc);
    assert_eq!(text(&doc, "plot-legend .c3"), "y = x^3");
}

#[test]
fn cancelling_a_fourth_curve_does_not_define_a_function() {
    let mut doc = page();
    for input in ["f(x)=x", "2x", "3x", "f(x)=x^2", "g(x)=4x"] {
        type_keys(&mut doc, input);
        enter(&mut doc);
    }
    assert_eq!(text(&doc, "dialog[open] .c1"), "f(x)=x^2");
    escape(&mut doc);
    assert!(rwg_example_calculator::with_session(|s| s
        .parse("g(x)")
        .is_err()));
    enter(&mut doc);
    click_on(&mut doc, "dialog .choice.c1");
    assert_eq!(text(&doc, "plot-legend .c1"), "g(x)=4x");
    type_keys(&mut doc, "g=7");
    enter(&mut doc);
    assert!(doc.query("plot-legend .c1").is_none());
    assert_eq!(text(&doc, "plot-legend .c2"), "y = 2x");
}

#[test]
fn the_last_three_entries_can_be_recalled_while_plotting() {
    let mut doc = page();
    for expression in ["42", "3sin(x)", "-3sin(x)", "3sin(x)cos(8x)"] {
        type_keys(&mut doc, expression);
        enter(&mut doc);
    }
    assert_eq!(doc.query_all("calc-history .entry").len(), 3);
    assert_eq!(text(&doc, "calc-history .entry .e"), "3sin(x)cos(8x)");
    assert_eq!(doc.query_all("plot-legend .chip").len(), 3);
    escape(&mut doc);
    assert_eq!(expr(&doc), "");
    click_on(&mut doc, "calc-history .entry");
    assert_eq!(expr(&doc), "3sin(x)cos(8x)");
}
