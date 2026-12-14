//! Public dataset contracts to preserve across the native bridge migration.

use super::*;

fn document() -> Document {
    let mut doc = Document::new();
    doc.load_html("<div id=x></div><div id=y></div>");
    doc.pump(&mut m());
    doc.eval_script("globalThis.el=$('#x');globalThis.data=el.dataset;")
        .unwrap();
    doc
}

fn assert_js(doc: &mut Document, script: &str, expected: &str) {
    assert_eq!(doc.eval_script(script).unwrap(), expected, "{script}");
}

#[test]
fn dataset_contract_aliases_case_and_unusual_names_match_original_js() {
    let mut doc = document();
    assert_js(
        &mut doc,
        r#"
      const names=['','rowId','row-id','Foo','foo-Bar','a--b','k1','1','__proto__',
        'constructor','toString','a.b','a:b','\u00c9X','\u0391','x_\u0430'];
      const attr=n=>'data-'+n.replace(/[A-Z]/g,c=>'-'+c.toLowerCase());
      const key=n=>n.slice(5).replace(/-([a-z])/g,(_,c)=>c.toUpperCase());
      for(const name of names){
        el.setAttribute(attr(name),'value');
        if(data[name]!=='value'||!(name in data))throw Error(name);
        const descriptor=Object.getOwnPropertyDescriptor(data,name);
        if(descriptor.value!=='value'||!descriptor.writable||!descriptor.enumerable||!descriptor.configurable)throw Error('descriptor');
        data[name]='changed';
        if(el.getAttribute(attr(name))!=='changed')throw Error('write');
        if(!Reflect.ownKeys(data).includes(key(attr(name))))throw Error('keys');
        if(!delete data[name]||el.hasAttribute(attr(name)))throw Error('delete');
      }
      [data.rowId,'rowId' in data,Object.getOwnPropertyDescriptor(data,'rowId')]
    "#,
        "[null,false,null]",
    );
}

#[test]
fn dataset_contract_enumeration_keeps_order_and_ignores_unrelated_values() {
    let mut doc = document();
    let x = doc.query("#x").unwrap();
    doc.set_attribute(x, "title", &"z".repeat(4096));
    doc.set_attribute(x, "data-2", "two");
    doc.set_attribute(x, "data-row-id", "first");
    doc.set_attribute(x, "data-1", "one");
    doc.set_attribute(x, "other", "unrelated");
    doc.set_attribute(x, "data-empty", "");
    assert_js(
        &mut doc,
        "[Reflect.ownKeys(data),Object.keys(data),Object.entries(data),Object.getOwnPropertySymbols(data)]",
        r#"[["2","rowId","1","empty"],["2","rowId","1","empty"],[["2","two"],["rowId","first"],["1","one"],["empty",""]],[]]"#,
    );
    assert_js(
        &mut doc,
        "data.rowId='second';delete data['2'];data['2']='again';Object.keys(data)",
        r#"["rowId","1","empty","2"]"#,
    );
    assert_js(
        &mut doc,
        "[data.empty,'empty' in data,Object.getOwnPropertyDescriptor(data,'empty').value]",
        r#"["",true,""]"#,
    );
}

#[test]
fn dataset_contract_values_coerce_to_strings_before_native_mutation() {
    let mut doc = document();
    assert_js(
        &mut doc,
        r#"
      data.zero=0;data.no=false;data.nil=null;data.undef=undefined;data.symbol=Symbol('v');
      data.object={toString(){el.setAttribute('data-side','before');return 'object'}};
      let failed=false;
      try{data.bad={toString(){throw Error('expected')}}}catch(e){failed=true}
      [data.zero,data.no,data.nil,data.undef,data.symbol,data.object,data.side,failed,'bad' in data]
    "#,
        r#"["0","false","null","undefined","Symbol(v)","object","before",true,false]"#,
    );
    assert_js(
        &mut doc,
        r#"
      const sym=Symbol('key');data[sym]='saved';
      const result=[data[sym],sym in data,Object.getOwnPropertyDescriptor(data,sym),data['Symbol(key)']];
      delete data[sym];result.push('Symbol(key)' in data);result
    "#,
        r#"[null,false,null,"saved",false]"#,
    );
}

#[test]
fn dataset_contract_saved_view_and_descriptors_observe_rust_edits_immediately() {
    let mut doc = document();
    let x = doc.query("#x").unwrap();
    doc.set_attribute(x, "data-row-id", "native");
    assert_js(
        &mut doc,
        "globalThis.snapshot=Object.getOwnPropertyDescriptor(data,'rowId');[data.rowId,snapshot.value,el.dataset===data]",
        r#"["native","native",true]"#,
    );
    doc.set_attribute(x, "data-row-id", "updated");
    assert_js(
        &mut doc,
        "[data.rowId,snapshot.value,Object.getOwnPropertyDescriptor(data,'rowId').value]",
        r#"["updated","native","updated"]"#,
    );
    doc.remove_attribute(x, "data-row-id");
    assert_js(
        &mut doc,
        "[data.rowId,'rowId' in data,Object.keys(data),Object.getOwnPropertyDescriptor(data,'rowId')]",
        "[null,false,[],null]",
    );
    doc.eval_script("data.rowId='script'").unwrap();
    assert_eq!(doc.dom().get_attribute(x, "data-row-id"), Some("script"));
}

#[test]
fn dataset_contract_mutations_include_same_value_writes_and_only_real_removals() {
    let mut doc = document();
    assert_js(
        &mut doc,
        r#"
      globalThis.mo=new MutationObserver(()=>{});
      mo.observe(el,{attributes:true,attributeOldValue:true});
      data.rowId='one';data.rowId='one';data.rowId='two';
      const writes=mo.takeRecords().map(r=>[r.type,r.attributeName,r.oldValue,r.target===el]);
      data.rowId;'rowId' in data;Object.keys(data);Object.getOwnPropertyDescriptors(data);
      const reads=mo.takeRecords().length;
      const a=delete data.rowId,b=delete data.rowId;
      [writes,reads,a,b,mo.takeRecords().map(r=>[r.attributeName,r.oldValue])]
    "#,
        r#"[[["attributes","data-row-id",null,true],["attributes","data-row-id","one",true],["attributes","data-row-id","one",true]],0,true,true,[["data-row-id","two"]]]"#,
    );
}

#[test]
fn dataset_contract_view_keeps_its_original_node_after_wrapper_retargeting() {
    let mut doc = document();
    assert_js(
        &mut doc,
        "data.rowId='first';el.nid=$('#y').nid;el.dataset.rowId='second';[data.rowId,el.dataset.rowId,data===el.dataset]",
        r#"["first","second",false]"#,
    );
}
