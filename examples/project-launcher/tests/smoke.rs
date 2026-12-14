use rwg::{Diagnostic, DiagnosticSink};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recording(Mutex<Vec<Diagnostic>>);

impl DiagnosticSink for Recording {
    fn emit(&self, diagnostic: &Diagnostic) {
        self.0.lock().unwrap().push(diagnostic.clone());
    }
}

fn settle(document: &mut rwg::Document) {
    for _ in 0..3 {
        document.pump(&mut rwg::CrudeText);
    }
}

#[test]
fn controls_update_the_preview_without_diagnostics() {
    let diagnostics = Arc::new(Recording::default());
    rwg::set_diagnostics(diagnostics.clone());
    let mut document = rwg_example_project_launcher::document();

    document
        .eval_script(
            "const field = document.querySelector('#name'); \
             field.value = 'Atlas'; \
             field.dispatchEvent(new Event('input'));",
        )
        .unwrap();
    settle(&mut document);

    document
        .eval_script(
            "document.querySelector('.template[data-template=\"Tool window\"]') \
             .dispatchEvent(new Event('click'));",
        )
        .unwrap();
    settle(&mut document);

    let preview_name = document.query("#preview-name").unwrap();
    let preview_template = document.query("#preview-template").unwrap();
    assert_eq!(document.dom().text_content(preview_name), "Atlas");
    assert_eq!(document.dom().text_content(preview_template), "Tool window");
    assert!(
        document
            .query(".template.selected[data-template=\"Tool window\"]")
            .is_some()
    );
    assert!(diagnostics.0.lock().unwrap().is_empty());
}
