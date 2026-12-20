#![cfg(feature = "script")]

use rwg::{CrudeText, Diagnostic, DiagnosticLevel, DiagnosticSink, Document, Size, events::*};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Capture(Mutex<Vec<Diagnostic>>);
impl DiagnosticSink for Capture {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}
fn ready() -> (Document, Arc<Capture>) {
    let mut doc = Document::new();
    let capture = Arc::new(Capture::default());
    doc.diagnostics().set_sink(capture.clone());
    doc.set_viewport(Size::new(900.0, 620.0));
    doc.load_html(rwg_example_table::SCRIPT_PAGE);
    settle(&mut doc);
    (doc, capture)
}
fn settle(doc: &mut Document) {
    for _ in 0..32 {
        doc.pump(&mut CrudeText);
        if !doc.needs_pump() {
            return;
        }
    }
    panic!("JS example did not settle");
}
fn clean(capture: &Capture) {
    let diagnostics = capture.0.lock().unwrap();
    assert!(
        !diagnostics.iter().any(|d| d.level >= DiagnosticLevel::Warn),
        "{diagnostics:?}"
    );
}
#[test]
fn script_source_has_bounded_rows_and_native_sort_and_end() {
    let (mut doc, capture) = ready();
    assert!(doc.query("#records tbody td[rowspan='2']").is_some());
    assert!(doc.query_all("#records tbody tr").len() <= 512);
    let header = doc.query("#records th[field=value]").unwrap();
    let pt = doc.box_of(header).unwrap().center();
    for _ in 0..2 {
        doc.pointer_down(pt, MouseButton::Left, Default::default());
        doc.pointer_up(pt, MouseButton::Left, Default::default());
        settle(&mut doc);
    }
    assert_eq!(
        doc.dom().get_attribute(header, "aria-sort"),
        Some("descending")
    );
    let node = doc.query("#records").unwrap();
    doc.set_focus(Some(node), true);
    doc.key_down(
        NamedKey::Home,
        Code::Home,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
        false,
    );
    settle(&mut doc);
    let body = doc.query("#records tbody").unwrap();
    let first = doc.eval_script("records.dataSource.order[0]").unwrap();
    assert!(
        doc.dom().text_content(body).contains("Record 004998"),
        "sort={:?} first={:?} body={}",
        doc.dom().get_attribute(header, "aria-sort"),
        first,
        doc.dom().text_content(body)
    );
    let node = doc.query("#records").unwrap();
    doc.set_focus(Some(node), true);
    doc.key_down(NamedKey::End, Code::End, Default::default(), false);
    settle(&mut doc);
    assert!(doc.query("#records tr[row-key='1']").is_some());
    clean(&capture);
}

#[test]
#[ignore = "writes a real-render PNG for visual review"]
fn render_script_snapshot() {
    let (mut doc, capture) = ready();
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    doc.set_viewport(Size::new(899.0, 620.0));
    doc.pump(text.as_mut());
    doc.set_viewport(Size::new(900.0, 620.0));
    for _ in 0..8 {
        doc.pump(text.as_mut());
    }
    #[cfg(windows)]
    let shot = rwg::win::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
    #[cfg(target_os = "macos")]
    let shot = rwg::mac::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
    #[cfg(target_os = "linux")]
    let shot = rwg::linux::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/shots/native-table-js.png");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::save_buffer(
        path,
        &shot.rgba,
        shot.width,
        shot.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
    clean(&capture);
}
