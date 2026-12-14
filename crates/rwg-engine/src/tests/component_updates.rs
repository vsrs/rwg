//! Conditional local updates, explicit invalidation and shallow input equality.

use super::*;

fn mounted() -> Document {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.renders=0; globalThis.did=0;
      class StateProbe extends Element {
        count=4; model={name:'Grace'}; number=NaN; zero=0;
        render() { renders++; return <b>{this.count}:{this.model.name}</b>; }
        componentDidUpdate() { did++; }
      }
    </script><state-probe id=probe></state-probe>"#,
    );
    settle(&mut doc);
    assert!(doc.component_failures().is_empty());
    js(
        &mut doc,
        "globalThis.probe=document.querySelector('#probe')",
    );
    doc
}

fn settle(doc: &mut Document) {
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    assert!(!doc.has_pending_work());
}

fn js(doc: &mut Document, source: &str) -> String {
    doc.eval_script(source).unwrap()
}

fn counts(doc: &mut Document, expected: &str) {
    assert_eq!(js(doc, "[renders,did]"), expected);
}

fn text(doc: &Document) -> String {
    doc.dom().text_content(doc.query("#probe").unwrap())
}

#[test]
fn conditional_update_same_values_and_empty_patch_do_not_render() {
    let mut doc = mounted();
    js(
        &mut doc,
        "probe.componentUpdate({count:4}); probe.componentUpdate({}); probe.componentUpdate({absent:undefined})",
    );
    settle(&mut doc);
    counts(&mut doc, "[1,0]");
    assert_eq!(js(&mut doc, "Object.hasOwn(probe,'absent')"), "false");
    assert_eq!(text(&doc), "4:Grace");
}

#[test]
fn conditional_update_merges_now_and_keeps_a_pending_render_when_values_return() {
    let mut doc = mounted();
    js(
        &mut doc,
        "probe.componentUpdate({count:5}); probe.componentUpdate({count:5})",
    );
    assert_eq!(js(&mut doc, "probe.count"), "5");
    assert_eq!(text(&doc), "4:Grace");
    js(
        &mut doc,
        "probe.componentUpdate({count:4}); probe.componentUpdate({}); probe.componentUpdate({count:4})",
    );
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    assert_eq!(text(&doc), "4:Grace");
}

#[test]
fn conditional_update_direct_assignment_needs_explicit_invalidation() {
    let mut doc = mounted();
    js(&mut doc, "probe.count=7; probe.componentUpdate({count:7})");
    settle(&mut doc);
    counts(&mut doc, "[1,0]");
    assert_eq!(text(&doc), "4:Grace");
    js(&mut doc, "probe.componentUpdate(); probe.componentUpdate()");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    assert_eq!(text(&doc), "7:Grace");
}

#[test]
fn conditional_update_mutated_model_needs_force_or_a_new_reference() {
    let mut doc = mounted();
    js(
        &mut doc,
        "probe.model.name='Ada'; probe.componentUpdate({model:probe.model})",
    );
    settle(&mut doc);
    counts(&mut doc, "[1,0]");
    assert_eq!(text(&doc), "4:Grace");
    js(&mut doc, "probe.componentUpdate()");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    assert_eq!(text(&doc), "4:Ada");
    js(
        &mut doc,
        "globalThis.oldModel=probe.model; probe.componentUpdate({model:{...probe.model,name:'Ada'}})",
    );
    assert_eq!(js(&mut doc, "probe.model!==oldModel"), "true");
    settle(&mut doc);
    counts(&mut doc, "[3,2]");
}

#[test]
fn conditional_update_uses_object_is_for_numbers_strings_and_types() {
    let mut doc = mounted();
    js(
        &mut doc,
        "probe.title='Ada'; probe.componentUpdate({number:NaN,zero:0,title:['A','da'].join('')})",
    );
    settle(&mut doc);
    counts(&mut doc, "[1,0]");
    js(&mut doc, "probe.componentUpdate({zero:-0})");
    assert_eq!(js(&mut doc, "Object.is(probe.zero,-0)"), "true");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    js(&mut doc, "probe.componentUpdate({zero:-0,number:NaN})");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    js(&mut doc, "probe.componentUpdate({count:'4'})");
    assert_eq!(js(&mut doc, "typeof probe.count"), r#""string""#);
    settle(&mut doc);
    counts(&mut doc, "[3,2]");
}

#[test]
fn conditional_update_skips_equal_setters_and_applies_changed_values_once() {
    let mut doc = mounted();
    js(
        &mut doc,
        "globalThis.writes=0; probe._score=4; Object.defineProperty(probe,'score',{get(){return this._score},set(v){writes++;this._score=Math.min(v,4)}}); probe.componentUpdate({score:4})",
    );
    settle(&mut doc);
    assert_eq!(js(&mut doc, "writes"), "0");
    counts(&mut doc, "[1,0]");
    js(&mut doc, "probe.componentUpdate({score:9})");
    assert_eq!(js(&mut doc, "[writes,probe.score]"), "[1,4]");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
}

#[test]
fn conditional_update_copies_only_enumerable_own_keys_including_symbols() {
    let mut doc = mounted();
    js(
        &mut doc,
        "globalThis.reads=0; globalThis.key=Symbol('value'); probe[key]=10; globalThis.patch=Object.create({ignored:1}); Object.defineProperty(patch,'hidden',{get(){throw Error('hidden')}}); Object.defineProperty(patch,'count',{enumerable:true,get(){reads++;return 5}}); patch[key]=11; probe.componentUpdate(patch)",
    );
    assert_eq!(
        js(
            &mut doc,
            "[reads,probe.count,probe[key],Object.hasOwn(probe,'ignored'),Object.hasOwn(probe,'hidden')]"
        ),
        "[1,5,11,false,false]"
    );
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    js(&mut doc, "probe.componentUpdate(patch)");
    settle(&mut doc);
    assert_eq!(js(&mut doc, "reads"), "2");
    counts(&mut doc, "[2,1]");
}

#[test]
fn conditional_update_rechecks_enumerability_and_keeps_partial_writes_on_error() {
    let mut doc = mounted();
    js(
        &mut doc,
        "const patch={get first(){delete patch.later;return 1},later:99}; probe.componentUpdate(patch)",
    );
    assert_eq!(js(&mut doc, "Object.hasOwn(probe,'later')"), "false");
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    js(
        &mut doc,
        "globalThis.failure=''; try{probe.componentUpdate({count:8,get fail(){throw Error('read failed')}})}catch(e){failure=e.message}",
    );
    assert_eq!(
        js(&mut doc, "[failure,probe.count]"),
        r#"["read failed",8]"#
    );
    settle(&mut doc);
    counts(&mut doc, "[2,1]");
    assert_eq!(text(&doc), "4:Grace");
    js(&mut doc, "probe.componentUpdate()");
    settle(&mut doc);
    counts(&mut doc, "[3,2]");
    assert_eq!(text(&doc), "8:Grace");
}

#[test]
fn conditional_update_does_not_skip_matching_parent_delivery() {
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.inputs=0; globalThis.renders=0;
      class Child extends Element {
        this(props){inputs++;this.label=props.label}
        render(){renders++;return <b>{this.label}</b>}
      }
      class Page extends Element {render(){return <Child label='same'/>}}
    </script><page></page>"#,
    );
    settle(&mut doc);
    js(&mut doc, "document.querySelector('page').componentUpdate()");
    settle(&mut doc);
    assert_eq!(js(&mut doc, "[inputs,renders]"), "[2,2]");
}
