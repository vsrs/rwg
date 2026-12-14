//! A test bench for text input and the IME (ADR-0083) - the manual suite of
//! `docs/ime.md` in one window:
//!
//!   cargo run -p rwg-example-ime      # or: cargo run --bin ime
//!
//! Fields for each case (plain, password, read-only, a `beforeinput`
//! digits-only filter, one inside a scrolling box, one at the window's
//! right edge, one far down the page), a live panel showing the composition
//! as the engine sees it (text, caret, target clause), and a log of every
//! `keydown` / `composition*` / `beforeinput` / `textinput` / `input`.
//!
//! The markup and script live in `src/page.html`, so `tests/smoke.rs` can
//! drive the same page headless with synthetic compositions.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - IME test")
        .size(1200.0, 860.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
