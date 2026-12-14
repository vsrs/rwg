use rwg::{Document, Value, events::EventKind, table as t, tree::source as tree};
use std::{cell::OnceCell, rc::Rc};

#[derive(Default)]
struct Locations(Option<tree::DataSink>);
impl tree::DataSource for Locations {
    fn attach(&mut self, sink: tree::DataSink) {
        self.0 = Some(sink);
    }
    fn request_children(&mut self, r: tree::ChildrenRequest) {
        let count = 100_000;
        let end = r.range.end.min(count);
        let items = (r.range.start..end)
            .map(|p| {
                tree::Item::new(
                    tree::ItemId(p + 1),
                    "file",
                    Value::string(format!("Warehouse {}", p + 1)),
                )
            })
            .collect();
        self.0
            .as_ref()
            .unwrap()
            .children(tree::ChildrenReply {
                request: r,
                items,
                total: Some(count),
                reached_end: end == count,
            })
            .unwrap();
    }
}

const FIELDS: [&str; 10] = [
    "id", "name", "state", "zone", "qty", "min", "max", "cost", "team", "rev",
];
struct Inventory(Rc<OnceCell<t::DataSink>>);

fn update(sink: &t::DataSink, revision: u64) {
    sink.info(t::SourceInfo {
        view: 0,
        revision,
        row_count: Some(1_000_000),
    })
    .unwrap();
}

impl t::DataSource for Inventory {
    fn schema(&self) -> Vec<t::SourceColumn> {
        FIELDS
            .iter()
            .map(|&id| t::SourceColumn {
                id: id.into(),
                label: id.into(),
                capabilities: Default::default(),
            })
            .collect()
    }
    fn attach(&mut self, sink: t::DataSink) {
        update(&sink, 1);
        assert!(self.0.set(sink).is_ok());
    }
    fn request(&mut self, r: t::RowsRequest) {
        let end = r.range.end.min(1_000_000);
        let blocks = (r.range.start..end)
            .map(|p| {
                let values = [
                    (p + 1).to_string(),
                    format!("Kit {}", p + 1),
                    "Ready".into(),
                    format!("A{}", p % 8),
                    (p % 250).to_string(),
                    "12".into(),
                    "250".into(),
                    (10 + p % 30).to_string(),
                    "North".into(),
                    r.revision.to_string(),
                ];
                let fields = Value::Map(
                    FIELDS
                        .into_iter()
                        .zip(values)
                        .map(|(k, v)| (Value::string(k), Value::string(v)))
                        .collect(),
                );
                t::RowsBlock {
                    template: "row".into(),
                    rows: vec![t::RowData::new(t::RowId(p + 1), fields)],
                }
            })
            .collect();
        self.0
            .get()
            .unwrap()
            .rows(t::RowsReply {
                id: r.id,
                view: r.view,
                revision: r.revision,
                start: r.range.start,
                blocks,
                reached_end: end == 1_000_000,
            })
            .unwrap();
    }
}

pub fn bind(d: &mut Document) {
    d.bind_tree(d.query("#tree").unwrap(), Locations::default())
        .unwrap();
    let sink = Rc::new(OnceCell::new());
    d.bind_table(d.query("#records").unwrap(), Inventory(sink.clone()))
        .unwrap();
    let mut revision = 1;
    d.on(
        d.query("#refresh").unwrap(),
        EventKind::Click,
        move |_, _| {
            revision += 1;
            update(sink.get().unwrap(), revision);
        },
    );
    let pane = d.query("#workspace").unwrap();
    for tab in ["log", "notes"] {
        d.on(
            d.query(&format!("#{tab}")).unwrap(),
            EventKind::Click,
            move |ctx, _| ctx.set_attribute(pane, "class", tab),
        );
    }
}
