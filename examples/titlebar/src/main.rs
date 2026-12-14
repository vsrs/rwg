//! Visual check for ADR-0058's **`type=custom`** title bar (the default:
//! `<title>` has element children, no `type` attribute): drag the bar,
//! hover/click the author-drawn minimize / maximize / close buttons (real
//! `HTMINBUTTON`/`HTMAXBUTTON`/`HTCLOSE` hit codes under the hood - Windows
//! 11's Snap Layouts flyout should still pop up on hovering the maximize
//! button), and watch the bar dim on `:window-inactive` when the window
//! loses focus (e.g. Alt-Tab away).
//!
//! Sibling binaries in this same example cover the other two `<title>`
//! content models: `titlebar-plain` (`plain.rs` - plain text, no chrome at
//! all) and `titlebar-system` (`system.rs` - `type=system`, DWM-drawn
//! buttons).
//!
//!   cargo run -p rwg-example-titlebar --bin titlebar

const PAGE: &str = include_str!("page.html");

fn main() {
    // the page names the window: its <title> (ADR-0216)
    rwg::Window::builder().html(PAGE).open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
