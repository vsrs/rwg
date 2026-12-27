use super::*;
use rwg_js_compiler::{Compiler, Mode};
use rwg_resources::{AppAssets, AppSchemeHandler, Response};

struct Bundle(Vec<(String, Response)>);
impl AppAssets for Bundle {
    fn get(&self, path: &str) -> Option<Response> {
        self.0
            .iter()
            .find(|(name, _)| name == path)
            .map(|(_, response)| response.clone())
    }
}

#[test]
fn component_script_registers_bytecode_exports_before_html_mount() {
    let bytes = Compiler::new()
        .unwrap()
        .compile(
            "card.js",
            "export class InfoCard extends Element { render(){return <b>loaded</b>;} }",
            Mode::Module,
        )
        .unwrap();
    crate::host::register_scheme(AppSchemeHandler::new(Bundle(vec![(
        "card.js".into(),
        Response::module_bytecode(bytes),
    )])));
    let mut doc = Document::new();
    doc.load_html_with_base(
        "<info-card id=card></info-card><script type=module component src=card.js></script>",
        Url::parse("app:///page.html").unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !doc.is_ready() {
        assert!(std::time::Instant::now() < deadline);
        doc.pump(&mut m());
        std::thread::yield_now();
    }
    assert_eq!(
        doc.dom().text_content(doc.query("#card").unwrap()),
        "loaded"
    );
}

#[test]
fn bytecode_mixed_cycle_meta_jsx_and_reload() {
    let c = Compiler::new().unwrap();
    let artifact = c.compile("build/main.js", "import {get} from './dep.js'; export const value=42; globalThis.result=[get(),import.meta.url]; $('#app').patch(<b>{get()}</b>);", Mode::Module).unwrap();
    crate::host::register_scheme(AppSchemeHandler::new(Bundle(vec![
        ("main.js".into(), Response::module_bytecode(artifact)),
        (
            "dep.js".into(),
            Response::new(
                b"import {value} from './main.js'; export function get(){return value;}".to_vec(),
                None,
            ),
        ),
        (
            "classic.js".into(),
            Response::script_bytecode(
                c.compile("classic.js", "globalThis.classic=1;", Mode::Script)
                    .unwrap(),
            ),
        ),
    ])));
    let mut doc = Document::new();
    for _ in 0..3 {
        doc.load_html_with_base("<div id=app></div><script src=classic.js></script><script type=module src=main.js></script>", Url::parse("app:///page.html").unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !doc.is_ready() {
            assert!(std::time::Instant::now() < deadline);
            doc.pump(&mut m());
            std::thread::yield_now();
        }
        assert_eq!(
            doc.eval_script("[classic,result,$('#app').textContent]")
                .unwrap(),
            r#"[1,[42,"app:///main.js"],"42"]"#
        );
    }
}

#[test]
fn bytecode_versions_fail_as_diagnostics_and_independent_roots_run() {
    let c = Compiler::new().unwrap();
    let valid = c
        .compile("bad.js", "globalThis.badRan=true;", Mode::Module)
        .unwrap();
    let mut rwg_bad = valid.clone();
    let offset = rwg_bad
        .windows(rwg_value::bytecode::RWG_VERSION.len())
        .position(|w| w == rwg_value::bytecode::RWG_VERSION.as_bytes())
        .unwrap();
    rwg_bad[offset] = b'9';
    let payload = rwg_value::bytecode::decode(
        &valid,
        rwg_value::bytecode::Kind::Module,
        rwg_rquickjs_version_for_test(),
    )
    .unwrap();
    let quickjs_bad =
        rwg_value::bytecode::encode(payload, rwg_value::bytecode::Kind::Module, "wrong");
    crate::host::register_scheme(AppSchemeHandler::new(Bundle(vec![
        ("rwg.js".into(), Response::module_bytecode(rwg_bad)),
        ("quickjs.js".into(), Response::module_bytecode(quickjs_bad)),
    ])));
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl rwg_diagnostics::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
            self.0.lock().unwrap().push(d.message.clone());
        }
    }
    crate::host::set_diagnostics(Sink(messages.clone()));
    let mut doc = Document::new();
    doc.load_html_with_base("<script type=module src=rwg.js></script><script type=module src=quickjs.js></script><script type=module>globalThis.good=42;</script>", Url::parse("app:///page.html").unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !doc.is_ready() {
        assert!(std::time::Instant::now() < deadline);
        doc.pump(&mut m());
        std::thread::yield_now();
    }
    assert_eq!(
        doc.eval_script("[typeof badRan,good]").unwrap(),
        "[\"undefined\",42]"
    );
    let messages = messages.lock().unwrap().join("\n");
    assert!(
        messages.contains("rwg bytecode version mismatch"),
        "{messages}"
    );
    assert!(
        messages.contains("QuickJS bytecode version mismatch"),
        "{messages}"
    );
}

fn rwg_rquickjs_version_for_test() -> &'static str {
    rwg_js_compiler::quickjs_version()
}

#[test]
fn bytecode_aliases_bind_nested_import_meta_and_have_independent_state() {
    let c = Compiler::new().unwrap();
    let bytes = c.compile("build/old-name.js", "export function url(){return import.meta.url;} export let count=0; export function next(){return ++count;}", Mode::Module).unwrap();
    crate::host::register_scheme(AppSchemeHandler::new(Bundle(vec![
        ("a.js".into(), Response::module_bytecode(bytes.clone())),
        ("b.js".into(), Response::module_bytecode(bytes)),
    ])));
    let mut doc = Document::new();
    doc.load_html_with_base("<script type=module>import * as a from './a.js'; import * as b from './b.js'; globalThis.result=[a.url(),b.url(),a.next(),b.next(),a.next()];</script>", Url::parse("app:///page.html").unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !doc.is_ready() {
        assert!(std::time::Instant::now() < deadline);
        doc.pump(&mut m());
        std::thread::yield_now();
    }
    assert_eq!(
        doc.eval_script("result").unwrap(),
        r#"["app:///a.js","app:///b.js",1,1,2]"#
    );
}

#[test]
fn bytecode_payload_limits_and_wrong_kind_fail_without_execution() {
    let c = Compiler::new().unwrap();
    let module = c
        .compile("module.js", "globalThis.moduleRan=true;", Mode::Module)
        .unwrap();
    let script = c
        .compile("script.js", "globalThis.scriptRan=true;", Mode::Script)
        .unwrap();
    let limit = module.len() - 1;
    crate::host::register_scheme(AppSchemeHandler::new(Bundle(vec![
        (
            "module.js".into(),
            Response::module_bytecode(module.clone()),
        ),
        ("wrong.js".into(), Response::module_bytecode(script)),
        ("classic.js".into(), Response::script_bytecode(module)),
    ])));
    let mut doc = Document::new();
    doc.set_module_limits(ModuleLimits {
        max_source_bytes: limit,
        ..Default::default()
    });
    doc.load_html_with_base(
        "<script type=module src=module.js></script>",
        Url::parse("app:///page.html").unwrap(),
    );
    let settle = |doc: &mut Document| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !doc.is_ready() {
            assert!(std::time::Instant::now() < deadline);
            doc.pump(&mut m());
            std::thread::yield_now();
        }
    };
    settle(&mut doc);
    assert_eq!(
        doc.eval_script("typeof moduleRan").unwrap(),
        "\"undefined\""
    );
    doc.set_module_limits(ModuleLimits::default());
    doc.load_html_with_base("<script src=classic.js></script><script type=module src=wrong.js></script><script>globalThis.good=42;</script>", Url::parse("app:///page.html").unwrap());
    settle(&mut doc);
    assert_eq!(
        doc.eval_script("[typeof moduleRan,typeof scriptRan,good]")
            .unwrap(),
        "[\"undefined\",\"undefined\",42]"
    );
}
