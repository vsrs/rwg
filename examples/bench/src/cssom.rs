//! Public CSSOM operations through real QuickJS and the engine DOM.
//! nodes is the number of inline declarations, not document node count.

use super::*;

pub(super) fn run(out: &mut Vec<Sample>) {
    for count in [1, 10, 100] {
        let mut doc = Document::new();
        doc.load_html("<div id=x></div>");
        let node = doc.query("#x").unwrap();
        let text = (0..count)
            .map(|i| format!("--k{i}: Value{i};"))
            .collect::<Vec<_>>()
            .join(" ");
        doc.set_attribute(node, "style", &text);
        doc.eval_script(&format!(
            "globalThis.el=$('#x'); globalThis.s=el.style; globalThis.key='--k{}';
             globalThis.raw=el.getAttribute('style'); globalThis.flip=false;",
            count - 1
        ))
        .unwrap();
        doc.pump(&mut CrudeText);
        // Fixed work per sample, including eval/turn cleanup, excluding pump.
        // Warm all views/methods before timing and make every changed write real.
        for (name, operation) in [
            ("cssom_get", "for(let i=0;i<20;i++) s.getPropertyValue(key)"),
            ("cssom_prop", "for(let i=0;i<20;i++) el.style[key]"),
            (
                "cssom_set",
                "for(let i=0;i<20;i++){flip=!flip;s.setProperty(key,flip?'A':'B')}",
            ),
            (
                "cssom_noop",
                "for(let i=0;i<20;i++) s.setProperty(key,s.getPropertyValue(key))",
            ),
            (
                "cssom_remove",
                "for(let i=0;i<20;i++){s.removeProperty(key);s.setProperty(key,'Value')}",
            ),
            ("cssom_text", "for(let i=0;i<20;i++) s.cssText"),
            (
                "cssom_replace",
                "for(let i=0;i<20;i++){flip=!flip;s.cssText=raw+(flip?' opacity: .5;':' opacity: .6;')}",
            ),
        ] {
            doc.set_attribute(node, "style", &text);
            doc.pump(&mut CrudeText);
            let operation = format!("(()=>{{{operation}}})()");
            out.push(bench_op(count, name, 30, || {
                doc.eval_script(&operation).unwrap();
            }));
            assert_eq!(
                doc.eval_script("s.getPropertyValue('--k0')!==''").unwrap(),
                "true"
            );
        }
        doc.pump(&mut CrudeText);
        assert!(doc.component_failures().is_empty());
        assert!(!doc.needs_pump());
    }
}
