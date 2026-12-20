use rwg::{Diagnostic, DiagnosticSink};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recording(Mutex<Vec<Diagnostic>>);
impl DiagnosticSink for Recording {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}

fn click(doc: &mut rwg::Document, selector: &str) {
    let rect = doc.box_of(doc.query(selector).unwrap()).unwrap();
    let pt = rwg::Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.pointer_moved(pt, Default::default(), 0);
    doc.pointer_down(pt, rwg::events::MouseButton::Left, Default::default());
    doc.pointer_up(pt, rwg::events::MouseButton::Left, Default::default());
    doc.pump(&mut rwg::CrudeText);
}

#[test]
fn parent_updates_keep_counter_and_panel_state_without_diagnostics() {
    let sink = Arc::new(Recording::default());
    rwg::set_diagnostics(sink.clone());
    let mut doc = rwg_example_components::updates_document();
    let counter = doc.query("#counter").unwrap();
    let panel = doc.query("#panel").unwrap();
    click(&mut doc, "#counter button");
    click(&mut doc, "#panel .toggle");
    click(&mut doc, "button.rename");
    click(&mut doc, "button.add-result");
    assert_eq!(doc.query("#counter"), Some(counter));
    assert_eq!(doc.query("#panel"), Some(panel));
    assert_eq!(doc.dom().text_content(counter), "Taps: 1");
    assert!(doc.query("#panel .content").is_none());
    click(&mut doc, "#panel .toggle");
    let content = doc.query("#panel .content").unwrap();
    assert_eq!(doc.dom().text_content(content).trim(), "Found: 2");
    assert!(doc.component_failures().is_empty());
    let recorded = sink.0.lock().unwrap();
    assert!(recorded.is_empty(), "{recorded:?}");
}

#[test]
#[ignore = "writes a rendered verification artifact"]
fn render_parent_inputs() {
    let mut doc = rwg::Document::new();
    let size = rwg::Size::new(620.0, 460.0);
    doc.set_viewport(size);
    doc.load_html(rwg_example_components::UPDATES_PAGE);
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    doc.eval_script("document.querySelector('#counter').increment(); document.querySelector('update-demo').rename()")
        .unwrap();
    doc.pump(text.as_mut());
    #[cfg(windows)]
    let shot = rwg::win::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(target_os = "macos")]
    let shot = rwg::mac::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(target_os = "linux")]
    let shot = rwg::linux::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/shots/components-inputs.png");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::save_buffer(
            path,
            &shot.rgba,
            shot.width,
            shot.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
