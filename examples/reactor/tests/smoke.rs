//! Headless smoke test for `src/page.html` - mount the component page, drive
//! `componentUpdate` the way a click would, and check the reconciled DOM.
//! Keeps the windowed example honest without a display.

use rwg::events::{Code, Modifiers, MouseButton};
use rwg::{Document, Size};

const PAGE: &str = include_str!("../src/page.html");

fn settle(doc: &mut Document) {
    for _ in 0..5 {
        doc.pump(&mut rwg::CrudeText);
    }
}

#[test]
fn reactor_page_mounts_and_updates() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(640.0, 520.0));
    doc.load_html(PAGE);
    settle(&mut doc);

    assert!(
        doc.component_failures().is_empty(),
        "component failures on mount: {:?}",
        doc.component_failures()
    );

    // --- <counter>: render() on mount, then componentUpdate --------------
    let c = doc.query("#c").unwrap();
    assert_eq!(doc.dom().text_content(c).trim(), "clicked 0 times");
    let inner = doc.dom().children(c).next().unwrap(); // the <span>

    doc.eval_script("document.querySelector('#c').componentUpdate({ n: 1 })")
        .unwrap();
    assert!(doc.needs_pump(), "a microtask update is owed a frame");
    settle(&mut doc);
    assert_eq!(doc.dom().text_content(c).trim(), "clicked 1 time");
    assert_eq!(
        doc.dom().children(c).next().unwrap(),
        inner,
        "the <span> was patched in place, not replaced"
    );

    // --- and the way it actually happens in the window: a real click ------
    // click through the synthesised mousedown -> mouseup -> click path; the
    // host-side listener calls componentUpdate, which must re-render *and*
    // dirty the frame (a window that sees `changed == false` never repaints).
    let bb = doc.box_of(c).unwrap();
    let hit = rwg::Point::new(bb.x + bb.w / 2.0, bb.y + bb.h / 2.0);
    for expect in ["clicked 2 times", "clicked 3 times"] {
        doc.pointer_moved(hit, Modifiers::default(), 0);
        doc.pointer_down(hit, MouseButton::Left, Modifiers::default());
        doc.pointer_up(hit, MouseButton::Left, Modifiers::default());
        // one bounded pump, exactly as `pump_and_present` does per event
        let stats = doc.pump_timed(&mut rwg::CrudeText);
        assert!(
            stats.changed,
            "the counter re-render did not dirty the frame"
        );
        settle(&mut doc);
        assert_eq!(
            doc.dom().text_content(c).trim(),
            expect,
            "a click on <counter> did not increment"
        );
        let in_display_list = doc
            .display_list()
            .iter()
            .any(|c| format!("{c:?}").contains(expect));
        assert!(
            in_display_list,
            "{expect:?} never made it into the display list"
        );
    }

    // --- <chip-box>: keyed list, remove the middle chip -----------------
    let box_ = doc.query("#chips").unwrap();
    let ids = |d: &Document| -> Vec<String> {
        d.dom()
            .children(box_)
            .filter_map(|n| d.dom().get_attribute(n, "data-id").map(str::to_string))
            .collect()
    };
    assert_eq!(ids(&doc), ["a", "b", "c", "d", "e"]);
    let node_c = doc.dom().children(box_).nth(2).unwrap();

    doc.eval_script(
        "var cb = document.querySelector('#chips');\
         cb.componentUpdate({ items: cb.items.filter(it => it.id !== 'b') })",
    )
    .unwrap();
    settle(&mut doc);
    assert_eq!(ids(&doc), ["a", "c", "d", "e"]);
    assert_eq!(
        doc.dom().children(box_).nth(1).unwrap(),
        node_c,
        "chip 'c' kept its DOM node across the keyed reconcile"
    );

    // --- stateless <greeter> + plain attached() <stamp> ----------------
    assert_eq!(
        doc.dom().text_content(doc.query("greeter").unwrap()).trim(),
        "Hello, Ada."
    );
    assert_eq!(
        doc.dom().text_content(doc.query("stamp").unwrap()).trim(),
        "built by attached(), not render()"
    );

    // --- <search-box>: `["on click at button.do"]` + post(Event) ---
    settle(&mut doc);
    let btn = doc.query("#sb button.do").unwrap();
    assert_eq!(doc.dom().text_content(btn).trim(), "search (0)");

    // type into the rendered <input> (ADR-0038 edit behavior): caret is seeded
    // at the end of "kitten", so "!" appends.
    let input = doc.query("#sb input.q").unwrap();
    doc.set_focus(Some(input), true);
    doc.key_down('!', Code::Unidentified, Modifiers::default(), false);
    assert_eq!(doc.dom().get_attribute(input, "value"), Some("kitten!"));

    let bb = doc.box_of(btn).unwrap();
    let hit = rwg::Point::new(bb.x + bb.w / 2.0, bb.y + bb.h / 2.0);
    doc.pointer_moved(hit, Modifiers::default(), 0);
    doc.pointer_down(hit, MouseButton::Left, Modifiers::default());
    doc.pointer_up(hit, MouseButton::Left, Modifiers::default());
    settle(&mut doc);
    // the declarative handler ran (button re-rendered) ...
    assert_eq!(
        doc.dom().text_content(doc.query("#sb .do").unwrap()).trim(),
        "search (1)"
    );
    // ... and its `post(new Event("do-search", { data }))` bubbled to the panel
    // carrying the *edited* field value.
    assert_eq!(
        doc.dom().text_content(doc.query("#last").unwrap()).trim(),
        "searched: kitten!"
    );
}
