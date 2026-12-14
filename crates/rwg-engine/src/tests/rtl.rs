//! Engine tests: right-to-left boxes (ADR-0202): `dir`, mirrored layout,
//! alignment, scrolling and the controls that paint their own parts.

use super::*;

fn rtl_doc(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(html);
    doc.pump(&mut m());
    doc
}

fn bx(doc: &Document, sel: &str) -> Rect {
    doc.box_of(doc.query(sel).unwrap()).unwrap()
}

/// `dir` sets `direction` and isolates; `<bdi>` isolates, `<bdo>`
/// overrides; `direction` is inherited.
#[test]
fn dir_sets_direction_and_isolation() {
    let doc = rtl_doc(
        "<div id=r dir=rtl><p id=p>x</p><span id=l dir=ltr>y</span></div>\
         <bdi id=i>z</bdi><bdo id=o>w</bdo><bdo id=od dir=rtl>v</bdo>",
    );
    let v = |sel: &str, p: &str| doc.computed_value(doc.query(sel).unwrap(), p).unwrap();
    assert_eq!(v("#r", "direction"), "rtl");
    assert_eq!(v("#p", "direction"), "rtl", "inherited");
    assert_eq!(v("#l", "direction"), "ltr");
    assert_eq!(v("#r", "unicode-bidi"), "isolate");
    assert_eq!(v("#p", "unicode-bidi"), "normal", "not inherited");
    assert_eq!(
        v("#i", "unicode-bidi"),
        "plaintext",
        "a <bdi> without dir is dir=auto"
    );
    assert_eq!(v("#o", "unicode-bidi"), "bidi-override");
    assert_eq!(v("#od", "unicode-bidi"), "isolate-override");
    assert_eq!(v("body", "direction"), "ltr");
}

/// A right-to-left flex row puts its first item on the right; a block
/// child narrower than its parent sits against the right edge.
#[test]
fn boxes_mirror_in_a_right_to_left_container() {
    let doc = rtl_doc(
        "<style>body{margin:0} #f{display:flex;width:300px} #f div{width:50px;height:10px}\
         #b{width:300px} #b div{width:100px;height:10px}</style>\
         <div id=f dir=rtl><div id=a></div><div id=c></div></div>\
         <div id=b dir=rtl><div id=n></div></div>",
    );
    assert_eq!(bx(&doc, "#a").x, 250.0, "first item at the right");
    assert_eq!(bx(&doc, "#c").x, 200.0);
    assert_eq!(bx(&doc, "#n").x, 200.0, "a block child against the right");
}

/// `text-align: start` (the initial value) is the right in a
/// right-to-left block, `end` the left.
#[test]
fn start_and_end_follow_the_direction() {
    let doc = rtl_doc(
        "<style>body{margin:0} p{width:300px;margin:0}</style>\
         <p id=s dir=rtl>abc</p><p id=e dir=rtl style='text-align:end'>abc</p><p id=l>abc</p>",
    );
    let text_x = |sel: &str| {
        let b = bx(&doc, sel);
        doc.display_list()
            .cmds()
            .iter()
            .find_map(|c| match c {
                rwg_gfx::DrawCmd::Text { origin, run }
                    if &*run.text == "abc" && origin.y >= b.y && origin.y < b.bottom() =>
                {
                    Some(origin.x)
                }
                _ => None,
            })
            .unwrap()
    };
    let w = 3.0 * 0.52 * 16.0; // CrudeText: 0.52 em a char
    assert!((text_x("#s") - (300.0 - w)).abs() < 1.0, "{}", text_x("#s"));
    assert!(text_x("#e").abs() < 1.0);
    assert!(text_x("#l").abs() < 1.0);
}

/// A right-to-left list's indent and markers are on the right; the
/// container checkbox's indicator is too.
#[test]
fn lists_and_checkbox_indicators_mirror() {
    let doc = rtl_doc(
        "<style>body{margin:0} ul{width:300px}</style>\
         <ul id=u dir=rtl><li id=li>one</li></ul>\
         <button id=cb type=checkbox dir=rtl style='width:200px'>Caption</button>",
    );
    let li = bx(&doc, "#li");
    let ul = bx(&doc, "#u");
    assert_eq!(li.x, ul.x, "the indent is on the right");
    assert!(li.right() < ul.right() - 30.0);
    let marker = doc
        .inner
        .borrow()
        .layout
        .marker_of(doc.query("#li").unwrap())
        .unwrap()
        .rect;
    assert!(
        marker.x > li.right(),
        "the bullet right of the item: {marker:?} {li:?}"
    );
    let pad = doc
        .inner
        .borrow()
        .layout
        .get(doc.query("#cb").unwrap())
        .unwrap()
        .padding;
    assert!(
        pad.right > pad.left,
        "the indicator's padding on the right: {pad:?}"
    );
}

/// A right-to-left scroll container scrolls from 0 down to -range (its
/// overflow is on the left), its vertical bar is on its left, and the
/// content box makes room for it there.
#[test]
fn a_right_to_left_scroller_scrolls_left_from_zero() {
    let mut doc = rtl_doc(
        "<style>body{margin:0} #s{width:200px;height:100px;overflow:auto}\
         #w{width:500px;height:300px}</style>\
         <div id=s dir=rtl><div id=w></div></div>",
    );
    let s = doc.query("#s").unwrap();
    let w = bx(&doc, "#w");
    let sb = bx(&doc, "#s");
    assert!(w.x < sb.x, "the overflow is on the left: {w:?}");
    assert_eq!(doc.scroll_offset(s).x, 0.0);
    assert_eq!(doc.scroll_by(s, 50.0, 0.0).x, 0.0, "nothing to the right");
    assert_eq!(doc.scroll_by(s, -50.0, 0.0).x, -50.0);
    doc.scroll_by(s, -1.0e6, 0.0);
    let range = doc.inner.borrow().scroll_range(s).x;
    assert!(range > 290.0);
    assert_eq!(doc.scroll_offset(s).x, -range);
    doc.pump(&mut m());
    let g = doc.scrollbar_geom(s).unwrap();
    assert!(
        g.v_track.x < sb.x + 20.0,
        "the vertical bar on the left: {:?}",
        g.v_track
    );
    let content = doc.inner.borrow().layout.get(s).unwrap().content_box;
    assert!(
        content.x > sb.x + 5.0,
        "the gutter is on the left: {content:?}"
    );
}

/// The direct parent's scrollable containing block extends left in RTL.
#[test]
fn sticky_direct_child_follows_negative_horizontal_scroll_offsets() {
    let mut doc = rtl_doc(
        "<style>body{margin:0} #s{width:200px;height:100px;padding:7px;\
         border:2px solid;overflow:scroll;scrollbar-width:8px;scrollbar-margin:0}\
         #h{position:sticky;right:3px;top:4px;width:40px;height:20px;background:#aaccee}\
         #wide{width:900px;height:1000px}</style>\
         <div id=s dir=rtl><div id=h>H</div><div id=wide></div></div>",
    );
    let s = doc.query("#s").unwrap();
    let h = doc.query("#h").unwrap();
    let natural = doc.viewport_rect_of(h).unwrap();
    let port = {
        let d = doc.inner.borrow();
        let b = d.layout.get(s).unwrap();
        b.border_box.deflate(b.border).deflate(b.scrollbar)
    };
    for (x, y) in [(-500.0, 500.0), (-1.0e6, 1.0e6)] {
        doc.scroll_to(s, x, y, false);
        doc.pump(&mut m());
        assert!(doc.scroll_offset(s).x < -400.0);
        let at = doc.viewport_rect_of(h).unwrap();
        assert_eq!(at.right(), port.right() - 3.0);
        assert_eq!(at.y, port.y + 4.0);
        assert_eq!(doc.hit_test(at.center()), Some(h));
    }
    doc.scroll_to(s, 0.0, 0.0, false);
    doc.pump(&mut m());
    assert_eq!(doc.viewport_rect_of(h), Some(natural));
}

/// The words of `sel`'s lines, left to right, with their x.
fn words(doc: &Document, sel: &str) -> Vec<(String, f32)> {
    let n = doc.query(sel).unwrap();
    let d = doc.inner.borrow();
    let il = d.layout.inline_of(n).expect("an inline context");
    let mut out: Vec<(String, f32)> = il
        .fragments
        .iter()
        .flat_map(|f| {
            // a fragment of several words: each at its share of the width
            let per = f.rect.w / f.text.chars().count().max(1) as f32;
            let mut x = f.rect.x;
            let mut v = Vec::new();
            for w in f.text.split(' ') {
                v.push((w.to_string(), x));
                x += per * (w.chars().count() + 1) as f32;
            }
            v
        })
        .filter(|(w, _)| !w.is_empty())
        .collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

fn order(doc: &Document, sel: &str) -> Vec<String> {
    words(doc, sel).into_iter().map(|w| w.0).collect()
}

/// Bidi (ADR-0202): right-to-left words read from the right; a
/// right-to-left run inside left-to-right text, and a left-to-right one
/// inside right-to-left text, keep their own order; a trailing period in a
/// right-to-left paragraph goes to its left; `<bdo>` overrides.
#[test]
fn lines_are_put_in_visual_order() {
    let doc = rtl_doc(
        "<style>body{margin:0} p{width:300px;margin:0}</style>\
         <p id=he dir=rtl>אב גד הו</p>\
         <p id=mix>ab אב גד cd</p>\
         <p id=en dir=rtl>abc def.</p>\
         <p id=bdo><bdo dir=rtl>ab cd</bdo></p>",
    );
    assert_eq!(order(&doc, "#he"), ["הו", "גד", "אב"]);
    let he = words(&doc, "#he");
    assert!(he.last().unwrap().1 > 250.0, "against the right: {he:?}");
    assert_eq!(order(&doc, "#mix"), ["ab", "גד", "אב", "cd"]);
    let en = order(&doc, "#en");
    assert_eq!(en, [".", "abc", "def"], "{en:?}");
    assert_eq!(order(&doc, "#bdo"), ["cd", "ab"]);
}

/// Without anything right-to-left, a line is laid out as before: no bidi
/// pass at all.
#[test]
fn left_to_right_text_needs_no_bidi() {
    let items = [rwg_layout::inline::InlineItem::Text {
        text: "plain words here".into(),
        style: Rc::new(rwg_css::properties::ComputedStyle::initial()),
        node: None,
    }];
    assert!(rwg_layout::inline::base_of(&items) == Some(false));
    assert!(!rwg_layout::bidi::needs_bidi("plain words, café, Привет"));
    assert!(rwg_layout::bidi::needs_bidi("x שלום"));
}

/// `dir=auto` takes its direction from its text's first strong letter;
/// `text-indent` is at the start of a right-to-left line: its right.
#[test]
fn auto_direction_and_indent() {
    let doc = rtl_doc(
        "<style>body{margin:0} p{width:300px;margin:0}</style>\
         <p id=auto dir=auto>אב גד</p>\
         <p id=ind dir=rtl style='text-indent:40px'>אב</p>",
    );
    assert_eq!(order(&doc, "#auto"), ["גד", "אב"]);
    let auto = words(&doc, "#auto");
    assert!(auto[0].1 > 200.0, "against the right: {auto:?}");
    let w = 2.0 * 0.52 * 16.0;
    let ind = words(&doc, "#ind");
    assert!((ind[0].1 - (300.0 - 40.0 - w)).abs() < 1.0, "{ind:?}");
}

/// A right-to-left page (ADR-0202): its vertical bar's room is on the left,
/// the content after it, and it scrolls sideways from its right edge, its
/// overflow on the left - as a right-to-left scroller does.
#[test]
fn a_right_to_left_page_has_its_bar_on_the_left_and_scrolls_from_the_right() {
    let mut doc = rtl_doc(
        "<html dir=rtl><body style='margin:0;scrollbar-width:12px'>\
         <div id=x style='width:1000px;height:1000px'>x</div>\
         <div id=f style='position:fixed;left:0;top:0;width:20px;height:20px'></div>\
         </body></html>",
    );
    let root = doc.document();
    let (v, g) = {
        let d = doc.inner.borrow();
        (d.page_sb, d.page_sb_h)
    };
    assert!(v > 0.0 && g > 0.0, "both bars: {v} {g}");
    let body = bx(&doc, "body");
    assert_eq!((body.x, body.right()), (v, 400.0), "after the bar");
    assert_eq!(bx(&doc, "#x").right(), 400.0, "the overflow on the left");
    assert_eq!(bx(&doc, "#f").x, v, "a fixed box after the bar too");

    let geom = doc.scrollbar_geom(root).unwrap();
    assert!(
        geom.v_track.right() <= v,
        "the bar on the left: {:?}",
        geom.v_track
    );
    let range = 1000.0 - (400.0 - v);
    let bounds = doc.inner.borrow().scroll_bounds(doc.inner.borrow().root);
    assert_eq!(bounds.0.x, -range, "{bounds:?}");
    assert_eq!(bounds.1.x, 0.0);

    // from its right edge: Shift+wheel left goes negative, right stays
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let p = Point::new(200.0, 100.0);
    doc.wheel(p, 0.0, 50.0, shift);
    assert_eq!(doc.scroll_offset(root).x, 0.0, "nothing to the right");
    doc.wheel(p, 0.0, -50.0, shift);
    doc.pump(&mut m());
    assert_eq!(doc.scroll_offset(root).x, -50.0);

    // the bar's room hits no element; the content next to it does
    let x = doc.query("#x");
    assert_eq!(
        doc.inner.borrow().hit_viewport(Point::new(v / 2.0, 100.0)),
        None
    );
    assert_eq!(
        doc.inner.borrow().hit_viewport(Point::new(v + 5.0, 100.0)),
        x
    );
}

/// A right-to-left page that fits the width scrolls only down: moving its
/// content over for the bar adds no sideways range.
#[test]
fn a_right_to_left_page_that_fits_has_no_sideways_range() {
    let doc = rtl_doc(
        "<html dir=rtl><body style='margin:0;scrollbar-width:12px'>\
         <div style='height:1000px'>x</div></body></html>",
    );
    let d = doc.inner.borrow();
    assert!(d.page_sb > 0.0);
    assert_eq!(d.page_sb_h, 0.0);
    assert_eq!(d.scroll_range(d.root).x, 0.0);
}

/// A right-to-left gauge (ADR-0265) fills from the right; a closed
/// right-to-left `<details>`' marker points left (ADR-0264).
#[test]
fn a_right_to_left_gauge_fills_from_the_right() {
    use super::controls::{RED, bars, gauge_doc};
    let doc = gauge_doc("<progress dir=rtl value=3 max=4></progress>");
    let fills = bars(&doc, RED);
    assert!(
        fills.contains(&Rect::new(50.0, 0.0, 150.0, 10.0)),
        "{fills:?}"
    );

    let doc = rtl_doc("<details dir=rtl><summary id=s>More</summary>x</details>");
    let s = doc.query("#s").unwrap();
    let marker = doc
        .inner
        .borrow()
        .layout
        .marker_of(s)
        .map(|m| m.text.clone());
    assert_eq!(marker.as_deref(), Some("\u{25C2}"));
}
