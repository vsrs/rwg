//! nodes is data-attribute count. *_extra adds 100 unrelated 1-KiB values.

use super::*;

pub(super) fn run(out: &mut Vec<Sample>) {
    for count in [1, 10, 100] {
        for extra in [false, true] {
            let mut doc = Document::new();
            doc.load_html("<div id=x></div>");
            let node = doc.query("#x").unwrap();
            for i in 0..count {
                doc.set_attribute(node, &format!("data-row-{i}"), "Value");
            }
            if extra {
                let value = "x".repeat(1024);
                for i in 0..100 {
                    doc.set_attribute(node, &format!("other-{i}"), &value);
                }
            }
            doc.eval_script(&format!(
                "globalThis.el=$('#x');globalThis.data=el.dataset;
                 globalThis.key='row-{}';globalThis.flip=false;",
                count - 1
            ))
            .unwrap();
            doc.pump(&mut CrudeText);
            for (plain, crowded, operation) in [
                (
                    "dataset_get",
                    "dataset_get_extra",
                    "for(let i=0;i<20;i++) data[key]",
                ),
                (
                    "dataset_set",
                    "dataset_set_extra",
                    "for(let i=0;i<20;i++){flip=!flip;data[key]=flip?'A':'B'}",
                ),
                (
                    "dataset_has",
                    "dataset_has_extra",
                    "for(let i=0;i<20;i++){key in data;'missing' in data}",
                ),
                (
                    "dataset_delete",
                    "dataset_delete_extra",
                    "for(let i=0;i<20;i++){delete data[key];data[key]='Value'}",
                ),
                (
                    "dataset_keys",
                    "dataset_keys_extra",
                    "for(let i=0;i<20;i++) Object.keys(data)",
                ),
                (
                    "dataset_ownkeys",
                    "dataset_ownkeys_extra",
                    "for(let i=0;i<20;i++) Reflect.ownKeys(data)",
                ),
                (
                    "dataset_descriptors",
                    "dataset_descriptors_extra",
                    "for(let i=0;i<20;i++) Object.getOwnPropertyDescriptors(data)",
                ),
            ] {
                out.push(bench_op(
                    count,
                    if extra { crowded } else { plain },
                    20,
                    || {
                        doc.eval_script(&format!("(()=>{{{operation}}})()"))
                            .unwrap();
                    },
                ));
                assert_eq!(
                    doc.eval_script("Object.keys(data).length").unwrap(),
                    count.to_string()
                );
            }
            doc.pump(&mut CrudeText);
            assert!(doc.component_failures().is_empty());
            assert!(!doc.needs_pump());
        }
    }
}
