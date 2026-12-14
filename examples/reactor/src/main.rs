//! Reactor in a real window (ADR-0035) - JSX `render()`, `componentUpdate`,
//! and keyed-list reconciliation, driven by clicks, painted with Direct2D.
//!
//!   cargo run -p rwg-example-reactor      # or: cargo run --bin reactor
//!
//! * `<counter>` - click it: the host listener calls `this.componentUpdate`,
//!   which schedules one `patch(this.render())` on the microtask queue.
//! * `<chip-box>` - a **keyed** list. Clicking a chip removes it; the chips
//!   that stay keep their exact DOM nodes (reconciled by `key`, not rebuilt).
//! * `<greeter name=...>` - a stateless component: `render()` straight from an
//!   attribute, no update path.
//! * `attached()` + `textContent` (`<stamp>`) still works, unchanged.
//!
//! The page markup + component scripts live in `src/page.html` so `tests/`
//! can mount it headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    let page = if std::env::args().any(|a| a == "--updates") {
        include_str!("../../components/src/updates.html")
    } else {
        PAGE
    };
    if let Err(e) = rwg::run_window("rwg - reactor", page) {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
