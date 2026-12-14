//! Expanded virtual-tree costs, including actual Rust/JS provider scheduling.
use super::*;
use rwg::tree::source::*;
struct Records {
    count: u64,
    sink: Option<DataSink>,
}
impl DataSource for Records {
    fn attach(&mut self, sink: DataSink) {
        self.sink = Some(sink);
    }
    fn request_children(&mut self, r: ChildrenRequest) {
        let roots = r.parent == Parent::Root;
        let count = if roots { 1 } else { self.count };
        let end = r.range.end.min(count);
        let items = (r.range.start..end)
            .map(|p| {
                let mut item = Item::new(
                    ItemId(if roots { 1 } else { p + 2 }),
                    "normal",
                    rwg::Value::string(if roots {
                        "Folder".into()
                    } else {
                        format!("Record {p}")
                    }),
                );
                if roots {
                    item.children = ChildHint::Present;
                }
                item
            })
            .collect();
        self.sink
            .as_ref()
            .unwrap()
            .children(ChildrenReply {
                request: r,
                items,
                total: Some(count),
                reached_end: end == count,
            })
            .unwrap();
    }
}
fn settle(doc: &mut Document) -> PumpStats {
    let mut total = PumpStats::default();
    for _ in 0..32 {
        let stats = doc.pump_timed(&mut CrudeText);
        total.restyle += stats.restyle;
        total.layout += stats.layout;
        total.paint += stats.paint;
        if !doc.needs_pump() {
            return total;
        }
    }
    panic!("native tree did not settle");
}

pub(super) fn run(out: &mut Vec<Sample>) {
    for script in [false, true] {
        run_source(out, script);
    }
    run_presentation(out);
}

fn run_presentation(out: &mut Vec<Sample>) {
    for (mode, hover, scroll) in [
        ("none", "tree_hover_none", "tree_wheel_none"),
        ("branches", "tree_hover_branches", "tree_wheel_branches"),
        ("guides", "tree_hover_guides", "tree_wheel_guides"),
    ] {
        for wheel in [false, true] {
            let scenario = if wheel { scroll } else { hover };
            let mut times = vec![];
            let mut allocations = vec![];
            let mut churn = vec![];
            let mut resident = vec![];
            let mut phases = [vec![], vec![], vec![]];
            for iteration in 0..8 {
                let heap = live_heap();
                let mut doc = Document::new();
                doc.set_viewport(Size::new(500.0, 300.0));
                doc.load_html(&format!("<style>body{{margin:0}}ul[type=tree]{{width:500px;height:260px;overflow:auto;tree-lines:{mode};tree-selection-area:row}}ul[type=tree] row:hover{{background:#def}}ul[type=tree] expander:hover{{background:#bcd}}li{{line-height:20px}}</style><ul type=tree id=t><template id=normal><li><span role=label field=.></span></li></template></ul>"));
                let root = doc.query("#t").unwrap();
                let h = doc
                    .bind_tree(
                        root,
                        Records {
                            count: 100_000_000,
                            sink: None,
                        },
                    )
                    .unwrap();
                settle(&mut doc);
                h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
                settle(&mut doc);
                let before = snap();
                let started = Instant::now();
                let mut total = PumpStats::default();
                for step in 0..24 {
                    if wheel {
                        doc.wheel(rwg::Point::new(450.0, 100.0), 0.0, 48.0, Default::default());
                    } else {
                        doc.pointer_moved(
                            rwg::Point::new(450.0, 35.0 + (step % 8) as f32 * 22.0),
                            Default::default(),
                            0,
                        );
                    }
                    let s = settle(&mut doc);
                    total.restyle += s.restyle;
                    total.layout += s.layout;
                    total.paint += s.paint;
                }
                let elapsed = started.elapsed();
                let allocated = since(before);
                assert!(doc.query_all("#t li").len() < 128);
                if iteration > 0 {
                    times.push(elapsed);
                    allocations.push(allocated.n);
                    churn.push(allocated.bytes);
                    resident.push(live_heap().saturating_sub(heap));
                    phases[0].push(total.restyle);
                    phases[1].push(total.layout);
                    phases[2].push(total.paint);
                }
            }
            allocations.sort_unstable();
            churn.sort_unstable();
            resident.sort_unstable();
            out.push(Sample {
                nodes: 100_000_000,
                scenario,
                restyle_ns: median(std::mem::take(&mut phases[0])).as_nanos() as u64,
                layout_ns: median(std::mem::take(&mut phases[1])).as_nanos() as u64,
                paint_ns: median(std::mem::take(&mut phases[2])).as_nanos() as u64,
                total_ns: median(times).as_nanos() as u64,
                allocs: allocations[allocations.len() / 2],
                bytes: churn[churn.len() / 2],
                resident_bytes: Some(resident[resident.len() / 2]),
            });
        }
    }
}

const JS_PROVIDER: &str = r#"
document.querySelector('#t').dataSource={
 attach(sink){this.sink=sink},
 requestChildren(r){
  const roots=r.parent==null,count=roots?1:COUNT,start=Number(r.range.start),end=Math.min(count,Number(r.range.end)),items=[];
  for(let p=start;p<end;++p)items.push({id:String(roots?1:p+2),template:'normal',fields:roots?'Folder':`Record ${p}`,children:roots});
  this.sink.children({request:r,items,total:String(count),reachedEnd:end===count});
 }
};
"#;

fn run_source(out: &mut Vec<Sample>, script: bool) {
    for count in [1_000, 1_000_000, 100_000_000] {
        for seek in [false, true] {
            let mut times = Vec::new();
            let mut allocations = Vec::new();
            let mut churn = Vec::new();
            let mut resident = Vec::new();
            let mut runtime_heap = Vec::new();
            let mut phases = [Vec::new(), Vec::new(), Vec::new()];
            for iteration in 0..8 {
                let before_heap = live_heap();
                let before = snap();
                let started = Instant::now();
                let mut doc = Document::new();
                doc.set_viewport(Size::new(500.0, 300.0));
                doc.load_html("<style>body{margin:0}ul[type=tree]{width:500px;height:260px;overflow:auto}li{line-height:20px}</style><ul type=tree id=t><template id=normal><li><span field=.></span></li></template></ul>");
                let root = doc.query("#t").unwrap();
                if script {
                    doc.eval_script(&JS_PROVIDER.replace("COUNT", &count.to_string()))
                        .unwrap();
                } else {
                    doc.bind_tree(root, Records { count, sink: None }).unwrap();
                }
                let mut stats = settle(&mut doc);
                doc.tree_handle(root)
                    .unwrap()
                    .set_item_expanded(&mut doc, ItemId(1), true)
                    .unwrap();
                let expanded = settle(&mut doc);
                stats.restyle += expanded.restyle;
                stats.layout += expanded.layout;
                stats.paint += expanded.paint;
                let mut allocated = since(before);
                let mut elapsed = started.elapsed();
                if seek {
                    doc.set_focus(Some(root), true);
                    settle(&mut doc);
                    let before = snap();
                    let started = Instant::now();
                    doc.key_down(NamedKey::End, Code::End, Default::default(), false);
                    stats = settle(&mut doc);
                    elapsed = started.elapsed();
                    allocated = since(before);
                    assert!(
                        doc.query(&format!("li[tree-source-id='{}']", count + 1))
                            .is_some()
                    );
                }
                assert!(doc.query_all("#t li").len() <= 1024);
                let heap = live_heap().saturating_sub(before_heap);
                if iteration > 0 {
                    times.push(elapsed);
                    allocations.push(allocated.n);
                    churn.push(allocated.bytes);
                    resident.push(heap);
                    if script {
                        runtime_heap.push(doc.script_heap_bytes());
                    }
                    phases[0].push(stats.restyle);
                    phases[1].push(stats.layout);
                    phases[2].push(stats.paint);
                }
            }
            allocations.sort_unstable();
            churn.sort_unstable();
            resident.sort_unstable();
            if script {
                runtime_heap.sort_unstable();
                eprintln!(
                    "JS runtime heap: rows={count} seek={seek} bytes={}",
                    runtime_heap[runtime_heap.len() / 2]
                );
            }
            out.push(Sample {
                nodes: count as usize,
                scenario: match (script, seek) {
                    (false, false) => "native_tree_load",
                    (false, true) => "native_tree_end",
                    (true, false) => "js_tree_load",
                    (true, true) => "js_tree_end",
                },
                restyle_ns: median(std::mem::take(&mut phases[0])).as_nanos() as u64,
                layout_ns: median(std::mem::take(&mut phases[1])).as_nanos() as u64,
                paint_ns: median(std::mem::take(&mut phases[2])).as_nanos() as u64,
                total_ns: median(times).as_nanos() as u64,
                allocs: allocations[allocations.len() / 2],
                bytes: churn[churn.len() / 2],
                resident_bytes: Some(resident[resident.len() / 2]),
            });
        }
    }
}
