//! Opt-in native-table costs. `nodes` is the logical row count for source cases.
use super::*;
use rwg::table::*;

struct Records {
    count: u64,
    sink: Option<DataSink>,
}
impl DataSource for Records {
    fn schema(&self) -> Vec<SourceColumn> {
        vec![SourceColumn {
            id: ".".into(),
            label: "Value".into(),
            capabilities: ColumnCapabilities::default(),
        }]
    }
    fn attach(&mut self, sink: DataSink) {
        sink.info(SourceInfo {
            view: 0,
            revision: 1,
            row_count: Some(self.count),
        })
        .unwrap();
        self.sink = Some(sink);
    }
    fn request(&mut self, r: RowsRequest) {
        let end = r.range.end.min(self.count);
        self.sink
            .as_ref()
            .unwrap()
            .rows(RowsReply {
                id: r.id,
                view: r.view,
                revision: r.revision,
                start: r.range.start,
                blocks: (r.range.start..end)
                    .map(|p| RowsBlock {
                        template: "normal".into(),
                        rows: vec![RowData::new(RowId(p + 1), format!("Record {p}").into())],
                    })
                    .collect(),
                reached_end: end == self.count,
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
    panic!("native table did not settle");
}

pub(super) fn run(out: &mut Vec<Sample>) {
    for script in [false, true] {
        run_source(out, script);
    }
}

const JS_PROVIDER: &str = r#"
document.querySelector('#t').dataSource={
  schema:[{id:'.',label:'Value',capabilities:{}}],
  attach(sink){this.sink=sink;sink.info({revision:1,rowCount:COUNT})},
  request(r){
    const start=Number(r.range.start),end=Math.min(COUNT,Number(r.range.end));
    const blocks=[];
    for(let p=start;p<end;p++) blocks.push({template:'normal',rows:[{id:p+1,fields:`Record ${p}`}]});
    this.sink.rows({...r,start,blocks,reachedEnd:end===COUNT});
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
                doc.load_html("<style>body{margin:0}table{width:100%}td,th{line-height:20px;padding:2px}</style><div style='height:260px;overflow:auto'><table id=t><template id=normal><td field=.></td></template><tbody virtual></tbody></table></div>");
                let table = doc.query("#t").unwrap();
                if script {
                    doc.eval_script(&JS_PROVIDER.replace("COUNT", &count.to_string()))
                        .unwrap();
                } else {
                    doc.bind_table(table, Records { count, sink: None })
                        .unwrap();
                }
                let mut stats = settle(&mut doc);
                let mut allocated = since(before);
                let mut elapsed = started.elapsed();
                if seek {
                    doc.set_focus(Some(table), true);
                    settle(&mut doc);
                    let before = snap();
                    let started = Instant::now();
                    doc.key_down(NamedKey::End, Code::End, Default::default(), false);
                    stats = settle(&mut doc);
                    elapsed = started.elapsed();
                    allocated = since(before);
                    assert!(doc.query(&format!("tr[row-key='{count}']")).is_some());
                }
                assert!(doc.query_all("tbody tr").len() <= 1024);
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
                    (false, false) => "native_table_load",
                    (false, true) => "native_table_end",
                    (true, false) => "js_table_load",
                    (true, true) => "js_table_end",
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
