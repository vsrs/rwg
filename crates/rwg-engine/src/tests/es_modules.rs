//! Static module graphs and page-owned JavaScript realms (ADR-0319).
use super::*;

#[test]
fn static_modules_share_dependencies_reexport_live_bindings_and_keep_scope_local() {
    let assets = Assets::new(&[
        (
            "app:///pages/state.js",
            "globalThis.stateRuns=(globalThis.stateRuns||0)+1; export let count=1; export function increment(){count++;}",
        ),
        (
            "app:///pages/left.js",
            "export {count,increment} from './state.js';",
        ),
        (
            "app:///pages/right.js",
            "import * as state from './state.js'; export default state;",
        ),
        (
            "app:///pages/main.js",
            "import {count,increment} from './left.js'; import state from './right.js'; increment(); globalThis.result=[count,state.count,stateRuns,import.meta.url]; const privateName=42;",
        ),
    ]);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script type=module src=main.js></script><script type=module src=main.js></script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "result"), r#"[2,2,1,"app:///pages/main.js"]"#);
    assert_eq!(js(&mut doc, "typeof privateName"), "\"undefined\"");
    assert_eq!(assets.count("app:///pages/state.js"), 1);
}

#[test]
fn component_module_publishes_only_named_element_exports_for_html() {
    let mut doc = Document::new();
    load(
        &mut doc,
        r#"
        <status-card id=card></status-card>
        <script type=module component>
            class Base extends Element {}
            export class StatusCard extends Base { render(){return <b>ready</b>;} }
            export class Data {}
            export function helper() {}
            export default class Hidden extends Element {}
        </script>
        <script type=module>export class Local extends Element {}</script>
    "#,
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(doc.dom().text_content(doc.query("#card").unwrap()), "ready");
    assert_eq!(
        js(&mut doc, "$('#card') instanceof globalThis.StatusCard"),
        "true"
    );
    assert_eq!(
        js(
            &mut doc,
            "['Base','Data','helper','Hidden','default','Local'].some(k=>k in globalThis)"
        ),
        "false"
    );
    load(
        &mut doc,
        "<script>globalThis.fresh = typeof StatusCard;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "fresh"), r#""undefined""#);
}

#[test]
fn component_flag_belongs_to_the_script_and_respects_export_aliases() {
    let assets = Assets::new(&[
        (
            "app:///pages/shared.js",
            "export class Base extends Element {} export class Row extends Base {}",
        ),
        (
            "app:///pages/main.js",
            "import {Base} from './shared.js'; export {Row as ListRow} from './shared.js'; globalThis.runs=(globalThis.runs||0)+1;",
        ),
    ]);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        r#"
        <script type=module src=main.js></script>
        <script type=module>globalThis.before = 'ListRow' in globalThis;</script>
        <script type=module component src=main.js></script>
        <script type=module src=main.js component></script>
        <script type=module>import {Row} from './shared.js'; globalThis.same = globalThis.ListRow === Row;</script>
    "#,
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(
            &mut doc,
            "[before,same,runs,'Row' in globalThis,'Base' in globalThis]"
        ),
        "[false,true,1,false,false]"
    );
    assert_eq!(assets.count("app:///pages/main.js"), 1);
}

#[test]
fn component_module_failures_publish_nothing_and_allow_later_roots() {
    #[derive(Default)]
    struct Sink(Mutex<Vec<String>>);
    impl rwg_diagnostics::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
            self.0.lock().unwrap().push(d.message.clone());
        }
    }
    let sink = Arc::new(Sink::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        r#"
        <script type=module component>export class Taken extends Element {}</script>
        <script type=module>globalThis.original=globalThis.Taken;</script>
        <script type=module component>export class Another extends Element {} export class Taken extends Element {}</script>
        <script type=module component>export class Broken extends Element {} throw Error('failed');</script>
        <script type=module component>export class Later extends Element {}</script>
    "#,
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(
            &mut doc,
            "[original===globalThis.Taken,'Another' in globalThis,'Broken' in globalThis,'Later' in globalThis]"
        ),
        "[true,false,false,true]"
    );
    let messages = sink.0.lock().unwrap().join("\n");
    assert!(
        messages.contains("component export conflicts with global Taken"),
        "{messages}"
    );
}

#[test]
fn cyclic_modules_link_before_execution() {
    crate::host::register_scheme(Assets::new(&[
        (
            "app:///pages/a.js",
            "import {b} from './b.js'; export function a(){return 'A';} globalThis.cycle=a()+b();",
        ),
        (
            "app:///pages/b.js",
            "import {a} from './a.js'; export function b(){return a()+'B';}",
        ),
    ]));
    let mut doc = Document::new();
    load(&mut doc, "<script type=module src=a.js></script>");
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "cycle"), "\"AAB\"");
}

#[test]
fn module_graph_loads_in_background_and_runs_after_classic_scripts_before_ready() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[
        (
            "app:///pages/main.js",
            "import {value} from './slow.js'; order.push(value);",
        ),
        ("app:///pages/slow.js", "export const value='module';"),
    ]);
    assets.held = Some(("app:///pages/slow.js".into(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script>globalThis.order=[]; document.on('DOMContentLoaded',()=>order.push('ready'));</script><script type=module src=main.js></script><script>order.push('classic');</script>",
    );
    until(&mut doc, |_| assets.count("app:///pages/slow.js") == 1);
    assert!(!doc.is_ready());
    assert_eq!(js(&mut doc, "order"), "[\"classic\"]");
    gate.release();
    until(&mut doc, |d| {
        d.inner.borrow().lifecycle.phase == lifecycle::Phase::Complete
    });
    assert_eq!(js(&mut doc, "order"), "[\"classic\",\"module\",\"ready\"]");
}

#[test]
fn inline_modules_resolve_against_document_and_mount_imported_jsx_components() {
    crate::host::register_scheme(Assets::new(&[(
        "app:///pages/components/counter.js",
        "export class Counter extends Element { this(props){this.count=props.count;} render(){return <b>{this.count}</b>;} }",
    )]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<main id=app></main><script type=module>import {Counter} from './components/counter.js'; $('#app').patch(<Counter count={4}/>); globalThis.moduleUrl=import.meta.url;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(doc.dom().text_content(doc.query("#app").unwrap()), "4");
    assert_eq!(js(&mut doc, "moduleUrl"), "\"app:///pages/main.html\"");
}

#[test]
fn bad_graphs_settle_without_running_partial_code_or_blocking_other_roots() {
    crate::host::register_scheme(Assets::new(&[
        (
            "app:///pages/bad.js",
            "import './missing.js'; globalThis.badRan=true;",
        ),
        ("app:///pages/good.js", "globalThis.goodRan=true;"),
    ]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script type=module src=bad.js></script><script type=module src=good.js></script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(&mut doc, "[typeof badRan,goodRan]"),
        "[\"undefined\",true]"
    );
}

#[test]
fn unsupported_dynamic_import_and_top_level_await_fail_before_side_effects() {
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script type=module>globalThis.tlaRan=true; await 1;</script><script type=module>globalThis.dynamicRan=true; const later=()=>import('./later.js');</script><script type=module>globalThis.asyncOk=async()=>await 42;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(&mut doc, "[typeof tlaRan,typeof dynamicRan,typeof asyncOk]"),
        "[\"undefined\",\"undefined\",\"function\"]"
    );
    assert!(
        doc.eval_script("const unsupported=()=>import('./later.js')")
            .is_err()
    );
}

#[test]
fn replacement_starts_a_fresh_realm_and_discards_old_promise_jobs() {
    let seen = Rc::new(Cell::new(0));
    let observed = seen.clone();
    crate::host::expose("recordOldJob", move |_, _| {
        observed.set(observed.get() + 1);
        Ok(rwg_value::Value::Undefined)
    })
    .unwrap();
    let mut doc = Document::new();
    doc.load_html("<script>const pageLocal=1; globalThis.oldGlobal=2;</script>");
    doc.eval_script("Promise.resolve().then(()=>recordOldJob())")
        .unwrap();
    doc.load_html("<script>const pageLocal=3; globalThis.newGlobal=pageLocal;</script>");
    doc.pump(&mut m());
    assert_eq!(
        js(&mut doc, "[typeof oldGlobal,newGlobal,typeof recordOldJob]"),
        "[\"undefined\",3,\"function\"]"
    );
    assert_eq!(seen.get(), 0);
}

#[test]
fn modules_have_new_instances_on_reload_and_in_another_document() {
    crate::host::register_scheme(Assets::new(&[(
        "app:///pages/main.js",
        "globalThis.instances=(globalThis.instances||0)+1;",
    )]));
    let mut one = Document::new();
    let mut two = Document::new();
    for index in 0..3 {
        let doc = if index == 1 { &mut two } else { &mut one };
        load(doc, "<script type=module src=main.js></script>");
        until(doc, Document::is_ready);
        assert_eq!(js(doc, "instances"), "1");
    }
}

#[test]
fn replacement_during_graph_loading_never_executes_old_modules() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[("app:///pages/slow.js", "recordOldModule();")]);
    assets.held = Some(("app:///pages/slow.js".into(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let seen = Rc::new(Cell::new(0));
    let observed = seen.clone();
    crate::host::expose("recordOldModule", move |_, _| {
        observed.set(observed.get() + 1);
        Ok(rwg_value::Value::Undefined)
    })
    .unwrap();
    let mut doc = Document::new();
    load(&mut doc, "<script type=module src=slow.js></script>");
    until(&mut doc, |_| assets.count("app:///pages/slow.js") == 1);
    load(&mut doc, "<script>globalThis.newPage=true;</script>");
    gate.release();
    until(&mut doc, |d| {
        d.resource(&Url::parse("app:///pages/slow.js").unwrap())
            .ready()
            .is_some()
    });
    assert_eq!(seen.get(), 0);
    assert_eq!(js(&mut doc, "newPage"), "true");
}

#[test]
fn strict_scope_errors_and_unsupported_imports_do_not_execute_or_poison_other_modules() {
    crate::host::register_scheme(Assets::new(&[
        ("app:///pages/value.js", "export const value=42;"),
        (
            "app:///pages/missing-export.js",
            "import {absent} from './value.js'; globalThis.badExport=true;",
        ),
        ("app:///pages/throw.js", "throw new Error('module failed');"),
        (
            "app:///pages/good.js",
            "import {value} from './value.js'; globalThis.good=[value,this===undefined];",
        ),
    ]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script type=module src=missing-export.js></script><script type=module src=throw.js></script><script type=module>import value from 'package'; globalThis.bareRan=true;</script><script type=module>import value from './value.js' with {type:'json'}; globalThis.attributesRan=true;</script><script type=module src=good.js></script><script nomodule>globalThis.fallbackRan=true;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(
            &mut doc,
            "[good,typeof badExport,typeof bareRan,typeof attributesRan,typeof fallbackRan]"
        ),
        "[[42,true],\"undefined\",\"undefined\",\"undefined\",\"undefined\"]"
    );
}

#[test]
fn independent_roots_execute_in_document_order_despite_reverse_fetch_completion() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[
        ("app:///pages/first.js", "order.push('first');"),
        ("app:///pages/second.js", "order.push('second');"),
    ]);
    assets.held = Some(("app:///pages/first.js".into(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script>globalThis.order=[];</script><script type=module src=first.js></script><script type=module src=second.js></script>",
    );
    until(&mut doc, |d| {
        d.resource(&Url::parse("app:///pages/second.js").unwrap())
            .ready()
            .is_some()
    });
    assert_eq!(js(&mut doc, "order"), "[]");
    gate.release();
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "order"), "[\"first\",\"second\"]");
}

#[test]
fn module_limits_can_be_lowered_raised_and_survive_page_replacement() {
    let mut doc = Document::new();
    doc.set_module_limits(ModuleLimits {
        max_modules: 2,
        max_source_bytes: 64,
        max_total_source_bytes: 128,
    });
    doc.load_html(&format!(
        "<script type=module>globalThis.tooLarge=true;/*{}*/</script>",
        " ".repeat(65)
    ));
    assert!(doc.is_ready());
    assert_eq!(js(&mut doc, "typeof tooLarge"), "\"undefined\"");
    let html = "<script type=module>export const a=1;</script><script type=module>export const b=2;</script><script type=module>globalThis.third=true;</script>";
    doc.load_html(html);
    assert!(doc.is_ready());
    assert_eq!(js(&mut doc, "typeof third"), "\"undefined\"");
    doc.set_module_limits(ModuleLimits {
        max_modules: 3,
        max_source_bytes: 128,
        max_total_source_bytes: 256,
    });
    doc.load_html(html);
    assert_eq!(js(&mut doc, "third"), "true");
    assert_eq!(doc.module_limits().max_modules, 3);
}

#[test]
fn aggregate_source_limit_is_independent_and_active_loads_keep_their_configuration() {
    crate::host::register_scheme(Assets::new(&[(
        "app:///pages/value.js",
        "export const value=42;",
    )]));
    let mut doc = Document::new();
    doc.set_module_limits(ModuleLimits {
        max_modules: 2,
        max_source_bytes: 128,
        max_total_source_bytes: 64,
    });
    let html =
        "<script type=module>import {value} from './value.js'; globalThis.total=value;</script>";
    load(&mut doc, html);
    doc.set_module_limits(ModuleLimits::default());
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "typeof total"), "\"undefined\"");
    load(&mut doc, html);
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "total"), "42");
}

#[test]
fn explicitly_raised_source_limit_is_not_capped_by_classic_text_resource_limit() {
    let source = format!("export const value=42;/*{}*/", " ".repeat((8 << 20) + 1));
    crate::host::register_scheme(Assets::new(&[("app:///pages/large.js", &source)]));
    let mut doc = Document::new();
    let html =
        "<script type=module>import {value} from './large.js'; globalThis.large=value;</script>";
    load(&mut doc, html);
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "typeof large"), "\"undefined\"");
    doc.set_module_limits(ModuleLimits {
        max_modules: 2,
        max_source_bytes: 9 << 20,
        max_total_source_bytes: 10 << 20,
    });
    load(&mut doc, html);
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "large"), "42");
}

#[test]
fn zero_module_budget_does_not_fetch_sources_or_start_a_runtime() {
    let assets = Assets::new(&[(
        "app:///pages/never.js",
        "throw Error('disabled module ran');",
    )]);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    doc.set_module_limits(ModuleLimits {
        max_modules: 0,
        ..Default::default()
    });
    load(&mut doc, "<script type=module src=never.js></script>");
    doc.pump(&mut m());
    assert!(doc.is_ready());
    assert_eq!(doc.script_heap_bytes(), 0);
    assert_eq!(assets.count("app:///pages/never.js"), 0);
}
