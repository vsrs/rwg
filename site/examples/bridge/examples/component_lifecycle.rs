//! Run: cargo run -p rwg-docs-bridge --example component-lifecycle
//! Test: cargo test -p rwg-docs-bridge --example component-lifecycle

const PAGE: &str = include_str!("component_lifecycle.html");

fn main() {
    if let Err(error) = rwg::run_window("Component lifetime and updates", PAGE) {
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
        for _ in 0..6 {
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
        assert!(diagnostics.0.lock().unwrap().is_empty());
        (doc, diagnostics)
    }

    fn js(doc: &mut Document, code: &str) -> String {
        doc.eval_script(code).unwrap()
    }

    fn text(doc: &Document, selector: &str) -> String {
        doc.dom().text_content(doc.query(selector).unwrap())
    }

    #[test]
    fn local_updates_merge_now_and_render_once_without_new_inputs() {
        let (mut doc, diagnostics) = page();
        assert_eq!(
            js(&mut doc, "lifecycleTrace.map(x => [x[0], ...x.slice(2)])"),
            r#"[["counter.inputs"],["counter.attached"],["counter.render",0]]"#
        );
        js(
            &mut doc,
            "lifecycleTrace.length = 0; const counter = $('#counter'); counter.componentUpdate({count: 1}); counter.componentUpdate({count: 2})",
        );
        assert_eq!(js(&mut doc, "$('#counter').count"), "2");
        assert_eq!(text(&doc, "#counter"), "Clicks: 0");
        settle(&mut doc);
        assert_eq!(text(&doc, "#counter"), "Clicks: 2");
        assert_eq!(
            js(&mut doc, "lifecycleTrace.map(x => [x[0], ...x.slice(2)])"),
            r#"[["counter.render",0],["counter.updated"]]"#
        );
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn parent_delivery_is_synchronous_on_a_mounted_instance_and_keeps_state() {
        let (mut doc, diagnostics) = page();
        js(&mut doc, "$('#counter').componentUpdate({count: 3})");
        settle(&mut doc);
        js(
            &mut doc,
            "globalThis.savedCounter = $('#counter'); lifecycleTrace.length = 0; const demo = $('#demo'); demo.caption = 'Taps'; demo.found = 2; demo.patch(demo.render())",
        );
        assert_eq!(text(&doc, "#counter"), "Taps: 3");
        assert_eq!(js(&mut doc, "$('#counter') === savedCounter"), "true");
        assert_eq!(
            js(&mut doc, "lifecycleTrace.map(x => [x[0], ...x.slice(2)])"),
            r#"[["counter.inputs"],["counter.render",0]]"#
        );
        settle(&mut doc);
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn collapsed_panel_accepts_latest_content_without_resetting_local_state() {
        let (mut doc, diagnostics) = page();
        js(&mut doc, "$('#panel').componentUpdate({expanded: false})");
        settle(&mut doc);
        assert!(doc.query("#panel .result").is_none());
        js(&mut doc, "$('#demo').componentUpdate({found: 9})");
        settle(&mut doc);
        assert_eq!(js(&mut doc, "$('#panel').expanded"), "false");
        assert!(doc.query("#panel .result").is_none());
        js(&mut doc, "$('#panel').componentUpdate({expanded: true})");
        settle(&mut doc);
        assert_eq!(text(&doc, "#panel .result"), "Found: 9");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn keyed_moves_reuse_instances_and_constructor_changes_replace_them() {
        let (mut doc, diagnostics) = page();
        js(
            &mut doc,
            "$('#demo').patch([<Counter key='a' id='a' label='A'/>, <Counter key='b' id='b' label='B'/>])",
        );
        settle(&mut doc);
        js(
            &mut doc,
            "globalThis.savedA = $('#a'); savedA.componentUpdate({count: 7})",
        );
        settle(&mut doc);
        js(
            &mut doc,
            "$('#demo').patch([<Counter key='b' id='b' label='Bee'/>, <Counter key='a' id='a' label='Ay'/>])",
        );
        settle(&mut doc);
        assert_eq!(js(&mut doc, "$('#a') === savedA"), "true");
        assert_eq!(text(&doc, "#a"), "Ay: 7");
        js(
            &mut doc,
            "class OtherCounter extends Counter {} globalThis.OtherCounter = OtherCounter; $('#demo').patch([<OtherCounter key='a' id='a' label='New'/>])",
        );
        settle(&mut doc);
        assert_eq!(js(&mut doc, "$('#a') === savedA"), "false");
        assert_eq!(text(&doc, "#a"), "New: 0");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn removal_skips_queued_render_and_releases_the_window_subscription() {
        let (mut doc, diagnostics) = page();
        js(
            &mut doc,
            "globalThis.removedCounter = $('#counter'); lifecycleTrace.length = 0; removedCounter.componentUpdate({count: 8}); $('#demo').patch([])",
        );
        settle(&mut doc);
        assert_eq!(
            js(&mut doc, "lifecycleTrace.map(x => x[0])"),
            r#"["counter.detached"]"#
        );
        js(
            &mut doc,
            "document.body.dispatchEvent(new Event('reset-counters'))",
        );
        settle(&mut doc);
        assert_eq!(js(&mut doc, "removedCounter.count"), "8");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn jsx_whitespace_participates_in_positional_child_matching() {
        let (mut doc, diagnostics) = page();
        assert_eq!(
            js(
                &mut doc,
                "$('#demo').render().kids.some(k => typeof k === 'string')"
            ),
            "true"
        );
        js(
            &mut doc,
            "globalThis.beforeWhitespaceChange = $('#counter'); $('#demo').patch(<div><Counter id='counter' label='Clicks'/><Panel id='panel' title='Results'><p class='result'>Found: 1</p></Panel></div>)",
        );
        settle(&mut doc);
        assert_eq!(
            js(&mut doc, "$('#counter') === beforeWhitespaceChange"),
            "false"
        );
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn hiding_keeps_the_instance_but_removal_and_recreation_reset_it() {
        let (mut doc, diagnostics) = page();
        js(
            &mut doc,
            "globalThis.hiddenCounter = $('#counter'); hiddenCounter.componentUpdate({count: 4}); hiddenCounter.style.display = 'none'",
        );
        settle(&mut doc);
        js(&mut doc, "$('#demo').componentUpdate({caption: 'Hidden'})");
        settle(&mut doc);
        assert_eq!(js(&mut doc, "$('#counter') === hiddenCounter"), "true");
        assert_eq!(js(&mut doc, "hiddenCounter.count"), "4");
        js(&mut doc, "hiddenCounter.style.display = 'block'");
        settle(&mut doc);
        assert_eq!(text(&doc, "#counter"), "Hidden: 4");
        js(&mut doc, "hiddenCounter.remove()");
        settle(&mut doc);
        js(&mut doc, "$('#demo').componentUpdate()");
        settle(&mut doc);
        assert_eq!(js(&mut doc, "$('#counter') === hiddenCounter"), "false");
        assert_eq!(text(&doc, "#counter"), "Hidden: 0");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn typed_inputs_keep_identity_and_callbacks_are_explicit() {
        let (mut doc, diagnostics) = page();
        js(
            &mut doc,
            "const model = {name: 'Ada'}; let callbackCalls = 0; const callback = () => ++callbackCalls; class Inspector extends Element { this(props, kids) { this.inputs = props; this.content = kids; } render() { return <div>{this.content}</div>; } } $('#demo').patch(<Inspector id='inspector' model={model} onClick={callback} limit={3} enabled={true}><b>child</b>text</Inspector>)",
        );
        settle(&mut doc);
        assert_eq!(
            js(
                &mut doc,
                "const inspector = $('#inspector'); [inspector.inputs.model === model, inspector.inputs.onClick === callback, typeof inspector.inputs.limit, inspector.getAttribute('limit'), inspector.getAttribute('enabled'), inspector.hasAttribute('model'), inspector.hasAttribute('onClick'), inspector.content[0].tag, inspector.content[1]]"
            ),
            r#"[true,true,"number","3","",false,false,"b","text"]"#
        );
        let inspector = doc.query("#inspector").unwrap();
        doc.dispatch_dom_event(inspector, rwg::events::EventKind::Click);
        settle(&mut doc);
        assert_eq!(js(&mut doc, "callbackCalls"), "0");
        assert_eq!(
            js(&mut doc, "inspector.inputs.onClick(); callbackCalls"),
            "1"
        );
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn function_components_forward_keys_only_when_their_output_does() {
        let (mut doc, diagnostics) = page();
        assert_eq!(
            js(
                &mut doc,
                "function Badge(props) { return <span>{props.label}</span>; } function KeyedBadge(props) { return <span key={props.key}>{props.label}</span>; } [(<Badge key='a' label='A'/>).props.key === undefined, (<KeyedBadge key='b' label='B'/>).props.key]"
            ),
            r#"[true,"b"]"#
        );
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn page_replacement_detaches_components_before_resetting_subscriptions() {
        let (mut doc, diagnostics) = page();
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let recorded = events.clone();
        rwg::expose("recordTeardown", move |_, args| {
            recorded.borrow_mut().push(args[0].to_string());
            Ok(rwg::Value::Undefined)
        })
        .unwrap();
        js(
            &mut doc,
            "globalThis.oldCounter = $('#counter'); globalThis.unloads = 0; lifecycleTrace.length = 0; window.addEventListener('unload', () => ++unloads)",
        );
        js(
            &mut doc,
            "window.on('unload',()=>recordTeardown('unload')); const counter=$('#counter'); const detach=counter.detached; counter.detached=function(){recordTeardown('counter.detached');return detach.call(this)}",
        );
        doc.load_html("<p id='replacement'>New page</p>");
        settle(&mut doc);
        assert_eq!(*events.borrow(), ["unload", "counter.detached"]);
        assert_eq!(
            js(&mut doc, "[typeof oldCounter,typeof lifecycleTrace]"),
            "[\"undefined\",\"undefined\"]"
        );
        assert_eq!(text(&doc, "#replacement"), "New page");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }

    #[test]
    fn complete_introductory_html_listings_load_without_script_errors() {
        let diagnostics = Arc::new(Diagnostics::default());
        rwg::set_diagnostics(diagnostics.clone());
        let content =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/content/docs");
        for (page, example) in [
            (
                "getting-started/first-window.mdx",
                Some("examples/hello/src/page.html"),
            ),
            ("html/dialogs.mdx", None),
            ("script/components.md", None),
        ] {
            let source = std::fs::read_to_string(content.join(page))
                .unwrap()
                .replace("\r\n", "\n");
            let html = if let Some(file) = example {
                std::fs::read_to_string(content.join("../../..").join(file)).unwrap()
            } else {
                let (options, listing) = source
                    .split_once("```html")
                    .unwrap()
                    .1
                    .split_once('\n')
                    .unwrap();
                let file = options.split_whitespace().find_map(|option| {
                    option
                        .strip_prefix("file=")
                        .map(|path| path.trim_matches(['"', '\'']))
                });
                if let Some(file) = file {
                    std::fs::read_to_string(content.join("../../..").join(file)).unwrap()
                } else {
                    listing.split_once("\n```").unwrap().0.to_owned()
                }
            };
            let mut doc = Document::new();
            doc.set_viewport(Size::new(800.0, 600.0));
            doc.load_html(&html);
            settle(&mut doc);
            assert!(diagnostics.0.lock().unwrap().is_empty(), "{page}");
            assert!(!doc.display_list().is_empty(), "{page}");
        }
    }

    #[test]
    fn documented_missing_attribute_and_deferred_event_contracts() {
        let (mut doc, diagnostics) = page();
        assert_eq!(
            js(
                &mut doc,
                "$('#counter').getAttribute('absent') === undefined"
            ),
            "true"
        );
        js(
            &mut doc,
            "globalThis.delivered = []; $('#counter').on('book-check', e => delivered.push(e.detail)); globalThis.dispatchReturned = $('#counter').dispatchEvent(new Event('book-check', {detail: 42}))",
        );
        assert_eq!(
            js(&mut doc, "[dispatchReturned, delivered.length]"),
            "[true,0]"
        );
        settle(&mut doc);
        assert_eq!(js(&mut doc, "delivered"), "[42]");
        assert!(diagnostics.0.lock().unwrap().is_empty());
    }
}
