//! The text caret styled from CSS (ADR-0143, ADR-0144, ADR-0145): the
//! system's blinking, `caret-blink-time`, a caret that doesn't blink, and
//! `caret-animation: manual` with `@keyframes` on `caret-color` - a
//! step blink, colours in steps, a smooth fade, a caret that pulses (a
//! block while overwriting, ADR-0146), and an underscore caret while
//! overwriting (Insert; Control+Option+I on a Mac). Tab moves between the
//! fields.
//!
//!   cargo run -p rwg-example-caret --bin caret

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .size(900.0, 840.0)
        .html(PAGE)
        .on_ready(|_, doc| {
            if let Some(first) = doc.query("#blink") {
                doc.set_focus(Some(first), true);
            }
        })
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
