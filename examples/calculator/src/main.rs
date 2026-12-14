//! A graphing calculator: HTML, CSS and JSX components for the window,
//! Rust for the arithmetic and a natively drawn plot.
//!
//!   cargo run -p rwg-example-calculator --release
//!
//! Type or click an expression; `=` (Enter) calculates it, or plots it when
//! it has `x` in it (up to three curves). Wheel to zoom the graph, drag to
//! pan, double click to go home; hover to trace. Backspace, Esc, arrow up
//! for the last entry, Ctrl+C (Cmd+C on macOS) copies the result.

use rwg::resources::AppSchemeHandler;
use rwg_example_calculator::{Assets, PAGE, expose, install};

fn main() {
    rwg::register_scheme(AppSchemeHandler::new(Assets));
    expose();
    // Force both the page's media queries and native title appearance in
    // the GUI regression without changing the user's system preferences.
    let page = if std::env::args().any(|arg| arg == "--gui-smoke-dark") {
        PAGE.replacen("type=\"system\"", "type=\"system-dark\"", 1)
    } else if std::env::args().any(|arg| arg == "--gui-smoke-light") {
        PAGE.replacen("type=\"system\"", "type=\"system-light\"", 1)
    } else {
        PAGE.to_owned()
    };
    rwg::Window::builder()
        .size(1000.0, 680.0)
        .html(page)
        .on_ready(|_, document| install(document))
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
