//! A window the page sizes (ADR-0187):
//!
//!   cargo run -p rwg-example-fit-window      # or: cargo run --bin fit-window
//!
//! `html { size: fit-content }` (width and height, ADR-0217) in the page: the
//! window opens just big enough for the form, centred on the monitor under
//! the cursor. `WindowBuilder::size` is only the fallback for an axis the
//! page leaves alone.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - sign in")
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
