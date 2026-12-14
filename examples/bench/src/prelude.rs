//! Real QuickJS/prelude workloads, separate from the frame pipeline table.
//! The result's nodes field identifies item count; class rows have both a
//! host and rendered children.

use super::*;

pub(super) fn run(nodes: usize, out: &mut Vec<Sample>) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.load_html("<div id=root></div>");
    doc.eval_script(&format!(
        r#"
        globalThis.n={nodes};
        globalThis.root=document.querySelector('#root');
        globalThis.empty=()=>Array.from({{length:n}},()=> <span/>);
        globalThis.rows=()=>Array.from({{length:n}},(_,i)=> <span key={{i}} title='row'/>);
        class Row extends Element {{
          count=0;
          this(p) {{ this.label=p.label; }}
          render() {{ return <b>{{this.label}}:{{this.count}}</b>; }}
        }}
        globalThis.components=()=>Array.from({{length:n}},(_,i)=> <Row key={{i}} label='row'/>);
        globalThis.swap=false;
        globalThis.reorder=()=>{{
          const list=rows(), a=Math.floor(n/2);
          swap=!swap;
          if(swap) [list[a],list[a+1]]=[list[a+1],list[a]];
          root.patch(list);
        }};
        globalThis.callback=()=>{{}};
        "#
    ))
    .unwrap();
    doc.pump(&mut CrudeText);

    for (name, setup, operation, pump, iterations) in [
        (
            "jsx_empty_patch",
            "root.patch(empty())",
            "root.patch(empty())",
            false,
            50,
        ),
        (
            "jsx_keyed_same",
            "root.patch(rows())",
            "root.patch(rows())",
            false,
            50,
        ),
        (
            "jsx_keyed_swap",
            "root.patch(rows())",
            "reorder()",
            false,
            50,
        ),
        (
            "jsx_parent_update",
            "root.patch(components())",
            "root.patch(components())",
            false,
            30,
        ),
        (
            "jsx_local_update",
            "root.patch(components())",
            "for(const c of items) c.componentUpdate({count:c.count+1})",
            true,
            20,
        ),
        (
            "jsx_mount_remove",
            "root.patch(null)",
            "root.patch(components())",
            true,
            10,
        ),
        (
            "jsx_local_same",
            "root.patch(components())",
            "for(const c of items) c.componentUpdate({count:c.count})",
            true,
            20,
        ),
        (
            "jsx_local_force",
            "root.patch(components())",
            "for(const c of items) c.componentUpdate()",
            true,
            20,
        ),
        (
            "js_first_child",
            "root.patch(rows())",
            "root.firstElementChild",
            false,
            100,
        ),
        (
            "js_style_dataset",
            "root.setAttribute('style','font-size: 12px'); root.dataset.rowId='row'",
            "for(let i=0;i<20;i++){root.style.fontSize;root.dataset.rowId}",
            false,
            100,
        ),
        (
            "js_off_last",
            "root.patch(rows()); globalThis.items=root.children",
            "const ids=items.map(e=>e.on('ping',callback)); for(let i=ids.length-1;i>=0;i--) items[i].off(ids[i])",
            false,
            20,
        ),
        (
            "js_case_names",
            "",
            "for(let i=0;i<100;i++) __rwg_kebab('borderTopLeftRadius')",
            false,
            100,
        ),
    ] {
        doc.eval_script(setup).unwrap();
        doc.pump(&mut CrudeText);
        if name.starts_with("jsx_local_") {
            // A new JSX host has only an ordinary wrapper until pump mounts
            // its class. Capture the instances after attachment, not before.
            doc.eval_script("globalThis.items=root.children; if(items.length!==n || items.some(c=>typeof c.render!=='function' || typeof c.count!=='number')) throw Error('local benchmark requires mounted components')")
                .unwrap();
        }
        let operation = format!("(() => {{ {operation} }})()");
        out.push(bench_op(nodes, name, iterations, || {
            doc.eval_script(&operation).unwrap();
            if pump {
                doc.pump(&mut CrudeText);
            }
            if name == "jsx_mount_remove" {
                doc.eval_script("root.patch(null)").unwrap();
                doc.pump(&mut CrudeText);
            }
        }));
        doc.pump(&mut CrudeText);
    }
    assert!(doc.component_failures().is_empty());
    assert!(!doc.needs_pump());
}
