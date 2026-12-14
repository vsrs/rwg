use super::*;

#[derive(Default)]
struct Capture(Mutex<Vec<String>>);
impl rwg_diagnostics::DiagnosticSink for Capture {
    fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
        if d.level == rwg_diagnostics::DiagnosticLevel::Error {
            self.0.lock().unwrap().push(d.message.to_string());
        }
    }
}
const PAGE: &str = "<style>ul[type=tree]{width:300px;height:180px;overflow:auto}</style><ul type=tree id=t><template id=normal><li><span field=. editable></span></li></template></ul>";
const PROVIDER: &str = r#"
globalThis.t=document.querySelector('#t'); globalThis.calls=[]; globalThis.detached=0;
globalThis.provider={
  editableFields:['.'], data:[{id:'9007199254740993',template:'normal',fields:'Alpha',children:true},{id:'18446744073709551615',template:'normal',fields:'Beta'}],
  attach(sink){this.sink=sink;globalThis.savedSink=sink;},
  requestChildren(r){
    calls.push(r);t.setAttribute('callback-ran','yes');
    const sink=this.sink;
    const data=r.parent==null?this.data:[{id:'7',template:'normal',fields:'Child'}];
    return Promise.resolve().then(()=>sink.children({request:r,items:data.slice(Number(r.range.start),Number(r.range.end)),total:data.length,reachedEnd:Number(r.range.end)>=data.length}));
  },
  locate(r){const index=this.data.findIndex(x=>x.id===r.item);this.sink.located({id:r.id,path:index<0?null:[{id:r.item,index}]});},
  find(r){const index=this.data.findIndex(x=>x.fields.includes(r.text));this.sink.located({id:r.id,path:index<0?null:[{id:this.data[index].id,index}]});},
  edit(r){globalThis.editedRequest=r;this.data.find(x=>x.id===r.item).fields=r.value;this.sink.edited({id:r.id,item:r.item,generation:r.generation,outcome:{accepted:r.value}});},
  detach(){detached++;}
}; t.dataSource=provider;
"#;
fn settle(doc: &mut Document) {
    for _ in 0..32 {
        doc.pump(&mut crate::CrudeText);
        if !doc.needs_pump() {
            return;
        }
    }
    panic!("JS tree did not settle");
}
fn setup(script: &str) -> (Document, Arc<Capture>) {
    let mut doc = Document::new();
    let capture = Arc::new(Capture::default());
    doc.diagnostics().set_sink(capture.clone());
    doc.set_viewport(crate::Size::new(500.0, 300.0));
    doc.load_html(PAGE);
    doc.eval_script(script).unwrap();
    settle(&mut doc);
    (doc, capture)
}
fn js(doc: &mut Document, source: &str) -> String {
    doc.eval_script(source).unwrap()
}
fn handle(doc: &Document) -> TreeHandle {
    doc.tree_handle(doc.query("#t").unwrap()).unwrap()
}

#[test]
fn js_provider_matches_native_protocol_and_preserves_full_width_ids() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    assert!(h.item_node(&doc, ItemId(u64::MAX)).is_some());
    assert_eq!(js(&mut doc, "typeof calls[0].range.start"), "\"string\"");
    assert_eq!(js(&mut doc, "t.dataSource===provider"), "true");
    assert_eq!(
        doc.dom().get_attribute(h.node(), "callback-ran"),
        Some("yes")
    );
    h.set_item_expanded(&mut doc, ItemId(9_007_199_254_740_993), true)
        .unwrap();
    settle(&mut doc);
    assert!(h.item_node(&doc, ItemId(7)).is_some());
    assert!(errors.0.lock().unwrap().is_empty());
}

#[test]
fn js_item_text_routes_owned_label_through_native_source_edit() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let n = h.item_node(&doc, ItemId(9007199254740993)).unwrap();
    let label = doc
        .dom()
        .children(n)
        .find(|n| doc.dom().get_attribute(*n, "field") == Some("."))
        .unwrap();
    doc.set_attribute(label, "role", "label");
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "t.getItemText('9007199254740993')"),
        "\"Alpha\""
    );
    js(&mut doc, "t.setItemText('9007199254740993','New name')");
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "t.getItemText('9007199254740993')"),
        "\"New name\""
    );
    assert!(doc.query("input").is_none());
    assert!(errors.0.lock().unwrap().is_empty());
}

#[test]
fn js_refresh_uses_same_nodes_and_editing_uses_real_native_editor() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let id = ItemId(9_007_199_254_740_993);
    let node = h.item_node(&doc, id).unwrap();
    js(
        &mut doc,
        "provider.data[0].fields='Changed';savedSink.invalidateChildren(null)",
    );
    settle(&mut doc);
    assert_eq!(h.item_node(&doc, id), Some(node));
    assert!(doc.dom().text_content(node).contains("Changed"));
    let editor = h.begin_edit(&mut doc, id, ".").unwrap();
    settle(&mut doc);
    doc.set_attribute(editor, "value", "Edited");
    h.commit_edit(&mut doc, id).unwrap();
    settle(&mut doc);
    assert_eq!(js(&mut doc, "editedRequest.item"), "\"9007199254740993\"");
    assert!(doc.dom().text_content(node).contains("Edited"));
    assert!(errors.0.lock().unwrap().is_empty());
}

#[test]
fn null_detaches_and_old_sinks_skip_getters_before_conversion() {
    let (mut doc, errors) = setup(PROVIDER);
    js(&mut doc, "t.dataSource=null");
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "[detached,savedSink.isAlive,t.dataSource]"),
        "[1,false,null]"
    );
    assert_eq!(
        js(
            &mut doc,
            "savedSink.children({get request(){throw Error('must not read')}})"
        ),
        "false"
    );
    assert!(errors.0.lock().unwrap().is_empty());
}

#[test]
fn failed_rebind_keeps_previous_provider_and_open_draft() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let id = ItemId(9_007_199_254_740_993);
    let editor = h.begin_edit(&mut doc, id, ".").unwrap();
    settle(&mut doc);
    js(
        &mut doc,
        "t.dataSource={requestChildren(){throw Error('must not attach')}}",
    );
    settle(&mut doc);
    assert_eq!(js(&mut doc, "t.dataSource===provider"), "true");
    assert_eq!(doc.focused(), Some(editor));
    assert!(
        errors
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("finish or cancel"))
    );
}

#[test]
fn js_exceptions_and_getters_use_diagnostics_and_leave_the_realm_usable() {
    let (mut doc, errors) = setup(
        "document.querySelector('#t').dataSource={requestChildren(){return Promise.reject(Error('provider failed'))}};",
    );
    assert!(
        errors
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("provider failed"))
    );
    assert_eq!(js(&mut doc, "40+2"), "42");
    let (mut doc, errors) = setup(
        "const t=document.querySelector('#t'); t.dataSource={attach(s){globalThis.s=s},requestChildren(){}};",
    );
    assert_eq!(
        js(
            &mut doc,
            "try{s.children({get request(){throw Error('getter failed')}})}catch(e){}; 21*2"
        ),
        "42"
    );
    assert!(
        errors
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("getter failed"))
    );
}

#[test]
fn js_selection_snapshots_keep_stable_membership_after_reorder() {
    let script = PROVIDER.replacen(
        "editableFields:",
        "selectionSnapshots:true,editableFields:",
        1,
    );
    let (mut doc, errors) = setup(&script);
    let h = handle(&doc);
    js(
        &mut doc,
        "provider.requestChildren=function(r){calls.push(r);const items=this.data.map(x=>({...x,selected:x.id==='9007199254740993'}));this.sink.children({request:r,items,total:items.length,reachedEnd:true})}",
    );
    let mut snapshot = h.selection(&doc).unwrap();
    snapshot.ranges.push(SelectionRange {
        parent: Parent::Root,
        generation: 0,
        children: 0..1,
    });
    h.set_selection(&mut doc, snapshot).unwrap();
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "typeof calls.at(-1).selection[0].generation"),
        "\"string\""
    );
    js(
        &mut doc,
        "provider.data.reverse();provider.sink.invalidateChildren(null)",
    );
    settle(&mut doc);
    let selected = h.item_node(&doc, ItemId(9_007_199_254_740_993)).unwrap();
    let other = h.item_node(&doc, ItemId(u64::MAX)).unwrap();
    assert_eq!(
        doc.dom().get_attribute(selected, "aria-selected"),
        Some("true")
    );
    assert_eq!(
        doc.dom().get_attribute(other, "aria-selected"),
        Some("false")
    );
    assert!(errors.0.lock().unwrap().is_empty());
}

#[test]
fn jsx_parent_patch_preserves_the_native_source_body() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let node = h.item_node(&doc, ItemId(u64::MAX)).unwrap();
    js(
        &mut doc,
        "t.patch(<ul type='tree' id='t' class='updated'/>);",
    );
    settle(&mut doc);
    assert_eq!(h.item_node(&doc, ItemId(u64::MAX)), Some(node));
    assert!(doc.dom().get(node).is_some());
    assert_eq!(js(&mut doc, "t.dataSource===provider"), "true");
    assert!(errors.0.lock().unwrap().is_empty());
}

#[cfg(feature = "table")]
#[test]
fn table_and_tree_providers_share_the_property_without_stealing_each_other() {
    let (mut doc, errors) = setup(PROVIDER);
    js(
        &mut doc,
        "document.body.appendChild(document.createElement('table')); const q=document.querySelector('table');q.innerHTML='<template id=table-row><td field=.></td></template>';q.dataSource={schema:[{id:'.',label:'Value'}],attach(s){this.s=s;s.info({revision:'1',rowCount:1})},request(r){this.s.rows({id:r.id,view:r.view,revision:r.revision,start:0,blocks:[{template:'table-row',rows:[{id:'1',fields:'Cell'}]}],reachedEnd:true})}};",
    );
    settle(&mut doc);
    assert_eq!(doc.query_all("table td").len(), 1);
    assert!(handle(&doc).item_node(&doc, ItemId(u64::MAX)).is_some());
    assert!(errors.0.lock().unwrap().is_empty());
}
