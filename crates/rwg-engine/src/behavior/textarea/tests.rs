//! Tests of `<textarea>`.

use crate::events::{Composition, CompositionData, Modifiers, MouseButton};
use crate::{Code, Document, EventKind, Key, NamedKey};
use rwg_dom::StateKind;
use rwg_geom::{Point, Size};
use rwg_gfx::DrawCmd;
use rwg_value::Value;

// 10px CrudeText: 5.2px per char, 10px rows; 104px wide = 20 chars
const CSS: &str = "body{margin:0} textarea{font-size:10px;line-height:10px;\
                   padding:0;border:0;width:104px;height:40px;scrollbar-width:8px}";

#[test]
fn native_focus_keeps_the_normal_frame_and_shows_the_caret() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html("<textarea id=t>Text</textarea>");
    doc.pump(&mut crate::CrudeText);
    let node = doc.query("#t").unwrap();
    let normal = rwg_paint::border_spec(&doc.inner.borrow().styles[&node]);
    doc.set_focus(Some(node), true);
    doc.pump(&mut crate::CrudeText);
    let d = doc.inner.borrow();
    let style = &d.styles[&node];
    assert_eq!(rwg_paint::border_spec(style), normal);
    assert!(matches!(
        style.rare().outline_style,
        rwg_css::properties::BorderStyle::None
    ));
    drop(d);
    let caret = |doc: &Document| {
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c,DrawCmd::FillRect{rect,color}if rect.w<=2.0&&rect.h>8.0&&color.a>0))
    };
    assert!(caret(&doc));
    doc.set_focus(None, false);
    doc.pump(&mut crate::CrudeText);
    assert!(!caret(&doc));
}

fn doc(body: &str) -> (Document, rwg_dom::NodeId) {
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html(&format!("<style>{CSS}</style>{body}"));
    d.pump(&mut crate::CrudeText);
    let t = d.query("#t").unwrap();
    d.set_focus(Some(t), true);
    d.pump(&mut crate::CrudeText);
    (d, t)
}

fn value(d: &mut Document, t: rwg_dom::NodeId) -> String {
    match d.invoke(t, "value", &[]) {
        Some(Ok(Value::String(s))) => s.to_string(),
        other => panic!("value: {other:?}"),
    }
}

fn key(d: &mut Document, k: impl Into<Key>) {
    d.key_down(k, Code::Unidentified, Modifiers::default(), false);
    d.pump(&mut crate::CrudeText);
}

fn key_with(d: &mut Document, k: impl Into<Key>, mods: Modifiers) {
    d.key_down(k, Code::Unidentified, mods, false);
    d.pump(&mut crate::CrudeText);
}

fn sel(d: &mut Document, t: rwg_dom::NodeId) -> (f64, f64) {
    let n = |v: Option<Result<Value, String>>| v.unwrap().unwrap().as_f64().unwrap();
    (
        n(d.invoke(t, "selectionStart", &[])),
        n(d.invoke(t, "selectionEnd", &[])),
    )
}

fn texts(d: &Document) -> Vec<String> {
    d.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some(run.text.to_string()),
            _ => None,
        })
        .collect()
}

const SHIFT: Modifiers = Modifiers {
    shift: true,
    ctrl: false,
    alt: false,
    meta: false,
    alt_graph: false,
};
const CTRL: Modifiers = Modifiers {
    shift: false,
    ctrl: true,
    alt: false,
    meta: false,
    alt_graph: false,
};

#[test]
fn typing_enter_and_deleting_across_lines() {
    let (mut d, t) = doc("<textarea id=t>ab\ncd</textarea>");
    assert_eq!(value(&mut d, t), "ab\ncd");
    let inputs = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = inputs.clone();
    d.on(t, EventKind::Input, move |_, e| {
        log.borrow_mut()
            .push(e.input().map(|i| i.input_type.as_str()).unwrap_or(""))
    });
    // the caret starts at the beginning
    key(&mut d, 'x');
    assert_eq!(value(&mut d, t), "xab\ncd");
    key(&mut d, NamedKey::End);
    key(&mut d, NamedKey::Enter);
    key(&mut d, 'y');
    assert_eq!(value(&mut d, t), "xab\ny\ncd");
    // Backspace at a line start joins the lines
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::Home);
    key(&mut d, NamedKey::Backspace);
    assert_eq!(value(&mut d, t), "xab\nycd");
    assert_eq!(
        *inputs.borrow(),
        [
            "insertText",
            "insertLineBreak",
            "insertText",
            "deleteContentBackward"
        ]
    );
    // undo takes the steps back
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "xab\ny\ncd");
    // the value isn't mirrored to an attribute
    assert_eq!(d.dom().get_attribute(t, "value"), None);
}

#[test]
fn up_and_down_keep_the_column_across_short_lines_and_wrapped_rows() {
    // line 2 wraps: 29 chars at 20 per row
    let (mut d, t) = doc("<textarea id=t>abcdefghij\nxy\naaaaaaaaa bbbbbbbbb ccccccccc</textarea>");
    key(&mut d, NamedKey::End); // end of "abcdefghij", column 10
    key(&mut d, NamedKey::ArrowDown); // "xy" is shorter: its end
    assert_eq!(sel(&mut d, t), (13.0, 13.0));
    key(&mut d, NamedKey::ArrowDown); // back to column 10 on the next line
    assert_eq!(sel(&mut d, t), (24.0, 24.0));
    key(&mut d, NamedKey::ArrowDown); // its second row is shorter: its end
    assert_eq!(sel(&mut d, t), (43.0, 43.0));
    key(&mut d, NamedKey::ArrowUp);
    key(&mut d, NamedKey::ArrowUp);
    key(&mut d, NamedKey::ArrowUp);
    assert_eq!(sel(&mut d, t), (10.0, 10.0));
    // End goes to the visual row's end
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::End);
    assert_eq!(sel(&mut d, t), (43.0, 43.0));
    key(&mut d, NamedKey::ArrowUp);
    key(&mut d, NamedKey::End);
    // the first row ends before its trailing space
    assert_eq!(sel(&mut d, t), (33.0, 33.0));
    // Shift extends
    key_with(&mut d, NamedKey::ArrowDown, SHIFT);
    let (a, b) = sel(&mut d, t);
    assert_eq!(a, 33.0);
    assert!(b > a);
}

#[test]
fn the_pointer_places_the_caret_and_selects_words_lines_and_drags() {
    let (mut d, t) = doc("<textarea id=t>one two\nthree four</textarea>");
    let b = d.box_of(t).unwrap();
    let at = |col: f32, row: f32| Point::new(b.x + col * 5.2 + 1.0, b.y + row * 10.0 + 5.0);
    let click = |d: &mut Document, p: Point, n: u32| {
        for _ in 0..n {
            d.pointer_moved(p, Modifiers::default(), 0);
            d.pointer_down(p, MouseButton::Left, Modifiers::default());
            d.pointer_up(p, MouseButton::Left, Modifiers::default());
        }
        d.pump(&mut crate::CrudeText);
    };
    click(&mut d, at(2.0, 1.0), 1);
    assert_eq!(sel(&mut d, t), (10.0, 10.0));
    click(&mut d, at(7.0, 1.0), 2);
    assert_eq!(
        sel(&mut d, t),
        (14.0, 18.0),
        "a double click selects \"four\""
    );
    click(&mut d, at(1.0, 0.0), 3);
    assert_eq!(
        sel(&mut d, t),
        (0.0, 8.0),
        "a triple click selects the line"
    );
    // a drag from line 0 into line 1
    let (p0, p1) = (at(4.0, 0.0), at(5.0, 1.0));
    d.pointer_moved(p0, Modifiers::default(), 0);
    d.pointer_down(p0, MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    d.pointer_moved(p1, Modifiers::default(), crate::events::buttons::LEFT);
    d.pump(&mut crate::CrudeText);
    d.pointer_up(p1, MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(sel(&mut d, t), (4.0, 13.0));
    // the selection paints across both lines
    let fills = d
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == rwg_value::Color::rgba(0x0a, 0x58, 0xca, 0x55)))
        .count();
    assert_eq!(fills, 2);
}

#[test]
fn a_far_jump_only_shapes_the_destination_screen() {
    struct Count(usize);
    impl rwg_layout::FontMetricsProvider for Count {
        fn font_metrics(&mut self, s: &rwg_css::ComputedStyle) -> rwg_layout::FontMetrics {
            rwg_layout::crude_font_metrics(s)
        }
    }
    impl rwg_layout::TextShaper for Count {
        fn shape(&mut self, text: &str, s: &rwg_css::ComputedStyle) -> rwg_layout::Shaped {
            self.0 += 1;
            rwg_layout::TextShaper::shape(&mut crate::CrudeText, text, s)
        }
    }
    impl rwg_layout::TextMeasure for Count {
        fn measure(&mut self, text: &str, s: &rwg_css::ComputedStyle, width: Option<f32>) -> Size {
            rwg_layout::crude_text_measure(text, s, width)
        }
    }
    let text: String = (0..10000).map(|i| format!("line {i}\n")).collect();
    let (mut d, _) = doc(&format!("<textarea id=t>{text}last</textarea>"));
    let mut counter = Count(0);
    d.key_down(NamedKey::End, Code::End, CTRL, false);
    d.pump(&mut counter);
    assert!(texts(&d).iter().any(|s| s == "last"));
    assert!(counter.0 < 100, "shaped {} runs", counter.0);
    d.key_down(NamedKey::Home, Code::Home, CTRL, false);
    d.pump(&mut counter);
    assert_eq!(texts(&d)[0], "line 0");
    assert!(counter.0 < 200);
}

#[test]
fn a_long_text_scrolls_to_the_caret_and_the_wheel_scrolls_it() {
    let text: String = (0..50).map(|i| format!("line {i}\n")).collect();
    let (mut d, t) = doc(&format!("<textarea id=t>{text}</textarea>"));
    // four rows show; only they are drawn
    assert_eq!(texts(&d), ["line 0", "line 1", "line 2", "line 3"]);
    // Ctrl+End: the caret's line comes into view at the bottom
    key_with(&mut d, NamedKey::End, CTRL);
    assert!(
        texts(&d).contains(&"line 49".to_string()),
        "{:?}",
        texts(&d)
    );
    // a scrollbar thumb
    assert!(d.display_list().cmds().iter().any(|c| matches!(
        c,
        DrawCmd::FillRoundRect { .. } | DrawCmd::BackgroundRoundRect { .. }
    )));
    // the wheel scrolls back up
    let b = d.box_of(t).unwrap();
    let p = Point::new(b.x + 10.0, b.y + 10.0);
    for _ in 0..40 {
        d.wheel(p, 0.0, -50.0, Modifiers::default());
    }
    d.pump(&mut crate::CrudeText);
    assert_eq!(texts(&d)[0], "line 0");
}

/// The page's scroll offset.
fn page(d: &Document) -> Point {
    d.scroll_offset(d.document())
}

#[test]
fn the_wheel_past_the_texts_end_scrolls_the_page() {
    // a textarea with nothing to scroll on a tall page: both ways go to
    // the page
    let (mut d, t) = doc(
        "<div style='height:100px'></div><textarea id=t>ab</textarea>\
                          <div style='height:1000px'></div>",
    );
    let b = d.box_of(t).unwrap();
    let p = Point::new(b.x + 10.0, b.y + 10.0);
    d.wheel(p, 0.0, 5.0, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(page(&d).y, 5.0, "down");
    d.wheel(p, 0.0, -5.0, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(page(&d).y, 0.0, "up");

    // a long text scrolled to its end: down goes to the page, up scrolls
    // the text
    let text: String = (0..50).map(|i| format!("line {i}\n")).collect();
    let (mut d, t) = doc(&format!(
        "<div style='height:100px'></div><textarea id=t>{text}</textarea>\
         <div style='height:1000px'></div>"
    ));
    // the text ends in a line break: an empty last line under "line 49"
    key_with(&mut d, NamedKey::End, CTRL);
    let b = d.box_of(t).unwrap();
    let p = Point::new(b.x + 10.0, b.y + 20.0);
    // two steps before a frame: the second doesn't scroll past the end
    d.wheel(p, 0.0, 5.0, Modifiers::default());
    d.wheel(p, 0.0, 5.0, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(page(&d).y, 10.0, "down at the end");
    assert_eq!(texts(&d), ["line 47", "line 48", "line 49"]);
    d.wheel(p, 0.0, -5.0, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(page(&d).y, 10.0, "up scrolls the text");
    assert_eq!(texts(&d)[0], "line 46");
}

#[test]
fn the_sideways_wheel_past_the_widest_line_scrolls_the_container() {
    // 30 chars = 156px in a 104px box: 53px to scroll (the caret's 1px)
    let (mut d, t) = doc(
        "<div id=s style='width:200px;overflow:auto'>                          <textarea id=t wrap=off>abcdefghijklmnopqrstuvwxyzabcd</textarea>                          <div style='width:2000px;height:10px'></div></div>",
    );
    let s = d.query("#s").unwrap();
    let b = d.box_of(t).unwrap();
    let p = Point::new(b.x + 10.0, b.y + 5.0);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    d.wheel(p, 0.0, 200.0, shift);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.scroll_offset(s).x, 0.0, "the text scrolled");
    d.wheel(p, 0.0, 20.0, shift);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.scroll_offset(s).x, 20.0, "at its end: the container");
}

#[test]
fn a_composition_shows_in_its_line_and_commits_once() {
    let (mut d, t) = doc("<textarea id=t>ab\ncd</textarea>");
    d.set_host_text_input(true);
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::Home);
    d.composition(Composition::Start);
    d.composition(Composition::Update(CompositionData {
        text: "\u{306b}".into(),
        caret: 3,
        target: None,
    }));
    d.pump(&mut crate::CrudeText);
    assert!(
        texts(&d).contains(&"\u{306b}cd".to_string()),
        "{:?}",
        texts(&d)
    );
    assert_eq!(value(&mut d, t), "ab\ncd", "not in the value yet");
    d.text_input("\u{65e5}");
    d.composition(Composition::End);
    d.pump(&mut crate::CrudeText);
    assert_eq!(value(&mut d, t), "ab\n\u{65e5}cd");
    assert!(
        d.text_input_state().is_some(),
        "reports its caret to the IME"
    );
}

#[test]
fn clipboard_keeps_line_breaks_and_readonly_and_maxlength_hold() {
    let (mut d, t) = doc("<textarea id=t maxlength=12>ab\ncd</textarea>");
    key_with(&mut d, 'a', CTRL);
    key_with(&mut d, 'c', CTRL);
    assert_eq!(
        d.with_clipboard(|c| c.text()).unwrap().as_deref(),
        Some("ab\ncd")
    );
    key_with(&mut d, NamedKey::End, CTRL);
    d.with_clipboard(|c| c.set_text("\r\nxyz\r\n12345").unwrap());
    key_with(&mut d, 'v', CTRL);
    // CRLF arrives as LF; maxlength cuts the rest
    assert_eq!(value(&mut d, t), "ab\ncd\nxyz\n12");

    let (mut d, t) = doc("<textarea id=t readonly>ro</textarea>");
    key(&mut d, 'x');
    key(&mut d, NamedKey::Enter);
    assert_eq!(value(&mut d, t), "ro");
}

/// Ctrl+arrows step by word, Ctrl+Backspace / Delete delete one, Ctrl+Y
/// redoes; Ctrl+Insert copies, Shift+Insert pastes, Shift+Delete and
/// Ctrl+X cut; in a read-only field the editing ones do nothing.
#[test]
fn word_keys_shift_clipboard_keys_and_redo() {
    let (mut d, t) = doc("<textarea id=t>one two three</textarea>");
    key_with(&mut d, NamedKey::Home, CTRL);
    key_with(&mut d, NamedKey::ArrowRight, CTRL);
    assert_eq!(sel(&mut d, t), (4.0, 4.0));
    key_with(&mut d, NamedKey::ArrowRight, CTRL);
    assert_eq!(sel(&mut d, t), (8.0, 8.0));
    key_with(&mut d, NamedKey::ArrowLeft, CTRL);
    assert_eq!(sel(&mut d, t), (4.0, 4.0));
    key_with(&mut d, NamedKey::Delete, CTRL);
    assert_eq!(value(&mut d, t), "one three");
    key_with(&mut d, NamedKey::Backspace, CTRL);
    assert_eq!(value(&mut d, t), "three");
    // the two deletions are one deleting run: one undo step
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "one two three");
    key_with(&mut d, 'y', CTRL);
    assert_eq!(value(&mut d, t), "three");

    let clip = |d: &mut Document| d.with_clipboard(|c| c.text()).unwrap().unwrap_or_default();
    key_with(&mut d, 'a', CTRL);
    key_with(&mut d, NamedKey::Insert, CTRL);
    assert_eq!(clip(&mut d), "three");
    key_with(&mut d, NamedKey::End, CTRL);
    key_with(&mut d, NamedKey::Insert, SHIFT);
    assert_eq!(value(&mut d, t), "threethree");
    key_with(&mut d, 'a', CTRL);
    key_with(&mut d, NamedKey::Delete, SHIFT);
    assert_eq!(value(&mut d, t), "");
    assert_eq!(clip(&mut d), "threethree");
    key_with(&mut d, 'v', CTRL);
    key_with(&mut d, 'a', CTRL);
    key_with(&mut d, 'x', CTRL);
    assert_eq!(value(&mut d, t), "");

    let (mut d, t) = doc("<textarea id=t readonly>a b</textarea>");
    key_with(&mut d, NamedKey::End, CTRL);
    key_with(&mut d, NamedKey::Backspace, CTRL);
    key_with(&mut d, NamedKey::Delete, CTRL);
    key_with(&mut d, NamedKey::Insert, SHIFT);
    key_with(&mut d, 'a', CTRL);
    key_with(&mut d, 'x', CTRL);
    key_with(&mut d, NamedKey::Delete, SHIFT);
    key(&mut d, NamedKey::Backspace);
    assert_eq!(value(&mut d, t), "a b");
    key_with(&mut d, 'c', CTRL);
    assert_eq!(clip(&mut d), "a b", "copying still works");
}

/// With the Mac's bindings (ADR-0243) Option+arrows step by words,
/// Command+arrows go to the ends, Option+Backspace deletes a word,
/// Control+A / E are the line's ends, Command+A / Z select all and undo -
/// and Control+A selects nothing.
#[test]
fn mac_bindings_move_delete_and_shortcut_the_mac_way() {
    let m = |ctrl, alt, meta| Modifiers {
        ctrl,
        alt,
        meta,
        ..Modifiers::default()
    };
    let (mut d, t) = doc("<textarea id=t>one two three</textarea>");
    d.set_key_bindings(crate::KeyBindings::Mac);
    key_with(&mut d, NamedKey::ArrowUp, m(false, false, true));
    assert_eq!(sel(&mut d, t), (0.0, 0.0), "Command+Up: the start");
    key_with(&mut d, NamedKey::ArrowRight, m(false, true, false));
    assert_eq!(sel(&mut d, t), (4.0, 4.0), "Option+Right: a word");
    key_with(&mut d, NamedKey::ArrowRight, m(false, false, true));
    assert_eq!(
        sel(&mut d, t),
        (13.0, 13.0),
        "Command+Right: the line's end"
    );
    key_with(&mut d, 'a', m(true, false, false));
    assert_eq!(
        sel(&mut d, t),
        (0.0, 0.0),
        "Control+A: the line's start, no selection"
    );
    key_with(&mut d, 'e', m(true, false, false));
    assert_eq!(sel(&mut d, t), (13.0, 13.0), "Control+E: its end");
    key_with(&mut d, NamedKey::Backspace, m(false, true, false));
    assert_eq!(value(&mut d, t), "one two ", "Option+Backspace: a word");
    key_with(&mut d, 'z', m(false, false, true));
    assert_eq!(value(&mut d, t), "one two three", "Command+Z: undo");
    key_with(&mut d, 'a', m(false, false, true));
    assert_eq!(sel(&mut d, t), (0.0, 13.0), "Command+A: all");
    // Control+Option+I: overwrite mode, as Insert
    key_with(&mut d, 'i', m(true, true, false));
    assert!(d.dom().has_state(t, rwg_dom::StateKind::Overwrite));
    key_with(&mut d, 'i', m(true, true, false));
    assert!(!d.dom().has_state(t, rwg_dom::StateKind::Overwrite));
}

/// PageDown / PageUp move the caret a page of rows (the view less a
/// row) in its column, Shift extending; ArrowLeft and Delete step one
/// character.
#[test]
fn page_keys_move_by_a_page_in_the_caret_column() {
    let text: String = (0..20).map(|i| format!("l{i:02}\n")).collect();
    let (mut d, t) = doc(&format!("<textarea id=t>{text}</textarea>"));
    key(&mut d, NamedKey::ArrowRight);
    key(&mut d, NamedKey::ArrowRight);
    key(&mut d, NamedKey::ArrowLeft);
    assert_eq!(sel(&mut d, t), (1.0, 1.0));
    key(&mut d, NamedKey::PageDown);
    let (p1, _) = sel(&mut d, t);
    let rows = (p1 as usize - 1) / 4;
    assert!(rows >= 2 && (p1 as usize - 1).is_multiple_of(4), "{p1}");
    key(&mut d, NamedKey::PageDown);
    assert_eq!(sel(&mut d, t).0 as usize, 1 + 2 * rows * 4);
    key_with(&mut d, NamedKey::PageUp, SHIFT);
    assert_eq!(sel(&mut d, t), (p1, 1.0 + 2.0 * rows as f64 * 4.0));
    key(&mut d, NamedKey::PageUp);
    key(&mut d, NamedKey::PageUp);
    assert_eq!(sel(&mut d, t), (1.0, 1.0));
    key(&mut d, NamedKey::Delete);
    assert!(value(&mut d, t).starts_with("l0\nl01"));
}

/// The scrollbar: a click on its track pages, its thumb drags; a
/// right-button press does nothing.
#[test]
fn the_scrollbar_track_pages_and_its_thumb_drags() {
    let text: String = (0..40).map(|i| format!("line {i}\n")).collect();
    let (mut d, t) = doc(&format!("<textarea id=t>{text}</textarea>"));
    let b = d.box_of(t).unwrap();
    let bar_x = b.right() - 4.0;
    let press = |d: &mut Document, p: Point| {
        d.pointer_moved(p, Modifiers::default(), 0);
        d.pointer_down(p, MouseButton::Left, Modifiers::default());
        d.pointer_up(p, MouseButton::Left, Modifiers::default());
        d.pump(&mut crate::CrudeText);
    };
    // right button: nothing
    let at = Point::new(b.x + 3.0, b.y + 15.0);
    d.pointer_down(at, MouseButton::Right, Modifiers::default());
    d.pointer_up(at, MouseButton::Right, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(sel(&mut d, t), (0.0, 0.0));
    // the track below the thumb: a page down
    press(&mut d, Point::new(bar_x, b.bottom() - 2.0));
    let shown = texts(&d);
    assert!(!shown.iter().any(|s| s == "line 0"), "{shown:?}");
    // and back up
    press(&mut d, Point::new(bar_x, b.y + 1.0));
    assert!(texts(&d).iter().any(|s| s == "line 0"));
    // drag the thumb all the way down
    let top = Point::new(bar_x, b.y + 2.0);
    d.pointer_moved(top, Modifiers::default(), 0);
    d.pointer_down(top, MouseButton::Left, Modifiers::default());
    d.pointer_moved(
        Point::new(bar_x, b.bottom() + 100.0),
        Modifiers::default(),
        1,
    );
    d.pump(&mut crate::CrudeText);
    d.pointer_up(
        Point::new(bar_x, b.bottom() + 100.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    d.pump(&mut crate::CrudeText);
    let shown = texts(&d);
    assert!(shown.iter().any(|s| s == "line 39"), "{shown:?}");
    assert_eq!(sel(&mut d, t), (0.0, 0.0), "a thumb drag doesn't select");
}

#[test]
#[cfg(feature = "script")]
fn script_reads_and_sets_the_value_and_the_selection() {
    let (mut d, t) = doc("<textarea id=t>h\u{e9}llo\nw\u{f6}rld</textarea>");
    d.enable_script().unwrap();
    let r = d
        .eval_script(
            "const t = document.querySelector('#t');\
             const v0 = t.value;\
             t.setSelectionRange(1, 4);\
             const s = [t.selectionStart, t.selectionEnd, t.selectionDirection];\
             t.setRangeText('EY');\
             const v1 = t.value;\
             t.value = 'new' + String.fromCharCode(10) + 'text';\
             JSON.stringify([v0.length, s, v1.slice(0, 4), t.value.length])",
        )
        .unwrap();
    assert_eq!(r, "\"[11,[1,4,\\\"forward\\\"],\\\"hEYo\\\",8]\"");
    assert_eq!(value(&mut d, t), "new\ntext");
    // a host's `value` attribute replaces the text too
    d.set_attribute(t, "value", "from rust");
    assert_eq!(value(&mut d, t), "from rust");
}

// --- highlighting (ADR-0141 section 5) ----------------------------------------

use crate::highlight::{Highlighter, HlRun, LineStyle};
use rwg_value::Color;
use std::cell::Cell;
use std::rc::Rc;

/// `fn` is a keyword, `/* ... */` a comment across lines (the state:
/// inside one), a line starting `#` a heading; counts its calls.
struct Mini(Rc<Cell<usize>>);
impl Highlighter for Mini {
    type State = bool;
    fn start(&self) -> bool {
        false
    }
    fn line(&self, text: &str, inside: &bool, out: &mut LineStyle) -> bool {
        self.0.set(self.0.get() + 1);
        if text.starts_with('#') {
            out.class = Some("h".into());
        }
        let mut inside = *inside;
        let mut from = 0;
        while from < text.len() {
            let rest = &text[from..];
            if inside {
                let end = rest.find("*/").map_or(text.len(), |e| from + e + 2);
                out.runs.push(HlRun::new(from..end, "comment"));
                inside = end == text.len() && !rest.contains("*/");
                from = end;
            } else if let Some(s) = rest.find("/*") {
                from += s;
                inside = true;
            } else {
                break;
            }
        }
        for (i, _) in text.match_indices("fn") {
            out.runs
                .push(HlRun::new(i..i + 2, "kw").with_tip("a function"));
        }
        inside
    }
}

const HL_CSS: &str = "textarea run.kw{color:#ff0000} textarea run.comment{color:#008000}\
                      textarea run.comment.kw{color:#0000ff}\
                      textarea line.h{font-size:20px;line-height:20px;background-color:#eeeeee}";

/// Each drawn text with its colour.
fn colored(d: &Document) -> Vec<(String, Color)> {
    d.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, .. } => Some((run.text.to_string(), run.color)),
            _ => None,
        })
        .collect()
}

const RED: Color = Color::rgb(0xff, 0, 0);
const GREEN: Color = Color::rgb(0, 0x80, 0);
const BLUE: Color = Color::rgb(0, 0, 0xff);

#[test]
fn a_rust_highlighter_styles_runs_and_lines_through_css() {
    let calls = Rc::new(Cell::new(0));
    let (mut d, t) = doc(&format!(
        "<style>{HL_CSS}</style><textarea id=t>fn a\nb /* c\nfn d */ e\n# T</textarea>"
    ));
    d.set_highlighter(t, Mini(calls.clone()));
    d.pump(&mut crate::CrudeText);
    let shown = colored(&d);
    assert!(shown.contains(&("fn".into(), RED)), "{shown:?}");
    assert!(shown.contains(&("/* c".into(), GREEN)), "{shown:?}");
    // a keyword inside the comment: both classes, the compound rule
    assert!(shown.contains(&("fn".into(), BLUE)), "{shown:?}");
    assert!(shown.contains(&(" d */".into(), GREEN)), "{shown:?}");
    assert_eq!(calls.get(), 4);
    // the heading line: its own size and background
    assert!(d.display_list().cmds().iter().any(
        |c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0xee, 0xee, 0xee))
    ));
    // a run's tip
    let b = d.box_of(t).unwrap();
    d.pointer_moved(Point::new(b.x + 3.0, b.y + 5.0), Modifiers::default(), 0);
    let tip = d.tooltip();
    assert_eq!(tip.map(|t| t.text).as_deref(), Some("a function"));
}

#[test]
fn an_edit_re_highlights_until_the_state_settles() {
    let calls = Rc::new(Cell::new(0));
    let (mut d, t) = doc(&format!(
        "<style>{HL_CSS}</style><textarea id=t>a\nb\nc\nfn\ne</textarea>"
    ));
    d.set_highlighter(t, Mini(calls.clone()));
    d.pump(&mut crate::CrudeText);
    assert_eq!(calls.get(), 5);
    // typing on line 0 that opens no comment: that line only
    key(&mut d, 'x');
    assert_eq!(calls.get(), 6);
    assert!(colored(&d).contains(&("fn".into(), RED)));
    // opening a comment on line 1: every line below changes state
    key(&mut d, NamedKey::ArrowDown);
    for c in ['/', '*'] {
        key(&mut d, c);
    }
    assert!(
        colored(&d).contains(&("fn".into(), BLUE)),
        "{:?}",
        colored(&d)
    );
    // closing it again settles at once below
    key(&mut d, NamedKey::End);
    let before = calls.get();
    key(&mut d, '*');
    key(&mut d, '/');
    assert!(colored(&d).contains(&("fn".into(), RED)));
    assert!(calls.get() - before <= 2 + 4, "{}", calls.get() - before);
    // clearing the highlighter drops the styles
    d.clear_highlighter(t);
    d.pump(&mut crate::CrudeText);
    assert!(!colored(&d).iter().any(|(_, c)| *c == RED));
}

#[test]
#[cfg(feature = "script")]
fn a_script_highlighter_runs_between_passes() {
    let (mut d, _t) = doc(&format!(
        "<style>{HL_CSS}</style><textarea id=t>let x = 1;\nfn y</textarea>"
    ));
    d.enable_script().unwrap();
    d.eval_script(
        "document.querySelector('#t').highlighter = (text, state) => {\
           const runs = [];\
           const i = text.indexOf('fn');\
           if (i >= 0) runs.push([i, i + 2, 'kw']);\
           return { runs, line: text.startsWith('let') ? 'h' : null, state: (state || 0) + 1 };\
         };",
    )
    .unwrap();
    d.pump(&mut crate::CrudeText);
    let shown = colored(&d);
    assert!(shown.contains(&("fn".into(), RED)), "{shown:?}");
    assert!(d.display_list().cmds().iter().any(
        |c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0xee, 0xee, 0xee))
    ));
    d.eval_script("document.querySelector('#t').highlighter = null;")
        .unwrap();
    d.pump(&mut crate::CrudeText);
    assert!(!colored(&d).iter().any(|(_, c)| *c == RED));
}

// --- marks and widgets (ADR-0141 section 6, section 7) -------------------------------

use crate::highlight::{Mark, Widget};

const MARK_CSS: &str = "textarea run.err{color:#ff0000}\
                        textarea inline.hint{color:#888888}\
                        textarea inline.fold{background-color:#dddddd}";

#[test]
fn run_background_stops_at_the_mark_and_keeps_the_syntax_color() {
    let (mut d, t) = doc("<style>textarea run.hit { background-color: #00ff00 }
                textarea run.kw { color: #ff0000 }</style>
         <textarea id=t>abKEYcd</textarea>");
    d.set_marks(t, "syntax", None, vec![Mark::style(2..5, "kw")]);
    d.set_marks(t, "search", None, vec![Mark::style(2..5, "hit")]);
    d.pump(&mut crate::CrudeText);
    let hits = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .filter_map(|c| match c {
                DrawCmd::FillRect { rect, color } if *color == Color::rgb(0, 255, 0) => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let rects = hits(&d);
    assert_eq!(rects.len(), 1);
    assert!((rects[0].x - 2. * 5.2).abs() < 0.1, "{rects:?}");
    assert!((rects[0].w - 3. * 5.2).abs() < 0.1, "{rects:?}");
    assert!(colored(&d).contains(&("KEY".into(), RED)));
    d.set_marks(t, "search", None, Vec::new());
    d.pump(&mut crate::CrudeText);
    assert!(hits(&d).is_empty());
}

#[test]
fn wrapped_run_backgrounds_paint_below_the_selection() {
    let (mut d, t) = doc("<style>textarea run.hit { background-color: #00ff00 }
                textarea::selection { background-color: #ff0000 }</style>
         <textarea id=t>123456789012345678901234567890</textarea>");
    d.set_marks(t, "search", None, vec![Mark::style(3..26, "hit")]);
    d.invoke(t, "setSelectionRange", &[Value::Int(7), Value::Int(10)]);
    d.pump(&mut crate::CrudeText);
    let mut hits = Vec::new();
    let mut selection = None;
    for (i, cmd) in d.display_list().cmds().iter().enumerate() {
        if let DrawCmd::FillRect { rect, color } = cmd {
            if *color == Color::rgb(0, 255, 0) {
                hits.push((i, *rect));
            } else if *color == RED {
                selection = Some(i);
            }
        }
    }
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert!(hits[0].1.y < hits[1].1.y);
    assert!((hits[0].1.w + hits[1].1.w - 23. * 5.2).abs() < 0.1);
    assert!(hits[1].0 < selection.expect("selection fill"));
}

#[test]
fn marks_set_for_an_older_version_land_where_the_text_moved() {
    let (mut d, t) = doc(&format!(
        "<style>{MARK_CSS}</style><textarea id=t>let x = 1;</textarea>"
    ));
    let v = d.textarea_version(t).unwrap();
    // the user types while the "compiler" looks at version v
    key(&mut d, 'a');
    key(&mut d, 'b');
    d.set_marks(
        t,
        "diag",
        Some(v),
        vec![Mark::style(4..5, "err").tip("unused")],
    );
    d.pump(&mut crate::CrudeText);
    assert!(
        colored(&d).contains(&("x".into(), RED)),
        "{:?}",
        colored(&d)
    );
    // the mark moves with later edits too
    key(&mut d, 'c');
    assert!(colored(&d).contains(&("x".into(), RED)));
    // deleting its text removes it
    key(&mut d, NamedKey::End);
    for _ in 0.."x = 1;".len() {
        key(&mut d, NamedKey::Backspace);
    }
    key(&mut d, 'y');
    assert!(
        !colored(&d).iter().any(|(_, c)| *c == RED),
        "{:?}",
        colored(&d)
    );
    // a version older than the history is refused (and diagnosed)
    d.set_marks(
        t,
        "diag",
        Some(v + 1_000_000),
        vec![Mark::style(0..1, "err")],
    );
    d.pump(&mut crate::CrudeText);
    assert!(!colored(&d).iter().any(|(_, c)| *c == RED));
    // clearing a layer
    d.set_marks(t, "diag", None, vec![Mark::style(0..1, "err")]);
    d.pump(&mut crate::CrudeText);
    assert!(colored(&d).iter().any(|(_, c)| *c == RED));
    d.clear_marks(t, "diag");
    d.pump(&mut crate::CrudeText);
    assert!(!colored(&d).iter().any(|(_, c)| *c == RED));
}

/// Text typed at a mark's edge joins it only on an inclusive side.
#[test]
fn typing_at_an_inclusive_mark_edge_extends_the_mark() {
    let red = |inclusive: (bool, bool)| {
        let (mut d, t) = doc(&format!(
            "<style>{MARK_CSS}</style><textarea id=t>ab cd</textarea>"
        ));
        let m = Mark::style(0..2, "err").inclusive(inclusive.0, inclusive.1);
        d.set_marks(t, "diag", None, vec![m]);
        d.pump(&mut crate::CrudeText);
        key(&mut d, NamedKey::Home);
        key(&mut d, 'x');
        key(&mut d, NamedKey::ArrowRight);
        key(&mut d, NamedKey::ArrowRight);
        key(&mut d, 'y');
        let red: String = colored(&d)
            .into_iter()
            .filter(|(_, c)| *c == RED)
            .map(|(s, _)| s)
            .collect();
        red
    };
    assert_eq!(red((false, false)), "ab");
    assert_eq!(red((true, false)), "xab");
    assert_eq!(red((false, true)), "aby");
    assert_eq!(red((true, true)), "xaby");
}

#[test]
fn an_inserted_widget_takes_room_but_no_text() {
    let (mut d, t) = doc(&format!(
        "<style>{MARK_CSS}</style><textarea id=t>let x = 1;</textarea>"
    ));
    d.set_marks(
        t,
        "hints",
        None,
        vec![Mark::insert(
            5,
            Widget::class("hint").text(": i32").tip("inferred"),
        )],
    );
    d.pump(&mut crate::CrudeText);
    let shown = colored(&d);
    assert!(
        shown.contains(&(": i32".into(), Color::rgb(0x88, 0x88, 0x88))),
        "{shown:?}"
    );
    assert_eq!(value(&mut d, t), "let x = 1;", "not in the value");
    // the text after it moved right by the widget's width
    let x_of = |d: &Document, s: &str| {
        d.display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                DrawCmd::Text { origin, run } if &*run.text == s => Some(origin.x),
                _ => None,
            })
            .unwrap()
    };
    let hint_x = x_of(&d, ": i32");
    let after = x_of(&d, " = 1;");
    assert!(after > hint_x + 4.0 * 5.2, "{hint_x} {after}");
    // its tip
    let b = d.box_of(t).unwrap();
    d.pointer_moved(Point::new(hint_x + 2.0, b.y + 5.0), Modifiers::default(), 0);
    assert_eq!(d.tooltip().map(|t| t.text).as_deref(), Some("inferred"));
}

#[test]
fn a_replaced_range_is_one_step_for_the_caret_and_backspace() {
    let (mut d, t) = doc(&format!(
        "<style>{MARK_CSS}</style><textarea id=t>if a {{ b(); c(); }} else</textarea>"
    ));
    // fold the block "{ b(); c(); }" (bytes 5..18)
    d.set_marks(
        t,
        "folds",
        None,
        vec![Mark::replace(5..18, Widget::class("fold").text("{…}"))],
    );
    d.pump(&mut crate::CrudeText);
    let shown: Vec<String> = colored(&d).into_iter().map(|(s, _)| s).collect();
    assert!(shown.contains(&"{…}".to_string()), "{shown:?}");
    assert!(!shown.iter().any(|s| s.contains("b();")), "{shown:?}");
    assert!(
        d.display_list().cmds().iter().any(
            |c| matches!(c, DrawCmd::FillRoundRect { color, .. } | DrawCmd::BackgroundRoundRect { color, .. } if *color == Color::rgb(0xdd, 0xdd, 0xdd))
        ),
        "the widget's background"
    );
    // ArrowRight steps over it
    for _ in 0..5 {
        key(&mut d, NamedKey::ArrowRight);
    }
    assert_eq!(sel(&mut d, t), (5.0, 5.0));
    key(&mut d, NamedKey::ArrowRight);
    assert_eq!(sel(&mut d, t), (18.0, 18.0));
    // Backspace after it deletes all of it
    key(&mut d, NamedKey::Backspace);
    assert_eq!(value(&mut d, t), "if a  else");
}

/// A colour swatch before every `#rgb`: a highlighter's own widget.
struct Swatches;
impl Highlighter for Swatches {
    type State = ();
    fn start(&self) {}
    fn line(&self, text: &str, _: &(), out: &mut LineStyle) {
        for (i, _) in text.match_indices('#') {
            out.widgets.push((i..i, Widget::class("swatch")));
        }
    }
}

#[test]
fn a_highlighter_inserts_widgets_and_script_ones_too() {
    let css = "textarea inline.swatch{width:8px;height:8px;background-color:#00ff00}";
    let (mut d, t) = doc(&format!(
        "<style>{css}</style><textarea id=t>a #f00 b #0f0</textarea>"
    ));
    d.set_highlighter(t, Swatches);
    d.pump(&mut crate::CrudeText);
    let green = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .filter(|c| {
                matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } | DrawCmd::FillRoundRect { color, .. } | DrawCmd::BackgroundRoundRect { color, .. }
                    if *color == Color::rgb(0, 0xff, 0))
            })
            .count()
    };
    assert_eq!(green(&d), 2);
    assert_eq!(value(&mut d, t), "a #f00 b #0f0");
    #[cfg(feature = "script")]
    {
        d.clear_highlighter(t);
        d.enable_script().unwrap();
        d.eval_script(
            "document.querySelector('#t').highlighter = (text) => ({\
               widgets: [[0, 0, 'swatch']] });",
        )
        .unwrap();
        d.pump(&mut crate::CrudeText);
        assert_eq!(green(&d), 1);
    }
}

/// ADR-0140: a real element in the text - placed where its line puts
/// it, hit and clicked as itself, hidden off screen, gone with its mark.
#[test]
fn an_element_widget_is_placed_in_its_line_and_takes_its_own_clicks() {
    let (mut d, t) = doc(
        "<style>button{padding:0;border:0;font-size:10px;line-height:10px}</style>\
         <textarea id=t>let x = 1;\nb\nc\nd\ne\nf</textarea><button id=b>Go</button>",
    );
    let b = d.query("#b").unwrap();
    d.set_marks(t, "w", None, vec![Mark::insert(5, Widget::element(b))]);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.dom().parent(b), Some(t), "adopted");
    let tb = d.box_of(t).unwrap();
    let bb = d.box_of(b).expect("placed");
    assert!((bb.x - (tb.x + 5.0 * 5.2)).abs() < 0.5, "{bb:?} in {tb:?}");
    assert!(bb.y >= tb.y && bb.bottom() <= tb.y + 10.5, "{bb:?}");
    // the text after it moved past it
    let after = d
        .display_list()
        .cmds()
        .iter()
        .find_map(|c| match c {
            DrawCmd::Text { origin, run } if &*run.text == " = 1;" => Some(origin.x),
            _ => None,
        })
        .unwrap();
    assert!(after >= bb.right() - 0.5, "{after} vs {bb:?}");
    // a click on it is its own: the caret stays put
    let clicks = Rc::new(Cell::new(0));
    let c2 = clicks.clone();
    d.on(b, EventKind::Click, move |_, _| c2.set(c2.get() + 1));
    let centre = Point::new(bb.x + bb.w / 2.0, bb.y + bb.h / 2.0);
    assert_eq!(d.hit_test(centre), Some(b));
    d.pointer_moved(centre, Modifiers::default(), 0);
    d.pointer_down(centre, MouseButton::Left, Modifiers::default());
    d.pointer_up(centre, MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(clicks.get(), 1);
    assert_eq!(sel(&mut d, t), (0.0, 0.0));
    // scrolled out of view: hidden
    d.set_focus(Some(t), true);
    key_with(&mut d, NamedKey::End, CTRL);
    assert!(d.box_of(b).is_none(), "{:?}", d.box_of(b));
    key_with(&mut d, NamedKey::Home, CTRL);
    assert!(d.box_of(b).is_some());
    // the mark gone, the element goes
    d.clear_marks(t, "w");
    d.pump(&mut crate::CrudeText);
    assert!(d.query("#b").is_none());
}

/// A placed widget takes its image's natural size once it loads, stays
/// hidden through a relayout while scrolled away, and an element taken
/// out of the document stops being placed.
#[test]
fn a_placed_widget_follows_its_image_relayouts_and_removal() {
    use rwg_resources::testing::StaticSchemeHandler;
    let rgba = image::RgbaImage::from_raw(20, 6, vec![255u8; 20 * 6 * 4]).unwrap();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let handler = StaticSchemeHandler::new(["app"]).with("app:///w.png", png, Some("image/png"));
    crate::host::register_scheme(handler);
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html(&format!(
        "<style>{CSS} span{{display:inline-block}} img{{display:block}}</style>             <textarea id=t>let x = 1;
b
c
d
e
f</textarea>             <span id=b><img src=app:///w.png></span>"
    ));
    d.pump(&mut crate::CrudeText);
    let t = d.query("#t").unwrap();
    let b = d.query("#b").unwrap();
    d.set_marks(t, "w", None, vec![Mark::insert(5, Widget::element(b))]);
    let sized = |d: &Document| d.box_of(b).is_some_and(|r| r.w == 20.0 && r.h == 6.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !sized(&d) && std::time::Instant::now() < deadline {
        d.pump(&mut crate::CrudeText);
        std::thread::yield_now();
    }
    assert!(sized(&d), "{:?}", d.box_of(b));
    // scrolled away, then a relayout: still hidden; scrolled back: shown
    d.set_focus(Some(t), true);
    key_with(&mut d, NamedKey::End, CTRL);
    assert!(d.box_of(b).is_none());
    d.set_viewport(Size::new(390.0, 300.0));
    d.pump(&mut crate::CrudeText);
    assert!(d.box_of(b).is_none());
    key_with(&mut d, NamedKey::Home, CTRL);
    assert!(sized(&d), "{:?}", d.box_of(b));
    // the element taken out of the document: the text carries on
    d.set_inner_html(b, "");
    d.pump(&mut crate::CrudeText);
    d.set_inner_html(t, "");
    d.set_viewport(Size::new(400.0, 300.0));
    d.pump(&mut crate::CrudeText);
    assert!(d.query("#b").is_none());
    key(&mut d, 'z');
    assert!(value(&mut d, t).starts_with('z'), "{}", value(&mut d, t));
}

#[test]
#[cfg(feature = "script")]
fn a_jsx_widget_is_mounted_and_placed() {
    let (mut d, t) = doc("<style>.c{color:#ff0000}</style><textarea id=t>ab cd</textarea>");
    d.enable_script().unwrap();
    d.eval_script(
        "const t = document.querySelector('#t');\
         t.setMarks('w', t.version, [{ at: 2, widget: <b id=\"jx\" class=\"c\">hi</b> }]);",
    )
    .unwrap();
    d.pump(&mut crate::CrudeText);
    let jx = d.query("#jx").expect("mounted");
    assert_eq!(
        d.computed_style(jx).map(|s| s.color),
        Some(Color::rgb(0xff, 0, 0)),
        "styled once adopted"
    );
    assert!(
        colored(&d).contains(&("hi".into(), Color::rgb(0xff, 0, 0))),
        "{:?}",
        colored(&d)
    );
    let w = d.dom().parent(jx).unwrap();
    assert_eq!(
        d.dom().parent(w),
        Some(t),
        "inside its <rwg-widget>, adopted"
    );
    let tb = d.box_of(t).unwrap();
    let wb = d.box_of(w).expect("placed");
    assert!((wb.x - (tb.x + 2.0 * 5.2)).abs() < 0.5, "{wb:?}");
    // its content is laid out and drawn (an inline `<b>` has no box of
    // its own: its text is the wrapper's line)
    assert!(texts(&d).contains(&"hi".to_string()), "{:?}", texts(&d));
}

// --- folding and the gutter (ADR-0141 stage 7) ---------------------------

/// Each drawn text with its origin.
fn placed_texts(d: &Document) -> Vec<(String, Point)> {
    d.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, origin } => Some((run.text.to_string(), *origin)),
            _ => None,
        })
        .collect()
}

#[test]
fn placed_element_starts_after_the_number_and_fold_columns() {
    let (mut d, t) = doc("<style>textarea gutter{display:block}</style>\
         <textarea id=t>alpha\nbeta</textarea><button id=b>Go</button>");
    let b = d.query("#b").unwrap();
    d.set_marks(
        t,
        "g",
        None,
        vec![
            Mark::fold_marker(0, false),
            Mark::insert(0, Widget::element(b)),
        ],
    );
    d.pump(&mut crate::CrudeText);
    let x = placed_texts(&d)
        .into_iter()
        .find(|(s, _)| s == "beta")
        .unwrap()
        .1
        .x;
    assert!((d.box_of(b).unwrap().x - x).abs() < 0.5);
}

#[test]
fn gutter_markers_follow_lines_across_edits_and_scroll() {
    let (mut d, t) = doc("<style>textarea gutter{display:block}\
         textarea gutter expander.expanded{content:'v';width:17px}\
         textarea gutter expander.collapsed{content:'>';width:20px}</style>\
         <textarea id=t>alpha\nbeta\nc\nd\ne\nf\ng\nend</textarea>");
    let pos = |d: &Document, name: &str| {
        placed_texts(d)
            .into_iter()
            .find(|(s, _)| s == name)
            .map(|p| p.1)
    };
    let x = pos(&d, "alpha").unwrap().x;
    d.set_marks(
        t,
        "g",
        None,
        vec![
            Mark::fold_marker(6, false),
            Mark::fold_marker(7, true),
            Mark::fold_marker(17, true),
        ],
    );
    d.pump(&mut crate::CrudeText);
    let glyph = pos(&d, "v").unwrap();
    assert!(pos(&d, ">").is_none());
    assert_eq!(pos(&d, "alpha").unwrap().x, x + 20.);
    assert!(glyph.x > pos(&d, "2").unwrap().x && glyph.x < pos(&d, "beta").unwrap().x);
    assert!((glyph.y - pos(&d, "beta").unwrap().y).abs() < 0.1);
    d.text_input("x\n");
    d.pump(&mut crate::CrudeText);
    assert!((pos(&d, "v").unwrap().y - pos(&d, "beta").unwrap().y).abs() < 0.1);
    key_with(&mut d, NamedKey::End, CTRL);
    assert!(pos(&d, "v").is_none());
    assert!(pos(&d, ">").is_some());
    d.clear_marks(t, "g");
    d.pump(&mut crate::CrudeText);
    assert!(pos(&d, ">").is_none());
    assert_eq!(pos(&d, "end").unwrap().x, x);
}

#[test]
fn gutter_click_requests_a_toggle_without_selecting_text() {
    use crate::events::EventData;
    let (mut d, t) = doc("<style>textarea gutter{display:block}</style>\
         <textarea id=t readonly>ab\u{1f600}\nsecond\nthird</textarea>");
    d.set_marks(t, "g", None, vec![Mark::fold_marker(7, true)]);
    d.pump(&mut crate::CrudeText);
    let glyph = placed_texts(&d)
        .into_iter()
        .find(|(s, _)| s == "+")
        .unwrap()
        .1;
    let p = Point::new(glyph.x + 2., glyph.y + 4.);
    let count = Rc::new(Cell::new(0));
    let calls = count.clone();
    d.on(t, crate::EventType::parse("foldtoggle"), move |_, event| {
        assert!(matches!(&event.data, EventData::Custom(detail)
            if detail == r#"{"at":5,"folded":false}"#));
        calls.set(calls.get() + 1);
    });
    d.pointer_moved(p, Modifiers::default(), 0);
    assert_eq!(d.cursor(), crate::CursorIcon::Pointer);
    for (dy, expected) in [(10., 0), (0., 1)] {
        d.pointer_down(p, MouseButton::Left, Default::default());
        d.pump(&mut crate::CrudeText);
        d.pointer_up(
            Point::new(p.x, p.y + dy),
            MouseButton::Left,
            Default::default(),
        );
        d.pump(&mut crate::CrudeText);
        assert_eq!(count.get(), expected);
        assert_eq!(sel(&mut d, t), (0., 0.));
    }
}

#[test]
fn a_fold_hides_its_lines_behind_one_widget() {
    let css = "textarea gutter{display:block;padding:0 3px;color:#777777;\
               background-color:#eeeeee}";
    let (mut d, t) = doc(&format!(
        "<style>{css}</style><textarea id=t>fn a() {{\n  x;\n  y;\n}}\nz</textarea>"
    ));
    let shown = placed_texts(&d);
    let num = |s: &str| shown.iter().find(|(t, _)| t == s).map(|(_, p)| *p);
    // the gutter: numbers, the text to their right
    let one = num("1").expect("line numbers");
    let fn_x = num("fn a() {").unwrap().x;
    assert!(fn_x > one.x + 4.0, "{one:?} {fn_x}");
    assert!(d.display_list().cmds().iter().any(
        |c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == Color::rgb(0xee, 0xee, 0xee))
    ));

    // fold "{ ... }" over lines 0..=3 (bytes 7..20)
    d.set_marks(
        t,
        "folds",
        None,
        vec![Mark::replace(7..20, Widget::class("fold").text("{…}"))],
    );
    d.pump(&mut crate::CrudeText);
    let shown = placed_texts(&d);
    let texts: Vec<&str> = shown.iter().map(|(t, _)| t.as_str()).collect();
    assert!(texts.contains(&"{…}"), "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("x;")), "{texts:?}");
    // "z" is the next row, numbered 5
    let z = shown.iter().find(|(t, _)| t == "z").unwrap().1;
    let five = shown.iter().find(|(t, _)| t == "5").unwrap().1;
    assert!(
        (z.y - five.y).abs() < 0.5 && z.y < shown[0].1.y + 15.0,
        "{shown:?}"
    );
    assert!(!texts.contains(&"2"), "{texts:?}");
    // Up from "z" lands on the fold's line
    key_with(&mut d, NamedKey::End, CTRL);
    key(&mut d, NamedKey::ArrowUp);
    let (a, _) = sel(&mut d, t);
    assert!(a <= 7.0, "{a}");
    // Backspace right after the fold takes it whole
    key(&mut d, NamedKey::End);
    assert_eq!(sel(&mut d, t), (20.0, 20.0));
    key(&mut d, NamedKey::Backspace);
    assert_eq!(value(&mut d, t), "fn a() \nz");
    let texts: Vec<String> = placed_texts(&d).into_iter().map(|(t, _)| t).collect();
    assert!(texts.contains(&"2".to_string()), "unfolded: {texts:?}");
}

#[test]
fn the_caret_blinks() {
    let (mut d, t) = doc("<textarea id=t>abc</textarea>");
    let has_caret = |d: &Document| {
        d.display_list().cmds().iter().any(|c| {
            matches!(c,
            DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if rect.w < 2.5 && rect.h > 4.0)
        })
    };
    d.set_focus(Some(t), true);
    d.pump(&mut crate::CrudeText);
    assert!(has_caret(&d), "shown on focus");
    assert!(d.blink_caret(), "a focused textarea blinks");
    d.pump(&mut crate::CrudeText);
    assert!(!has_caret(&d), "hidden on the off phase");
    d.blink_caret();
    d.pump(&mut crate::CrudeText);
    assert!(has_caret(&d), "back on the next phase");
    // typing shows it at once
    d.blink_caret();
    d.pump(&mut crate::CrudeText);
    key(&mut d, NamedKey::End);
    assert!(has_caret(&d), "solid after a key");
}

#[test]
fn caret_blinking_comes_from_css() {
    let css = "<style>#t{caret-blink-time:200ms} #m{caret-animation:manual}\
               #z{caret-blink-time:0s}</style>";
    let (mut d, t) = doc(&format!(
        "{css}<textarea id=t>abc</textarea><textarea id=m>x</textarea>\
         <textarea id=z>y</textarea><textarea id=a>q</textarea>"
    ));
    let b = d.caret_blink().expect("a focused field blinks");
    assert_eq!(b.interval.as_millis(), 200);
    // a key restarts the interval; a blink doesn't
    key(&mut d, NamedKey::End);
    let b2 = d.caret_blink().unwrap();
    assert_ne!(b, b2);
    assert_eq!(b2.interval, b.interval);
    assert!(d.blink_caret());
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.caret_blink(), Some(b2));
    assert!(caret_fill(&d).is_none(), "off");
    // turned manual while off: the caret is on, and stays on
    d.set_attribute(t, "style", "caret-animation:manual");
    d.pump(&mut crate::CrudeText);
    assert!(caret_fill(&d).is_some());
    assert_eq!(d.caret_blink(), None);
    assert!(!d.blink_caret());

    // manual, a zero time: no blinking
    for id in ["#m", "#z"] {
        d.set_focus(d.query(id), false);
        d.pump(&mut crate::CrudeText);
        assert_eq!(d.caret_blink(), None, "{id}");
    }
    // auto: the system's, 530 ms until the host says otherwise
    d.set_focus(d.query("#a"), false);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.caret_blink().unwrap().interval.as_millis(), 530);
    assert!(d.set_system_caret_blink(Some(std::time::Duration::from_millis(300))));
    assert_eq!(d.caret_blink().unwrap().interval.as_millis(), 300);
    assert!(d.set_system_caret_blink(None));
    assert_eq!(d.caret_blink(), None);
    assert!(!d.set_system_caret_blink(None));
}

/// The caret's rect and colour: the last fill no wider than a few
/// characters and at most a row high, drawn after the text.
fn caret_fill(d: &Document) -> Option<(rwg_geom::Rect, Color)> {
    d.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRect { rect, color, .. } | DrawCmd::BackgroundRect { rect, color, .. }
                if rect.w < 8.0 && rect.h <= 10.0 =>
            {
                Some((*rect, *color))
            }
            _ => None,
        })
        .next_back()
}

/// The colour of the first text drawn after the caret's fill: the
/// characters under a block caret.
fn after_caret_text(d: &Document) -> Option<Color> {
    let cmds = d.display_list().cmds();
    let at = cmds.iter().rposition(
        |c| matches!(c, DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. } if rect.w < 8.0 && rect.h <= 10.0),
    )?;
    cmds[at..].iter().find_map(|c| match c {
        DrawCmd::Text { run, .. } => Some(run.color),
        DrawCmd::Glyphs { color, .. } => Some(*color),
        _ => None,
    })
}

/// A selecting drag held below the field keeps scrolling and extending
/// the selection, frame after frame, with the pointer still; it asks
/// for frames only while it does (ADR-0149).
#[test]
fn a_drag_held_past_the_edge_keeps_scrolling() {
    let text: String = (0..40).map(|i| format!("line {i}\n")).collect();
    let (mut d, t) = doc(&format!("<textarea id=t>{text}</textarea>"));
    d.set_animation_time(0.0);
    let b = d.box_of(t).unwrap();
    let start = Point::new(b.x + 2.0, b.y + 5.0);
    d.pointer_moved(start, Modifiers::default(), 1);
    d.pointer_down(start, MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    // out below the field, then held there
    let below = Point::new(b.x + 2.0, b.bottom() + 30.0);
    d.pointer_moved(below, Modifiers::default(), 1);
    d.pump(&mut crate::CrudeText);
    let first = sel(&mut d, t).1;
    assert!(d.animating(), "a held drag wants frames");
    let mut ends = vec![first];
    for i in 1..=5 {
        d.set_animation_time(100.0 * i as f64);
        d.pump(&mut crate::CrudeText);
        ends.push(sel(&mut d, t).1);
    }
    assert!(ends.windows(2).all(|w| w[1] > w[0]), "{ends:?}");
    assert_eq!(sel(&mut d, t).0, 0.0, "the anchor stays");
    // back inside: no more scrolling, no more frames
    let inside = Point::new(b.x + 2.0, b.y + 15.0);
    d.pointer_moved(inside, Modifiers::default(), 1);
    d.set_animation_time(700.0);
    d.pump(&mut crate::CrudeText);
    d.set_animation_time(800.0);
    d.pump(&mut crate::CrudeText);
    assert!(!d.animating());
    // and a release ends it
    d.pointer_moved(below, Modifiers::default(), 1);
    d.pump(&mut crate::CrudeText);
    assert!(d.animating());
    d.pointer_up(below, MouseButton::Left, Modifiers::default());
    d.set_animation_time(900.0);
    d.pump(&mut crate::CrudeText);
    assert!(!d.animating());
}

/// ADR-0158: with `tab-key: insert`, Tab types a tab and keeps focus;
/// Shift+Tab and Ctrl+Tab still move it; by default Tab moves it. A
/// typed line break is an undo step of its own.
#[test]
fn tab_key_insert_types_a_tab_and_a_line_break_is_its_own_undo_step() {
    let html = "<style>textarea{tab-key:insert}</style>\
                <textarea id=t>ab</textarea><input id=next>";
    let (mut d, t) = doc(html);
    let next = d.query("#next").unwrap();
    key_with(&mut d, NamedKey::End, CTRL);
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "ab\t");
    assert_eq!(d.focused(), Some(t), "focus stays");
    // Shift+Tab outdents, here nothing: the focus stays all the same
    key_with(&mut d, NamedKey::Home, CTRL);
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "ab\t");
    assert_eq!(d.focused(), Some(t), "Shift+Tab keeps focus");
    // Ctrl+Tab is the page's: by default it moves focus
    key_with(&mut d, NamedKey::Tab, CTRL);
    assert_eq!(d.focused(), Some(next), "Ctrl+Tab moves on");
    // by default Tab moves focus
    let (mut d, t) = doc("<textarea id=t>ab</textarea><input id=next>");
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "ab");
    assert_ne!(d.focused(), Some(t));

    // a line break between two typed runs: three undo steps
    let (mut d, t) = doc("<textarea id=t></textarea>");
    for k in [
        Key::char('a'),
        Key::char('b'),
        Key::from(NamedKey::Enter),
        Key::char('c'),
        Key::char('d'),
    ] {
        key(&mut d, k);
    }
    assert_eq!(value(&mut d, t), "ab\ncd");
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "ab\n");
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "ab");
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "");
}

/// `tab-key: insert` (ADR-0158): Tab indents every line a selection spans,
/// Shift+Tab outdents them (or the caret's line); one undo step each.
#[test]
fn tab_key_insert_indents_and_outdents_the_selected_lines() {
    let html = "<style>textarea{tab-key:insert;tab-size:4}</style>\
                <textarea id=t>ab\n\ncd\n  ef\ngh</textarea>";
    let (mut d, t) = doc(html);
    let types = std::rc::Rc::new(std::cell::RefCell::new(Vec::<&str>::new()));
    let log = types.clone();
    d.on(t, EventKind::BeforeInput, move |_, e| {
        log.borrow_mut()
            .extend(e.input().map(|i| i.input_type.as_str()))
    });
    // from inside "ab" to the start of "gh": four lines, not "gh"
    d.invoke(
        t,
        "setSelectionRange",
        &[Value::Float(1.0), Value::Float(12.0)],
    );
    key(&mut d, NamedKey::Tab);
    // the empty line stays empty
    assert_eq!(value(&mut d, t), "\tab\n\n\tcd\n\t  ef\ngh");
    assert_eq!(
        sel(&mut d, t),
        (2.0, 15.0),
        "the selection moved with its text"
    );
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "ab\n\ncd\n  ef\ngh");
    assert_eq!(sel(&mut d, t), (1.0, 12.0));
    // less than a tab-size of spaces: all of them; lines without: nothing
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "ab\n\ncd\nef\ngh");
    assert_eq!(d.focused(), Some(t));
    assert_eq!(
        *types.borrow(),
        ["formatIndent", "formatOutdent", "formatOutdent"]
    );
    // one undo step each
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "ab\n\ncd\n  ef\ngh");
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "\tab\n\n\tcd\n\t  ef\ngh");

    // the caret's line: a tab off, else a tab-size of spaces
    let html = "<style>textarea{tab-key:insert;tab-size:4}</style>\
                <textarea id=t>\t      x</textarea>";
    let (mut d, t) = doc(html);
    key_with(&mut d, NamedKey::End, CTRL);
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "      x");
    assert_eq!(sel(&mut d, t), (7.0, 7.0));
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "  x");
    // a cancelled `beforeinput` keeps the text
    d.on(t, EventKind::BeforeInput, |_, e| e.prevent_default());
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "  x");
}

/// `tab-key: spaces` (ADR-0158): Tab types spaces up to the next tab
/// stop; an indent is `tab-size` spaces.
#[test]
fn tab_key_spaces_fills_to_the_next_tab_stop() {
    let html = "<style>textarea{tab-key:spaces;tab-size:4}</style>\
                <textarea id=t>ab</textarea>";
    let (mut d, t) = doc(html);
    key_with(&mut d, NamedKey::End, CTRL);
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "ab  ");
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "ab      ");
    assert_eq!(d.focused(), Some(t));
    // a tab before the caret reaches its stop: "\tx" is 5 columns
    let html = "<style>textarea{tab-key:spaces;tab-size:4}</style>\
                <textarea id=t>\tx</textarea>";
    let (mut d, t) = doc(html);
    key_with(&mut d, NamedKey::End, CTRL);
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "\tx   ");
    // lines indent and outdent by tab-size spaces
    let html = "<style>textarea{tab-key:spaces;tab-size:4}</style>\
                <textarea id=t>a\nb</textarea>";
    let (mut d, t) = doc(html);
    key_with(&mut d, 'a', CTRL);
    key(&mut d, NamedKey::Tab);
    assert_eq!(value(&mut d, t), "    a\n    b");
    key_with(&mut d, NamedKey::Tab, SHIFT);
    assert_eq!(value(&mut d, t), "a\nb");

    // undo and redo replay a step's per-line replacements; the line index
    // (bytes and UTF-16) follows them
    let html = "<style>textarea{tab-key:spaces;tab-size:4}</style>\
                <textarea id=t>\u{1F600}a\nb\nc</textarea>";
    let (mut d, t) = doc(html);
    key_with(&mut d, 'a', CTRL);
    key(&mut d, NamedKey::Tab);
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "\u{1F600}a\nb\nc");
    key_with(&mut d, 'y', CTRL);
    assert_eq!(value(&mut d, t), "    \u{1F600}a\n    b\n    c");
    assert_eq!(
        texts(&d),
        ["    \u{1F600}a", "    b", "    c"],
        "each line laid out from its own text"
    );
    key_with(&mut d, NamedKey::End, CTRL);
    assert_eq!(sel(&mut d, t), (19.0, 19.0), "UTF-16 offsets");
}

/// `input` on every edit, `change` on blur after one (ADR-0157); Enter
/// is a line break, not a commit, and a value set from script isn't
/// reported.
#[test]
fn change_fires_on_blur_after_an_edit() {
    let (mut d, t) = doc("<textarea id=t>ab</textarea>");
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    for ev in [EventKind::Input, EventKind::Change] {
        let l = log.clone();
        d.on(t, ev, move |_, e| {
            l.borrow_mut().push(e.type_().to_string())
        });
    }
    let take =
        |log: &std::rc::Rc<std::cell::RefCell<Vec<String>>>| std::mem::take(&mut *log.borrow_mut());
    key(&mut d, 'x');
    key(&mut d, NamedKey::Enter);
    assert_eq!(take(&log), ["input", "input"]);
    d.set_focus(None, false);
    assert_eq!(take(&log), ["change"]);
    d.set_focus(Some(t), true);
    d.set_focus(None, false);
    assert!(take(&log).is_empty(), "no edit, no change");
    d.set_focus(Some(t), true);
    key(&mut d, 'y');
    d.invoke(t, "setValue", &[Value::from("set")]);
    d.set_focus(None, false);
    assert_eq!(take(&log), ["input"], "a script's value isn't reported");
}

/// Tabs reach `tab-size` stops (ADR-0148): the caret steps over a tab
/// in one move, to the stop; a click lands on the tab's nearer edge.
#[test]
fn tabs_reach_tab_stops_and_the_caret_follows() {
    let (mut d, t) = doc("<style>textarea{tab-size:4}</style><textarea id=t>a\tb</textarea>");
    key_with(&mut d, NamedKey::Home, CTRL);
    key(&mut d, NamedKey::ArrowRight);
    let x1 = caret_fill(&d).unwrap().0.x;
    key(&mut d, NamedKey::ArrowRight);
    assert_eq!(sel(&mut d, t), (2.0, 2.0));
    let x2 = caret_fill(&d).unwrap().0.x;
    // "a" is 5.2 wide; the stop is at 4 spaces = 20.8
    assert!((x2 - x1 - (20.8 - 5.2)).abs() < 0.3, "{x1} {x2}");
    let b = d.box_of(t).unwrap();
    let click = |d: &mut Document, x: f32| {
        let p = Point::new(b.x + x, b.y + 5.0);
        d.pointer_moved(p, Modifiers::default(), 0);
        d.pointer_down(p, MouseButton::Left, Modifiers::default());
        d.pointer_up(p, MouseButton::Left, Modifiers::default());
        d.pump(&mut crate::CrudeText);
    };
    // (far enough apart not to count as double clicks)
    click(&mut d, 22.0);
    assert_eq!(sel(&mut d, t), (2.0, 2.0), "before b");
    click(&mut d, 8.0);
    assert_eq!(sel(&mut d, t), (1.0, 1.0), "the tab's near edge");
    click(&mut d, 18.0);
    assert_eq!(sel(&mut d, t), (2.0, 2.0), "its far edge");
}

/// A line with no spaces wider than the field is cut into rows
/// (`overflow-wrap: break-word` in the UA sheet, ADR-0147); Home / End
/// and the caret follow the rows.
#[test]
fn a_long_word_wraps_into_rows() {
    let (mut d, t) = doc("<textarea id=t>abcdefghijklmnopqrstuvwxyz0123</textarea>");
    let shown = texts(&d);
    assert!(
        shown.contains(&"abcdefghijklmnopqrst".to_string())
            && shown.contains(&"uvwxyz0123".to_string()),
        "{shown:?}"
    );
    key_with(&mut d, NamedKey::Home, CTRL);
    key(&mut d, NamedKey::End);
    assert_eq!(sel(&mut d, t), (20.0, 20.0), "the end of the first row");
    key(&mut d, NamedKey::ArrowDown);
    key(&mut d, NamedKey::End);
    assert_eq!(sel(&mut d, t), (30.0, 30.0));
    // `overflow-wrap: normal` keeps it whole
    let (d, _) = doc("<style>textarea{overflow-wrap:normal}</style>\
         <textarea id=t>abcdefghijklmnopqrstuvwxyz0123</textarea>");
    assert!(texts(&d).contains(&"abcdefghijklmnopqrstuvwxyz0123".to_string()));
}

#[test]
fn caret_foreground_draws_the_covered_character() {
    let blocked = |css: &str| {
        let (mut d, _) = doc(&format!(
            "<style>textarea{{caret-shape:block;color:#102030;{css}}}</style>\
             <textarea id=t>abc</textarea>"
        ));
        key_with(&mut d, NamedKey::Home, CTRL);
        after_caret_text(&d)
    };
    // explicit
    assert_eq!(
        blocked("caret-foreground:#00ff00"),
        Some(Color::rgb(0, 0xff, 0))
    );
    // auto on a transparent field: what stands out on the caret
    assert_eq!(
        blocked("background-color:transparent"),
        Some(Color::rgb(0xff, 0xff, 0xff))
    );
    assert_eq!(
        blocked("background-color:transparent;caret-color:#ffff00"),
        Some(Color::rgb(0, 0, 0))
    );
    // a block half there: half way back to the text's colour
    let half = blocked("caret-foreground:#ffffff;caret-color:rgba(0,0,0,0.5)").unwrap();
    assert!((120..=140).contains(&half.r), "{half:?}");
    // a fully transparent block or an underscore covers nothing
    assert_eq!(blocked("caret-color:transparent"), None);
    assert_eq!(blocked("caret-shape:underscore"), None);
}

#[test]
fn insert_switches_to_overwriting_and_back() {
    let (mut d, t) = doc("<textarea id=t>abc\nde</textarea>");
    key_with(&mut d, NamedKey::Home, CTRL);
    let (bar, _) = caret_fill(&d).unwrap();
    assert!(bar.w <= 1.0, "{bar:?}");

    key(&mut d, NamedKey::Insert);
    assert!(d.dom().has_state(t, StateKind::Overwrite));
    // a block over "a" in the text colour; the text under it drawn
    // again in the field's background (ADR-0146)
    let (block, color) = caret_fill(&d).unwrap();
    assert!((block.w - 5.2).abs() < 0.3, "{block:?}");
    let cs = d.computed_style(t).unwrap();
    assert_eq!(color, cs.color);
    assert_eq!(
        after_caret_text(&d),
        Some(cs.background_color.with_alpha(255))
    );

    // typed keys replace, up to the line's end, then insert
    for k in ['x', 'y', 'z', 'w'] {
        key(&mut d, k);
    }
    assert_eq!(value(&mut d, t), "xyzw\nde");
    // at the end of the line the block is a space wide
    let (end, _) = caret_fill(&d).unwrap();
    assert!(end.w > 1.0, "{end:?}");
    // Enter inserts a line
    key(&mut d, NamedKey::Enter);
    assert_eq!(value(&mut d, t), "xyzw\n\nde");
    // the line break is a step of its own (ADR-0158), the overwritten
    // run another
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "xyzw\nde");
    key_with(&mut d, 'z', CTRL);
    assert_eq!(value(&mut d, t), "abc\nde");

    key(&mut d, NamedKey::Insert);
    assert!(!d.dom().has_state(t, StateKind::Overwrite));
    key(&mut d, 'q');
    assert_eq!(value(&mut d, t), "qabc\nde");
    assert!(caret_fill(&d).unwrap().0.w <= 1.0);
}

/// Focused before its behavior attached (a host's `set_focus` right
/// after loading): no `focus` event reaches it, the caret shows anyway.
#[test]
fn focused_before_attaching_shows_the_caret() {
    let mut d = Document::new();
    d.set_viewport(Size::new(400.0, 300.0));
    d.load_html(&format!(
        "<style>{CSS}</style><textarea id=t>abc</textarea>"
    ));
    let t = d.query("#t").unwrap();
    d.set_focus(Some(t), false);
    d.pump(&mut crate::CrudeText);
    assert!(caret_fill(&d).is_some_and(|(r, _)| r.w <= 1.0));
}

#[test]
fn caret_shape_and_color_come_from_css() {
    let css = "<style>textarea{caret-color:#00ff00}\
               textarea:overwrite{caret-shape:underscore;caret-color:#ff0000}</style>";
    let (mut d, t) = doc(&format!("{css}<textarea id=t>abc</textarea>"));
    key_with(&mut d, NamedKey::Home, CTRL);
    let (bar, color) = caret_fill(&d).unwrap();
    assert!(bar.w <= 1.0);
    assert_eq!(color, Color::rgb(0, 0xff, 0));
    // `:overwrite` set from outside restyles the caret too
    d.set_state(t, StateKind::Overwrite, true);
    d.pump(&mut crate::CrudeText);
    let (under, color) = caret_fill(&d).unwrap();
    assert_eq!(color, Color::rgb(0xff, 0, 0));
    assert!(under.h <= 2.0 && under.w > 4.0, "{under:?}");
    // and typing overwrites
    key(&mut d, 'x');
    assert_eq!(value(&mut d, t), "xbc");
    // an explicit shape holds in either mode
    let (mut d, _) = doc("<style>textarea{caret-shape:block}</style><textarea id=t>abc</textarea>");
    key_with(&mut d, NamedKey::Home, CTRL);
    assert!(caret_fill(&d).unwrap().0.w > 4.0);
}

#[test]
#[cfg(feature = "script")]
fn script_reads_and_sets_overwrite() {
    let (mut d, t) = doc("<textarea id=t>abc</textarea>");
    d.enable_script().unwrap();
    d.eval_script("document.querySelector('#t').overwrite = true")
        .unwrap();
    d.pump(&mut crate::CrudeText);
    assert!(d.overwrite(t));
    key_with(&mut d, NamedKey::Home, CTRL);
    key(&mut d, 'x');
    assert_eq!(value(&mut d, t), "xbc");
    d.set_overwrite(t, false);
    let got = d
        .eval_script("document.querySelector('#t').overwrite")
        .unwrap();
    assert_eq!(got, "false");
}

#[test]
fn a_gutter_margin_parts_it_from_the_text() {
    let gutter = "textarea gutter{display:block;padding:0 3px;\
                  border-right:1px solid #ff0000}";
    let text_x = |extra: &str| {
        let (d, _) = doc(&format!(
            "<style>{gutter} textarea gutter{{{extra}}}</style><textarea id=t>abc</textarea>"
        ));
        let x = placed_texts(&d)
            .into_iter()
            .find(|(t, _)| t == "abc")
            .unwrap()
            .1
            .x;
        let border = d.display_list().cmds().iter().find_map(|c| match c {
            DrawCmd::FillRect { rect, color, .. } | DrawCmd::BackgroundRect { rect, color, .. }
                if *color == Color::rgb(0xff, 0, 0) =>
            {
                Some(rect.x + rect.w)
            }
            _ => None,
        });
        (x, border.expect("the gutter's border"))
    };
    let (x0, b0) = text_x("");
    let (x1, b1) = text_x("margin-right:6px");
    // the border stays where it was; the text moves by the margin
    assert!((b1 - b0).abs() < 0.01, "{b0} {b1}");
    assert!((x1 - x0 - 6.0).abs() < 0.01, "{x0} {x1}");
    assert!(x1 >= b1 + 6.0, "{x1} {b1}");
}

#[test]
#[cfg(feature = "script")]
fn script_sets_marks_in_utf16_units_for_a_version() {
    let (mut d, _t) = doc(&format!(
        "<style>{MARK_CSS}</style><textarea id=t>\u{e9}t\u{e9} x</textarea>"
    ));
    d.enable_script().unwrap();
    d.eval_script(
        "const t = document.querySelector('#t');\
         globalThis.v = t.version;\
         t.setRangeText('\u{1F600}', 0, 0);\
         t.setMarks('m', globalThis.v, [{ from: 4, to: 5, class: 'err' }]);",
    )
    .unwrap();
    d.pump(&mut crate::CrudeText);
    assert!(
        colored(&d).contains(&("x".into(), RED)),
        "{:?}",
        colored(&d)
    );
}

/// ADR-0202 stage 3: a right-to-left textarea lays each line out from the
/// right, its words in visual order; the caret at a line's start is at
/// its right edge, and the right arrow goes back towards the start; a
/// click on a Hebrew letter lands beside it.
#[cfg(feature = "rtl")]
#[test]
fn a_right_to_left_textarea_runs_from_the_right() {
    let (mut d, t) = doc("<textarea id=t dir=rtl>\u{05D0}\u{05D1} \u{05D2}\u{05D3}</textarea>");
    // the words: the first is the rightmost
    let frags: Vec<(String, f32)> = d
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { run, origin } => Some((run.text.to_string(), origin.x)),
            _ => None,
        })
        .collect();
    let x_of = |w: &str| {
        frags
            .iter()
            .find(|f| f.0.trim() == w)
            .map(|f| f.1)
            .unwrap_or_else(|| panic!("{w:?} in {frags:?}"))
    };
    assert!(
        x_of("\u{05D0}\u{05D1}") > x_of("\u{05D2}\u{05D3}"),
        "{frags:?}"
    );

    let caret_x = |d: &Document| -> f32 {
        d.display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. }
                    if (rect.w - 1.0).abs() < 0.01 =>
                {
                    Some(rect.x)
                }
                _ => None,
            })
            .expect("a caret")
    };
    key_with(
        &mut d,
        NamedKey::Home,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    let start = caret_x(&d);
    assert!(start > 100.0, "the start is the right edge: {start}");
    // the left arrow moves on (left), the right one back
    key(&mut d, NamedKey::ArrowLeft);
    // (selection offsets are UTF-16 units, as in JavaScript)
    assert_eq!(sel(&mut d, t), (1.0, 1.0));
    let one = caret_x(&d);
    assert!(one < start - 4.0, "{start} -> {one}");
    key(&mut d, NamedKey::ArrowRight);
    assert_eq!(sel(&mut d, t), (0.0, 0.0));

    // a click on the first letter's left half: after it
    let x = start - 5.2 + 1.0;
    d.pointer_down(Point::new(x, 5.0), MouseButton::Left, Modifiers::default());
    d.pointer_up(Point::new(x, 5.0), MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_eq!(sel(&mut d, t), (1.0, 1.0));
}

/// A right-to-left textarea's scrollbar is on its left (ADR-0202), the
/// text after it; pressing the track below the thumb pages down.
#[cfg(feature = "rtl")]
#[test]
fn a_right_to_left_textarea_has_its_bar_on_the_left() {
    let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
    let (mut d, t) = doc(&format!("<textarea id=t dir=rtl>{text}</textarea>"));
    // the bar appears, then the text moves over for it
    d.pump(&mut crate::CrudeText);
    let b = d.box_of(t).unwrap();
    let thumb = d
        .display_list()
        .cmds()
        .iter()
        .find_map(|c| match c {
            DrawCmd::FillRoundRect { rect, .. } | DrawCmd::BackgroundRoundRect { rect, .. }
                if rect.w <= 8.0 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("a thumb");
    assert!(
        thumb.right() <= b.x + 8.0,
        "on the left: {thumb:?} in {b:?}"
    );
    let leftmost_text = d
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::Text { origin, .. } => Some(origin.x),
            _ => None,
        })
        .fold(f32::INFINITY, f32::min);
    assert!(
        leftmost_text >= b.x + 8.0,
        "the text after it: {leftmost_text}"
    );

    let first = texts(&d)[0].clone();
    let p = Point::new(b.x + 4.0, b.y + b.h - 2.0);
    d.pointer_down(p, MouseButton::Left, Modifiers::default());
    d.pointer_up(p, MouseButton::Left, Modifiers::default());
    d.pump(&mut crate::CrudeText);
    assert_ne!(texts(&d)[0], first, "the track pages down");
}

/// In a row of mixed text the arrows move the way they point, one
/// character on screen at a time (ADR-0225), in a left-to-right textarea
/// and a right-to-left one; past the row's edge they go on to the next
/// line, at its start; the other arrow comes back to the row's end.
#[cfg(feature = "rtl")]
#[test]
fn the_arrows_move_visually_in_a_mixed_row() {
    let caret_x = |d: &Document| -> f32 {
        d.display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                DrawCmd::FillRect { rect, .. } | DrawCmd::BackgroundRect { rect, .. }
                    if (rect.w - 1.0).abs() < 0.01 =>
                {
                    Some(rect.x)
                }
                _ => None,
            })
            .expect("a caret")
    };
    let adv = 5.2;
    for dir in ["ltr", "rtl"] {
        // a line that starts at the textarea's start edge: Latin in a
        // left-to-right one, Hebrew in a right-to-left one; a second line
        // in the textarea's direction only (its arrows by characters)
        let (line, next) = if dir == "ltr" {
            ("ab \u{05D0}\u{05D1} cd", "xy")
        } else {
            ("\u{05D0}\u{05D1} cd \u{05D2}\u{05D3}", "\u{05D4}\u{05D5}")
        };
        let (mut d, t) = doc(&format!(
            "<textarea id=t dir={dir}>{line}\n{next}</textarea>"
        ));
        key_with(
            &mut d,
            NamedKey::Home,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        // the way the textarea reads: right in a left-to-right one
        let (on, back) = if dir == "ltr" {
            (NamedKey::ArrowRight, NamedKey::ArrowLeft)
        } else {
            (NamedKey::ArrowLeft, NamedKey::ArrowRight)
        };
        let sign = if dir == "ltr" { 1.0 } else { -1.0 };
        let mut x = caret_x(&d);
        for i in 0..8 {
            key(&mut d, on);
            let nx = caret_x(&d);
            assert!(
                (sign * (nx - x) - adv).abs() < 0.6,
                "{dir} {i}: {x} -> {nx}"
            );
            x = nx;
        }
        // on to the next line, at its start
        key(&mut d, on);
        assert_eq!(sel(&mut d, t), (9.0, 9.0), "{dir}");
        // and back to the first line's end
        key(&mut d, back);
        assert_eq!(sel(&mut d, t), (8.0, 8.0), "{dir}");
    }
}

#[test]
fn utf16_positions_match_the_core_with_and_without_pending_edits() {
    let mut field = super::TextArea::default();
    field.core.log_changes();
    field.core.reset("a\n\u{1f642}b\nlast".into());
    field.sync_lines();
    for _ in 0..2 {
        for u in 0..16 {
            let b = field.core.byte_at_utf16(u);
            assert_eq!(field.byte_at_utf16(u), b);
            assert_eq!(field.utf16_at(b), field.core.utf16_at(b));
        }
        field.core.reset("changed\ntext".into());
    }
}
