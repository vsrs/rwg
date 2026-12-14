//! Managed unload only; page construction and mount stay outside the timer.

use super::*;

pub(super) fn run(out: &mut Vec<Sample>) {
    for script in [false, true] {
        for nodes in [0, 100, 1000] {
            let mut html = String::new();
            if script {
                html.push_str("<script>globalThis.detachedCount=0;class TeardownRow extends Element{render(){return <b>row</b>}detached(){detachedCount++}}</script>");
                html.push_str(&"<teardown-row></teardown-row>".repeat(nodes));
            } else {
                html.push_str(&"<input type=checkbox>".repeat(nodes));
            }
            let mut times = Vec::new();
            let mut allocations = Vec::new();
            let mut bytes = Vec::new();
            for iteration in 0..8 {
                let mut doc = Document::new();
                doc.set_viewport(Size::new(800.0, 600.0));
                doc.load_html(&html);
                for _ in 0..4 {
                    doc.pump(&mut CrudeText);
                }
                if script {
                    assert_eq!(doc.eval_script(&format!("document.querySelectorAll('teardown-row').filter(x=>typeof x.detached==='function').length === {nodes}")).unwrap(), "true");
                    assert!(doc.component_failures().is_empty());
                } else if nodes > 0 {
                    assert!(!doc.behaviors_of(doc.query("input").unwrap()).is_empty());
                }
                let start = snap();
                let clock = Instant::now();
                doc.finish_unload(rwg::events::UnloadReason::Code);
                let elapsed = clock.elapsed();
                let allocated = since(start);
                if script {
                    assert_eq!(
                        doc.eval_script("detachedCount").unwrap(),
                        nodes.to_string(),
                        "managed unload did not finish every mounted instance"
                    );
                }
                if iteration > 0 {
                    times.push(elapsed);
                    allocations.push(allocated.n);
                    bytes.push(allocated.bytes);
                }
            }
            allocations.sort_unstable();
            bytes.sort_unstable();
            out.push(Sample {
                nodes,
                scenario: if script {
                    "page_unload_js"
                } else {
                    "page_unload_native"
                },
                restyle_ns: 0,
                layout_ns: 0,
                paint_ns: 0,
                total_ns: median(times).as_nanos() as u64,
                allocs: allocations[allocations.len() / 2],
                bytes: bytes[bytes.len() / 2],
                resident_bytes: None,
            });
        }
    }
}
