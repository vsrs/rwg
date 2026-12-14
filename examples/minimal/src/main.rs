//! Build this package on its own to measure the cost of the default features.
#![cfg_attr(windows, windows_subsystem = "windows")]

const PAGE: &str = "<label><input type=checkbox> Remember me</label>";

fn main() {
    rwg::run_window("Minimal", PAGE).unwrap();
}

#[test]
fn checkbox_works_without_a_script() {
    use rwg::{CrudeText, Document, Size, events::EventKind};

    let mut doc = Document::new();
    doc.set_viewport(Size::new(320.0, 100.0));
    doc.load_html(PAGE);
    doc.pump(&mut CrudeText);
    let input = doc.query("input").unwrap();
    assert!(doc.box_of(input).unwrap().w > 0.0);
    assert!(doc.query("input:checked").is_none());
    doc.dispatch_dom_event(input, EventKind::Click);
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query("input:checked"), Some(input));
}
