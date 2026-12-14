//! Headless smoke test for `src/page.html` on a hand-set clock: a click
//! starts the panel's fade, frames advance it, the log shows the events -
//! keeps the live demo working.

use rwg::events::EventKind;

use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

fn frame(doc: &mut Document, ms: f64) {
    doc.set_animation_time(ms);
    for _ in 0..3 {
        doc.pump(&mut rwg::CrudeText);
    }
}

#[test]
fn the_fade_panel_transitions_and_logs() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.set_animation_time(0.0);
    doc.load_html(PAGE);
    frame(&mut doc, 0.0);
    let fade = doc.query("#fade").unwrap();
    assert!((doc.computed_style(fade).unwrap().opacity - 0.1).abs() < 1e-4);

    let toggle = doc.query("#toggle-fade").unwrap();
    doc.dispatch_event(rwg::events::Event::new(EventKind::Click, toggle));
    frame(&mut doc, 0.0);
    assert!(doc.animating());
    frame(&mut doc, 300.0);
    let mid = doc.computed_style(fade).unwrap().opacity;
    assert!(mid > 0.1 && mid < 1.0, "half-way: {mid}");
    frame(&mut doc, 700.0);
    assert_eq!(doc.computed_style(fade).unwrap().opacity, 1.0);
    // (the page's infinite @keyframes keep `doc.animating()` true)

    let log = doc.dom().text_content(doc.query("#log").unwrap());
    assert!(
        log.contains("#fade  transitionend  opacity  0.600s"),
        "{log}"
    );
    assert!(log.contains("#fade  transitionrun  opacity"), "{log}");

    // the spinner goes through the matrix: half-way it's a matrix()
    let spin = doc.query("#spin").unwrap();
    doc.dispatch_event(rwg::events::Event::new(
        EventKind::Click,
        doc.query("#toggle-spin").unwrap(),
    ));
    frame(&mut doc, 1000.0);
    frame(&mut doc, 1450.0);
    let cs = doc.computed_style(spin).unwrap();
    assert!(
        cs.raw_get("transform").unwrap().starts_with("matrix("),
        "{cs:?}"
    );

    // the @keyframes wheel turns, and pausing freezes it
    let wheel = doc.query("#wheel").unwrap();
    let angle = |doc: &Document| {
        let cs = doc.computed_style(wheel).unwrap();
        cs.raw_get("transform").unwrap().to_string()
    };
    frame(&mut doc, 2000.0);
    let a = angle(&doc);
    frame(&mut doc, 2100.0);
    assert_ne!(angle(&doc), a, "turning");
    doc.dispatch_event(rwg::events::Event::new(
        EventKind::Click,
        doc.query("#toggle-hold").unwrap(),
    ));
    frame(&mut doc, 2100.0);
    let held = angle(&doc);
    frame(&mut doc, 2500.0);
    assert_eq!(angle(&doc), held, "paused");

    // a view transition: the deck slides to card 2
    doc.dispatch_event(rwg::events::Event::new(
        EventKind::Click,
        doc.query("#vt-next").unwrap(),
    ));
    frame(&mut doc, 2600.0);
    let deck = doc.query("#deck").unwrap();
    assert_eq!(doc.dom().text_content(deck), "Card 2");
    let slid = doc
        .display_list()
        .cmds()
        .iter()
        .filter(|c| matches!(c, rwg::gfx::DrawCmd::PushTransform(_)))
        .count();
    assert!(slid >= 2, "the old and new cards both drawn, shifted");
}

/// The show / hide panel: the dialog fades in from its starting style and
/// out through `display: none`; the accordion opens to its measured height
/// (ADR-0107 - ADR-0109).
#[test]
fn show_hide_panel() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.set_animation_time(0.0);
    doc.load_html(PAGE);
    frame(&mut doc, 0.0);
    let click = |doc: &mut Document, id: &str| {
        let b = doc.query(id).unwrap();
        doc.dispatch_event(rwg::events::Event::new(EventKind::Click, b));
    };
    let dlg = doc.query("#dlg").unwrap();
    let acc = doc.query("#acc").unwrap();
    assert!(
        doc.box_of(dlg).is_none_or(|b| b.h == 0.0),
        "hidden at first"
    );

    click(&mut doc, "#dlg-btn");
    click(&mut doc, "#acc-btn");
    frame(&mut doc, 0.0);
    frame(&mut doc, 100.0);
    let o = doc.computed_style(dlg).unwrap().opacity;
    assert!(o > 0.0 && o < 1.0, "fading in: {o}");
    let h = doc.box_of(acc).unwrap().h;
    assert!(h > 0.0, "opening: {h}");
    frame(&mut doc, 400.0);
    assert_eq!(doc.computed_style(dlg).unwrap().opacity, 1.0);
    let open = doc.box_of(acc).unwrap().h;
    assert!(open > h, "open: {open}");

    click(&mut doc, "#dlg-btn");
    frame(&mut doc, 400.0);
    frame(&mut doc, 500.0);
    assert!(
        doc.box_of(dlg).is_some_and(|b| b.h > 0.0),
        "still shown while it fades"
    );
    frame(&mut doc, 700.0);
    let display = format!("{:?}", doc.computed_style(dlg).unwrap().display);
    assert_eq!(display, "None", "gone at the end");

    // a toast enters from its starting style, leaves after 1.5 s, and is
    // removed once its display transition ends
    click(&mut doc, "#toast-btn");
    frame(&mut doc, 1000.0);
    let toast = doc.query(".toast").expect("added");
    assert_eq!(doc.computed_style(toast).unwrap().opacity, 0.0, "entering");
    frame(&mut doc, 1300.0);
    assert_eq!(doc.computed_style(toast).unwrap().opacity, 1.0);
    frame(&mut doc, 2600.0);
    frame(&mut doc, 2700.0);
    let o = doc.computed_style(toast).unwrap().opacity;
    assert!(o > 0.0 && o < 1.0, "leaving: {o}");
    frame(&mut doc, 3000.0);
    frame(&mut doc, 3000.0);
    assert!(doc.query(".toast").is_none(), "removed");
}

/// The `scrollbar-reveal` lists (ADR-0105): untouched, only `always`
/// shows its bar and takes the pointer there; pointing at `edge`'s strip
/// shows its bar.
#[test]
fn scrollbar_reveal_lists() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(1000.0, 760.0));
    doc.set_animation_time(0.0);
    doc.load_html(PAGE);
    frame(&mut doc, 0.0);
    let strip = |doc: &Document, mode: &str| {
        let t = doc
            .scrollbar_geom(doc.query(&format!("#rv-{mode}")).unwrap())
            .unwrap_or_else(|| panic!("{mode}: no bar"))
            .v_track;
        rwg::Point::new(t.x + t.w / 2.0, t.y + t.h / 2.0)
    };
    for mode in ["edge", "hover", "scroll"] {
        assert!(
            doc.scrollbar_at(strip(&doc, mode)).is_none(),
            "{mode}: hidden"
        );
    }
    assert!(doc.scrollbar_at(strip(&doc, "always")).is_some());

    let p = strip(&doc, "edge");
    doc.pointer_moved(p, Default::default(), 0);
    frame(&mut doc, 0.0);
    assert!(
        doc.scrollbar_at(p).is_some(),
        "edge: shown under the pointer"
    );
}
