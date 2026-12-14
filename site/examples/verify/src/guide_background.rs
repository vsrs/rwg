use rwg::Document;
use std::thread::{self, JoinHandle};

pub fn start(document: &Document, source: String) -> JoinHandle<()> {
    let remote = document.remote();
    thread::spawn(move || {
        // Replace this computation with the application's background work.
        let count = source.lines().count();
        let text = format!("Lines: {count}");
        let accepted = remote.post(move |document| {
            // Resolve the target at execution time; it may have been removed.
            if let Some(node) = document.query("#status") {
                document.set_text(node, &text);
            }
        });
        if !accepted {
            // The document has closed; there is no UI to update.
        }
    })
}
