//! Run: cargo run -p rwg-docs-bridge --example conditional-updates
//! Test: cargo test -p rwg-docs-bridge --example conditional-updates

const PAGE: &str = include_str!("conditional_updates.html");

fn main() {
    if let Err(error) = rwg::run_window("Conditional component updates", PAGE) {
        eprintln!("error: {error:?}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::PAGE;
    use rwg::{Document, Size};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Diagnostics(Mutex<Vec<String>>);

    impl rwg::DiagnosticSink for Diagnostics {
        fn emit(&self, diagnostic: &rwg::Diagnostic) {
            if diagnostic.level >= rwg::DiagnosticLevel::Warn
                || diagnostic.message.contains("threw")
            {
                self.0.lock().unwrap().push(diagnostic.message.to_string());
            }
        }
    }

    fn settle(doc: &mut Document) {
        for _ in 0..4 {
            doc.pump(&mut rwg::CrudeText);
        }
        assert!(doc.component_failures().is_empty());
    }

    fn page() -> (Document, Arc<Diagnostics>) {
        let diagnostics = Arc::new(Diagnostics::default());
        rwg::set_diagnostics(diagnostics.clone());
        let mut doc = Document::new();
        doc.set_viewport(Size::new(800.0, 600.0));
        doc.load_html(PAGE);
        settle(&mut doc);
        assert_eq!(text(&doc, ".summary"), "Rendered: 4 / Grace");
        assert!(diagnostics.0.lock().unwrap().is_empty());
        (doc, diagnostics)
    }

    fn text(doc: &Document, selector: &str) -> String {
        doc.dom().text_content(doc.query(selector).unwrap())
    }

    fn click(doc: &mut Document, selector: &str) {
        doc.dispatch_dom_event(doc.query(selector).unwrap(), rwg::events::EventKind::Click);
        settle(doc);
    }

    #[test]
    fn equal_count_skips_render_but_direct_assignment_can_force_it() {
        let (mut doc, diagnostics) = page();
        click(&mut doc, "button.same");
        assert_eq!(text(&doc, ".renders"), "Render calls: 1");
        click(&mut doc, "button.assign");
        assert_eq!(text(&doc, ".renders"), "Render calls: 2");
        click(&mut doc, "button.change");
        assert_eq!(text(&doc, ".summary"), "Rendered: 5 / Grace");
        assert_eq!(text(&doc, ".renders"), "Render calls: 3");
        click(&mut doc, "button.change");
        assert_eq!(text(&doc, ".renders"), "Render calls: 3");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn mutating_the_same_model_keeps_old_dom_until_explicit_render() {
        let (mut doc, diagnostics) = page();
        click(&mut doc, "button.mutate");
        assert_eq!(text(&doc, "#state"), "Fields: count=4, model.name=Ada");
        assert_eq!(text(&doc, ".summary"), "Rendered: 4 / Grace");
        assert_eq!(text(&doc, ".renders"), "Render calls: 1");
        click(&mut doc, "button.force");
        assert_eq!(text(&doc, ".summary"), "Rendered: 4 / Ada");
        assert_eq!(text(&doc, ".renders"), "Render calls: 2");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn replacing_the_model_renders_even_when_its_content_is_equal() {
        let (mut doc, diagnostics) = page();
        click(&mut doc, "button.mutate");
        doc.eval_script("globalThis.savedModel=$('#demo').model")
            .unwrap();
        click(&mut doc, "button.replace");
        assert_eq!(text(&doc, ".summary"), "Rendered: 4 / Ada");
        assert_eq!(text(&doc, ".renders"), "Render calls: 2");
        assert_eq!(
            doc.eval_script("$('#demo').model!==savedModel").unwrap(),
            "true"
        );
        click(&mut doc, "button.replace");
        assert_eq!(text(&doc, ".renders"), "Render calls: 3");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }
}
