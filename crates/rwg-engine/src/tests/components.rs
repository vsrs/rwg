//! Engine tests: script components and their `render` / `patch` (ADR-0035).

use super::*;

#[cfg(feature = "script")]
#[test]
fn script_component_upgrades_unknown_tag_and_runs_attached() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class UserCard extends Element { \
           attached(){ this.setAttribute('mounted','yes'); this.textContent = 'hi ' + this.id; } \
         }</script>\
         <user-card id=c></user-card><span>plain</span>",
    );
    doc.pump(&mut m());
    let c = doc.query("#c").unwrap();
    // the component behaviour is attached, keyed by the tag
    assert_eq!(doc.behaviors_of(c), vec!["<user-card>"]);
    // attached() ran (deferred, during the pump's drain)
    assert_eq!(doc.dom().get_attribute(c, "mounted"), Some("yes"));
    doc.pump(&mut m()); // settle the DOM attached() built
    assert_eq!(doc.dom().text_content(c), "hi c");
}

#[cfg(feature = "script")]
#[test]
fn script_component_instance_is_returned_by_query_selector() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Widget extends Element { greet(){ return 'hi-' + this.id; } }</script>\
         <widget id=w></widget>",
    );
    doc.pump(&mut m());
    // querySelector hands back the component instance, with its own methods
    assert_eq!(
        doc.eval_script("document.querySelector('#w').greet()")
            .unwrap(),
        "\"hi-w\""
    );
    assert_eq!(
        doc.eval_script("document.querySelector('#w') instanceof Widget")
            .unwrap(),
        "true"
    );
}

#[cfg(feature = "script")]
#[test]
fn script_component_namespaced_via_ns_attribute() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>const widgets = { UserCard: class extends Element {} };</script>\
         <user-card ns='widgets' id=u></user-card>\
         <user-card id=bare></user-card>",
    );
    doc.pump(&mut m());
    // the namespaced element resolves; the bare one (no global UserCard) does not
    assert_eq!(
        doc.behaviors_of(doc.query("#u").unwrap()),
        vec!["<user-card ns=widgets>"]
    );
    assert!(doc.behaviors_of(doc.query("#bare").unwrap()).is_empty());
}

#[cfg(feature = "script")]
#[test]
fn script_component_detaches_and_evicts_on_removal() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.log = [];\
         class Box extends Element { attached(){ log.push('a'); } detached(){ log.push('d'); } }</script>\
         <box id=b></box>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("log.join(',')").unwrap(), "\"a\"");

    doc.eval_script("document.querySelector('#b').remove()")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("log.join(',')").unwrap(), "\"a,d\"");
    assert!(doc.query("#b").is_none());
}

#[cfg(feature = "script")]
#[test]
fn script_component_resolves_in_content_added_after_load() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Panel extends Element { attached(){ this.setAttribute('ok','1'); } }</script>\
         <div id=host></div>",
    );
    doc.pump(&mut m());

    // via JS innerHTML
    doc.eval_script("document.querySelector('#host').innerHTML = '<panel id=p></panel>'")
        .unwrap();
    doc.pump(&mut m()); // needs_component_rescan -> resolve -> reconcile -> attach
    let p = doc.query("#p").unwrap();
    assert_eq!(doc.behaviors_of(p), vec!["<panel>"]);
    assert_eq!(doc.dom().get_attribute(p, "ok"), Some("1"));

    // via the native Document::set_inner_html path
    let host = doc.query("#host").unwrap();
    doc.set_inner_html(host, "<panel id=q></panel>");
    doc.pump(&mut m());
    assert_eq!(doc.behaviors_of(doc.query("#q").unwrap()), vec!["<panel>"]);
}

#[cfg(feature = "script")]
#[test]
fn component_attached_dom_settles_in_one_pump() {
    // review2 P2.3: the bounded pump loop re-runs restyle/reconcile so DOM a
    // component builds in `attached()` is fully laid out this pump, not next.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Panel extends Element { attached(){ this.innerHTML = '<b id=deep>x</b>'; } }</script>\
         <panel id=p></panel>",
    );
    assert!(doc.pump(&mut m()));
    let deep = doc
        .query("#deep")
        .expect("attached()'s DOM is present after one pump");
    assert!(doc.computed_style(deep).is_some(), "and it was styled");
    assert!(!doc.needs_pump(), "settled - no second pump needed");
    assert!(doc.component_failures().is_empty());
}

#[cfg(feature = "script")]
#[test]
fn component_constructor_and_attached_failures_are_reported() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>\
         class Boom extends Element { constructor(n){ super(n); throw new Error('x'); } }\
         class Ouch extends Element { attached(){ throw new Error('y'); } }\
         </script>\
         <boom id=b></boom><ouch id=o></ouch>",
    );
    doc.pump(&mut m());
    let (b, o) = (doc.query("#b").unwrap(), doc.query("#o").unwrap());
    let f = doc.component_failures();
    assert!(
        f.iter().any(|(n, r)| *n == b && *r == "constructor threw"),
        "{f:?}"
    );
    assert!(
        f.iter().any(|(n, r)| *n == o && *r == "attached() threw"),
        "{f:?}"
    );

    // removing a failed component clears its entry
    doc.eval_script("document.querySelector('#b').remove()")
        .unwrap();
    doc.pump(&mut m());
    assert!(!doc.component_failures().iter().any(|(n, _)| *n == b));
}

#[cfg(feature = "script")]
#[test]
fn ns_qualified_component_resolution_failures_are_reported_through_diagnostics() {
    // `resolve_components`'s two `ns.is_some()` diagnostic branches (a
    // wrong-type resolution and a missing one) had no test anywhere --
    // `component_constructor_and_attached_failures_are_reported` above
    // only covers the *unqualified* Missing/NotAComponent paths through
    // `ComponentPhase::Attached`'s reason strings, never the `ns="..."`
    // form's own pre-attach resolution diagnostics.
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>const bag = { thing: 5 };</script>\
         <thing ns=\"bag\"></thing><nope ns=\"bag\"></nope>",
    );
    doc.pump(&mut m());

    let recorded = sink.0.lock().unwrap();
    assert!(
        recorded.iter().any(|d| d.target == "engine.component"
            && d.message.contains("not an Element subclass")
            && d.message.contains("thing")),
        "bag.thing = 5 is not an Element subclass: {recorded:?}"
    );
    assert!(
        recorded.iter().any(|d| d.target == "engine.component"
            && d.message.contains("no component class found")
            && d.message.contains("nope")),
        "bag.nope doesn't exist: {recorded:?}"
    );
}

// --- ADR-0035 step B: render() + patch() -------------------------------

#[cfg(feature = "script")]
#[test]
fn component_render_mounts_its_subtree_on_attach() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Card extends Element {\
           render(){ return <div class='body'><b>{this.getAttribute('name')}</b></div>; }\
         }</script>\
         <card id=c name='Kit'></card>",
    );
    assert!(doc.pump(&mut m()));
    let c = doc.query("#c").unwrap();
    // render() ran after attach and patch() mounted the vnode as a child
    let body = doc.query("#c .body").expect("render output mounted");
    assert_eq!(doc.dom().text_content(body), "Kit");
    assert_eq!(doc.dom().get_attribute(body, "class"), Some("body"));
    // the child <b> is a real, styled element
    let b = doc
        .dom()
        .children(c)
        .next()
        .and_then(|d| doc.dom().children(d).next());
    assert!(b.is_some_and(|b| doc.computed_style(b).is_some()));
    assert!(doc.component_failures().is_empty());
}

#[cfg(feature = "script")]
#[test]
fn patch_reconciles_in_place_keeping_matched_nodes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class V extends Element { render(){ return <p class={this.getAttribute('c')}>{this.getAttribute('t')}</p>; } }</script>\
         <v id=v c='one' t='a'></v>",
    );
    doc.pump(&mut m());
    let v = doc.query("#v").unwrap();
    let p1 = doc.dom().children(v).next().unwrap();
    assert_eq!(doc.dom().get_attribute(p1, "class"), Some("one"));
    assert_eq!(doc.dom().text_content(p1), "a");

    // re-render with new prop values -> same <p> node, patched attrs/text
    doc.set_attribute(v, "c", "two");
    doc.set_attribute(v, "t", "b");
    doc.eval_script("document.querySelector('#v').patch(document.querySelector('#v').render())")
        .unwrap();
    doc.pump(&mut m());
    let p2 = doc.dom().children(v).next().unwrap();
    assert_eq!(p2, p1, "the <p> was reconciled in place, not replaced");
    assert_eq!(doc.dom().get_attribute(p2, "class"), Some("two"));
    assert_eq!(doc.dom().text_content(p2), "b");
}

#[cfg(feature = "script")]
#[test]
fn patch_replaces_on_tag_change_and_trims_extra_children() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<script>class L extends Element {}</script><l id=l></l>");
    doc.pump(&mut m());
    let l = doc.query("#l").unwrap();

    doc.eval_script("document.querySelector('#l').patch([<a/>, <b/>, <c/>])")
        .unwrap();
    doc.pump(&mut m());
    let tags: Vec<String> = doc
        .dom()
        .children(l)
        .map(|d| doc.dom().node(d).as_element().unwrap().name.to_string())
        .collect();
    assert_eq!(tags, ["a", "b", "c"]);

    // fewer kids + a tag change at index 1
    doc.eval_script("document.querySelector('#l').patch([<a/>, <x/>])")
        .unwrap();
    doc.pump(&mut m());
    let tags: Vec<String> = doc
        .dom()
        .children(l)
        .map(|d| doc.dom().node(d).as_element().unwrap().name.to_string())
        .collect();
    assert_eq!(tags, ["a", "x"]);
}

#[cfg(feature = "script")]
#[test]
fn component_render_failure_is_reported_but_attach_survives() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Bad extends Element {\
           attached(){ this.setAttribute('att','1'); }\
           render(){ throw new Error('nope'); }\
         }</script>\
         <bad id=b></bad>",
    );
    doc.pump(&mut m());
    let b = doc.query("#b").unwrap();
    assert_eq!(
        doc.dom().get_attribute(b, "att"),
        Some("1"),
        "attached() still ran"
    );
    assert!(
        doc.component_failures()
            .iter()
            .any(|(n, r)| *n == b && *r == "render() threw")
    );
}

#[cfg(feature = "script")]
#[test]
fn patch_handles_text_mixed_with_elements() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<script>class Mx extends Element {\
           render(){ return <p>count: {this.getAttribute('n')} <b>done</b> ok</p>; }\
         }</script>\
         <mx id=m n='2'></mx>",
    );
    doc.pump(&mut m());
    let p = doc.dom().children(doc.query("#m").unwrap()).next().unwrap();
    // text node, <b> element, text node - in order
    let kinds: Vec<&str> = doc
        .dom()
        .children(p)
        .map(|n| {
            if doc.dom().node(n).is_element() {
                "el"
            } else {
                "text"
            }
        })
        .collect();
    assert_eq!(kinds, ["text", "el", "text"]);
    assert_eq!(doc.dom().text_content(p), "count: 2 done ok");

    // re-render: the text nodes update in place, the <b> is kept
    let b = doc.dom().children(p).nth(1).unwrap();
    doc.set_attribute(doc.query("#m").unwrap(), "n", "9");
    doc.eval_script("var e=document.querySelector('#m'); e.patch(e.render())")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.dom().text_content(p), "count: 9 done ok");
    assert_eq!(
        doc.dom().children(p).nth(1).unwrap(),
        b,
        "the <b> kept its node"
    );
}

// --- ADR-0035 step C: componentUpdate + keyed children ---------------

#[cfg(feature = "script")]
#[test]
fn component_update_rerenders_on_the_next_pump() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Ct extends Element {\
           n = 0;\
           render(){ return <b>{String(this.n)}</b>; }\
         }</script>\
         <ct id=c></ct>",
    );
    doc.pump(&mut m());
    let c = doc.query("#c").unwrap();
    let b = doc.dom().children(c).next().unwrap();
    assert_eq!(doc.dom().text_content(b), "0");

    doc.eval_script("document.querySelector('#c').componentUpdate({ n: 7 })")
        .unwrap();
    // the microtask is queued - the engine knows a pump is owed
    assert!(doc.needs_pump());
    doc.pump(&mut m());
    assert_eq!(
        doc.dom().children(c).next().unwrap(),
        b,
        "same <b>, patched"
    );
    assert_eq!(doc.dom().text_content(b), "7");
}

#[cfg(feature = "script")]
#[test]
fn component_update_collapses_and_runs_did_update() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.renders = 0; globalThis.didUpdates = 0;\
         class Cx extends Element {\
           v = 'a';\
           render(){ renders++; return <i>{this.v}</i>; }\
           componentDidUpdate(){ didUpdates++; }\
         }</script>\
         <cx id=x></cx>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("renders").unwrap(), "1"); // mount render

    doc.eval_script(
        "const e = document.querySelector('#x');\
         e.componentUpdate({ v: 'b' }); e.componentUpdate({ v: 'c' }); e.componentUpdate();",
    )
    .unwrap();
    doc.pump(&mut m());
    // three calls in one turn -> exactly one extra render + one didUpdate
    assert_eq!(doc.eval_script("renders").unwrap(), "2");
    assert_eq!(doc.eval_script("didUpdates").unwrap(), "1");
    assert_eq!(
        doc.dom()
            .text_content(doc.dom().children(doc.query("#x").unwrap()).next().unwrap()),
        "c"
    );
}

#[cfg(feature = "script")]
#[test]
fn pending_component_update_is_cancelled_when_host_is_removed() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.renders = 0; globalThis.didUpdates = 0;\
         class Vanishing extends Element {\
           render(){ renders++; return <i>{String(this.value || 0)}</i>; }\
           componentDidUpdate(){ didUpdates++; }\
         }</script>\
         <vanishing id=x></vanishing>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("renders").unwrap(), "1");

    doc.eval_script(
        "const x = document.querySelector('#x');\
         x.componentUpdate({value: 1});\
         x.remove();",
    )
    .unwrap();
    let nodes_after_removal = doc.dom().len();
    doc.pump(&mut m());

    assert_eq!(doc.eval_script("renders").unwrap(), "1");
    assert_eq!(doc.eval_script("didUpdates").unwrap(), "0");
    assert_eq!(
        doc.dom().len(),
        nodes_after_removal,
        "a cancelled update must not leave detached render nodes in the arena"
    );
}

#[cfg(feature = "script")]
#[test]
fn keyed_children_reorder_reuses_nodes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class K extends Element {\
           order = ['a', 'b', 'c'];\
           render(){ return <ul>{this.order.map(k => <li key={k}>{k}</li>)}</ul>; }\
         }</script>\
         <k id=k></k>",
    );
    doc.pump(&mut m());
    let ul = doc.dom().children(doc.query("#k").unwrap()).next().unwrap();
    let li: Vec<NodeId> = doc.dom().children(ul).collect();
    assert_eq!(li.len(), 3);
    let texts = |d: &Document, ul: NodeId| -> Vec<String> {
        d.dom()
            .children(ul)
            .map(|n| d.dom().text_content(n))
            .collect()
    };
    assert_eq!(texts(&doc, ul), ["a", "b", "c"]);

    // reverse the order - the same three <li> nodes, reordered
    doc.eval_script("document.querySelector('#k').componentUpdate({ order: ['c', 'b', 'a'] })")
        .unwrap();
    doc.pump(&mut m());
    let li2: Vec<NodeId> = doc.dom().children(ul).collect();
    assert_eq!(texts(&doc, ul), ["c", "b", "a"]);
    assert_eq!(li2, vec![li[2], li[1], li[0]], "nodes reused, just moved");

    // drop one, add one
    doc.eval_script("document.querySelector('#k').componentUpdate({ order: ['b', 'd'] })")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(texts(&doc, ul), ["b", "d"]);
    assert_eq!(
        doc.dom().children(ul).next().unwrap(),
        li[1],
        "the surviving 'b' node kept its identity"
    );
}

#[cfg(feature = "script")]
#[test]
fn jsx_element_subclass_child_mounts_as_a_component() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.clockConstructed = 0; globalThis.clockAttached = 0;\
         class Clock extends Element {\
           constructor(n){ super(n); clockConstructed++; }\
           attached(){ clockAttached++; }\
           render(){ return <b>12:34</b>; }\
         }\
         class ClockHost extends Element {\
           render(){ return <Clock id='clock'/>; }\
         }</script>\
         <clock-host id=host></clock-host>",
    );
    doc.pump(&mut m());
    doc.pump(&mut m());

    assert_eq!(doc.eval_script("clockConstructed").unwrap(), "1");
    assert_eq!(doc.eval_script("clockAttached").unwrap(), "1");
    let clock = doc.query("#clock").expect("JSX must create the Clock host");
    assert_eq!(doc.behaviors_of(clock), vec!["<clock>"]);
    assert_eq!(doc.dom().text_content(clock), "12:34");
}

#[cfg(feature = "script")]
#[test]
fn jsx_parent_inputs_preserve_state_and_distinguish_update_routes() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.calls = []; globalThis.model = {name:'Ada'};
      globalThis.callback = () => 42;
      class Counter extends Element {
        count = 0;
        constructor(n) { super(n); calls.push('construct'); }
        this(props,kids) {
          calls.push('inputs:' + arguments.length); this.label = props.label;
          this.model = props.model; this.callback = props.callback;
          this.setAttribute('data-owned', 'keep');
        }
        render() {
          calls.push('render:' + arguments.length);
          return <button>{this.label}:{this.count}:{this.model.name}</button>;
        }
        componentDidUpdate() { calls.push('didUpdate'); }
      }
      class Page extends Element {
        label = 'Clicks';
        render() { return <Counter id='counter' className='counter' label={this.label}
          model={model} callback={callback} ns={this.label}/>; }
      }
    </script><page></page>"#,
    );
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    assert_eq!(
        doc.eval_script("calls").unwrap(),
        r#"["construct","inputs:2","render:0"]"#
    );
    doc.eval_script("globalThis.child = document.querySelector('#counter'); calls=[]; child.componentUpdate({count:3}); child.componentUpdate({count:4})").unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("calls").unwrap(),
        r#"["render:0","didUpdate"]"#
    );
    doc.eval_script("calls=[]; document.querySelector('page').componentUpdate({label:'Taps'})")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("calls").unwrap(),
        r#"["inputs:2","render:0"]"#
    );
    assert_eq!(doc.eval_script("child === document.querySelector('#counter') && child.model === model && child.callback === callback && child.callback() === 42").unwrap(), "true");
    let n = doc.query("#counter").unwrap();
    assert_eq!(doc.dom().text_content(n), "Taps:4:Ada");
    assert_eq!(doc.dom().get_attribute(n, "data-owned"), Some("keep"));
    assert_eq!(doc.dom().get_attribute(n, "class"), Some("counter"));
    assert_eq!(doc.dom().get_attribute(n, "model"), None);
    assert_eq!(doc.dom().get_attribute(n, "callback"), None);
}

#[cfg(feature = "script")]
#[test]
fn component_render_uses_saved_inputs_without_arguments_on_both_mount_routes() {
    for jsx in [false, true] {
        let mut doc = Document::new();
        doc.load_html(
            r#"<script>
          globalThis.calls = [];
          class Receiver extends Element {
            count = 0;
            this(props, kids) {
              calls.push(['inputs', arguments.length]);
              this.label = props.label;
              this.content = kids;
            }
            attached() { calls.push(['attached', this.label, this.content.length]); }
            render() {
              calls.push(['render', arguments.length]);
              return <b>{this.label}:{this.content.length}:{this.count}</b>;
            }
          }
          class NoReceiver extends Element {
            attached() { this.label = 'ready'; }
            render() {
              calls.push(['bare-render', arguments.length]);
              return <i>{this.label}</i>;
            }
          }
        </script><div id=root></div>"#,
        );
        if jsx {
            doc.eval_script("document.querySelector('#root').patch([<Receiver id='child' label='JSX'><em>content</em></Receiver>, <NoReceiver/>])")
                .unwrap();
        } else {
            doc.eval_script("document.querySelector('#root').innerHTML = '<receiver id=child label=markup><em>content</em></receiver><no-receiver></no-receiver>'")
                .unwrap();
        }
        for _ in 0..3 {
            doc.pump(&mut m());
        }
        assert!(doc.component_failures().is_empty(), "jsx={jsx}");
        let label = if jsx { "JSX" } else { "markup" };
        assert_eq!(
            doc.eval_script("calls").unwrap(),
            format!(r#"[["inputs",2],["attached","{label}",1],["render",0],["bare-render",0]]"#),
            "jsx={jsx}"
        );
        assert_eq!(
            doc.dom().text_content(doc.query("no-receiver").unwrap()),
            "ready"
        );
        doc.eval_script("calls=[]; document.querySelector('#child').componentUpdate({count:7})")
            .unwrap();
        doc.pump(&mut m());
        assert_eq!(doc.eval_script("calls").unwrap(), r#"[["render",0]]"#);
        let child = doc.query("#child").unwrap();
        assert_eq!(doc.dom().text_content(child), format!("{label}:1:7"));
    }
}

#[cfg(feature = "script")]
#[test]
fn jsx_parent_kids_are_render_descriptions_and_survive_local_updates() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      class Panel extends Element {
        expanded = true;
        this(props,kids) { this.title=props.title; this.content=kids; }
        render() { return <section><header>{this.title}</header>
          {this.expanded ? <div>{this.content}</div> : null}</section>; }
      }
      class Page extends Element {
        count=1;
        render() { return <Panel id='panel' title='Results'><p>Found: {this.count}</p></Panel>; }
      }
    </script><page></page>"#,
    );
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    doc.eval_script("document.querySelector('#panel').componentUpdate({expanded:false})")
        .unwrap();
    doc.pump(&mut m());
    doc.eval_script("document.querySelector('page').componentUpdate({count:7})")
        .unwrap();
    doc.pump(&mut m());
    assert!(doc.query("#panel p").is_none());
    doc.eval_script("document.querySelector('#panel').componentUpdate({expanded:true})")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.dom().text_content(doc.query("#panel p").unwrap()),
        "Found: 7"
    );
}

#[cfg(feature = "script")]
#[test]
fn jsx_constructor_identity_keys_and_cleanup_are_node_specific() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.constructed=0; globalThis.detached=0;
      function make(text) { return class Same extends Element {
        count=0;
        constructor(n) { super(n); constructed++; }
        render() { return <b>{text}:{this.count}</b>; }
        detached() { detached++; }
      }; }
      const A=make('A'), B=make('B');
      class Page extends Element {
        reversed=false; replace=false;
        render() {
          const C=this.replace ? B : A;
          const a=<C key='a' id='a'/>, b=<B key='b' id='b'/>;
          return <div>{this.reversed ? [b,a] : [a,b]}</div>;
        }
      }
    </script><page></page>"#,
    );
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    doc.eval_script("globalThis.oldA=document.querySelector('#a'); oldA.componentUpdate({count:9}); document.querySelector('page').componentUpdate({reversed:true})").unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.query("#a"), Some(a));
    assert_eq!(doc.query("#b"), Some(b));
    assert_eq!(
        doc.eval_script("constructed + ':' + detached").unwrap(),
        r#""2:0""#
    );
    assert_eq!(doc.dom().text_content(a), "A:9");
    doc.eval_script("document.querySelector('page').componentUpdate({replace:true})")
        .unwrap();
    for _ in 0..2 {
        doc.pump(&mut m());
    }
    assert_ne!(doc.query("#a"), Some(a));
    assert_eq!(doc.dom().text_content(doc.query("#a").unwrap()), "B:0");
    assert_eq!(
        doc.eval_script("constructed + ':' + detached").unwrap(),
        r#""3:1""#
    );
    doc.eval_script("document.querySelector('page').remove(); oldA.componentUpdate({count:99})")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("detached").unwrap(), "3");
    assert_eq!(doc.eval_script("__rwgJsxComponents.size").unwrap(), "0");
    assert!(doc.inner.borrow().jsx_components.is_empty());
}

#[cfg(feature = "script")]
#[test]
fn jsx_pending_inputs_builtin_hosts_and_string_replacement() {
    let mut doc = Document::new();
    doc.load_html("<div id=root></div>");
    doc.eval_script(
        r#"
      const Button = class extends Element {
        this(props,kids) { this.valueFromParent=props.value; }
        render() { return <b>{this.valueFromParent}</b>; }
      };
      const root=document.querySelector('#root');
      root.patch(<Button id='child' className='old' value={1}/>);
      root.patch(<Button id='child' value={2}/>);
    "#,
    )
    .unwrap();
    for _ in 0..2 {
        doc.pump(&mut m());
    }
    let n = doc.query("#child").unwrap();
    assert_eq!(doc.dom().text_content(n), "2");
    assert_eq!(doc.dom().get_attribute(n, "class"), None);
    assert_eq!(doc.behaviors_of(n), ["button", "<button>"]);
    doc.eval_script("root.patch(<button id='plain'>plain</button>)")
        .unwrap();
    doc.pump(&mut m());
    assert!(doc.query("#child").is_none());
    assert_eq!(doc.eval_script("__rwgJsxComponents.size").unwrap(), "0");
    doc.load_html("<div>new page</div>");
    assert!(doc.inner.borrow().jsx_components.is_empty());
}

#[cfg(feature = "script")]
#[test]
fn jsx_removed_before_mount_and_page_replacement_release_bindings() {
    let mut doc = Document::new();
    doc.load_html("<div id=root></div>");
    doc.eval_script(
        r#"
      globalThis.constructed=0;
      const Anonymous = (0, class extends Element {
        constructor(n) { super(n); constructed++; }
        render() { return <b>anonymous</b>; }
      });
      document.querySelector('#root').patch(<Anonymous id='child'/>);
      document.querySelector('#child').remove();
    "#,
    )
    .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("constructed + ':' + __rwgJsxComponents.size")
            .unwrap(),
        r#""0:0""#
    );
    doc.eval_script("document.querySelector('#root').patch(<Anonymous id='child'/>)")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("document.querySelector('#child').tagName.toLowerCase()")
            .unwrap(),
        r#""jsx-component""#
    );
    assert_eq!(doc.eval_script("constructed").unwrap(), "1");
    doc.load_html("<p>replacement</p>");
    assert_eq!(doc.eval_script("__rwgJsxComponents.size").unwrap(), "0");
    assert!(doc.inner.borrow().jsx_components.is_empty());
}

#[cfg(feature = "script")]
#[test]
fn jsx_mount_failures_use_existing_component_failure_reporting() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      class BadCtor extends Element { constructor(n) { super(n); throw Error('ctor'); } }
      class BadInputs extends Element { this() { throw Error('inputs'); } }
      class BadRender extends Element { render() { throw Error('render'); } }
      class Page extends Element {
        render() { return <div><BadCtor/><BadInputs/><BadRender/></div>; }
      }
    </script><page></page>"#,
    );
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    let reasons: Vec<_> = doc.component_failures().iter().map(|(_, r)| *r).collect();
    assert!(reasons.contains(&"constructor threw"), "{reasons:?}");
    assert!(reasons.contains(&"this() threw"), "{reasons:?}");
    assert!(reasons.contains(&"render() threw"), "{reasons:?}");
}

#[cfg(feature = "script")]
#[test]
fn hovered_child_removed_by_a_re_render_does_not_crash_the_next_move() {
    // repro (examples/reactor): hover a chip, click it -> componentUpdate
    // removes that node on the next pump -> the following mouse-move fired
    // `mouseleave` at the freed key -> `event_path` panicked ("invalid
    // SlotMap key").
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<style>body{margin:0} box{display:block} .chip{display:block;height:20px}</style>\
         <script>class Box extends Element {\
           items = ['a', 'b', 'c'];\
           drop(id){ this.componentUpdate({ items: this.items.filter(x => x !== id) }); }\
           render(){ return this.items.map(x => <span class='chip' key={x} data-id={x}>{x}</span>); }\
         }</script>\
         <box id=b></box>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let box_ = doc.query("#b").unwrap();
    let chip_b = doc.dom().children(box_).nth(1).unwrap();
    let bb = doc.box_of(chip_b).unwrap();

    // hover the middle chip - it's now in the :hover chain
    doc.pointer_moved(
        Point::new(bb.x + 3.0, bb.y + 3.0),
        events::Modifiers::default(),
        0,
    );
    doc.pump(&mut mm);

    // a re-render removes it
    doc.eval_script("document.querySelector('#b').drop('b')")
        .unwrap();
    doc.pump(&mut mm);
    assert!(doc.dom().get(chip_b).is_none(), "chip 'b' is gone");

    // the move that used to panic - now a clean no-op over the freed node
    doc.pointer_moved(
        Point::new(bb.x + 3.0, bb.y + 40.0),
        events::Modifiers::default(),
        0,
    );
    doc.pump(&mut mm);
    // and the whole flow left no wreckage
    assert!(doc.component_failures().is_empty());
    assert_eq!(
        doc.dom().children(box_).count(),
        2,
        "keyed reconcile kept the other two chips"
    );
}

#[cfg(feature = "script")]
#[test]
fn component_handlers_include_base_classes_and_respect_overrides() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<div id=root></div><script>
        const log = [];
        class Base extends Element {
          ['on ping']() { log.push('base'); }
          ['on pong']() { log.push('overridden'); }
        }
        class Child extends Base {
          ['on pong']() { log.push('child'); }
          render() { return <span/>; }
        }
        document.querySelector('#root').patch(<Child/>);
        </script>"#,
    );
    doc.pump(&mut m());
    doc.eval_script(
        "const c = $('#root').firstElementChild; c.dispatchEvent(new Event('ping')); c.dispatchEvent(new Event('pong'))",
    )
    .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("log.join('|')").unwrap(), "\"base|child\"");
}

#[cfg(feature = "script")]
#[test]
fn component_declarative_on_at_handlers_fire_scoped() {
    // The `["on click at button.do"](evt, button)` idiom.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<script>\
         globalThis.log = [];\
         class SearchBox extends Element {\
           render(){ return <div><button.do>go</button.do><button.cancel>x</button.cancel></div>; }\
           ['on click at button.do'](evt, b){ log.push('do:' + b.textContent); }\
           ['on ping'](evt){ log.push('ping:' + evt.detail); }\
         }\
         </script>\
         <search-box id=s></search-box>",
    );
    doc.pump(&mut m());
    let s = doc.query("#s").unwrap();

    // click the .do button (its <b>-less text child, or the button itself)
    let do_btn = doc.query("#s .do").unwrap();
    doc.dispatch_dom_event(do_btn, EventKind::Click);
    doc.pump(&mut m());
    // click the .cancel button - the "at button.do" handler must NOT fire
    let cancel = doc.query("#s .cancel").unwrap();
    doc.dispatch_dom_event(cancel, EventKind::Click);
    doc.pump(&mut m());

    // a no-selector handler catches an event dispatched at the host
    doc.eval_script("document.querySelector('#s').dispatchEvent(new Event('ping', { detail: 7 }))")
        .unwrap();
    doc.pump(&mut m());
    doc.pump(&mut m());

    let _ = s;
    assert_eq!(
        doc.eval_script("globalThis.log.join('|')").unwrap(),
        "\"do:go|ping:7\""
    );
}

#[cfg(feature = "script")]
#[test]
fn component_post_custom_event_bubbles_with_detail() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>\
         globalThis.got = null;\
         class SearchBox extends Element {\
           fire(){ this.post(new Event('do-search', { data: 'kitten' })); }\
         }\
         </script>\
         <div id=host><search-box id=s></search-box></div>",
    );
    doc.pump(&mut m());
    // a listener on the ancestor
    doc.eval_script(
        "document.querySelector('#host').on('do-search', e => { \
           globalThis.got = e.type + ':' + e.detail + ':' + (e.data === e.detail); });",
    )
    .unwrap();

    doc.eval_script("document.querySelector('#s').fire()")
        .unwrap();
    // post() -> microtask -> dispatchEvent -> deferred -> drain -> bubble
    doc.pump(&mut m());
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("globalThis.got").unwrap(),
        "\"do-search:kitten:true\""
    );
}

#[cfg(feature = "script")]
#[test]
fn component_search_idiom_render_input_and_declarative_handlers() {
    // The ADR-0037 target sample, now that <input> takes text (ADR-0038):
    // render() draws an <input|text> + <button.do>, `["on input at input"]`
    // sees each keystroke, `["on change at input"]` the commit (Enter,
    // ADR-0157), `["on click at button.do"]` reads `this.value`.
    use crate::events::Modifiers;

    let mut doc = Document::new();
    doc.set_viewport(Size::new(320.0, 160.0));
    doc.load_html(
        "<script>\
         globalThis.log = [];\
         class SearchBox extends Element {\
           render(){ return <search><input|text /><button.do>go</button.do></search>; }\
           ['on click at button.do'](evt, b){ log.push('do:' + this.value); }\
           ['on input at input'](evt, input){ log.push('input:' + input.value); }           ['on change at input'](evt, input){ log.push('change:' + input.value); }\
           get value(){ return this.$('input').value; }\
           set value(nv){ this.$('input').value = nv; }\
         }\
         </script>\
         <search-box id=s></search-box>",
    );
    doc.pump(&mut m());
    assert!(
        doc.component_failures().is_empty(),
        "{:?}",
        doc.component_failures()
    );

    let input = doc.query("#s input").unwrap();
    doc.set_focus(Some(input), true);
    for c in ['k', 'i', 't'] {
        doc.key_down(c, Code::Unidentified, Modifiers::default(), false);
    }
    doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
    doc.pump(&mut m());

    doc.dispatch_dom_event(doc.query("#s .do").unwrap(), EventKind::Click);
    doc.pump(&mut m());

    assert_eq!(
        doc.eval_script("globalThis.log.join('|')").unwrap(),
        "\"input:k|input:ki|input:kit|change:kit|do:kit\""
    );
    // the setter round-trips through the edit buffer
    doc.eval_script("document.querySelector('#s').value = 'dog'")
        .unwrap();
    doc.key_down('s', Code::Unidentified, Modifiers::default(), false);
    assert_eq!(
        doc.dom().get_attribute(input, "value"),
        Some("dogs"),
        "set value -> edit buffer re-sync -> next keystroke appends"
    );
}

#[cfg(feature = "script")]
#[test]
fn patch_text_only_change_repaints() {
    // regression (examples/reactor click counter): a re-render that only
    // changes a text node updated the DOM but left no RELAYOUT/REPAINT
    // flag, so `pump` reported `changed == false` and the window never
    // redrew.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 120.0));
    doc.load_html(
        "<script>class Tt extends Element { n = 0; render(){ return <b>{'n=' + this.n}</b>; } }</script>\
         <tt id=t></tt>",
    );
    doc.pump(&mut m());
    assert!(
        doc.display_list()
            .iter()
            .any(|c| format!("{c:?}").contains("n=0"))
    );

    doc.eval_script("document.querySelector('#t').componentUpdate({ n: 5 })")
        .unwrap();
    // run_jobs happens inside pump; assert the frame is dirtied
    let stats = doc.pump_timed(&mut m());
    assert!(stats.changed, "text-only re-render must dirty the frame");
    assert!(
        doc.display_list()
            .iter()
            .any(|c| format!("{c:?}").contains("n=5")),
        "the new text never reached the display list"
    );
}

#[cfg(feature = "script")]
#[test]
fn component_this_receives_props_and_markup_kids_before_render() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>class Wrap extends Element {\
           this(props, kids){ this.label = props.label; this.kidCount = kids.length; }\
           render(){ return <b>{this.label + ' (' + this.kidCount + ')'}</b>; }\
         }</script>\
         <wrap id=w label='Hi'><i>a</i><i>b</i></wrap>",
    );
    doc.pump(&mut m());
    let w = doc.query("#w").unwrap();
    // render() ran with data that `this()` pulled from props + markup kids
    assert_eq!(doc.dom().text_content(w), "Hi (2)");
    assert!(doc.component_failures().is_empty());
}

#[cfg(feature = "script")]
#[test]
fn component_attribute_changed_fires_on_change_only() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<script>globalThis.log = [];\
         class Ac extends Element {\
           attributeChanged(name, old, val){ log.push(name + ':' + old + '->' + val); }\
         }</script>\
         <ac id=a title='hi'></ac>",
    );
    doc.pump(&mut m());
    let a = doc.query("#a").unwrap();
    // nothing for the initial markup attribute
    assert_eq!(doc.eval_script("log.join('|')").unwrap(), "\"\"");

    // native set -> change -> remove
    doc.set_attribute(a, "title", "yo");
    doc.set_attribute(a, "title", "yo"); // same value - no fire
    doc.set_attribute(a, "role", "button");
    doc.pump(&mut m());
    doc.remove_attribute(a, "title");
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("log.join('|')").unwrap(),
        "\"title:hi->yo|role:null->button|title:yo->null\""
    );

    // JS-side setAttribute goes through the same path
    doc.eval_script("document.querySelector('#a').setAttribute('data-x', '1')")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("log[log.length - 1]").unwrap(),
        "\"data-x:null->1\""
    );
}
