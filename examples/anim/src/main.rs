//! CSS transitions, live (ADR-0094):
//!
//!   cargo run -p rwg-example-anim      # or: cargo run --bin anim
//!
//! Buttons with hover transitions, a panel that fades in slowly and out
//! fast (each state's own `transition`), an inherited `color` transition,
//! a timing-function gallery (the CSS curves and rwg's Penner extension)
//! and a log of the transition events.
//!
//! The markup and script live in `src/page.html`, so `tests/smoke.rs` can
//! drive the same page headless on a hand-set clock.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - transitions")
        .size(1000.0, 760.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
