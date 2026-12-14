//! A native no-script table, with worker-owned projections and merged blocks.

mod source;
use rwg::table::{Filter, FindSpec, TableHandle};
use rwg::{Document, Window, events::EventKind};
pub use source::Records;

pub const PAGE: &str = include_str!("../ui/main.html");

#[cfg(feature = "script")]
pub const SCRIPT_PAGE: &str = include_str!("../ui/script.html");

#[cfg(feature = "script")]
pub fn open_script() -> Window {
    Window::builder()
        .html(SCRIPT_PAGE)
        .size(900.0, 620.0)
        .open()
}

pub fn setup(doc: &mut Document) -> TableHandle {
    let node = doc.query("#records").expect("example table");
    let table = doc
        .bind_table(node, Records::new(100_000))
        .expect("valid table templates");
    for (selector, operation) in [("#find", 0), ("#filter", 1), ("#clear", 2)] {
        let button = doc.query(selector).unwrap();
        doc.on(button, EventKind::Click, move |ctx, _| {
            ctx.post(move |doc| {
                let input = doc.query("#search").unwrap();
                let text = doc
                    .dom()
                    .get_attribute(input, "value")
                    .unwrap_or("")
                    .to_string();
                if operation == 0 {
                    let from = table
                        .selection(doc)
                        .ok()
                        .and_then(|s| s.rows.last().copied());
                    let _ = table.find(
                        doc,
                        FindSpec {
                            column: "value".into(),
                            text,
                            from,
                            backwards: false,
                        },
                    );
                } else if let Ok(mut query) = table.query(doc) {
                    query.filters = if operation == 1 && !text.is_empty() {
                        vec![Filter {
                            column: "value".into(),
                            text,
                        }]
                    } else {
                        Vec::new()
                    };
                    let _ = table.set_query(doc, query);
                }
            });
        });
    }
    table
}

pub fn open() -> Window {
    Window::builder()
        .html(PAGE)
        .size(900.0, 720.0)
        .on_ready(|_, doc| {
            setup(doc);
        })
        .open()
}
