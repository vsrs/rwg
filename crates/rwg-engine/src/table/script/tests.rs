use super::*;
use rwg_diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticSink};
use rwg_layout::CrudeText;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Capture(Mutex<Vec<Diagnostic>>);
impl DiagnosticSink for Capture {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}
impl Capture {
    fn errors(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .map(|d| d.message.to_string())
            .collect()
    }
}

const PAGE: &str = "<style>table{width:300px}td{line-height:20px}</style><div style='height:100px;overflow:auto'><table id=t><template id=normal><td field=value header=Value sortable searchable filterable editable></td></template><template id=pair><tr><td field=value rowspan=2></td></tr><tr></tr></template><tbody virtual></tbody></table></div>";
const PROVIDER: &str = r#"
globalThis.t = document.querySelector('#t');
globalThis.calls = [];
globalThis.detached = 0;
globalThis.provider = {
  schema: [{id:'value', label:'Value', capabilities:{sortable:true,searchable:true,filterable:true,editable:true}}],
  supportsSelectionSnapshots: true,
  data: [{id:'9007199254740993',fields:{value:'Alpha'}},
         {id:'18446744073709551615',fields:{value:'Beta'}},
         {id:'7',fields:{value:'Gamma'}}],
  attach(sink) {
    this.sink=sink;
    globalThis.savedSink=sink;
    sink.info({revision:'9007199254740993',rowCount:3});
  },
  project(q) {
    let rows=this.data.filter(r=>q.filters.every(f=>r.fields.value.includes(f.text)));
    if(q.sort.length) rows=rows.slice().sort((a,b)=>a.fields.value.localeCompare(b.fields.value)*(q.sort[0].descending?-1:1));
    return rows;
  },
  request(r) {
    t.setAttribute('callback-ran','yes');
    calls.push(r);
    const rows=this.project(r.query);
    this.sink.info({view:r.view,revision:r.revision,rowCount:rows.length});
    const reply={id:r.id,view:r.view,revision:r.revision,start:r.range.start,
      blocks:rows.map(row=>({template:'normal',rows:[{...row,selected:true,selectedColumns:['value']}]})),reachedEnd:true};
    return Promise.resolve().then(()=>this.sink.rows(reply));
  },
  find(r) {
    const rows=this.project(r.query), p=rows.findIndex(x=>x.fields.value.includes(r.spec.text));
    this.sink.found({...r,found:p<0?null:{id:rows[p].id,position:p}});
  },
  locate(r) {
    globalThis.located=r;
    const rows=this.project(r.query), p=rows.findIndex(x=>x.id===r.row);
    this.sink.found({...r,found:p<0?null:{id:r.row,position:p}});
  },
  edit(r) {
    globalThis.editedRequest=r;
    if(r.value==='reject') this.sink.edited({...r,outcome:{rejected:'validation'}});
    else {
      this.data.find(x=>x.id===r.row).fields.value=r.value;
      this.sink.edited({...r,outcome:{accepted:r.value}});
    }
  },
  cancel(id) { globalThis.canceled=id; },
  detach() { detached++; globalThis.aliveAtDetach=this.sink.isAlive; }
};
t.dataSource=provider;
"#;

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
fn settle(doc: &mut Document) {
    for _ in 0..32 {
        doc.pump(&mut CrudeText);
        if !doc.needs_pump() {
            return;
        }
    }
    panic!("JS table did not settle");
}
fn handle(doc: &Document) -> TableHandle {
    let node = doc.query("#t").unwrap();
    doc.table_handle(node).unwrap()
}
fn js(doc: &mut Document, script: &str) -> String {
    doc.eval_script(script).unwrap()
}

#[test]
fn js_source_preserves_full_width_ids_and_receives_selection_snapshots() {
    let (mut doc, errors) = setup(PROVIDER);
    assert_eq!(doc.query_all("tbody tr").len(), 3);
    assert!(doc.query("tr[row-key='18446744073709551615']").is_some());
    assert_eq!(js(&mut doc, "calls[0].revision"), "\"9007199254740993\"");
    assert_eq!(js(&mut doc, "t.dataSource===provider"), "true");
    let h = handle(&doc);
    h.set_selection(
        &mut doc,
        SelectionSnapshot {
            ranges: vec![SelectionRange {
                view: 1,
                revision: 9_007_199_254_740_993,
                query: Query::default(),
                rows: 0..3,
                columns: vec!["value".into()],
            }],
            excluded: vec![RowId(u64::MAX)],
            ..Default::default()
        },
    )
    .unwrap();
    h.set_query(
        &mut doc,
        Query {
            sort: vec![Sort {
                column: "value".into(),
                descending: true,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "calls.at(-1).selection.excluded[0]"),
        "\"18446744073709551615\""
    );
    assert_eq!(
        js(&mut doc, "calls.at(-1).selection.ranges[0].revision"),
        "\"9007199254740993\""
    );
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_find_locate_filter_and_versioned_edit_use_the_native_control() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let operation = h
        .find(
            &mut doc,
            FindSpec {
                column: "value".into(),
                text: "Beta".into(),
                from: None,
                backwards: false,
            },
        )
        .unwrap();
    settle(&mut doc);
    assert!(matches!(
        operation.status(),
        FindStatus::Found(Some(FoundRow {
            id: RowId(u64::MAX),
            ..
        }))
    ));
    h.set_query(
        &mut doc,
        Query {
            sort: vec![Sort {
                column: "value".into(),
                descending: true,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    h.reveal(&mut doc, RowId(u64::MAX), "value".into()).unwrap();
    settle(&mut doc);
    assert_eq!(js(&mut doc, "located.row"), "\"18446744073709551615\"");
    let editor = h
        .begin_edit(&mut doc, RowId(u64::MAX), "value".into())
        .unwrap();
    doc.set_value(editor, "Changed");
    h.commit_edit(&mut doc, editor).unwrap();
    settle(&mut doc);
    assert!(doc.dom().get(editor).is_none());
    assert_eq!(
        js(&mut doc, "editedRequest.row"),
        "\"18446744073709551615\""
    );
    h.set_query(
        &mut doc,
        Query {
            filters: vec![Filter {
                column: "value".into(),
                text: "Changed".into(),
            }],
            ..Default::default()
        },
    )
    .unwrap();
    settle(&mut doc);
    assert_eq!(doc.query_all("tbody tr").len(), 1);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_source_chooses_complete_multirow_templates() {
    let script = format!(
        "{PROVIDER}\nprovider.request=function(r){{this.sink.rows({{...r,start:0,reachedEnd:true,blocks:[{{template:'pair',rows:this.data.slice(0,2)}},{{template:'normal',rows:[this.data[2]]}}]}})}};"
    );
    let (doc, errors) = setup(&script);
    assert_eq!(doc.query_all("tbody tr").len(), 3);
    assert_eq!(doc.query_all("tbody td[rowspan='2']").len(), 1);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_replacement_detaches_once_and_old_sinks_ignore_even_cyclic_data() {
    let (mut doc, errors) = setup(PROVIDER);
    js(
        &mut doc,
        "globalThis.old=savedSink; t.dataSource={...provider,attach(s){this.sink=s;s.info({revision:1,rowCount:0})},request(r){this.sink.rows({...r,start:0,blocks:[],reachedEnd:true})}};",
    );
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "detached===1 && aliveAtDetach===false"),
        "true"
    );
    assert_eq!(
        js(&mut doc, "let cycle={};cycle.self=cycle;old.rows(cycle)"),
        "false"
    );
    js(&mut doc, "t.dataSource=null");
    settle(&mut doc);
    assert_eq!(js(&mut doc, "t.dataSource===null && detached===2"), "true");
    assert!(doc.inner.borrow().tables.is_empty());
    assert!(doc.inner.borrow().script_tables.is_none());
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_failed_binding_preserves_the_previous_provider_and_live_edit() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let editor = h
        .begin_edit(&mut doc, RowId(u64::MAX), "value".into())
        .unwrap();
    js(&mut doc, "t.dataSource={...provider}");
    settle(&mut doc);
    assert_eq!(
        js(&mut doc, "t.dataSource===provider && detached===0"),
        "true"
    );
    assert!(doc.dom().get(editor).is_some());
    assert!(
        errors
            .errors()
            .iter()
            .any(|e| e.contains("finish or cancel"))
    );
    h.cancel_edit(&mut doc, editor).unwrap();
}

#[test]
fn js_removal_and_page_unload_deliver_detach_outside_document_borrows() {
    let (mut doc, errors) = setup(PROVIDER);
    js(
        &mut doc,
        "provider.detach=function(){t.getAttribute('id');detached++;globalThis.closed=!this.sink.isAlive};t.remove()",
    );
    settle(&mut doc);
    assert_eq!(js(&mut doc, "detached===1 && closed"), "true");
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
    let (mut doc, errors) = setup(PROVIDER);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let out = seen.clone();
    doc.expose("recordDetach", move |_, args| {
        out.lock().unwrap().push(args[0].clone());
        Ok(Value::Null)
    })
    .unwrap();
    js(
        &mut doc,
        "provider.detach=function(){recordDetach(this.sink.isAlive);t.getAttribute('id')}",
    );
    doc.load_html("<p>New page</p>");
    assert_eq!(seen.lock().unwrap().as_slice(), &[Value::Bool(false)]);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_async_errors_reject_pending_edits_and_retain_the_draft() {
    let (mut doc, errors) = setup(PROVIDER);
    js(
        &mut doc,
        "provider.edit=async function(){throw new Error('edit failed')}",
    );
    let h = handle(&doc);
    let editor = h
        .begin_edit(&mut doc, RowId(u64::MAX), "value".into())
        .unwrap();
    doc.set_value(editor, "Draft");
    h.commit_edit(&mut doc, editor).unwrap();
    settle(&mut doc);
    assert_eq!(h.edit_status(&doc, editor).unwrap(), EditStatus::Rejected);
    assert_eq!(doc.dom().get_attribute(editor, "value"), Some("Draft"));
    assert!(errors.errors().iter().any(|e| e.contains("edit failed")));
}

#[test]
fn js_canceled_queued_edit_is_not_submitted_to_the_provider() {
    let (mut doc, errors) = setup(PROVIDER);
    let h = handle(&doc);
    let editor = h
        .begin_edit(&mut doc, RowId(u64::MAX), "value".into())
        .unwrap();
    doc.set_value(editor, "Canceled draft");
    h.commit_edit(&mut doc, editor).unwrap();
    h.cancel_edit(&mut doc, editor).unwrap();
    settle(&mut doc);
    assert_eq!(js(&mut doc, "typeof editedRequest"), "\"undefined\"");
    assert_eq!(js(&mut doc, "provider.data[1].fields.value"), "\"Beta\"");
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_unsafe_ids_and_cyclic_payloads_are_diagnosed_without_panicking() {
    let (mut doc, errors) = setup(PROVIDER);
    assert_eq!(
        js(&mut doc, "try{t.dataSource={};''}catch(e){e.name}"),
        "\"TypeError\""
    );
    assert_eq!(js(&mut doc, "t.dataSource===provider"), "true");
    assert_eq!(
        js(
            &mut doc,
            "try{savedSink.info({revision:9007199254740992,rowCount:3});false}catch(e){true}"
        ),
        "true"
    );
    assert_eq!(
        js(
            &mut doc,
            "try{let c={};c.c=c;savedSink.rows(c);false}catch(e){true}"
        ),
        "true"
    );
    assert_eq!(
        js(
            &mut doc,
            "try{savedSink.rows({get blocks(){throw new Error('getter failed')}});false}catch(e){true}"
        ),
        "true"
    );
    assert_eq!(js(&mut doc, "savedSink.isAlive"), "true");
    assert!(errors.errors().iter().any(|e| e.contains("getter failed")));
    assert!(
        errors
            .errors()
            .iter()
            .any(|e| e.contains("safe nonnegative"))
    );
    assert!(
        errors
            .errors()
            .iter()
            .any(|e| e.contains("conversion budget"))
    );
}

#[test]
fn js_tree_defaults_can_be_collapsed_through_the_shared_query() {
    let script = format!(
        "{PROVIDER}\nprovider.isTree=true; provider.request=function(r){{globalThis.treeQuery=r.query;const expanded=!r.query.collapsed.includes(this.data[0].id);let rows=this.data.slice(0,expanded?2:1).map((v,i)=>({{...v,tree:{{parent:i===0?null:this.data[0].id,level:i+1,expandable:i===0,expanded:i===0&&expanded}}}}));this.sink.info({{view:r.view,revision:r.revision,rowCount:rows.length}});this.sink.rows({{...r,start:0,blocks:rows.map(v=>({{template:'normal',rows:[v]}})),reachedEnd:true}})}};t.dataSource=provider;"
    );
    let (mut doc, errors) = setup(&script);
    assert_eq!(doc.query_all("tbody tr").len(), 2);
    handle(&doc)
        .set_expanded(&mut doc, RowId(9_007_199_254_740_993), false)
        .unwrap();
    settle(&mut doc);
    assert_eq!(doc.query_all("tbody tr").len(), 1);
    assert_eq!(
        js(&mut doc, "treeQuery.collapsed[0]"),
        "\"9007199254740993\""
    );
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_canceled_view_replies_cannot_replace_the_latest_page() {
    let (mut doc, errors) = setup(PROVIDER);
    js(
        &mut doc,
        "globalThis.late=[];provider.request=function(r){late.push(r)}",
    );
    let h = handle(&doc);
    for descending in [true, false] {
        h.set_query(
            &mut doc,
            Query {
                sort: vec![Sort {
                    column: "value".into(),
                    descending,
                }],
                ..Default::default()
            },
        )
        .unwrap();
        settle(&mut doc);
    }
    assert_eq!(js(&mut doc, "late.length"), "2");
    js(
        &mut doc,
        "const old=late[0], live=late[1];savedSink.rows({...old,start:0,blocks:[{template:'missing',rows:[provider.data[1]]}],reachedEnd:true});savedSink.info({view:live.view,revision:live.revision,rowCount:1});savedSink.rows({...live,start:0,blocks:[{template:'normal',rows:[provider.data[0]]}],reachedEnd:true});savedSink.error(old.id,'stale error');",
    );
    settle(&mut doc);
    assert_eq!(doc.query_all("tbody tr").len(), 1);
    assert!(doc.query("tr[row-key='9007199254740993']").is_some());
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_and_rust_sources_can_replace_each_other() {
    struct Empty(Option<DataSink>);
    impl DataSource for Empty {
        fn schema(&self) -> Vec<SourceColumn> {
            Vec::new()
        }
        fn attach(&mut self, sink: DataSink) {
            sink.info(SourceInfo {
                row_count: Some(0),
                ..Default::default()
            })
            .unwrap();
            self.0 = Some(sink);
        }
        fn request(&mut self, r: RowsRequest) {
            self.0
                .as_ref()
                .unwrap()
                .rows(RowsReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    start: 0,
                    blocks: vec![],
                    reached_end: true,
                })
                .unwrap();
        }
    }
    let (mut doc, errors) = setup(PROVIDER);
    let node = doc.query("#t").unwrap();
    doc.bind_table(node, Empty(None)).unwrap();
    settle(&mut doc);
    assert_eq!(
        js(
            &mut doc,
            "t.dataSource===null && detached===1 && !savedSink.isAlive"
        ),
        "true"
    );
    js(&mut doc, "t.dataSource=provider");
    settle(&mut doc);
    assert_eq!(doc.query_all("tbody tr").len(), 3);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_rapid_rebinding_is_bounded_and_only_attaches_the_live_provider() {
    let (mut doc, errors) = setup(PROVIDER);
    assert_eq!(
        js(
            &mut doc,
            "let full=false;for(let i=0;i<65;i++){try{t.dataSource={...provider}}catch(e){full=true}}full"
        ),
        "true"
    );
    assert_eq!(
        doc.inner
            .borrow()
            .script_tables
            .as_ref()
            .unwrap()
            .borrow()
            .queue
            .len(),
        64
    );
    settle(&mut doc);
    assert_eq!(
        doc.inner
            .borrow()
            .script_tables
            .as_ref()
            .unwrap()
            .borrow()
            .sinks
            .len(),
        1
    );
    assert_eq!(js(&mut doc, "detached"), "1");
    assert!(errors.errors().iter().any(|e| e.contains("queue is full")));
}

#[test]
fn js_pending_bind_removal_and_unload_are_silent() {
    let (doc, errors) = setup(&format!("{PROVIDER}\nt.remove();"));
    assert!(doc.inner.borrow().tables.is_empty());
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
    let mut doc = Document::new();
    let errors = Arc::new(Capture::default());
    doc.diagnostics().set_sink(errors.clone());
    doc.load_html(PAGE);
    doc.eval_script(PROVIDER).unwrap();
    doc.load_html("<p>Replacement</p>");
    settle(&mut doc);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}

#[test]
fn js_synchronous_request_and_detach_failures_use_diagnostics() {
    let (mut doc, errors) = setup(&format!(
        "{PROVIDER}\nprovider.request=function(){{throw new Error('request failed')}};provider.detach=function(){{throw new Error('cleanup failed')}};"
    ));
    assert!(
        doc.inner
            .borrow()
            .tables
            .get(&doc.query("#t").unwrap())
            .unwrap()
            .failed
    );
    js(&mut doc, "t.dataSource=null");
    settle(&mut doc);
    assert!(errors.errors().iter().any(|e| e.contains("request failed")));
    assert!(errors.errors().iter().any(|e| e.contains("cleanup failed")));
}

#[test]
#[cfg(feature = "a11y")]
fn js_offscreen_accessibility_realizes_a_hundred_million_row_source_without_focus() {
    let script = format!(
        "{PROVIDER}\nprovider.attach=function(s){{this.sink=s;s.info({{revision:1,rowCount:100000000}})}};provider.request=function(r){{const start=Number(r.range.start),end=Math.min(100000000,Number(r.range.end)),blocks=[];for(let p=start;p<end;p++)blocks.push({{template:'normal',rows:[{{id:p+1,fields:{{value:`Row ${{p}}`}}}}]}});this.sink.rows({{...r,start,blocks,reachedEnd:end===100000000}})}};"
    );
    let (mut doc, errors) = setup(&script);
    let node = doc.query("#t").unwrap();
    let tree = doc.accessibility_tree(1.0);
    let generation = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == accesskit::Role::Table)
        .unwrap()
        .1
        .class_name()
        .unwrap()
        .to_string();
    assert!(doc.accessibility_table_request(
        node,
        &generation,
        90_000_001,
        0,
        AccessibilityTableAction::Realize
    ));
    settle(&mut doc);
    assert!(doc.query("tbody tr[row-key='90000001']").is_some());
    assert_eq!(doc.focused(), None);
    assert!(doc.query_all("tbody tr").len() <= 512);
    assert!(errors.errors().is_empty(), "{:?}", errors.errors());
}
