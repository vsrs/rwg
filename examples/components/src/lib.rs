//! Runnable component input/state examples; see docs/component-updates.md.

/// Parent inputs, local state and JSX content, shared by the runner/tests.
pub const UPDATES_PAGE: &str = include_str!("updates.html");

/// Load the sample without a native window.
pub fn updates_document() -> rwg::Document {
    let mut doc = rwg::Document::new();
    doc.set_viewport(rwg::Size::new(620.0, 460.0));
    doc.load_html(UPDATES_PAGE);
    for _ in 0..4 {
        doc.pump(&mut rwg::CrudeText);
    }
    doc
}
