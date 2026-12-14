//! Script components (ADR-0032 / ADR-0035) - a `class extends Element` in a
//! `<script>` turns an unknown tag into a working element with **no
//! registration**: the engine resolves `<user-card>` to the class `UserCard`
//! by name after the script runs, then attaches it like any native behavior.
//!
//! `UserCard` uses a `render()` that returns JSX (ADR-0035 step B): the engine
//! calls it right after `attached()` and `patch()` reconciles the returned
//! virtual node into real DOM. `Badge` keeps the plain `attached()` +
//! `textContent` path to show it still works.
//!
//! Headless: loads a document, pumps, and prints what the engine did.
//!
//!   cargo run -p rwg-example-components

use rwg::{CrudeText, Document, Size};

const DOC: &str = include_str!("page.html");

fn main() {
    if std::env::args().any(|a| a == "--updates") {
        let mut doc = rwg_example_components::updates_document();
        doc.eval_script("document.querySelector('#counter').increment()")
            .unwrap();
        doc.pump(&mut CrudeText);
        doc.eval_script("document.querySelector('update-demo').rename()")
            .unwrap();
        doc.pump(&mut CrudeText);
        let n = doc.query("#counter").unwrap();
        println!("{}", doc.dom().text_content(n));
        assert_eq!(doc.dom().text_content(n), "Taps: 1");
        return;
    }
    let mut doc = Document::new();
    doc.set_viewport(Size::new(420.0, 320.0));
    doc.load_html(DOC);

    // First pump attaches the components and runs `attached()`; the second
    // lays out the DOM each `attached()` built.
    doc.pump(&mut CrudeText);
    doc.pump(&mut CrudeText);

    println!(
        "unknown tags seen by the parser: {:?}\n",
        doc.unresolved_tags()
    );

    for sel in ["user-card", "user-card + user-card", "badge", "mystery-tag"] {
        match doc.query(sel) {
            Some(n) => println!(
                "{sel:>24}  behaviors={:?}\n{:>24}  text={:?}",
                doc.behaviors_of(n),
                "",
                doc.dom().text_content(n).trim(),
            ),
            None => println!("{sel:>24}  (no match)"),
        }
    }
}
