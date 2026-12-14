//! Behavior checks for the actual HTML files included in the documentation.
#[cfg(test)]
mod tests {
    include!("../../catalog.rs");
    use rwg::events::EventKind;
    use rwg::{Diagnostic, DiagnosticLevel, DiagnosticSink, Document, Size};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Messages(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Messages {
        fn emit(&self, diagnostic: &Diagnostic) {
            self.0.lock().unwrap().push(diagnostic.clone());
        }
    }
    fn settle(doc: &mut Document) {
        for _ in 0..6 {
            doc.pump(&mut rwg::CrudeText);
        }
    }
    fn page(name: &str) -> Document {
        let fixture = CHECKPOINTS.iter().find(|p| p.name == name).unwrap();
        let mut doc = Document::new();
        doc.set_viewport(Size::new(1000.0, 720.0));
        doc.load_html(fixture.html);
        settle(&mut doc);
        assert!(
            doc.component_failures().is_empty(),
            "{name}: {:?}",
            doc.component_failures()
        );
        doc
    }
    fn text(doc: &Document, selector: &str) -> String {
        doc.dom()
            .text_content(doc.query(selector).unwrap())
            .trim()
            .to_owned()
    }
    fn click(doc: &mut Document, selector: &str) {
        let node = doc.query(selector).unwrap();
        doc.dispatch_dom_event(node, EventKind::Click);
        settle(doc);
    }

    #[test]
    fn every_document_loads_without_errors_or_component_failures() {
        for fixture in CHECKPOINTS {
            let messages = Arc::new(Messages::default());
            rwg::set_diagnostics(messages.clone());
            let mut doc = Document::new();
            doc.set_viewport(Size::new(1000.0, 720.0));
            doc.load_html(fixture.html);
            settle(&mut doc);
            let errors: Vec<_> = messages
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|d| {
                    d.level >= DiagnosticLevel::Warn
                        || d.message.contains("threw")
                })
                .map(|d| format!("{}: {}", d.target, d.message))
                .collect();
            assert!(
                errors.is_empty(),
                "{} ({}): {errors:?}",
                fixture.name,
                fixture.title
            );
            assert!(doc.component_failures().is_empty(), "{}", fixture.name);
            assert!(
                !doc.display_list().is_empty(),
                "{} did not paint",
                fixture.name
            );
        }
    }
    #[test]
    fn quickstart_responds_to_a_click() {
        let mut doc = page("quickstart");
        click(&mut doc, "#hello");
        assert_eq!(
            text(&doc, "#greeting"),
            "You clicked a native rwg interface."
        );
    }
    #[test]
    fn ported_list_appends_literal_text_and_skips_empty_input() {
        let mut doc = page("porting");
        doc.eval_script("$('#task').value = 'Read <notes>'")
            .unwrap();
        click(&mut doc, "#add");
        click(&mut doc, "#add");
        assert_eq!(text(&doc, "#tasks li"), "Read <notes>");
        assert_eq!(doc.query_all("#tasks li").len(), 1);
        assert!(doc.query("notes").is_none());
    }

    /// Every sample the site shows a picture of (`site/samples`) loads with
    /// no warning, as the page it is: with the shared picture styles.
    #[test]
    fn every_sample_loads_without_warnings() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../samples");
        let css = std::fs::read_to_string(root.join("_shot.css")).unwrap();
        let mut seen = 0;
        for group in std::fs::read_dir(&root).unwrap().flatten() {
            if !group.path().is_dir() {
                continue;
            }
            for f in std::fs::read_dir(group.path()).unwrap().flatten() {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "html") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                let messages = Arc::new(Messages::default());
                rwg::set_diagnostics(messages.clone());
                let mut doc = Document::new();
                doc.set_viewport(Size::new(480.0, 1200.0));
                doc.load_html(&format!("<style>{css}</style>{src}"));
                settle(&mut doc);
                let errors: Vec<_> = messages
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|d| d.level >= DiagnosticLevel::Warn)
                    .map(|d| format!("{}: {}", d.target, d.message))
                    .collect();
                assert!(errors.is_empty(), "{}: {errors:?}", path.display());
                seen += 1;
            }
        }
        assert!(seen > 0, "no samples found");
    }
}
