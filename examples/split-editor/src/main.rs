//! Editors in a `<frameset>`, live (ADR-0184): the caret through a
//! divider drag.
//!
//!   cargo run -p rwg-example-split-editor   # or: cargo run --bin split-editor
//!
//! Two `<textarea>`s side by side, one wrapping its lines and one not
//! (`wrap=off`), over a panel that shows where the caret is. Put the caret
//! in a long line and drag a divider: the editor keeps focus, the caret
//! stays on its character as the lines rewrap, and it keeps blinking.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - editors and a splitter")
        .size(1100.0, 720.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
