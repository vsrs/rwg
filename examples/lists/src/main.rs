//! List markers, live (ADR-0172, ADR-0175):
//!
//!   cargo run -p rwg-example-lists      # or: cargo run --bin lists
//!
//! Every `list-style-type`, nested bullets, numbering from `start`,
//! `reversed` and `<li value>`, markers outside and `inside` side by side,
//! the `list-style` shorthand, and markers that take their item's colour
//! and size (and follow its `:hover`).
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - lists")
        .size(1000.0, 760.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
