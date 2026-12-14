//! `position: sticky`, live (ADR-0174):
//!
//!   cargo run -p rwg-example-sticky      # or: cargo run --bin sticky
//!
//! A toolbar stuck to the window's top, letter headings stuck in a
//! scrolling contact list, a table whose header row and first column stay
//! put both ways, a form whose buttons stick to its bottom, and chapters
//! whose titles follow the page until their chapter ends.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - position: sticky")
        .size(1000.0, 760.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
