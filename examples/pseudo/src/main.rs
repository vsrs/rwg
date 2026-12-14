//! `::before` / `::after`, live (ADR-0180):
//!
//!   cargo run -p rwg-example-pseudo      # or: cargo run --bin pseudo
//!
//! Quote marks around a quote, a required field's star, an underline under
//! the active tab, a tooltip's arrow, a badge whose number comes from an
//! attribute, an outside link's arrow, a hover hint - all from CSS, with no
//! extra markup. Click the tabs and the counter's buttons.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - ::before / ::after")
        .size(900.0, 640.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
