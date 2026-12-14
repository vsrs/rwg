//! `position: fixed`, live (ADR-0177):
//!
//!   cargo run -p rwg-example-fixed      # or: cargo run --bin fixed
//!
//! A header bar across the window's top, a contents panel down its right
//! side (it scrolls on its own), a "back to top" button and a toast in the
//! bottom corners, and a badge that is fixed although it sits inside a
//! positioned card. Scroll the page: none of them move.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - position: fixed")
        .size(1000.0, 760.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
