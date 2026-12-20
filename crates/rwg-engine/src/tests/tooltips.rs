//! Engine tests: tooltips (ADR-0060).

use super::*;

// --- tooltips (ADR-0060)---------------------------------------------

#[test]
fn tooltip_comes_from_the_nearest_title_and_is_keyed_by_its_owner() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} #card{height:100px} #a,#b{height:40px}</style>\
         <div id=card title=\"Card tip\"><div id=a></div><div id=b></div></div>\
         <div id=plain style=\"height:50px\"></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let card = doc.query("#card").unwrap();

    assert_eq!(doc.tooltip(), None, "nothing hovered yet");
    doc.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0); // over #a
    let t = doc.tooltip().expect("inherited from #card");
    assert_eq!(t.text, "Card tip");
    assert_eq!(t.region, doc.box_of(card).unwrap());
    // moving to a sibling under the same `title` owner keeps the key -
    // a host must not restart its show delay
    doc.pointer_moved(Point::new(10.0, 60.0), Modifiers::default(), 0); // over #b
    assert_eq!(doc.tooltip().unwrap().key, t.key);
    // off the card: no tip
    doc.pointer_moved(Point::new(10.0, 120.0), Modifiers::default(), 0);
    assert_eq!(doc.tooltip(), None);
}

/// Rich tips (ADR-0169): a `tooltip` attribute's HTML in a
/// `<popup role=tooltip>`, a `tooltipid`'s element with its role set to
/// `tooltip`; `title` first; an empty `tooltip` suppresses; a `<popup>` in
/// the page isn't drawn.
#[test]
fn rich_tooltips_come_from_tooltip_and_tooltipid() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} div{height:40px}</style>         <div id=a tooltip=\"<b>Bold</b> tip\"></div>         <div id=b tooltipid=card></div>         <div id=c title=plain tooltip=\"<i>ignored</i>\"></div>         <section tooltip=\"outer\"><div id=d tooltip=\"\"></div></section>         <div id=e tooltipid=missing></div>         <popup id=card role=dialog class=k><p>Card <em>body</em></p></popup>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let at = |doc: &mut Document, y: f32| {
        doc.pointer_moved(Point::new(5.0, y), Modifiers::default(), 0);
        doc.tooltip()
    };
    let t = at(&mut doc, 5.0).unwrap();
    assert_eq!(
        t.html.as_deref(),
        Some("<popup role=tooltip><b>Bold</b> tip</popup>")
    );
    assert_eq!(t.text, "");
    let t = at(&mut doc, 45.0).unwrap();
    assert_eq!(
        t.html.as_deref(),
        Some("<popup role=\"tooltip\" id=\"card\" class=\"k\"><p>Card <em>body</em></p></popup>")
    );
    let t = at(&mut doc, 85.0).unwrap();
    assert_eq!((t.text.as_str(), t.html), ("plain", None), "title first");
    assert_eq!(at(&mut doc, 125.0), None, "an empty tooltip suppresses");
    assert_eq!(at(&mut doc, 165.0), None, "an unknown tooltipid");
    let card = doc.query("#card").unwrap();
    assert_eq!(
        doc.box_of(card),
        None,
        "a <popup> isn't laid out in the page"
    );
}

/// `tooltiprequest` (ADR-0170): an element listening for it gets asked when
/// its tip shows -- a native answer, a fresh one each time;
/// `preventDefault()` for none; no answer falls back to its `title`, then
/// its ancestors'.
#[test]
fn tooltip_request_asks_the_owner_when_the_tip_shows() {
    use crate::events::{EventData, EventKind};
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} div{height:40px}</style>         <div id=a></div><div id=b></div>         <section title=outer><div id=c title=own></div><div id=d></div></section>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let (a, b, c, d) = (
        id(&doc, "#a"),
        id(&doc, "#b"),
        id(&doc, "#c"),
        id(&doc, "#d"),
    );
    let shown = Rc::new(Cell::new(0));
    let s2 = shown.clone();
    doc.on(a, EventKind::TooltipRequest, move |_, ev| {
        s2.set(s2.get() + 1);
        if let EventData::TooltipRequest(r) = &mut ev.data {
            r.html = Some(format!("<popup role=tooltip>shown {}</popup>", s2.get()));
        }
    });
    doc.on(b, EventKind::TooltipRequest, |_, ev| ev.prevent_default());
    doc.on(c, EventKind::TooltipRequest, |_, _| {});
    doc.on(d, EventKind::TooltipRequest, |_, _| {});
    let hover = |doc: &mut Document, y: f32| {
        doc.pointer_moved(Point::new(5.0, y), Modifiers::default(), 0);
        doc.tooltip().expect("a tip to resolve")
    };
    let t = hover(&mut doc, 5.0);
    assert_eq!(
        (t.text.as_str(), t.html.as_deref()),
        ("", None),
        "asked only when shown"
    );
    assert_eq!(shown.get(), 0);
    assert_eq!(
        doc.resolve_tooltip(&t).unwrap().html.as_deref(),
        Some("<popup role=tooltip>shown 1</popup>")
    );
    assert_eq!(
        doc.resolve_tooltip(&t).unwrap().html.as_deref(),
        Some("<popup role=tooltip>shown 2</popup>")
    );
    let t = hover(&mut doc, 45.0);
    assert_eq!(doc.resolve_tooltip(&t), None, "preventDefault: no tip");
    let t = hover(&mut doc, 85.0);
    assert_eq!(
        doc.resolve_tooltip(&t).unwrap().text,
        "own",
        "no answer: its title"
    );
    let t = hover(&mut doc, 125.0);
    assert_eq!(
        doc.resolve_tooltip(&t).unwrap().text,
        "outer",
        "then an ancestor's"
    );
}

/// A script `tooltiprequest` listener answers with `e.tooltip`: HTML, or an
/// element shown as the tip (ADR-0170).
#[cfg(feature = "script")]
#[test]
fn script_answers_tooltip_requests() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} div{height:40px}</style>         <div id=a></div><div id=b></div>         <popup id=card class=k>Card <b>body</b></popup>         <script>let n = 0;           $('#a').addEventListener('tooltiprequest', e => { e.tooltip = '<b>' + (++n) + '</b>'; });           $('#b').addEventListener('tooltiprequest', e => { e.tooltip = $('#card'); });         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let mut tip_at = |y: f32| {
        doc.pointer_moved(Point::new(5.0, y), Modifiers::default(), 0);
        let t = doc.tooltip().expect("a tip to resolve");
        doc.resolve_tooltip(&t).and_then(|t| t.html)
    };
    assert_eq!(
        tip_at(5.0).as_deref(),
        Some("<popup role=tooltip><b>1</b></popup>")
    );
    assert_eq!(
        tip_at(5.0).as_deref(),
        Some("<popup role=tooltip><b>2</b></popup>")
    );
    assert_eq!(
        tip_at(45.0).as_deref(),
        Some("<popup role=\"tooltip\" id=\"card\" class=\"k\">Card <b>body</b></popup>")
    );
}

#[test]
fn empty_title_suppresses_an_inherited_tooltip() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} div{height:40px}</style>\
         <section title=\"outer\"><div id=quiet title=\"\"></div><div id=loud></div></section>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc.pointer_moved(Point::new(5.0, 5.0), Modifiers::default(), 0);
    assert_eq!(doc.tooltip(), None, "title=\"\" stops the walk");
    doc.pointer_moved(Point::new(5.0, 45.0), Modifiers::default(), 0);
    assert_eq!(doc.tooltip().unwrap().text, "outer");
}

#[test]
fn behavior_tooltip_wins_over_title_and_maps_to_viewport_coords() {
    // A behavior with two 20px-tall tip bands; the element also carries
    // a `title`, which only shows where the behavior has nothing.
    struct Bands;
    impl Behavior for Bands {
        fn tooltip_at(&self, _node: NodeId, p: Point) -> Option<TooltipHit> {
            // `p` is in document coords: the element starts at y=300
            let band = ((p.y - 300.0) / 20.0).floor();
            (0.0..2.0).contains(&band).then(|| TooltipHit {
                text: format!("band {band}"),
                region: Rect::new(0.0, 300.0 + band * 20.0, 100.0, 20.0),
            })
        }
    }
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} #pad{height:300px} \
         #w{behavior:bands;height:100px;width:100px}</style>\
         <div id=pad></div><div id=w title=\"fallback\"></div>",
    );
    doc.register_behavior("bands", |_| Bands);
    let mut mm = m();
    doc.pump(&mut mm);
    doc.scroll_by(doc.document(), 0.0, 280.0);
    doc.pump(&mut mm);

    // viewport y=25 -> document y=305 -> band 0
    doc.pointer_moved(Point::new(5.0, 25.0), Modifiers::default(), 0);
    let t = doc.tooltip().unwrap();
    assert_eq!(t.text, "band 0");
    assert_eq!(
        t.region,
        Rect::new(0.0, 20.0, 100.0, 20.0),
        "viewport coords"
    );
    // band 1 is a different region -> different key
    doc.pointer_moved(Point::new(5.0, 45.0), Modifiers::default(), 0);
    let t1 = doc.tooltip().unwrap();
    assert_eq!(t1.text, "band 1");
    assert_ne!(t1.key, t.key);
    // past the bands the element's own `title` applies
    doc.pointer_moved(Point::new(5.0, 80.0), Modifiers::default(), 0);
    assert_eq!(doc.tooltip().unwrap().text, "fallback");
}

#[test]
fn behavior_cursor_at_overrides_the_computed_cursor_per_region() {
    // ADR-0063: a hand over the top 20px band of the element only, in
    // document coords (the element starts at y=300; the page is scrolled)
    struct HandBand;
    impl Behavior for HandBand {
        fn cursor_at(&self, _node: NodeId, p: Point) -> Option<CursorIcon> {
            (p.y < 320.0).then_some(CursorIcon::Pointer)
        }
    }
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} #pad{height:300px} \
         #w{behavior:hand;height:100px;cursor:text}</style>\
         <div id=pad></div><div id=w></div>",
    );
    doc.register_behavior("hand", |_| HandBand);
    let mut mm = m();
    doc.pump(&mut mm);
    doc.scroll_by(doc.document(), 0.0, 280.0);
    doc.pump(&mut mm);
    doc.pointer_moved(Point::new(5.0, 25.0), Modifiers::default(), 0); // doc y=305
    assert_eq!(doc.cursor(), CursorIcon::Pointer);
    doc.pointer_moved(Point::new(5.0, 60.0), Modifiers::default(), 0); // doc y=340
    assert_eq!(
        doc.cursor(),
        CursorIcon::Text,
        "falls back to the computed cursor"
    );
}

/// A tip shown as a view (ADR-0223): a `<rwg-tip>` at the end of `<body>`
/// with the tip's root, a request for its window, the page's CSS over the
/// UA's defaults; a second tip replaces the first; closing removes it,
/// and only the tip still open closes.
#[test]
fn a_tip_is_a_view_of_the_page() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} div{height:40px}\
         popup[role=tooltip]{background-color:rgb(1,2,3)} em{color:rgb(4,5,6)}</style>\
         <div id=a title=\"one\ntwo\"></div><div id=b tooltip=\"<em>rich</em>\"></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let body = doc.body();
    let a = doc.query("#a").unwrap();
    let page_box = doc.box_of(a);
    let tip_at = |doc: &mut Document, y: f32| {
        doc.pointer_moved(Point::new(5.0, y), Modifiers::default(), 0);
        doc.tooltip().unwrap()
    };

    let t = tip_at(&mut doc, 5.0);
    let first = doc.open_tip(&t);
    assert_eq!(doc.tip_view(), Some(first));
    assert_eq!(doc.dom().parent(first), Some(body));
    assert_eq!(doc.dom().children(body).last(), Some(first));
    assert_eq!(doc.take_view_requests(), [ViewRequest::Tip { root: first }]);
    doc.set_view_size(first, Size::new(200.0, 100.0));
    doc.pump(&mut mm);
    let popup = doc.dom().first_child(first).unwrap();
    assert_eq!(doc.dom().get_attribute(popup, "role"), Some("tooltip"));
    assert_eq!(doc.dom().text_content(popup), "one\ntwo");
    let cs = doc.computed_style(popup).unwrap();
    assert_eq!(cs.font_size, 12.0, "the UA's default");
    let bg = cs.background_color;
    assert_eq!((bg.r, bg.g, bg.b), (1, 2, 3), "the page's rule");
    assert_eq!(doc.box_of(a), page_box, "the page's layout untouched");
    assert!(doc.view_display_list(first).is_some());

    // a rich tip takes its place
    let t = tip_at(&mut doc, 45.0);
    let second = doc.open_tip(&t);
    assert!(doc.dom().get(first).is_none(), "the first tip's gone");
    assert_eq!(
        doc.take_view_requests(),
        [
            ViewRequest::Close { root: first },
            ViewRequest::Tip { root: second }
        ]
    );
    doc.set_view_size(second, Size::new(200.0, 100.0));
    doc.pump(&mut mm);
    let em = doc.query("rwg-tip em").unwrap();
    let c = doc.computed_style(em).unwrap().color;
    assert_eq!((c.r, c.g, c.b), (4, 5, 6), "the page's rule in a rich tip");

    doc.close_tip(first);
    assert_eq!(doc.tip_view(), Some(second), "not the tip open");
    doc.close_tip(second);
    assert_eq!(doc.tip_view(), None);
    assert!(doc.dom().get(second).is_none());
    assert_eq!(
        doc.take_view_requests(),
        [ViewRequest::Close { root: second }]
    );

    // Replacing a page while the host's auto-hide timer is armed must
    // forget the old root before the new DOM can reuse its node ID.
    let third = doc.open_tip(&t);
    doc.take_view_requests();
    doc.load_html("<p>Replacement</p>");
    assert_eq!(doc.tip_view(), None);
    doc.close_tip(third);
    assert_eq!(
        doc.take_view_requests(),
        [ViewRequest::Close { root: third }]
    );
}

#[test]
fn tooltip_lookup_after_hover_target_removal() {
    let mut doc = Document::new();
    doc.load_html("<div id=a title=tip style='height:60px'>hover</div>");
    doc.set_viewport(Size::new(300., 200.));
    doc.pump(&mut m());
    doc.pointer_moved(Point::new(20., 20.), Modifiers::default(), 0);
    assert!(doc.tooltip().is_some());
    doc.remove(doc.query("#a").unwrap());
    assert!(doc.tooltip().is_none());
}
