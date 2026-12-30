use super::*;

mod cssom;
mod dataset;
mod startup;
mod view_cache;

#[test]
fn textarea_extension_matches_the_compiled_feature() {
    let e = engine();
    let enabled = if cfg!(feature = "textarea") {
        "true"
    } else {
        "false"
    };
    assert_eq!(
        e.eval("'highlighter' in Element.prototype").unwrap(),
        enabled
    );
    assert_eq!(e.eval("'setMarks' in Element.prototype").unwrap(), enabled);
    assert_eq!(
        e.eval("typeof __rwgHighlight === 'function'").unwrap(),
        enabled
    );
    // Both lifecycle paths must also work when their textarea maps are absent.
    e.eval("__rwgDropNode(123); __rwgResetPageSubscriptions()")
        .unwrap();
    assert_eq!(
        PRELUDE.contains("const __hl = new Map()"),
        cfg!(feature = "textarea")
    );
}

#[test]
fn native_name_conversions_preserve_css_dataset_and_host_rules() {
    let e = engine();
    assert_eq!(e.eval(r#"
      const names=['','foo','Foo','HTMLInput','cssFloat','--MyColor','rowId','a-1-B',
        'a_b-cD','a.b C','\u00e9X','x\u{1f680}Y'];
      names.every(n=>
        __rwg_cssName(n)===(n.startsWith('--')?n:n==='cssFloat'?'float':n.replace(/[A-Z]/g,c=>'-'+c.toLowerCase())) &&
        __rwg_dataName(n,true)===('data-'+n.replace(/[A-Z]/g,c=>'-'+c.toLowerCase())) &&
        __rwg_dataName('data-'+n,false)===n.replace(/-([a-z])/g,(_,c)=>c.toUpperCase()) &&
        __rwg_tag(__rwg_createJsxHost(n))===n.replace(/([a-z0-9])([A-Z])/g,'$1-$2').replace(/[^a-zA-Z0-9_-]/g,'-').toLowerCase()
      )
    "#).unwrap(),"true");
}

/// QuickJS's own heap, including C allocations the global Rust allocator
/// cannot see. Opt in when comparing prelude storage changes.
#[test]
#[ignore = "manual QuickJS retained-view heap measurement"]
fn prelude_live_view_heap_probe() {
    let host = Rc::new(RefCell::new(MockHost::default()));
    let rt = Runtime::new().unwrap();
    let context = Context::full(&rt).unwrap();
    let source = std::env::var("RWG_PRELUDE_HEAP_SOURCE")
        .map(|p| std::fs::read_to_string(p).unwrap())
        .unwrap_or_else(|_| PRELUDE.to_owned());
    let items: usize = std::env::var("RWG_VIEW_CACHE_ITEMS")
        .map(|n| n.parse().unwrap())
        .unwrap_or(1000);
    context.with(|ctx| {
        install_globals(
            &ctx,
            &host,
            &Rc::default(),
            &Rc::new(Cell::new(1)),
            &Diagnostics::default(),
        )
        .unwrap();
        ctx.eval::<(), _>(source).unwrap();
    });
    rt.run_gc();
    let base = rt.memory_usage().memory_used_size;
    context.with(|ctx| ctx.eval::<(),_>(format!("globalThis.items=Array.from({{length:{items}}},(_,i)=>new Element(100+i)); for(const x of items){{x.style;x.dataset}}"))).unwrap();
    rt.run_gc();
    let used = rt.memory_usage().memory_used_size;
    context
        .with(|ctx| ctx.eval::<(), _>("items=null; __rwgResetPageSubscriptions()"))
        .unwrap();
    rt.run_gc();
    let cleanup = rt.memory_usage().memory_used_size;
    println!("prelude_heap items={items} base={base} views={used} after_cleanup={cleanup}");
    assert!(cleanup < used);
}

/// A tiny in-memory host for testing the binding surface.
#[derive(Default)]
struct MockHost {
    created_name: Option<String>,
    attrs: HashMap<(u64, String), String>,
    text: HashMap<u64, String>,
    updates: u32,
    clicked: Vec<u64>,
    dispatched: Vec<(u64, String, String)>,
}
impl BindingHost for MockHost {
    fn query_selector(&mut self, _s: u64, sel: &str) -> u64 {
        if sel == "#a" { 10 } else { 0 }
    }
    fn query_selector_all(&mut self, _s: u64, _sel: &str) -> Vec<u64> {
        vec![10, 11, 12]
    }
    fn closest(&mut self, n: u64, _s: &str) -> u64 {
        n
    }
    fn matches(&mut self, _n: u64, _s: &str) -> bool {
        true
    }
    fn tag_name(&mut self, n: u64) -> Option<String> {
        if n == 99 && self.created_name.is_some() {
            return self.created_name.clone();
        }
        Some(if n == 10 { "div".into() } else { "span".into() })
    }
    fn get_attr(&mut self, n: u64, name: &str) -> Option<String> {
        self.attrs.get(&(n, name.to_string())).cloned()
    }
    fn attr_names(&mut self, n: u64) -> Vec<String> {
        self.attrs
            .keys()
            .filter(|(node, _)| *node == n)
            .map(|(_, name)| name.clone())
            .collect()
    }
    fn attrs(&mut self, n: u64) -> Vec<(String, String)> {
        self.attrs
            .iter()
            .filter(|((node, _), _)| *node == n)
            .map(|((_, name), v)| (name.clone(), v.clone()))
            .collect()
    }
    fn set_attr(&mut self, n: u64, name: &str, v: &str) {
        self.attrs.insert((n, name.to_string()), v.to_string());
    }
    fn remove_attr(&mut self, n: u64, name: &str) {
        self.attrs.remove(&(n, name.to_string()));
    }
    fn class_list(&mut self, _n: u64) -> Vec<String> {
        vec!["x".into()]
    }
    fn set_class(&mut self, _n: u64, _c: &str, _on: bool) {}
    fn set_state(&mut self, _n: u64, _name: &str, _on: bool) {}
    fn has_state(&mut self, _n: u64, name: &str) -> bool {
        name == "hover"
    }
    fn text_content(&mut self, n: u64) -> String {
        self.text.get(&n).cloned().unwrap_or_default()
    }
    fn set_text_content(&mut self, n: u64, t: &str) {
        self.text.insert(n, t.to_string());
    }
    fn set_inner_html(&mut self, _n: u64, _h: &str) {}
    fn get_inner_html(&mut self, _n: u64) -> String {
        String::new()
    }
    fn get_outer_html(&mut self, _n: u64) -> String {
        String::new()
    }
    fn parent(&mut self, _n: u64) -> u64 {
        1
    }
    fn children(&mut self, _n: u64) -> Vec<u64> {
        vec![]
    }
    fn child_nodes(&mut self, _n: u64) -> Vec<u64> {
        vec![]
    }
    fn append_child(&mut self, _p: u64, _c: u64) {}
    fn insert_before(&mut self, _p: u64, _c: u64, _r: u64) {}
    fn remove_node(&mut self, _n: u64) {}
    fn create_element(&mut self, t: &str) -> u64 {
        self.created_name = Some(t.to_owned());
        99
    }
    fn create_text(&mut self, _t: &str) -> u64 {
        98
    }
    fn set_node_text(&mut self, n: u64, t: &str) {
        self.text.insert(n, t.to_string());
    }
    fn document_element(&mut self) -> u64 {
        1
    }
    fn document_node(&mut self) -> u64 {
        5000
    }
    fn body_element(&mut self) -> u64 {
        2
    }
    fn element_by_id(&mut self, id: &str) -> u64 {
        if id == "a" { 10 } else { 0 }
    }
    fn invoke(&mut self, n: u64, method: &str, args: &[Value]) -> Option<Result<Value, String>> {
        match method {
            "sum" => Some(Ok(Value::Float(
                args.iter().filter_map(|v| v.as_f64()).sum(),
            ))),
            "echo" => Some(Ok(Value::Array(args.to_vec()))),
            "void" => Some(Ok(Value::Undefined)),
            "fail" => Some(Err("bad input".to_string())),
            _ => {
                self.clicked.push(n);
                None
            }
        }
    }
    fn dispatch_event(&mut self, n: u64, ty: &str, _b: bool, _c: bool, detail: &str) {
        self.dispatched
            .push((n, ty.to_string(), detail.to_string()));
    }
    fn request_update(&mut self) {
        self.updates += 1;
    }
}

fn engine() -> ScriptEngine<MockHost> {
    ScriptEngine::new(Rc::new(RefCell::new(MockHost::default()))).unwrap()
}

#[test]
fn numeric_map_keys_keep_identity_after_growth_and_deletion() {
    let e = engine();
    assert_eq!(
        e.eval(
            r#"(() => {
        const first = 2 ** 32, map = new Map(), ids = new Set();
        for (let i = 0; i < 4096; i++) {
            map.set(first + i, i);
            ids.add(first + i);
        }
        for (let i = 0; i < 4096; i += 2) {
            map.delete(first + i);
            ids.delete(first + i);
        }
        for (let i = 0; i < 4096; i++) {
            if (ids.has(first + i) !== Boolean(i % 2)) return false;
            if (map.get(first + i) !== (i % 2 ? i : undefined)) return false;
        }
        map.set(-0, 1).set(NaN, 2).set(1, 3);
        return map.get(+0) === 1 && map.get(0 / 0) === 2 && map.get(1.0) === 3
            && map.keys().next().value === first + 1;
    })()"#
        )
        .unwrap(),
        "true"
    );
}

#[test]
fn eval_basic() {
    let e = engine();
    assert_eq!(e.eval("40 + 2").unwrap(), "42");
    assert_eq!(e.eval("'a' + 'b'").unwrap(), "\"ab\"");
}

#[test]
fn system_dialog_methods_follow_the_build_feature() {
    let e = engine();
    let expected = if cfg!(feature = "system-dialogs") {
        "function,function,function,function,function,function"
    } else {
        "undefined,undefined,undefined,undefined,undefined,undefined"
    };
    assert_eq!(e.eval("[typeof window.openFile,typeof window.saveFile,typeof window.openFileAsync,typeof window.saveFileAsync,typeof window.openFolder,typeof window.openFolderAsync].join(',')").unwrap(), format!("\"{expected}\""));
}

#[test]
fn pascal_case_and_ident_helpers() {
    assert_eq!(pascal_case("user-card"), "UserCard");
    assert_eq!(pascal_case("user_card"), "UserCard");
    assert_eq!(pascal_case("usercard"), "Usercard");
    assert_eq!(pascal_case("a-b-c"), "ABC");
    assert_eq!(pascal_case(""), "");
    assert!(is_js_ident("UserCard") && is_js_ident("_x$9"));
    assert!(!is_js_ident("user-card") && !is_js_ident("9x") && !is_js_ident(""));
    assert_eq!(component_key(None, "user-card"), "user-card");
    assert_eq!(component_key(Some("a::b"), "c"), "a::b::c");
}

#[test]
fn value_to_json_covers_every_variant() {
    use rwg_value::{Angle, Bytes, Color, DateTime, Duration, Length, Symbol};

    assert_eq!(value_to_json(&Value::Undefined), "null");
    assert_eq!(value_to_json(&Value::Null), "null");
    assert_eq!(value_to_json(&Value::Bool(true)), "true");
    assert_eq!(value_to_json(&Value::Int(-7)), "-7");
    assert_eq!(value_to_json(&Value::Int64(9_000_000_000)), "9000000000");
    assert_eq!(value_to_json(&Value::Float(1.5)), "1.5");
    // non-finite floats degrade to null (valid JSON)
    assert_eq!(value_to_json(&Value::Float(f64::INFINITY)), "null");
    assert_eq!(value_to_json(&Value::Float(f64::NAN)), "null");
    assert_eq!(
        value_to_json(&Value::string("hi \"x\"")),
        "\"hi \\\"x\\\"\""
    );
    assert_eq!(value_to_json(&Value::Symbol(Symbol(3))), "null");
    assert_eq!(value_to_json(&Value::Length(Length::dip(12.0))), "12");
    assert_eq!(value_to_json(&Value::Duration(Duration::ms(2500.0))), "2.5");
    assert_eq!(value_to_json(&Value::Angle(Angle::deg(180.0))), {
        std::f64::consts::PI.to_string()
    });
    assert_eq!(
        value_to_json(&Value::Color(Color::rgba(0x11, 0x22, 0x33, 0xff))),
        "\"#FF112233\""
    );
    assert_eq!(value_to_json(&Value::Range(2, 9)), "[2,9]");
    assert_eq!(
        value_to_json(&Value::Date(DateTime {
            ms: 1000,
            has_time: true,
            utc: true
        })),
        "1000"
    );
    assert_eq!(
        value_to_json(&Value::Bytes(Bytes::new(vec![1, 2, 3]))),
        "[bytes;3]"
    );
    assert_eq!(
        value_to_json(&Value::Array(vec![Value::Int(1), Value::string("a")])),
        "[1,\"a\"]"
    );
    assert_eq!(
        value_to_json(&Value::Map(vec![(Value::string("k"), Value::Bool(false))])),
        "{\"k\":false}"
    );
}

#[test]
fn json_string_escaping() {
    // control chars, quote, backslash, tab/newline/return
    assert_eq!(
        Value::string("a\tb\nc\r\"\\\u{1}").to_json(),
        "\"a\\tb\\nc\\r\\\"\\\\\\u0001\""
    );
}

#[test]
fn resolve_component_bare_pascal_then_verbatim() {
    let e = engine();
    e.eval("class UserCard extends Element { hi(){return 42;} }")
        .unwrap();
    e.eval("class my_widget extends Element {}").unwrap();

    assert_eq!(
        e.resolve_component(None, "user-card").unwrap(),
        ComponentResolution::Registered
    );
    assert_eq!(
        e.eval("__rwg_components.get('user-card') === UserCard")
            .unwrap(),
        "true"
    );
    // constructible via the registry
    assert_eq!(
        e.eval("new (__rwg_components.get('user-card'))(0).hi()")
            .unwrap(),
        "42"
    );

    // no PascalCase match -> falls back to the verbatim (snake) name
    assert_eq!(
        e.resolve_component(None, "my_widget").unwrap(),
        ComponentResolution::Registered
    );
    assert_eq!(
        e.eval("__rwg_components.get('my_widget') === my_widget")
            .unwrap(),
        "true"
    );
}

#[test]
fn probe_els_visible_and_component_ctor_wires_identity() {
    let e = engine();
    // `const __els` in the prelude is a global lexical binding, reachable
    // from a later global eval (same as top-level classes).
    assert_eq!(e.eval("typeof __els").unwrap(), "\"object\"");
    e.eval("class Uc extends Element { attached(){ this.setAttribute('mounted','1'); } }")
        .unwrap();
    assert_eq!(
        e.resolve_component(None, "uc").unwrap(),
        ComponentResolution::Registered
    );
    e.eval(
        "const inst = new (__rwg_components.get('uc'))(10); __els.set(10, inst); inst.attached();",
    )
    .unwrap();
    // __rwg_makeElement now returns the same instance for node 10
    assert_eq!(
        e.eval("__rwg_makeElement(10) === __els.get(10)").unwrap(),
        "true"
    );
}

#[test]
fn resolve_component_namespaced_verbatim() {
    let e = engine();
    e.eval("const widgets = { forms: { UserCard: class extends Element {} } };")
        .unwrap();
    assert_eq!(
        e.resolve_component(Some("widgets::forms"), "user-card")
            .unwrap(),
        ComponentResolution::Registered
    );
    assert_eq!(
        e.eval("__rwg_components.get('widgets::forms::user-card') === widgets.forms.UserCard")
            .unwrap(),
        "true"
    );
}

#[test]
fn resolve_component_missing_and_wrong_type_and_invalid_ns() {
    let e = engine();
    e.eval("class NotIt {}").unwrap(); // plain class, not an Element
    e.eval("const bag = { thing: 5 };").unwrap();

    assert_eq!(
        e.resolve_component(None, "nope-nope").unwrap(),
        ComponentResolution::Missing
    );
    assert_eq!(
        e.resolve_component(None, "not-it").unwrap(),
        ComponentResolution::NotAComponent
    );
    assert_eq!(
        e.resolve_component(Some("bag"), "thing").unwrap(),
        ComponentResolution::NotAComponent
    );
    // `bad-ns` is not an identifier -> never probed
    assert_eq!(
        e.resolve_component(Some("bad-ns::x"), "y").unwrap(),
        ComponentResolution::Invalid
    );
}

#[test]
fn dom_read_write_from_js() {
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         if (a.tagName.toLowerCase() !== 'div') throw new Error('tag');
         a.setAttribute('data-x', '7');
         a.textContent = 'hello';",
    )
    .unwrap();
    let host = e.host.borrow();
    assert_eq!(
        host.attrs
            .get(&(10, "data-x".to_string()))
            .map(String::as_str),
        Some("7")
    );
    assert_eq!(host.text.get(&10).map(String::as_str), Some("hello"));
    assert!(host.updates >= 2);
}

#[test]
fn get_element_by_id_uses_the_native_primitive() {
    let e = engine();
    // MockHost::element_by_id maps "a" -> 10, everything else -> 0
    assert_eq!(
        e.eval("document.getElementById('a').tagName").unwrap(),
        "\"div\""
    );
    assert_eq!(e.eval("document.getElementById('nope')").unwrap(), "null");
}

#[test]
fn query_all_and_classlist() {
    let e = engine();
    let out = e
        .eval("document.querySelectorAll('span').map(el => el.id).length")
        .unwrap();
    assert_eq!(out, "3");
    assert_eq!(
        e.eval("document.querySelector('#a').classList[0]").unwrap(),
        "\"x\""
    );
}

#[test]
fn events_dispatch_and_prevent() {
    let e = engine();
    e.eval(
        "globalThis.hits = 0;
         const a = document.querySelector('#a');
         a.on('click', ev => { globalThis.hits++; ev.preventDefault(); });",
    )
    .unwrap();
    assert_eq!(e.listener_count(), 1);
    let out = e.dispatch_event(10, "click", 10, false).unwrap();
    assert!(out.prevented);
    assert!(!out.stop_propagation);
    assert_eq!(e.eval("globalThis.hits").unwrap(), "1");
    e.dispatch_event(10, "click", 10, false).unwrap();
    assert_eq!(e.eval("globalThis.hits").unwrap(), "2");
}

#[test]
fn window_listener_registers_and_fires_with_window_as_current_target() {
    let e = engine();
    e.eval(
        "globalThis.log = [];
         window.addEventListener('navigate', ev => {
             globalThis.log.push(ev.type + ':' + (ev.currentTarget === window) + ':' + !!ev.atWindow);
             ev.preventDefault();
         });",
    )
    .unwrap();
    assert_eq!(e.listener_count(), 1);

    // engine fires the window step with the reserved key; target is the <a>
    let out = e.dispatch_event(WINDOW_KEY, "navigate", 10, false).unwrap();
    assert!(out.prevented);
    assert_eq!(
        e.eval("globalThis.log[0]").unwrap(),
        "\"navigate:true:true\""
    );

    // capture flag is honoured - a bubble-phase fire doesn't hit a capture listener
    e.eval("window.addEventListener('nav2', () => globalThis.log.push('cap'), {capture:true});")
        .unwrap();
    e.dispatch_event(WINDOW_KEY, "nav2", 10, false).unwrap();
    assert_eq!(e.eval("globalThis.log.length").unwrap(), "1");
    e.dispatch_event(WINDOW_KEY, "nav2", 10, true).unwrap();
    assert_eq!(e.eval("globalThis.log.at(-1)").unwrap(), "\"cap\"");

    // removeEventListener by identity clears it and drops the native listener
    e.eval(
        "globalThis.h = () => globalThis.log.push('h');
         window.addEventListener('gone', globalThis.h);
         window.removeEventListener('gone', globalThis.h);",
    )
    .unwrap();
    e.dispatch_event(WINDOW_KEY, "gone", 10, false).unwrap();
    assert_eq!(e.eval("globalThis.log.includes('h')").unwrap(), "false");
}

#[test]
fn stop_propagation_reported() {
    let e = engine();
    e.eval("document.querySelector('#a').on('click', ev => ev.stopPropagation());")
        .unwrap();
    let out = e.dispatch_event(10, "click", 10, false).unwrap();
    assert!(out.stop_propagation);
    assert!(!out.prevented);
}

#[test]
fn once_listener_and_drop() {
    let e = engine();
    e.eval("document.querySelector('#a').on('click', () => {}, {once:true});")
        .unwrap();
    assert_eq!(e.listener_count(), 1);
    e.dispatch_event(10, "click", 10, false).unwrap();
    assert_eq!(e.listener_count(), 0);

    e.eval("document.querySelector('#a').on('mouseover', () => {});")
        .unwrap();
    assert_eq!(e.listener_count(), 1);
    e.drop_node_listeners(10);
    assert_eq!(e.listener_count(), 0);
}

#[test]
fn invoke_roundtrips_values() {
    let e = engine();
    assert_eq!(
        e.eval("document.querySelector('#a').invoke('sum', 2, 3, 4.5)")
            .unwrap(),
        "9.5"
    );
    // js_to_value: bool, string and (nested) array args survive the trip
    assert_eq!(
        e.eval("JSON.stringify(document.querySelector('#a').invoke('echo', true, 'hi', [1, 2]))")
            .unwrap(),
        "\"[true,\\\"hi\\\",[1,2]]\""
    );
    // non-ASCII crosses intact; a lone surrogate isn't UTF-8 and comes
    // over as "" (ADR-0126)
    assert_eq!(
        e.eval("JSON.stringify(document.querySelector('#a').invoke('echo', 'дом 🏠', '\\uD800'))")
            .unwrap(),
        "\"[\\\"дом 🏠\\\",\\\"\\\"]\""
    );
}

/// ADR-0132: `invoke` throws a `TypeError` for a method nobody handles
/// and an `Error` with the native message for a failure; a native
/// `undefined` arrives as `undefined`; `xcall` is gone.
#[test]
fn invoke_errors() {
    let e = engine();
    let el = "document.querySelector('#a')";
    let caught = |m: &str| {
        e.eval(&format!(
            "(() => {{ try {{ {el}.invoke('{m}'); return 'no throw'; }} \
             catch (x) {{ return x.constructor.name + ': ' + x.message; }} }})()"
        ))
        .unwrap()
    };
    assert_eq!(
        caught("nope"),
        "\"TypeError: no native method 'nope' on <div>\""
    );
    assert_eq!(caught("fail"), "\"Error: bad input\"");
    assert_eq!(
        e.eval(&format!("{el}.invoke('void') === undefined"))
            .unwrap(),
        "true"
    );
    assert_eq!(e.eval(&format!("'xcall' in {el}")).unwrap(), "false");
}

/// ADR-0132: declared names become the element's own methods; the DOM
/// API, `then` and non-declared names stay untouched; a new set
/// replaces the old one, an empty one removes them.
#[test]
fn native_methods_become_element_methods() {
    let e = engine();
    let el = "document.querySelector('#a')";
    // set before the wrapper exists: applied when it's made
    e.set_native_methods(
        10,
        ["sum", "closest", "then", "echo"]
            .map(String::from)
            .to_vec(),
    )
    .unwrap();
    assert_eq!(e.eval(&format!("{el}.sum(1, 2, 3)")).unwrap(), "6");
    assert_eq!(
        e.eval(&format!("JSON.stringify({el}.echo('x'))")).unwrap(),
        "\"[\\\"x\\\"]\""
    );
    // the DOM API wins; `then` never becomes a method (no thenable)
    assert_eq!(
        e.eval(&format!("{el}.closest === Element.prototype.closest"))
            .unwrap(),
        "true"
    );
    assert_eq!(e.eval(&format!("'then' in {el}")).unwrap(), "false");
    // not enumerable: `Object.keys` shows only the wrapper's own data
    assert_eq!(
        e.eval(&format!("JSON.stringify(Object.keys({el}))"))
            .unwrap(),
        "\"[\\\"nid\\\"]\""
    );
    // set again on the live wrapper: replaced
    e.set_native_methods(10, vec!["echo".into()]).unwrap();
    assert_eq!(e.eval(&format!("'sum' in {el}")).unwrap(), "false");
    assert_eq!(
        e.eval(&format!("typeof {el}.echo")).unwrap(),
        "\"function\""
    );
    e.set_native_methods(10, Vec::new()).unwrap();
    assert_eq!(e.eval(&format!("'echo' in {el}")).unwrap(), "false");
}

#[test]
fn no_native_object_graph_so_no_gc_leak() {
    // ADR-0009 spike: a listener closure that captures its own Element is
    // dropped when the node is removed - no cycle survives.
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         a.on('click', function reentrant() { a.textContent = a.tagName; });",
    )
    .unwrap();
    assert_eq!(e.listener_count(), 1);
    e.eval("document.querySelector('#a').remove();").unwrap();
    assert_eq!(e.listener_count(), 0, "listener not reclaimed on remove()");
}

#[test]
fn eval_syntax_and_runtime_errors_are_errors() {
    let e = engine();
    assert!(e.eval("this is not js (((").is_err());
    assert!(e.eval("throw new Error('boom')").is_err());
    assert!(e.eval("undefinedFn()").is_err());
    // a good eval after a bad one still works (context not poisoned)
    assert_eq!(e.eval("1 + 1").unwrap(), "2");
}

#[test]
fn element_dom_navigation_and_mutation() {
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         globalThis.p = a.parentElement.id !== undefined;
         a.setAttribute('x','1');
         if (a.getAttribute('x') !== '1') throw 'get';
         if (!a.hasAttribute('x')) throw 'hasAttribute';
         a.removeAttribute('x');
         if (a.getAttribute('x') != null) throw 'still there';
         a.classList.toggle('on');
         const fresh = document.createElement('b');
         a.appendChild(fresh);
         globalThis.ok = typeof fresh.tagName === 'string';",
    )
    .unwrap();
    assert_eq!(e.eval("globalThis.ok").unwrap(), "true");
    let h = e.host.borrow();
    assert!(!h.attrs.contains_key(&(10, "x".to_string())));
}

#[test]
fn document_body_and_matches_and_closest() {
    let e = engine();
    e.eval(
        "if (!document.body) throw 'no body';
         if (!document.documentElement) throw 'no root';
         const a = document.querySelector('#a');
         if (!a.matches('div')) throw 'matches';
         if (a.closest('x').id === undefined) throw 'closest';",
    )
    .unwrap();
}

#[test]
fn console_log_and_stringify_shapes() {
    let e = engine();
    // console.log must not throw for assorted types
    e.eval("console.log('s', 1, true, null, undefined, {a:1}, [1,2])")
        .unwrap();
    assert_eq!(e.eval("({}).toString ? 'ok' : 'no'").unwrap(), "\"ok\"");
    assert_eq!(e.eval("JSON.stringify([1,2,3])").unwrap(), "\"[1,2,3]\"");
    assert_eq!(e.eval("null").unwrap(), "null");
    assert_eq!(e.eval("undefined").unwrap(), "undefined");
    assert_eq!(e.eval("true").unwrap(), "true");
}

#[test]
fn promise_jobs_run_via_run_jobs() {
    let e = engine();
    e.eval("globalThis.done = 0; Promise.resolve().then(() => { globalThis.done = 1; });")
        .unwrap();
    // microtask hasn't run yet
    assert_eq!(e.eval("globalThis.done").unwrap(), "0");
    while e.run_jobs() {}
    assert_eq!(e.eval("globalThis.done").unwrap(), "1");
}

#[test]
fn dispatch_event_with_a_throwing_listener_does_not_abort() {
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         a.on('click', () => { throw new Error('listener boom'); });
         a.on('click', () => { globalThis.second = true; });",
    )
    .unwrap();
    // the dispatch itself returns Ok; the second listener still runs
    let _ = e.dispatch_event(10, "click", 10, false).unwrap();
    assert_eq!(e.eval("globalThis.second").unwrap(), "true");
}

#[test]
fn off_removes_a_listener_by_id() {
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         globalThis.n = 0;
         globalThis.lid = a.on('click', () => { globalThis.n++; });",
    )
    .unwrap();
    assert_eq!(e.listener_count(), 1);
    e.dispatch_event(10, "click", 10, false).unwrap();
    e.eval("document.querySelector('#a').off(globalThis.lid)")
        .unwrap();
    assert_eq!(e.listener_count(), 0);
    e.dispatch_event(10, "click", 10, false).unwrap();
    assert_eq!(e.eval("globalThis.n").unwrap(), "1");
}

#[test]
fn listeners_fire_in_registration_order() {
    // ADR-0135: enough listeners on one node that a hash order would
    // show; one removed in the middle, one `once`
    let e = engine();
    e.eval(
        "const a = document.querySelector('#a');
         globalThis.log = [];
         globalThis.ids = [];
         for (let i = 0; i < 16; i++)
           globalThis.ids.push(a.on('click', () => globalThis.log.push(i), { once: i == 3 }));
         a.off(globalThis.ids[7]);
         window.addEventListener('click', () => globalThis.log.push('w'));",
    )
    .unwrap();
    assert!(e.has_listeners(10, "click", false));
    assert!(!e.has_listeners(10, "click", true));
    assert!(!e.has_listeners(10, "keydown", false));
    assert!(!e.has_listeners(11, "click", false));

    e.dispatch_event(10, "click", 10, false).unwrap();
    e.dispatch_event(10, "click", 10, false).unwrap();
    let once: Vec<String> = (0..16).filter(|&i| i != 7).map(|i| i.to_string()).collect();
    let again: Vec<String> = (0..16)
        .filter(|&i| i != 7 && i != 3)
        .map(|i| i.to_string())
        .collect();
    assert_eq!(
        e.eval("globalThis.log.join()").unwrap(),
        format!("\"{},{}\"", once.join(","), again.join(","))
    );
    assert_eq!(e.listener_count(), 15); // 14 on #a, 1 on the window

    e.drop_node_listeners(10);
    assert!(!e.has_listeners(10, "click", false));
    assert!(e.has_listeners(WINDOW_KEY, "click", false));
    assert_eq!(e.listener_count(), 1);
}

// -- Reactor / JSX (ADR-0035, step A) ----------------------------------

#[test]
fn multiline_jsx_preserves_error_locations() {
    let cases = [
        (
            "const nodes = [\n  <a\n    class='x'>\n  </a>\n\n  <b class='y'/>\n];",
            6,
        ),
        ("const node = <a\n  value={\n    1 +\n  }\n/>;", 4),
        ("const node = <div>\n  <a>{1 +\n  }</a>\n</div>;", 3),
        ("const node = <a title='one\ntwo'>\ntext\n</b>;", 4),
        (
            "const node = <a>\none\n</a>;\n\nthrow Error('after JSX');",
            5,
        ),
        (
            "const node = <a>one\u{2028}two\u{2029}three</a>;\nthrow Error('after JSX');",
            4,
        ),
    ];
    for (source, line) in cases {
        for separator in ["\n", "\r\n", "\r"] {
            let e = engine();
            let source = source.replace('\n', separator);
            let error = e.eval(&source).unwrap_err().to_string();
            assert!(
                error.contains(&format!(":{line}:")),
                "expected line {line} for {source:?}: {error}"
            );
        }
    }
}

#[test]
fn jsx_compiles_to_a_virtual_node() {
    let e = engine();
    assert_eq!(e.eval("(<div id='x'>hi</div>).tag").unwrap(), "\"div\"");
    assert_eq!(e.eval("(<a href='/y' />).props.href").unwrap(), "\"/y\"");
    // a bare attribute is boolean-true
    assert_eq!(
        e.eval("(<input disabled/>).props.disabled").unwrap(),
        "true"
    );
    // adjacent text + interpolation coalesce into one string kid
    assert_eq!(
        e.eval("JSON.stringify((<p>x{1 + 1}</p>).kids)").unwrap(),
        "\"[\\\"x2\\\"]\""
    );
    // a nested element breaks the run: [text, vnode, text]
    assert_eq!(e.eval("(<p>a<b>c</b>d</p>).kids.length").unwrap(), "3");
    assert_eq!(e.eval("(<p>a<b>c</b>d</p>).kids[1].tag").unwrap(), "\"b\"");
    assert_eq!(e.eval("(<p>a<b>c</b>d</p>).kids[2]").unwrap(), "\"d\"");
}

#[test]
fn jsx_children_flatten_and_drop_empties() {
    let e = engine();
    assert_eq!(
        e.eval("(<ul>{[1, 2, 3].map(n => <li>{n}</li>)}</ul>).kids.length")
            .unwrap(),
        "3"
    );
    assert_eq!(
        e.eval("(<ul>{null}{false}{undefined}<li/>{0}</ul>).kids.length")
            .unwrap(),
        "2" // the <li/> and the "0"
    );
}

#[test]
fn jsx_spread_attributes_merge() {
    let e = engine();
    assert_eq!(
        e.eval("(<div {...{a: '1', b: '2'}} b='3' />).props.b")
            .unwrap(),
        "\"3\""
    );
    assert_eq!(e.eval("(<div {...{a: '1'}} />).props.a").unwrap(), "\"1\"");
}

#[test]
fn jsx_tag_shorthands_class_id_type() {
    let e = engine();
    assert_eq!(e.eval("(<button.do/>).tag").unwrap(), "\"button\"");
    assert_eq!(e.eval("(<button.do/>).props.class").unwrap(), "\"do\"");
    assert_eq!(e.eval("(<div#main.card.big/>).tag").unwrap(), "\"div\"");
    assert_eq!(
        e.eval("(<div#main.card.big/>).props.id").unwrap(),
        "\"main\""
    );
    assert_eq!(
        e.eval("(<div#main.card.big/>).props.class").unwrap(),
        "\"card big\""
    );
    assert_eq!(e.eval("(<input|text/>).tag").unwrap(), "\"input\"");
    assert_eq!(e.eval("(<input|text/>).props.type").unwrap(), "\"text\"");
    // explicit props win / merge
    assert_eq!(
        e.eval("(<span.a class='b'/>).props.class").unwrap(),
        "\"b a\""
    );
    assert_eq!(
        e.eval("(<input|text type='password'/>).props.type")
            .unwrap(),
        "\"password\""
    );
    // no shorthand chars -> untouched
    assert_eq!(e.eval("(<div/>).tag").unwrap(), "\"div\"");
    // no base name at all -> defaults to div (Emmet-style: "just give me
    // a div with this class/id")
    assert_eq!(e.eval("(<.foo/>).tag").unwrap(), "\"div\"");
    assert_eq!(e.eval("(<.foo/>).props.class").unwrap(), "\"foo\"");
    assert_eq!(e.eval("(<#bar/>).tag").unwrap(), "\"div\"");
    assert_eq!(e.eval("(<#bar/>).props.id").unwrap(), "\"bar\"");
}

#[test]
fn jsx_function_component_is_expanded_inline() {
    let e = engine();
    e.eval("function Hi(p, kids) { return <h1 class='g'>{p.name}{kids}</h1>; }")
        .unwrap();
    assert_eq!(e.eval("(<Hi name='Bob'>!</Hi>).tag").unwrap(), "\"h1\"");
    assert_eq!(
        e.eval("(<Hi name='Bob'>!</Hi>).props.class").unwrap(),
        "\"g\""
    );
    // {p.name} then the spread-in {kids} coalesce
    assert_eq!(
        e.eval("JSON.stringify((<Hi name='Bob'>!</Hi>).kids)")
            .unwrap(),
        "\"[\\\"Bob!\\\"]\""
    );
}

#[test]
fn jsx_element_subclass_stays_a_node_carrying_the_class() {
    let e = engine();
    e.eval("class Clock extends Element { render() { return <b/>; } }")
        .unwrap();
    assert_eq!(
        e.eval("(<Clock ticks='1'/>).tag === Clock").unwrap(),
        "true"
    );
    assert_eq!(e.eval("(<Clock ticks='1'/>).props.ticks").unwrap(), "\"1\"");
}

/// A microtask that throws neither stops the ones after it nor leaves an
/// exception behind for the next evaluation (ADR-0219: rquickjs 0.14
/// clears a job's pending exception).
#[test]
fn a_throwing_microtask_neither_stops_the_queue_nor_leaks() {
    let e = engine();
    e.eval(
        "globalThis.after = 0;\
         queueMicrotask(() => { throw new Error('x') });\
         queueMicrotask(() => { after = 1 });",
    )
    .unwrap();
    assert!(e.run_jobs());
    assert_eq!(e.eval("after").unwrap(), "1");
    assert_eq!(e.eval("1 + 1").unwrap(), "2");
}

/// A host that implements only what it must: the script's other APIs fall
/// back quietly, none of them throws - the defaults `BindingHost` gives.
#[test]
fn a_minimal_host_answers_the_rest_quietly() {
    let e = engine();
    let r = e
        .eval(
            "const a = document.querySelector('#a');
             const out = {};
             const t = (k, f) => { try { out[k] = f(); } catch (err) { out[k] = 'threw ' + err; } };
             t('title', () => document.title);
             t('setTitle', () => { document.title = 'x'; return document.title; });
             t('focus', () => { a.focus(); a.blur(); return 'ok'; });
             t('active', () => document.activeElement === null ? 'null' : typeof document.activeElement);
             t('mutations', () => { const o = new MutationObserver(() => {}); o.observe(a, { childList: true, subtree: true }); return o.takeRecords().length; });
             t('resize', () => { new ResizeObserver(() => {}).observe(a); return 'ok'; });
             t('timer', () => { const id = setTimeout(() => {}, 10); clearTimeout(id); return typeof id; });
             t('frame', () => typeof requestAnimationFrame(() => {}));
             t('scope', () => { a.disabledScope = true; return a.disabledScope; });
             t('target', () => a.controlTarget === null ? 'null' : typeof a.controlTarget);
             t('scroll', () => { a.scrollTo(0, 10); a.scrollBy(0, 5); a.scrollIntoView(); return [a.scrollLeft, a.scrollTop].join(','); });
             t('rect', () => { const r = a.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(','); });
             t('style', () => getComputedStyle(a).getPropertyValue('color'));
             t('animate', () => { const an = a.animate([{ opacity: 0 }, { opacity: 1 }], 100); an.cancel(); return 'ok'; });
             t('property', () => typeof a.noSuchProperty);
             Object.entries(out).map(([k, v]) => k + '=' + v).join(' ')",
        )
        .unwrap();
    // nothing on the page, nowhere: no title, no focus, no box, no style,
    // no scroll, no behavior property; the calls themselves just return
    assert_eq!(
        r,
        r#""title= setTitle= focus=ok active=null mutations=0 resize=ok timer=number frame=number scope=false target=null scroll=0,0 rect=0,0,0,0 style= animate=ok property=undefined""#
    );
}

#[test]
fn subtree_cleanup_continues_after_an_exception_and_clears_held_wrappers() {
    let e = engine();
    e.set_native_methods(10, vec!["sum".into()]).unwrap();
    e.eval(
        "globalThis.held = document.querySelector('#a');
        held.on('click', () => {});
        window.addEventListener('click', () => {});
        const drop = globalThis.__rwgDropNode;
        globalThis.__rwgDropNode = n => {
            if (n === 7) throw new Error('test');
            drop(n);
        };",
    )
    .unwrap();
    assert_eq!(e.eval("typeof held.sum === 'function'").unwrap(), "true");
    e.drop_nodes(&[7, 10, 11]);
    assert_eq!(e.listener_count(), 1);
    assert!(e.has_listeners(WINDOW_KEY, "click", false));
    assert_eq!(
        e.eval("!('sum' in held) && held !== document.querySelector('#a')")
            .unwrap(),
        "true"
    );
}
