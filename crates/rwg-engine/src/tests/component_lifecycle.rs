//! Combinations of JSX identity, deferred lifecycle and microtask updates.

use super::*;

fn mounted(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(420.0, 300.0));
    doc.load_html(html);
    step(&mut doc);
    assert!(
        doc.component_failures().is_empty(),
        "{:?}",
        doc.component_failures()
    );
    doc
}

fn step(doc: &mut Document) {
    doc.pump(&mut m());
    assert!(
        !doc.has_pending_work(),
        "lifecycle work must settle in the bounded pump"
    );
}

fn js(doc: &mut Document, src: &str) -> String {
    doc.eval_script(src).unwrap()
}

fn assert_no_orphans(doc: &Document) {
    let dom = doc.dom();
    assert_eq!(
        dom.len(),
        1 + dom.descendants_iter(doc.document()).count(),
        "an aborted/removed render must not leave detached nodes in the arena"
    );
}

#[test]
fn lifecycle_parent_removal_and_pending_child_update_in_both_queue_orders() {
    for child_first in [false, true] {
        let mut doc = mounted(
            r#"<script>
          globalThis.renders=0; globalThis.did=0; globalThis.detached=0;
          class Child extends Element {
            value=0;
            render() { renders++; return <b>{this.value}</b>; }
            componentDidUpdate() { did++; }
            detached() { detached++; }
          }
          class Page extends Element {
            show=true;
            render() { return <div>{this.show ? <Child id='child'/> : null}</div>; }
          }
        </script><page></page>"#,
        );
        js(
            &mut doc,
            "globalThis.saved=document.querySelector('#child'); globalThis.page=document.querySelector('page')",
        );
        let update = "saved.componentUpdate({value:1})";
        let remove = "page.componentUpdate({show:false})";
        js(
            &mut doc,
            &if child_first {
                format!("{update};{remove}")
            } else {
                format!("{remove};{update}")
            },
        );
        step(&mut doc);
        assert_eq!(
            js(&mut doc, "renders"),
            if child_first { "2" } else { "1" },
            "child_first={child_first}"
        );
        assert_eq!(js(&mut doc, "did"), if child_first { "1" } else { "0" });
        assert_eq!(js(&mut doc, "detached"), "1");
        assert!(doc.query("#child").is_none());
        assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "0");
        assert_eq!(js(&mut doc, "__rwgDomProps.size"), "1"); // surviving Page div
        assert_no_orphans(&doc);
    }
}

#[test]
fn lifecycle_constructor_switch_cancels_old_job_with_the_same_key() {
    let mut doc = mounted(
        r#"<script>
      globalThis.aRenders=0; globalThis.aDetached=0;
      globalThis.bConstructed=0; globalThis.bAttached=0;
      class A extends Element {
        render() { aRenders++; return <b>A</b>; }
        detached() { aDetached++; }
      }
      class B extends Element {
        constructor(n) { super(n); bConstructed++; }
        attached() { bAttached++; }
        render() { return <b>B</b>; }
      }
      class Page extends Element {
        replace=false;
        render() { const C=this.replace ? B : A; return <C key='same' id='child'/>; }
      }
    </script><page></page>"#,
    );
    let old = doc.query("#child").unwrap();
    js(
        &mut doc,
        "globalThis.saved=document.querySelector('#child'); document.querySelector('page').componentUpdate({replace:true}); saved.componentUpdate()",
    );
    step(&mut doc);
    assert_ne!(doc.query("#child"), Some(old));
    assert_eq!(
        js(&mut doc, "[aRenders,aDetached,bConstructed,bAttached]"),
        "[1,1,1,1]"
    );
    assert_eq!(doc.dom().text_content(doc.query("#child").unwrap()), "B");
    assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "1");
    assert_no_orphans(&doc);
}

const THROWING_CHILD: &str = r#"<script>
  globalThis.constructed=0; globalThis.attached=0;
  globalThis.detached=0; globalThis.newConstructed=0;
  class Child extends Element {
    label=''; count=0;
    constructor(n) { super(n); constructed++; }
    attached() { attached++; }
    detached() { detached++; }
    this(props) {
      if(props.fail==='inputs') throw Error('inputs failed');
      this.label=props.label;
      this.failRender=props.fail==='render';
    }
    render() {
      // Fail once so a later local update can recover the retained instance.
      if(this.failRender) { this.failRender=false; throw Error('render failed'); }
      return <b>{this.label}:{this.count}</b>;
    }
  }
  class Pending extends Element {
    constructor(n) { super(n); newConstructed++; }
    render() { return <i>pending</i>; }
  }
</script><div id=root></div>"#;

fn throwing_document() -> Document {
    let mut doc = mounted(THROWING_CHILD);
    js(
        &mut doc,
        "globalThis.root=document.querySelector('#root'); root.patch(<Child key='keep' id='child' label='good'/>)",
    );
    step(&mut doc);
    js(
        &mut doc,
        "globalThis.saved=document.querySelector('#child')",
    );
    doc
}

#[test]
fn lifecycle_parent_hook_exceptions_preserve_the_instance_and_allow_recovery() {
    for phase in ["inputs", "render"] {
        let mut doc = throwing_document();
        let host = doc.query("#child").unwrap();
        js(
            &mut doc,
            &format!(
                "globalThis.failure=''; try {{ root.patch(<Child key='keep' id='child' label='bad' fail='{phase}'/>) }} catch(e) {{ failure=e.message }}"
            ),
        );
        assert_eq!(js(&mut doc, "failure"), format!("\"{phase} failed\""));
        assert_eq!(doc.query("#child"), Some(host));
        assert_eq!(doc.dom().text_content(host), "good:0");
        js(&mut doc, "saved.componentUpdate({count:5})");
        step(&mut doc);
        assert_eq!(
            doc.dom().text_content(host),
            if phase == "inputs" { "good:5" } else { "bad:5" }
        );
        js(
            &mut doc,
            "root.patch(<Child key='keep' id='child' label='recovered'/>)",
        );
        step(&mut doc);
        assert_eq!(doc.dom().text_content(host), "recovered:5");
        assert_eq!(
            js(
                &mut doc,
                "[constructed,attached,detached,saved===document.querySelector('#child')]"
            ),
            "[1,1,0,true]"
        );
        assert_no_orphans(&doc);
    }
}

#[test]
fn lifecycle_aborted_keyed_patch_releases_new_uninserted_hosts() {
    for phase in ["inputs", "render"] {
        let mut doc = throwing_document();
        js(
            &mut doc,
            &format!(
                "try {{ root.patch([<Pending key='new' id='pending'/>, <Child key='keep' id='child' label='bad' fail='{phase}'/>]) }} catch(e) {{ globalThis.failure=e.message }}"
            ),
        );
        assert_eq!(js(&mut doc, "failure"), format!("\"{phase} failed\""));
        assert_eq!(js(&mut doc, "newConstructed"), "0");
        assert_eq!(
            js(&mut doc, "__rwgJsxComponents.size"),
            "1",
            "{phase}: abandoned JSX binding"
        );
        assert_eq!(doc.inner.borrow().jsx_components.len(), 1);
        assert_no_orphans(&doc);
        js(&mut doc, "root.patch(null)");
        step(&mut doc);
        assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "0");
        assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
        assert_no_orphans(&doc);
    }
}

#[test]
fn lifecycle_aborted_subtree_build_releases_partial_nodes_and_bindings() {
    let mut doc = mounted(THROWING_CHILD);
    js(
        &mut doc,
        r#"
      const bad={toString(){throw Error('attribute failed')}};
      globalThis.failure='';
      try { document.querySelector('#root').patch(
        <div><Pending/><i title={bad}/></div>
      ); } catch(e) { failure=e.message; }
    "#,
    );
    assert_eq!(js(&mut doc, "failure"), "\"attribute failed\"");
    assert_eq!(js(&mut doc, "newConstructed"), "0");
    assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "0");
    assert!(doc.inner.borrow().jsx_components.is_empty());
    assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
    assert_no_orphans(&doc);
}

#[test]
fn lifecycle_keyed_moves_preserve_focus_selection_and_edit_state() {
    let mut doc = mounted(
        r#"<style>page,editor{display:block}</style><script>
      globalThis.constructed=0; globalThis.detached=0;
      class Editor extends Element {
        constructor(n) { super(n); constructed++; }
        detached() { detached++; }
        this(props) { this.name=props.name; }
        render() { return <input id={this.name}/>; }
      }
      class Replacement extends Editor {}
      class Page extends Element {
        reversed=false; replace=false;
        render() {
          const C=this.replace ? Replacement : Editor;
          const a=<C key='a' name='field-a'/>, b=<Editor key='b' name='field-b'/>;
          return <div>{this.reversed ? [b,a] : [a,b]}</div>;
        }
      }
    </script><page></page>"#,
    );
    let field = doc.query("#field-a").unwrap();
    doc.set_focus(Some(field), true);
    js(
        &mut doc,
        "globalThis.field=document.querySelector('#field-a'); field.value='abcdef'; field.setSelectionRange(2,4)",
    );
    for reverse in [true, false, true] {
        js(
            &mut doc,
            &format!("document.querySelector('page').componentUpdate({{reversed:{reverse}}})"),
        );
        step(&mut doc);
        assert_eq!(doc.query("#field-a"), Some(field));
        assert_eq!(doc.focused(), Some(field));
        assert_eq!(
            js(
                &mut doc,
                "[field===document.querySelector('#field-a'),field.value,field.selectionStart,field.selectionEnd,constructed,detached]"
            ),
            "[true,\"abcdef\",2,4,2,0]"
        );
    }
    doc.text_input("Z");
    step(&mut doc);
    assert_eq!(js(&mut doc, "field.value"), "\"abZef\"");
    js(
        &mut doc,
        "document.querySelector('page').componentUpdate({replace:true})",
    );
    step(&mut doc);
    assert_ne!(doc.query("#field-a"), Some(field));
    assert_eq!(
        doc.focused(),
        None,
        "replacement must not leave focus on the removed field"
    );
    assert_eq!(js(&mut doc, "[constructed,detached]"), "[3,1]");
    assert_no_orphans(&doc);
}

#[test]
fn lifecycle_throwing_detach_still_releases_siblings_and_cancels_updates() {
    let mut doc = mounted(
        r#"<script>
      globalThis.renders=0; globalThis.detaches=[];
      class Child extends Element {
        this(props) { this.name=props.name; }
        render() { renders++; return <b>{this.name}</b>; }
        ['on ping']() {}
        detached() {
          detaches.push(this.name); this.componentUpdate();
          if(this.name==='a') throw Error('detach failed');
        }
      }
      class Page extends Element {
        render() { return <div><Child name='a'/><Child name='b'/></div>; }
      }
    </script><page></page>"#,
    );
    assert_eq!(doc.script_listener_count(), 2);
    let page = doc.query("page").unwrap();
    doc.remove(page);
    step(&mut doc);
    step(&mut doc);
    assert_eq!(js(&mut doc, "detaches.sort()"), "[\"a\",\"b\"]");
    assert_eq!(js(&mut doc, "renders"), "2");
    assert_eq!(doc.script_listener_count(), 0);
    assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "0");
    assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
    assert_no_orphans(&doc);
}

#[test]
fn lifecycle_page_replacement_retires_component_references() {
    let mut doc = mounted(
        r#"<script>
      globalThis.renders=0; globalThis.did=0;
      class Child extends Element {
        render() { renders++; return <b>old page</b>; }
        componentDidUpdate() { did++; }
      }
      class Page extends Element { render() { return <Child id='child'/>; } }
    </script><page></page><div id=plain></div>"#,
    );
    js(&mut doc, "globalThis.old=document.querySelector('#child')");
    js(
        &mut doc,
        "globalThis.plain=document.querySelector('#plain'); plain.render=()=>{renders++;return <i>old plain</i>}",
    );
    doc.finish_unload(UnloadReason::Code);
    js(&mut doc, "old.componentUpdate(); plain.componentUpdate()");
    step(&mut doc);
    assert_eq!(js(&mut doc, "[renders,did]"), "[1,0]");
    doc.load_html(&format!(
        "<main>{}</main>",
        "<div>new page</div>".repeat(20)
    ));
    step(&mut doc);
    let before = doc.dom().outer_html(doc.document());
    assert_eq!(
        js(&mut doc, "[typeof old,typeof plain,typeof renders]"),
        "[\"undefined\",\"undefined\",\"undefined\"]"
    );
    assert_eq!(doc.dom().outer_html(doc.document()), before);
    assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
    assert_no_orphans(&doc);
}

#[test]
fn lifecycle_mixed_to_keyed_children_keep_the_instance_and_remove_old_text() {
    let mut doc = mounted(
        r#"<script>
      globalThis.constructed=0; globalThis.detached=0;
      class Child extends Element {
        constructor(n) { super(n); constructed++; }
        detached() { detached++; }
        render() { return <b>child</b>; }
      }
      class Page extends Element {
        mixed=true;
        render() {
          const child=<Child key='keep' id='child'/>;
          return this.mixed ? ['before',child,'after'] : [child];
        }
      }
    </script><page></page>"#,
    );
    let host = doc.query("#child").unwrap();
    let page = doc.query("page").unwrap();
    js(
        &mut doc,
        "document.querySelector('page').componentUpdate({mixed:false})",
    );
    step(&mut doc);
    assert_eq!(doc.query("#child"), Some(host));
    assert_eq!(doc.dom().text_content(page), "child");
    assert_eq!(doc.dom().children(page).collect::<Vec<_>>(), vec![host]);
    assert_eq!(js(&mut doc, "[constructed,detached]"), "[1,0]");
    doc.remove(page);
    step(&mut doc);
    assert_eq!(js(&mut doc, "[constructed,detached]"), "[1,1]");
    assert_eq!(js(&mut doc, "__rwgJsxComponents.size"), "0");
    assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
    assert_no_orphans(&doc);
}

#[test]
fn lifecycle_vnode_owned_control_attributes_remain_authoritative() {
    let mut doc = mounted("<div id=root></div>");
    js(
        &mut doc,
        "globalThis.root=document.querySelector('#root'); root.patch(<input id='field' value='seed' title='old'/>)",
    );
    step(&mut doc);
    js(
        &mut doc,
        "globalThis.field=document.querySelector('#field'); field.value='user'; field.setAttribute('data-runtime','keep'); root.patch(<input id='field' value='seed'/>)",
    );
    step(&mut doc);
    assert_eq!(js(&mut doc, "field.value"), "\"seed\"");
    let field = doc.query("#field").unwrap();
    assert_eq!(doc.dom().get_attribute(field, "title"), None);
    assert_eq!(doc.dom().get_attribute(field, "data-runtime"), Some("keep"));
    js(&mut doc, "root.patch(<input id='field'/>)");
    step(&mut doc);
    assert_eq!(js(&mut doc, "field.value"), "\"\"");
    js(
        &mut doc,
        "field.value='uncontrolled'; root.patch(<input id='field' title='new'/>)",
    );
    step(&mut doc);
    assert_eq!(js(&mut doc, "field.value"), "\"uncontrolled\"");
    assert_eq!(doc.dom().get_attribute(field, "title"), Some("new"));
    js(&mut doc, "root.patch(null)");
    step(&mut doc);
    assert_eq!(js(&mut doc, "__rwgDomProps.size"), "0");
    assert_no_orphans(&doc);
}

#[test]
fn patch_single_text_preserves_identity_and_character_data_records() {
    let mut doc = mounted("<main id=app>first</main>");
    let root = doc.query("#app").unwrap();
    let text = doc.dom().children(root).next().unwrap();
    js(
        &mut doc,
        r#"
        const root = $('#app'), log = [];
        const observer = new MutationObserver(rs => {
            for (const r of rs) log.push([r.type, r.oldValue, r.target.textContent]);
        });
        observer.observe(root, {childList:true, characterDataOldValue:true, subtree:true});
        root.patch('first');
        root.patch(['next', 42]);
        root.patch('next42');
    "#,
    );
    step(&mut doc);
    assert_eq!(doc.dom().children(root).collect::<Vec<_>>(), [text]);
    assert_eq!(
        js(&mut doc, "log.splice(0)"),
        r#"[["characterData","first","next42"]]"#
    );
    js(&mut doc, "root.textContent = 'last'");
    step(&mut doc);
    assert_ne!(doc.dom().children(root).next().unwrap(), text);
    assert_eq!(js(&mut doc, "log.map(e=>e[0])"), r#"["childList"]"#);
}

#[test]
fn patch_single_text_checks_live_children_and_detaches_old_hosts() {
    let mut doc = mounted("<main id=app>first</main>");
    js(&mut doc, "const root = $('#app'); root.patch('second');");
    for markup in ["", "<i>only</i>", "before<b>middle</b>after", "<u/>tail"] {
        js(
            &mut doc,
            &format!("root.innerHTML = '{markup}'; root.patch('next');"),
        );
        step(&mut doc);
        assert_eq!(js(&mut doc, "root.innerHTML"), r#""next""#);
        assert_no_orphans(&doc);
    }
    js(
        &mut doc,
        r#"
        let dropped = 0;
        class Label extends Element {
            render() { return "label"; }
            detached() { dropped++; }
        }
        root.patch(<Label/>);
    "#,
    );
    step(&mut doc);
    js(&mut doc, "root.patch('replacement')");
    step(&mut doc);
    assert_eq!(
        js(&mut doc, "[root.textContent, dropped]"),
        r#"["replacement",1]"#
    );
    assert_no_orphans(&doc);
}

#[test]
fn patch_single_text_rechecks_empty_and_following_sibling() {
    let mut doc = mounted(
        "<style>main,aside{height:20px}main:empty{height:40px}main:empty + aside{height:50px}</style>\
        <main id=app>initial</main><aside></aside>",
    );
    let root = doc.query("#app").unwrap();
    let aside = doc.query("aside").unwrap();
    let text = doc.dom().children(root).next().unwrap();
    for (value, a, b) in [
        ("  ", 40., 50.),
        ("words", 20., 20.),
        ("", 40., 50.),
        ("x", 20., 20.),
    ] {
        js(&mut doc, &format!("$('#app').patch('{value}')"));
        step(&mut doc);
        assert_eq!(doc.dom().children(root).next().unwrap(), text);
        assert_eq!(doc.box_of(root).unwrap().h, a);
        assert_eq!(doc.box_of(aside).unwrap().h, b);
    }
}

#[test]
fn patch_empty_children_distinguishes_empty_string_and_clears_live_nodes() {
    let mut doc = mounted("<main id=app></main>");
    let root = doc.query("#app").unwrap();
    js(
        &mut doc,
        "const root = $('#app'); root.patch(null); root.patch('');",
    );
    step(&mut doc);
    assert_eq!(doc.dom().children(root).count(), 1);
    js(&mut doc, "root.patch(null); root.patch(null)");
    step(&mut doc);
    assert_eq!(doc.dom().children(root).count(), 0);
    js(&mut doc, "root.innerHTML = '<i>1</i>2'; root.patch([]);");
    step(&mut doc);
    assert_eq!(doc.dom().children(root).count(), 0);
    assert_no_orphans(&doc);
}

#[test]
fn patch_first_text_child_reports_append_then_in_place_edit() {
    let mut doc = mounted("<main id=app></main>");
    js(
        &mut doc,
        r#"
        const root = $('#app'), log = [];
        const observer = new MutationObserver(rs => {
            for (const r of rs) log.push([r.type, r.addedNodes.length, r.oldValue]);
        });
        observer.observe(root, {childList:true, characterDataOldValue:true, subtree:true});
        root.patch('one');
        root.patch('two');
    "#,
    );
    step(&mut doc);
    assert_eq!(
        js(&mut doc, "log"),
        r#"[["childList",1,null],["characterData",0,"one"]]"#
    );
    assert_eq!(js(&mut doc, "root.textContent"), r#""two""#);
    assert_no_orphans(&doc);
}

#[test]
fn keyed_snapshot_tracks_live_keys_and_drops_only_authored_props() {
    let mut doc = mounted("<main id=app><div key=a title=old>first</div>text<b>unused</b></main>");
    js(
        &mut doc,
        r#"
        const root = $('#app'), row = root.firstElementChild;
        row.setAttribute('key', 'b');
        root.patch([<div key="b" className="old" title="keep">second</div>]);
        row.setAttribute('data-extra', 'external');
        root.patch([<div key="b" title="next">third</div>]);
    "#,
    );
    assert_eq!(
        js(
            &mut doc,
            "[row === root.firstElementChild, root.textContent, row.className, row.title, row.getAttribute('data-extra')]"
        ),
        r#"[true,"third","","next","external"]"#
    );
    js(&mut doc, r#"root.patch(<div/>);"#);
    assert_eq!(
        js(
            &mut doc,
            "[row.hasAttribute('key'), row.hasAttribute('title'), row.getAttribute('data-extra')]"
        ),
        r#"[false,false,"external"]"#
    );
    assert_no_orphans(&doc);
}
