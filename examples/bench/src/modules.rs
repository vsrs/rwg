//! Warm-resource module graphs vs equivalent classic scripts, plus reload heap.
use super::*;
use rwg::resources::{AppAssets, AppSchemeHandler, Response};
use std::collections::HashMap;

include!(concat!(env!("OUT_DIR"), "/module-bytecode.rs"));

struct Assets(HashMap<String, Response>);
impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        self.0.get(path).cloned()
    }
}

pub(super) fn run(out: &mut Vec<Sample>) {
    for count in [1, 32, 256] {
        let mut files = HashMap::new();
        let mut entry = String::new();
        let mut sum = Vec::new();
        let mut classic = "<script>globalThis.total=0;".to_string();
        for i in 0..count {
            files.insert(format!("leaf{i}.js"), format!("export const value={i};"));
            entry.push_str(&format!("import {{value as v{i}}} from './leaf{i}.js';"));
            sum.push(format!("v{i}"));
            classic.push_str(&format!("total+={i};"));
        }
        classic.push_str("</script>");
        entry.push_str(&format!("globalThis.total={};", sum.join("+")));
        files.insert("entry.js".into(), entry);
        let mut files: HashMap<String, Response> = files
            .into_iter()
            .map(|(name, source)| {
                (
                    name,
                    Response::new(source.into_bytes(), Some("text/javascript".into())),
                )
            })
            .collect();
        for (name, bytes) in bytecode_files(count) {
            let response = if name == "classic.js" {
                Response::script_bytecode(bytes)
            } else {
                Response::module_bytecode(bytes)
            };
            files.insert(format!("bytecode/{name}"), response);
        }
        let urls = files
            .keys()
            .map(|name| rwg::Url::parse(&format!("app:///module-bench/{name}")).unwrap())
            .collect::<Vec<_>>();
        let files = files
            .into_iter()
            .map(|(name, source)| (format!("module-bench/{name}"), source))
            .collect();
        rwg::register_scheme(AppSchemeHandler::new(Assets(files)));
        // Keep a subscriber alive to pin bytes, excluding worker latency from
        // compilation/execution samples and keeping allocation counts stable.
        let mut warm = Document::new();
        for url in &urls {
            warm.resource(url);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while urls.iter().any(|url| warm.resource(url).ready().is_none()) {
            assert!(Instant::now() < deadline);
            warm.pump(&mut CrudeText);
            std::thread::yield_now();
        }
        let html = "<script type=module src='app:///module-bench/entry.js'></script>";
        for (scenario, source) in [
            ("classic_script_reload", classic.as_str()),
            ("static_module_reload", html),
            (
                "bytecode_module_reload",
                "<script type=module src='app:///module-bench/bytecode/entry.js'></script>",
            ),
            (
                "bytecode_script_reload",
                "<script src='app:///module-bench/bytecode/classic.js'></script>",
            ),
        ] {
            let mut doc = Document::new();
            doc.set_module_limits(rwg::ModuleLimits {
                max_modules: count + 1,
                ..Default::default()
            });
            doc.set_viewport(Size::new(800.0, 600.0));
            let mut times = Vec::new();
            let mut allocs = Vec::new();
            let mut bytes = Vec::new();
            for iteration in 0..8 {
                let before = snap();
                let started = Instant::now();
                doc.load_html(source);
                doc.pump(&mut CrudeText);
                let elapsed = started.elapsed();
                let allocated = since(before);
                assert!(doc.is_ready());
                assert_eq!(
                    doc.eval_script("total").unwrap(),
                    (count * (count - 1) / 2).to_string()
                );
                if iteration > 0 {
                    times.push(elapsed);
                    allocs.push(allocated.n);
                    bytes.push(allocated.bytes);
                }
            }
            allocs.sort_unstable();
            bytes.sort_unstable();
            out.push(Sample {
                nodes: count,
                scenario,
                restyle_ns: 0,
                layout_ns: 0,
                paint_ns: 0,
                total_ns: median(times).as_nanos() as u64,
                allocs: allocs[allocs.len() / 2],
                bytes: bytes[bytes.len() / 2],
                resident_bytes: Some(doc.script_heap_bytes() as u64),
            });
            if scenario == "static_module_reload" || scenario == "bytecode_module_reload" {
                let before = doc.script_heap_bytes();
                for _ in 0..100 {
                    doc.load_html(source);
                    doc.pump(&mut CrudeText);
                    assert_eq!(
                        doc.eval_script("total").unwrap(),
                        (count * (count - 1) / 2).to_string()
                    );
                }
                let after = doc.script_heap_bytes();
                assert_eq!(
                    before, after,
                    "module heap accumulated across page replacement"
                );
                doc.load_html("<p>script-free</p>");
                assert_eq!(doc.script_heap_bytes(), 0);
            }
        }
        drop(warm);
        rwg::host::purge_unused_resources();
    }
}
