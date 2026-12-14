//! Right-to-left, live (ADR-0202 ... ADR-0205):
//!
//!   cargo run -p rwg-example-rtl      # or: cargo run --bin rtl
//!
//! A settings window in Hebrew, `<html dir="rtl">`: the header's buttons,
//! the grid's columns and the nested list run from the right; a form with
//! a Hebrew field, an e-mail field kept left to right (`dir="ltr"`), a
//! `dir="auto"` field that turns with what's typed, container checkboxes
//! and radios, a `<select>`; an editor (`<textarea>`) with line numbers on
//! the right and a highlighter for keywords and numbers in Hebrew, English
//! and Arabic; mixed text - numbers, a file name, `<bdi>` user names,
//! `<bdo>`, an Arabic quote with a logical-property border; an ordered
//! list (`.1`); a horizontal scroller that starts at its right
//! (`scrollLeft` from 0 down). "LTR <-> RTL" flips the whole window.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder().size(900.0, 760.0).html(PAGE).open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
