//! Public inline-style contracts to preserve when moving CSSOM work to Rust.
//! ADR-0178 deliberately exposes raw declarations, not computed longhands.

use super::*;

fn document(style: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html("<style>#x{width:10px;height:10px}</style><div id=x></div>");
    if !style.is_empty() {
        doc.set_attribute(doc.query("#x").unwrap(), "style", style);
    }
    doc.pump(&mut m());
    doc.eval_script("globalThis.el=$('#x'); globalThis.s=el.style;")
        .unwrap();
    doc
}

fn assert_js(doc: &mut Document, script: &str, expected: &str) {
    assert_eq!(doc.eval_script(script).unwrap(), expected, "{script}");
}

fn attribute(doc: &Document) -> Option<String> {
    doc.dom()
        .get_attribute(doc.query("#x").unwrap(), "style")
        .map(str::to_owned)
}

#[test]
fn style_contract_duplicates_keep_order_and_read_the_last_occurrence() {
    let raw = "WIDTH: 10px; color: red; width: 20px !IMPORTANT; width: 30px;";
    let mut doc = document(raw);
    // The declaration view's last occurrence is separate from cascade priority.
    assert_js(
        &mut doc,
        "[s.width,s.getPropertyValue('WIDTH'),s.getPropertyPriority('width'),
          s.length,Array.from({length:s.length},(_,i)=>s.item(i)),s[2]]",
        r#"["30px","30px","",4,["width","color","width","width"],"width"]"#,
    );
    assert_eq!(
        attribute(&doc).as_deref(),
        Some(raw),
        "reading must not rewrite text"
    );
    let x = doc.query("#x").unwrap();
    doc.set_attribute(x, "style", "width: 30px; width: 20px !ImPoRtAnT;");
    assert_js(
        &mut doc,
        "[s.width,s.getPropertyPriority('WIDTH'),s.length]",
        r#"["20px","important",2]"#,
    );
}

#[test]
fn style_contract_writes_remove_all_duplicates_and_append_once() {
    let mut doc = document("width: 10px; color: red; WIDTH: 20px !important; opacity: .5;");
    assert_js(
        &mut doc,
        "s.setProperty('WIDTH',' 30px ','ImPoRtAnT');
         [s.width,s.getPropertyPriority('width'),s.length,s.item(2)]",
        r#"["30px","important",3,"width"]"#,
    );
    assert_eq!(
        attribute(&doc).as_deref(),
        Some("color: red; opacity: .5; width: 30px !important;")
    );
    assert_js(
        &mut doc,
        "[s.removeProperty('WIDTH'),s.width,s.getPropertyPriority('width'),s.length]",
        r#"["30px","","",2]"#,
    );
    assert_eq!(attribute(&doc).as_deref(), Some("color: red; opacity: .5;"));

    let x = doc.query("#x").unwrap();
    doc.set_attribute(x, "style", "width: 1px; color: red; width: 2px;");
    assert_js(
        &mut doc,
        "[s.removeProperty('width'),s.length,s.item(0)]",
        r#"["2px",1,"color"]"#,
    );
    assert_eq!(attribute(&doc).as_deref(), Some("color: red;"));
}

#[test]
fn style_contract_values_stay_raw_and_shorthands_stay_unexpanded() {
    let mut doc = document(
        "width: 100; color: ReD; margin: 4px; made-up: Function(Token); --Tone: Warm; --tone: cool;",
    );
    assert_js(
        &mut doc,
        "[s.width,s.color,s.margin,s.marginTop,s.getPropertyValue('MADE-UP'),
          s.getPropertyValue('--Tone'),s.getPropertyValue('--tone'),s.getPropertyValue('--TONE')]",
        r#"["100","ReD","4px","","Function(Token)","Warm","cool",""]"#,
    );
    assert_js(
        &mut doc,
        "s.setProperty('--Tone',' Hot ','IMPORTANT'); s.cssFloat='left'; s.fontSize='12px';
         [s.getPropertyValue('--Tone'),s.getPropertyPriority('--Tone'),
          s.getPropertyPriority('--tone'),s.getPropertyValue('float'),s.getPropertyValue('font-size')]",
        r#"["Hot","important","","left","12px"]"#,
    );
    assert_eq!(
        attribute(&doc).as_deref(),
        Some(
            "width: 100; color: ReD; margin: 4px; made-up: Function(Token); --tone: cool; --Tone: Hot !important; float: left; font-size: 12px;"
        )
    );
}

#[test]
fn style_contract_quoted_escaped_nested_and_unicode_values_survive_edits() {
    for (name, value) in [
        ("background", r#"url("data:image/svg+xml;a:b;c")"#),
        ("--Payload", "outer(inner(a;b), c)"),
        ("content", r#""semi; colon: (x)""#),
        ("content", r"'it\'s; still: value'"),
        ("content", r#""escaped \"quote; : (still)""#),
        ("content", r#""!important""#),
        ("content", r#""Привет; 😀: λ""#),
    ] {
        let mut doc = document(&format!("{name}: {value}; color: blue;"));
        assert_js(
            &mut doc,
            &format!("s.getPropertyValue({name:?}) === {value:?}"),
            "true",
        );
        assert_js(
            &mut doc,
            &format!("[s.length,s.color,s.getPropertyPriority({name:?})]"),
            r#"[2,"blue",""]"#,
        );
        doc.eval_script("s.height='9px'").unwrap();
        assert_eq!(
            attribute(&doc).as_deref(),
            Some(format!("{name}: {value}; color: blue; height: 9px;").as_str())
        );
    }
}

#[test]
fn style_contract_empty_fragments_and_missing_items_do_not_change_the_attribute() {
    let raw = "; junk; : ignored; width: ; color: red; --zero: 0; opacity: 0;;";
    let mut doc = document(raw);
    assert_js(
        &mut doc,
        "[s.length,s[0],s.item(1),s[2],s.item(3),s[99],s.item(-1),
          s.getPropertyValue('missing'),s.getPropertyPriority('missing'),s.cssText]",
        r#"[3,"color","--zero","opacity","","","","","","color: red; --zero: 0; opacity: 0;"]"#,
    );
    assert_eq!(attribute(&doc).as_deref(), Some(raw));
    doc.eval_script("s.cssText=s.cssText").unwrap();
    assert_eq!(
        attribute(&doc).as_deref(),
        Some("color: red; --zero: 0; opacity: 0;")
    );
}

#[test]
fn style_contract_empty_null_and_zero_writes_have_distinct_meanings() {
    let mut doc = document("color: red; width: 10px !important; opacity: .5;");
    assert_js(
        &mut doc,
        "s.color=null; s.setProperty('width',' \t '); s.opacity=0;
         [s.color,s.width,s.getPropertyPriority('width'),s.opacity,s.length]",
        r#"["","","","0",1]"#,
    );
    assert_eq!(attribute(&doc).as_deref(), Some("opacity: 0;"));
    assert_js(
        &mut doc,
        "[s.removeProperty('absent'),s.removeProperty('opacity'),s.length,s.cssText]",
        r#"["","0",0,""]"#,
    );
    assert_eq!(attribute(&doc), None);
    doc.eval_script("s.setProperty('color','red'); s.setProperty('color','')")
        .unwrap();
    assert_eq!(attribute(&doc), None);
}

#[test]
fn style_contract_whole_list_assignment_normalizes_and_keeps_saved_methods_live() {
    let mut doc = document("width: 20px;");
    assert_js(
        &mut doc,
        "globalThis.get=s.getPropertyValue; globalThis.set=s.setProperty;
         s.cssText=' COLOR : ReD ; width: 40px !IMPORTANT;';
         [get('color'),s.getPropertyPriority('width'),el.style===s]",
        r#"["ReD","important",true]"#,
    );
    assert_eq!(
        attribute(&doc).as_deref(),
        Some("color: ReD; width: 40px !important;")
    );
    assert_js(
        &mut doc,
        "el.style='height:5px'; set('opacity','.5');
         [get('width'),get('height'),s.cssText,s.getPropertyValue===get,s.setProperty===set]",
        r#"["","5px","height: 5px; opacity: .5;",true,true]"#,
    );
    doc.eval_script("s.cssText=null").unwrap();
    assert_eq!(attribute(&doc), None);
    assert_js(
        &mut doc,
        "[s.length,get('height'),s.cssText]",
        r#"[0,"",""]"#,
    );
    doc.eval_script("el.style='width:15px'; el.style=''")
        .unwrap();
    assert_eq!(attribute(&doc), None);
}

#[test]
fn style_contract_saved_views_and_methods_see_rust_changes_before_pump() {
    let mut doc = document("width: 20px; color: red;");
    doc.eval_script("globalThis.get=s.getPropertyValue; globalThis.set=s.setProperty;")
        .unwrap();
    let x = doc.query("#x").unwrap();
    doc.set_attribute(
        x,
        "style",
        "height: 13px; width: 42px !important; --Tag: Native;",
    );
    assert_js(
        &mut doc,
        "[get('width'),get('color'),s.height,s.getPropertyPriority('width'),
          s.getPropertyValue('--Tag'),s.length,s.item(0)]",
        r#"["42px","","13px","important","Native",3,"height"]"#,
    );
    doc.eval_script("set('color','blue')").unwrap();
    assert_eq!(
        attribute(&doc).as_deref(),
        Some("height: 13px; width: 42px !important; --Tag: Native; color: blue;")
    );
    doc.pump(&mut m());
    assert_eq!(doc.box_of(x).unwrap().w, 42.0);
    assert_eq!(doc.box_of(x).unwrap().h, 13.0);
    assert_eq!(
        doc.computed_style(x).unwrap().color,
        rwg_value::Color::rgb(0, 0, 255)
    );
    doc.remove_attribute(x, "style");
    assert_js(
        &mut doc,
        "[get('width'),s.length,s.cssText]",
        r#"["",0,""]"#,
    );
    doc.eval_script("set('width','55px')").unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.box_of(x).unwrap().w, 55.0);
    assert_eq!(doc.box_of(x).unwrap().h, 10.0);
}

#[test]
fn style_contract_noop_writes_skip_mutations_but_changed_writes_report_old_text() {
    let mut doc = document("color: red;");
    assert_js(
        &mut doc,
        "globalThis.mo=new MutationObserver(()=>{});
         mo.observe(el,{attributeFilter:['style'],attributeOldValue:true});
         s.color='red'; s.setProperty('color','red'); s.cssText='color:red'; el.style='color: red';
         s.removeProperty('missing'); s.color; s.length; s.cssText;
         mo.takeRecords().length",
        "0",
    );
    assert_js(
        &mut doc,
        "el.setAttribute('style','color: red;');
         const direct=mo.takeRecords();
         s.color='blue'; const change=mo.takeRecords();
         const removed=s.removeProperty('color'); const removal=mo.takeRecords();
         s.cssText='';
         [direct.length,change.length,removal.length,removed,
          [...direct,...change,...removal].map(r=>[r.type,r.attributeName,r.oldValue,r.target===el]),
          mo.takeRecords().length]",
        r#"[1,1,1,"blue",[["attributes","style","color: red;",true],["attributes","style","color: red;",true],["attributes","style","color: blue;",true]],0]"#,
    );
    assert_eq!(attribute(&doc), None);
}

#[test]
fn style_contract_same_value_writes_still_move_the_declaration_to_the_end() {
    let mut doc = document(" color:red ; width:10px ");
    assert_js(
        &mut doc,
        "globalThis.mo=new MutationObserver(()=>{});
         mo.observe(el,{attributeFilter:['style'],attributeOldValue:true});
         s.color='red'; const first=mo.takeRecords();
         s.color='red'; const second=mo.takeRecords();
         s.setProperty('width','10px'); const third=mo.takeRecords();
         [first.map(r=>r.oldValue),second.length,third.map(r=>r.oldValue),s.cssText]",
        r#"[[" color:red ; width:10px "],0,["width: 10px; color: red;"],"color: red; width: 10px;"]"#,
    );
    assert_eq!(attribute(&doc).as_deref(), Some("color: red; width: 10px;"));
}

#[test]
fn style_contract_one_ten_and_hundred_declarations_preserve_unrelated_entries() {
    for count in [1, 10, 100] {
        let raw = (0..count)
            .map(|i| format!("--k{i}: Value{i};"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut doc = document(&raw);
        let middle = count / 2;
        assert_js(&mut doc, "s.length", &count.to_string());
        assert_js(
            &mut doc,
            &format!("s.removeProperty('--k{middle}')"),
            &format!(r#""Value{middle}""#),
        );
        doc.eval_script(&format!(
            "s.setProperty('--k{middle}','Changed','important')"
        ))
        .unwrap();
        let mut expected: Vec<String> = (0..count)
            .filter(|&i| i != middle)
            .map(|i| format!("--k{i}: Value{i};"))
            .collect();
        expected.push(format!("--k{middle}: Changed !important;"));
        assert_eq!(
            attribute(&doc).as_deref(),
            Some(expected.join(" ").as_str())
        );
        assert_js(
            &mut doc,
            &format!("[s.length,s.item(s.length-1),s.getPropertyPriority('--k{middle}') ]"),
            &format!(r#"[{count},"--k{middle}","important"]"#),
        );
    }
}
