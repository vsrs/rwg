//! Authored and virtual trees with an asynchronous Rust or optional JS source.
mod source;
use rwg::{
    Document, Window,
    events::EventKind,
    tree::{
        TreeHandle,
        source::{ItemId, Parent},
    },
};
pub use source::Files;
pub const PAGE: &str = include_str!("../ui/main.html");
#[cfg(feature = "script")]
pub const SCRIPT_PAGE: &str = concat!(
    include_str!("../ui/main.html"),
    include_str!("../ui/script.html")
);

pub fn setup(doc: &mut Document) -> TreeHandle {
    let root = doc.query("#files").unwrap();
    let tree = doc.bind_tree(root, Files::default()).unwrap();
    actions(doc);
    tree
}
fn actions(doc: &mut Document) {
    if std::env::args().any(|arg| arg == "--wheel-test") {
        let root = doc.query("#files").unwrap();
        doc.on(root, EventKind::Scroll, move |ctx, _| {
            ctx.post(move |doc| {
                println!("TREE_WHEEL {}", doc.scroll_offset(root).y);
            })
        });
    }
    for theme in ["explorer", "compact", "classic", "editor", "rich"] {
        let button = doc.query(&format!("#style-{theme}")).unwrap();
        doc.on(button, EventKind::Click, move |ctx, _| {
            ctx.post(move |doc| {
                for selector in ["#static", "#files"] {
                    let root = doc.query(selector).unwrap();
                    doc.set_attribute(root, "class", theme);
                }
            })
        });
    }
    for (selector, last) in [("#refresh", false), ("#last", true)] {
        let button = doc.query(selector).unwrap();
        doc.on(button, EventKind::Click, move |ctx, _| {
            ctx.post(move |doc| {
                let root = doc.query("#files").unwrap();
                if let Some(tree) = doc.tree_handle(root) {
                    if last {
                        let _ = tree.reveal(doc, ItemId(1_000_001_000));
                    } else {
                        let _ = tree.invalidate_children(doc, Parent::Root);
                    }
                }
            })
        });
    }
}
pub fn open() -> Window {
    Window::builder()
        .html(PAGE)
        .size(900.0, 620.0)
        .on_ready(|_, d| {
            setup(d);
        })
        .open()
}
#[cfg(feature = "script")]
pub fn open_script() -> Window {
    Window::builder()
        .html(SCRIPT_PAGE)
        .size(900.0, 620.0)
        .on_ready(|_, d| actions(d))
        .open()
}
