//! Visual check for CSS `material` (ADR-0271): a `type=system` title bar
//! and a sidebar that reaches up to it, both in the same material, so they
//! read as one surface - on a Mac they are one `NSVisualEffectView`, masked
//! to both. A floating panel shows another material, with round corners
//! and a tint (its `background-color`, drawn over the material).
//! The title strip is 52pt tall: on a Mac the traffic lights are centred
//! in it (ADR-0272).
//!
//! Each platform has its own names (ADR-0270), so every list names a
//! Windows backdrop and a Mac material: the first a host knows is the one
//! it takes.
//!
//!   cargo run -p rwg-example-titlebar --bin titlebar-sidebar

const PAGE: &str = include_str!("sidebar.html");

fn main() {
    // the page names the window: its <title> (ADR-0216)
    rwg::Window::builder().html(PAGE).open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
