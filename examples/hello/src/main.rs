//! Minimal rwg host: open a window, render some HTML/CSS, react to :hover/:active.
//!
//!   cargo run -p rwg-example-hello

const PAGE: &str = include_str!("page.html");

fn main() {
    if let Err(e) = rwg::run_window("rwg - hello", PAGE) {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
