//! A text colour that changes without a relayout, live:
//!
//!   cargo run -p rwg-example-hover-text      # or: cargo run --bin hover-text
//!
//! A `:hover { color }` (or a class, or a transition) changes an element's
//! computed colour without a relayout. Its text used to be painted from
//! the style its line fragments took at the last layout, so it kept the old
//! colour until something laid the page out again, and then kept the new
//! one after the hover had gone; paint now reads the current style
//! (ADR-0176). Each row puts a case next to a swatch of its computed
//! colour, and the text must match it; `R` forces a relayout, and a
//! checkbox forces one every second, which must change nothing.
//!
//! The markup and script live in `src/page.html`, so `tests/smoke.rs` can
//! drive the same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - text colour without a relayout")
        .size(1000.0, 760.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
