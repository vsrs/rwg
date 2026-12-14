use rwg::Value;
use rwg::tree::source::*;
use std::{collections::HashMap, sync::mpsc};

enum Work {
    Children(ChildrenRequest),
    Locate(LocateRequest),
    Find(SearchRequest),
    Edit(EditRequest),
}
#[derive(Default)]
pub struct Files {
    worker: Option<mpsc::Sender<Work>>,
}
fn fields(name: String, detail: String) -> Value {
    Value::Map(vec![
        (Value::string("name"), Value::string(name)),
        (Value::string("detail"), Value::string(detail)),
    ])
}
fn location(id: ItemId) -> Option<Vec<Location>> {
    if (1..=1000).contains(&id.0) {
        return Some(vec![Location {
            id,
            index: id.0 - 1,
        }]);
    }
    let folder = id.0 / 1_000_000;
    let file = id.0 % 1_000_000;
    ((1..=1000).contains(&folder) && (1..=1000).contains(&file)).then(|| {
        vec![
            Location {
                id: ItemId(folder),
                index: folder - 1,
            },
            Location {
                id,
                index: file - 1,
            },
        ]
    })
}
impl DataSource for Files {
    fn supports_selection_snapshots(&self) -> bool {
        true
    }
    fn attach(&mut self, sink: DataSink) {
        let (tx, rx) = mpsc::channel();
        self.worker = Some(tx);
        std::thread::spawn(move || {
            let mut names: HashMap<ItemId, String> = HashMap::new();
            while let Ok(work) = rx.recv() {
                match work {
                    Work::Children(r) => {
                        let end = r.range.end.min(1000);
                        let items = (r.range.start..end)
                            .map(|index| {
                                let id = match r.parent {
                                    Parent::Root => ItemId(index + 1),
                                    Parent::Item(id) => ItemId(id.0 * 1_000_000 + index + 1),
                                };
                                let folder = r.parent == Parent::Root;
                                let detail = !folder && index % 11 == 0;
                                let name = names.get(&id).cloned().unwrap_or_else(|| {
                                    if folder {
                                        format!("Folder {:04}", index + 1)
                                    } else {
                                        format!("File {:04}.rs", index + 1)
                                    }
                                });
                                let mut item = Item::new(
                                    id,
                                    if folder {
                                        "folder"
                                    } else if detail {
                                        "detail"
                                    } else {
                                        "file"
                                    },
                                    fields(
                                        name,
                                        if detail {
                                            "A longer file description on a second line".into()
                                        } else {
                                            String::new()
                                        },
                                    ),
                                );
                                item.children = if folder {
                                    ChildHint::Present
                                } else {
                                    ChildHint::None
                                };
                                // This example never reorders: every generation names the same ordering.
                                item.selected =
                                    Some(r.selection.iter().any(|s| {
                                        s.parent == r.parent && s.children.contains(&index)
                                    }));
                                item
                            })
                            .collect();
                        let _ = sink.children(ChildrenReply {
                            request: r,
                            items,
                            total: Some(1000),
                            reached_end: end == 1000,
                        });
                    }
                    Work::Locate(r) => {
                        let _ = sink.located(LocatedReply {
                            id: r.id,
                            path: location(r.item),
                        });
                    }
                    Work::Find(r) => {
                        let path = r
                            .text
                            .trim()
                            .parse::<u64>()
                            .ok()
                            .and_then(|n| location(ItemId(n)));
                        let _ = sink.located(LocatedReply { id: r.id, path });
                    }
                    Work::Edit(r) => {
                        let name = r.value.to_string();
                        let outcome = if name.trim().is_empty() {
                            EditOutcome::Rejected("File name cannot be empty".into())
                        } else {
                            names.insert(r.item, name);
                            EditOutcome::Accepted(r.value)
                        };
                        let _ = sink.edited(EditReply {
                            id: r.id,
                            item: r.item,
                            generation: r.generation,
                            outcome,
                        });
                    }
                }
            }
        });
    }
    fn request_children(&mut self, r: ChildrenRequest) {
        if let Some(tx) = &self.worker {
            let _ = tx.send(Work::Children(r));
        }
    }
    fn locate(&mut self, r: LocateRequest) -> Result<(), String> {
        self.worker
            .as_ref()
            .ok_or("source is detached")?
            .send(Work::Locate(r))
            .map_err(|e| e.to_string())
    }
    fn find(&mut self, r: SearchRequest) -> Result<(), String> {
        self.worker
            .as_ref()
            .ok_or("source is detached")?
            .send(Work::Find(r))
            .map_err(|e| e.to_string())
    }
    fn editable(&self, field: &str) -> bool {
        field == "name"
    }
    fn edit(&mut self, r: EditRequest) -> Result<(), String> {
        self.worker
            .as_ref()
            .ok_or("source is detached")?
            .send(Work::Edit(r))
            .map_err(|e| e.to_string())
    }
    fn detach(&mut self) {
        self.worker = None;
    }
}
