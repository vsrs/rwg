//! Observable costs and contracts of prelude fast paths.

use super::*;

fn document(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 400.0));
    doc.load_html(html);
    doc.pump(&mut m());
    assert!(doc.component_failures().is_empty());
    doc
}

#[test]
fn prelude_first_element_wraps_only_the_first_child() {
    let mut doc = document(&format!(
        "<div id=root>text{}</div>",
        "<span></span>".repeat(1000)
    ));
    assert_eq!(doc.eval_script(
        "globalThis.root=document.querySelector('#root'); globalThis.before=__els.size; root.firstElementChild; __els.size-before"
    ).unwrap(), "1");
    assert_eq!(
        doc.eval_script("root.firstElementChild === root.children[0]")
            .unwrap(),
        "true"
    );
}

#[test]
fn prelude_keyed_swap_moves_only_one_host_and_preserves_identity() {
    let mut doc = document("<div id=root></div>");
    doc.eval_script(
        "globalThis.root=document.querySelector('#root');
         globalThis.rows=n=>Array.from({length:n},(_,i)=><span key={i}>{i}</span>);
         root.patch(rows(1000)); globalThis.saved=root.children;
         globalThis.observer=new MutationObserver(()=>{});
         observer.observe(root,{childList:true});
         const next=rows(1000); [next[500],next[501]]=[next[501],next[500]];
         root.patch(next); globalThis.moveRecords=observer.takeRecords().length;",
    )
    .unwrap();
    assert_eq!(doc.eval_script("moveRecords").unwrap(), "2");
    assert_eq!(
        doc.eval_script("root.children[500]===saved[501] && root.children[501]===saved[500]")
            .unwrap(),
        "true"
    );
}

#[test]
fn prelude_cached_views_read_live_attributes_and_follow_retargeting() {
    let mut doc =
        document("<div id=a style='font-size: 12px' data-row-id=old></div><div id=b></div>");
    assert_eq!(doc.eval_script(
        "globalThis.a=document.querySelector('#a'); globalThis.style=a.style; globalThis.data=a.dataset;
         [a.style===style,a.dataset===data]"
    ).unwrap(), "[true,true]");
    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "style", "font-size: 14px");
    doc.set_attribute(a, "data-row-id", "new");
    assert_eq!(
        doc.eval_script("[style.fontSize,data.rowId,Object.keys(data)]")
            .unwrap(),
        "[\"14px\",\"new\",[\"rowId\"]]"
    );
    assert_eq!(doc.eval_script(
        "const get=style.getPropertyValue, set=style.setProperty; set('--MyKey','saved');
         [get('--MyKey'),Object.keys(style).length,Object.getOwnPropertyDescriptor(style,'getPropertyValue').value===get]"
    ).unwrap(), "[\"saved\",5,true]");
    assert_eq!(
        doc.eval_script(
            "const frozen=document.querySelector('#b'); Object.freeze(frozen);
         frozen.style.color='blue'; frozen.dataset.x='ok'; [frozen.style.color,frozen.dataset.x]"
        )
        .unwrap(),
        "[\"blue\",\"ok\"]"
    );
    assert_eq!(
        doc.eval_script(
            "a.nid=document.querySelector('#b').nid; a.style.color='red'; a.dataset.rowId='other';
         [a.style===style,a.dataset===data,style.fontSize,data.rowId,a.dataset.rowId]"
        )
        .unwrap(),
        "[false,false,\"14px\",\"new\",\"other\"]"
    );
}

#[test]
fn prelude_parent_props_are_enumerated_once_without_losing_typed_inputs() {
    let mut doc = document(
        "<script>class Child extends Element { this(p){this.model=p.model} render(){return null} }</script><div id=root></div>",
    );
    doc.eval_script(
        "globalThis.root=document.querySelector('#root'); root.patch(<Child key='a' title='old'/>)",
    )
    .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script(
        "globalThis.model={id:1}; globalThis.enumerations=0;
         const originalKeys=Object.keys; Object.keys=o=>{enumerations++;return originalKeys(o)};
         try {root.patch(<Child key='a' model={model} title={model}/>)} finally {Object.keys=originalKeys}
         [enumerations,root.firstElementChild.model===model,root.firstElementChild.hasAttribute('title')]"
    ).unwrap(), "[1,true,false]");
}

#[test]
fn prelude_once_and_cross_node_off_release_js_and_native_registrations() {
    let mut doc = document("<div id=a></div><div id=b></div>");
    doc.eval_script(
        "globalThis.a=document.querySelector('#a'); globalThis.b=document.querySelector('#b');
         globalThis.calls=0; a.once('ping',()=>{calls++;throw Error('expected')});
         globalThis.id=b.on('ping',()=>calls++); a.off(id); a.dispatchEvent(new Event('ping'));",
    )
    .unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("[calls,__regs.size]").unwrap(), "[1,0]");
    assert_eq!(doc.script_listener_count(), 0);
}

#[test]
fn prelude_handler_filter_preserves_whitespace_inheritance_and_shadowing() {
    let mut doc = document(
        r#"<script>
        globalThis.calls=0;
        class Base extends Element {
          ['on \tping'](){calls+=100}
          ['on \tpong'](){calls++}
          get unused(){throw Error('must not read this getter')}
        }
        class Child extends Base { ['on \tping']=null; }
        </script><child></child>"#,
    );
    doc.eval_script("const c=document.querySelector('child'); c.dispatchEvent(new Event('ping')); c.dispatchEvent(new Event('pong'))").unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("calls").unwrap(), "1");
}

#[test]
fn prelude_view_cache_cleans_views_requested_by_a_throwing_detach_hook() {
    let mut doc = document(
        "<script>class Child extends Element { detached(){globalThis.saved=this.style; this.dataset; throw Error('expected')} }</script><child></child>",
    );
    let node = doc.query("child").unwrap();
    doc.remove(node);
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("[__rwgViews.strong.size,__rwgViews.byNode.size]")
            .unwrap(),
        "[0,0]"
    );
}
