//! `<frameset>` and `<splitter>`, live (ADR-0184):
//!
//!   cargo run -p rwg-example-frameset      # or: cargo run --bin frameset
//!
//! An IDE-like shell: a file tree on the left, an editor (a `<textarea>`)
//! over an output panel (a read-only one) in the middle, properties on the
//! right. Drag a splitter, or Tab to one and use the arrow keys (Shift for
//! bigger steps): the editor keeps its focus and caret; the status bar
//! shows the `cols` / `rows` the drag wrote.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - frameset")
        .size(1100.0, 720.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
