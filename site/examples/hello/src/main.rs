//! Chapter 1.3: the first window.
//!
//!   cargo run -p rwg-docs-hello

fn main() {
    const HTML: &str = include_str!("page.html");

    if let Err(e) = rwg::run_window("My first rwg window", HTML) {
        eprintln!("ERROR: {e:?}");
    }
}
