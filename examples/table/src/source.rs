//! The UI never prepares all DOM records. A worker owns the source view and
//! historical edits; requests/responses are bounded and cancel-safe.

use rwg::{Value, table::*};
use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, SyncSender},
};

enum Work {
    Rows(RowsRequest),
    Find(FindRequest),
    Locate(LocateRequest),
    Edit(EditRequest),
}

pub struct Records {
    count: u64,
    work: Option<SyncSender<Work>>,
    sink: Option<DataSink>,
}
impl Records {
    pub fn new(count: u64) -> Self {
        Self {
            count,
            work: None,
            sink: None,
        }
    }
    fn send(&self, work: Work) -> Result<(), String> {
        self.work
            .as_ref()
            .ok_or("source is detached")?
            .try_send(work)
            .map_err(|e| format!("table worker queue: {e}"))
    }
}
impl DataSource for Records {
    fn schema(&self) -> Vec<SourceColumn> {
        ["group", "value"]
            .into_iter()
            .map(|id| SourceColumn {
                id: id.into(),
                label: if id == "group" { "Group" } else { "Value" }.into(),
                capabilities: ColumnCapabilities {
                    sortable: true,
                    searchable: true,
                    filterable: true,
                    editable: id == "value",
                },
            })
            .collect()
    }
    fn supports_selection_snapshots(&self) -> bool {
        true
    }
    fn supports_locate(&self) -> bool {
        true
    }
    fn locate(&mut self, request: LocateRequest) -> Result<(), String> {
        self.send(Work::Locate(request))
    }
    fn attach(&mut self, sink: DataSink) {
        let (send, receive) = mpsc::sync_channel(8);
        self.work = Some(send);
        self.sink = Some(sink.clone());
        let count = self.count;
        if let Err(error) = std::thread::Builder::new()
            .name("rwg-table-source".into())
            .spawn(move || worker(receive, sink, count))
            && let Some(sink) = &self.sink
        {
            let _ = sink.error(0, format!("cannot start table source worker: {error}"));
        }
    }
    fn request(&mut self, request: RowsRequest) {
        let id = request.id;
        if let Err(message) = self.send(Work::Rows(request))
            && let Some(sink) = &self.sink
        {
            let _ = sink.error(id, message);
        }
    }
    fn find(&mut self, request: FindRequest) -> Result<(), String> {
        self.send(Work::Find(request))
    }
    fn edit(&mut self, request: EditRequest) -> Result<(), String> {
        self.send(Work::Edit(request))
    }
    fn detach(&mut self) {
        self.work = None;
        self.sink = None;
    }
}

struct Model {
    count: u64,
    revision: u64,
    edits: HashMap<RowId, Vec<(u64, String)>>,
}
impl Model {
    fn value(&self, id: RowId, revision: u64) -> String {
        self.edits
            .get(&id)
            .and_then(|v| v.iter().rev().find(|(r, _)| *r <= revision))
            .map_or_else(|| format!("Record {:06}", id.0 - 1), |(_, v)| v.clone())
    }
    fn field(&self, id: RowId, column: &ColumnId, revision: u64) -> String {
        if column.0.as_ref() == "group" {
            format!("Group {:05}", (id.0 - 1) / 2)
        } else {
            self.value(id, revision)
        }
    }
    fn projection(&self, query: &Query, revision: u64) -> Vec<RowId> {
        let mut rows: Vec<_> = (1..=self.count)
            .map(RowId)
            .filter(|&id| {
                query.filters.iter().all(|f| {
                    self.field(id, &f.column, revision)
                        .to_lowercase()
                        .contains(&f.text.to_lowercase())
                })
            })
            .collect();
        for sort in query.sort.iter().rev() {
            let mut keys: Vec<_> = rows
                .into_iter()
                .map(|id| (self.field(id, &sort.column, revision), id))
                .collect();
            keys.sort_by(|a, b| {
                if sort.descending {
                    b.0.cmp(&a.0)
                } else {
                    a.0.cmp(&b.0)
                }
            });
            rows = keys.into_iter().map(|(_, id)| id).collect();
        }
        rows
    }
    fn record(&self, id: RowId) -> RowData {
        RowData::new(
            id,
            Value::Map(vec![
                (
                    Value::string("group"),
                    Value::string(self.field(id, &"group".into(), self.revision)),
                ),
                (
                    Value::string("value"),
                    Value::string(self.value(id, self.revision)),
                ),
            ]),
        )
    }
}

fn worker(work: Receiver<Work>, sink: DataSink, count: u64) {
    let mut model = Model {
        count,
        revision: 1,
        edits: HashMap::new(),
    };
    let _ = sink.info(SourceInfo {
        view: 0,
        revision: 1,
        row_count: Some(count),
    });
    let mut cached: Option<(u64, u64, Query, Vec<RowId>)> = None;
    for message in work {
        if !sink.is_alive() {
            break;
        }
        match message {
            Work::Locate(r) => {
                let rows = model.projection(&r.query, r.revision);
                let _ = sink.info(SourceInfo {
                    view: r.view,
                    revision: r.revision,
                    row_count: Some(rows.len() as u64),
                });
                let found = rows.iter().position(|&id| id == r.row).map(|p| FoundRow {
                    id: r.row,
                    position: p as u64,
                });
                let _ = sink.found(FindReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    found,
                });
            }
            Work::Rows(r) => {
                if r.revision != model.revision {
                    let _ = sink.error(r.id, "stale source revision");
                    continue;
                }
                if cached.as_ref().is_none_or(|(view, revision, query, _)| {
                    *view != r.view || *revision != r.revision || query != &r.query
                }) {
                    let rows = model.projection(&r.query, r.revision);
                    let _ = sink.info(SourceInfo {
                        view: r.view,
                        revision: r.revision,
                        row_count: Some(rows.len() as u64),
                    });
                    cached = Some((r.view, r.revision, r.query.clone(), rows));
                }
                let rows = &cached.as_ref().unwrap().3;
                let mut start = (r.range.start as usize).min(rows.len());
                // Requests starting inside a pair include its owner above.
                if start > 0
                    && start < rows.len()
                    && (rows[start - 1].0 - 1) / 2 == (rows[start].0 - 1) / 2
                {
                    start -= 1;
                }
                let mut end = (r.range.end as usize).min(rows.len());
                if end > 0 && end < rows.len() && (rows[end - 1].0 - 1) / 2 == (rows[end].0 - 1) / 2
                {
                    end += 1;
                }
                let mut records: Vec<_> = rows[start..end]
                    .iter()
                    .map(|&id| model.record(id))
                    .collect();
                for range in &r.selection.ranges {
                    let old = model.projection(&range.query, range.revision);
                    let positions: HashMap<_, _> = old
                        .iter()
                        .enumerate()
                        .map(|(i, &id)| (id, i as u64))
                        .collect();
                    for record in &mut records {
                        record.selected.get_or_insert(false);
                        if positions
                            .get(&record.id)
                            .is_some_and(|p| range.rows.contains(p))
                        {
                            if range.columns.is_empty() {
                                record.selected = Some(true);
                            } else {
                                record.selected_columns.extend(range.columns.clone());
                            }
                        }
                    }
                }
                let mut blocks = Vec::new();
                let mut records = records.into_iter().peekable();
                while let Some(row) = records.next() {
                    if records
                        .peek()
                        .is_some_and(|next| (row.id.0 - 1) / 2 == (next.id.0 - 1) / 2)
                    {
                        blocks.push(RowsBlock {
                            template: "pair".into(),
                            rows: vec![row, records.next().unwrap()],
                        });
                    } else {
                        blocks.push(RowsBlock {
                            template: "normal".into(),
                            rows: vec![row],
                        });
                    }
                }
                let _ = sink.rows(RowsReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    start: start as u64,
                    blocks,
                    reached_end: end == rows.len(),
                });
            }
            Work::Find(r) => {
                let rows = model.projection(&r.query, r.revision);
                let from = r
                    .spec
                    .from
                    .and_then(|id| rows.iter().position(|&n| n == id));
                let len = rows.len();
                let text = r.spec.text.to_lowercase();
                let found = (0..len)
                    .map(|i| {
                        if r.spec.backwards {
                            (from.unwrap_or(0) + len - 1 - i) % len
                        } else {
                            (from.map_or(0, |p| p + 1) + i) % len
                        }
                    })
                    .find(|&p| {
                        model
                            .field(rows[p], &r.spec.column, r.revision)
                            .to_lowercase()
                            .contains(&text)
                    })
                    .map(|p| FoundRow {
                        id: rows[p],
                        position: p as u64,
                    });
                let _ = sink.found(FindReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    found,
                });
            }
            Work::Edit(r) => {
                let value = r.value.to_string();
                let outcome = if r.revision != model.revision
                    || model.value(r.row, model.revision) != r.original.to_string()
                {
                    EditOutcome::Rejected("The source changed; cancel and reopen the editor".into())
                } else if value.trim().is_empty() {
                    EditOutcome::Rejected("Value cannot be empty".into())
                } else {
                    model.revision += 1;
                    model
                        .edits
                        .entry(r.row)
                        .or_default()
                        .push((model.revision, value.clone()));
                    EditOutcome::Accepted(Value::string(value))
                };
                let accepted = matches!(outcome, EditOutcome::Accepted(_));
                let _ = sink.edited(EditReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    outcome,
                });
                if accepted {
                    cached = None;
                    let _ = sink.info(SourceInfo {
                        view: r.view,
                        revision: model.revision,
                        row_count: None,
                    });
                }
            }
        }
    }
}
