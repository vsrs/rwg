//! Visual check for ADR-0058's **plain** `<title>` content model: text only
//! (no element children) means an ordinary, OS-drawn title bar - no frame
//! extension, no `WM_NCCALCSIZE`/`WM_NCHITTEST` involvement at all, exactly
//! as if ADR-0058 didn't exist. `Document::title()` just feeds `SetWindowTextW`
//! (the window shows `Document::title()`, ADR-0216).
//!
//! Compare against `titlebar` (`main.rs`, `type=custom`) and `titlebar-system`
//! (`system.rs`, `type=system`) in this same example.
//!
//!   cargo run -p rwg-example-titlebar --bin titlebar-plain

const PAGE: &str = include_str!("plain.html");

fn main() {
    // the page names the window: its <title> (ADR-0216)
    rwg::Window::builder().html(PAGE).open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
