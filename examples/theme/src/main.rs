//! The UA theme's controls, unstyled (ADR-0256) - to compare with the
//! platform's own:
//!
//!   cargo run -p rwg-example-theme             # the page follows the system
//!   cargo run -p rwg-example-theme -- light    # or: dark
//!
//! The page is `src/page.html`; nothing in it styles a control.

const PAGE: &str = include_str!("page.html");

fn main() {
    let scheme = match std::env::args().nth(1).as_deref() {
        Some("light") => "light",
        Some("dark") => "dark",
        _ => "light dark",
    };
    rwg::Window::builder()
        .title("rwg - theme")
        .size(520.0, 420.0)
        .html(PAGE.replace("SCHEME", scheme))
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
