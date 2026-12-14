//! `<dialog>` and `inert`, live (ADR-0185):
//!
//!   cargo run -p rwg-example-dialog      # or: cargo run --bin dialog
//!
//! A confirmation and a settings dialog (with a second dialog on top of
//! it), opened with `showModal()`: focus moves in, Tab stays inside, the
//! page beneath can't be clicked, Esc closes the top one, focus comes back.
//! Export... and Rename... open theirs in a modal window of its own
//! (`showModal({ window: true })`, ADR-0188), titled by the dialog's
//! `title` attribute or the `title` option; Export's Advanced... opens a
//! window over that window. They work as the page's window does: a
//! `<select>` drops down under itself, a hover tip shows, a list scrolls
//! by its thumb, an IME types inline. A checkbox makes a whole panel
//! `inert`. The bar at the bottom shows `document.activeElement` and the
//! last `returnValue`.
//!
//! The markup lives in `src/page.html`, so `tests/smoke.rs` can drive the
//! same page headless.

const PAGE: &str = include_str!("page.html");

mod fast;

fn main() {
    if std::env::args().any(|arg| arg == "--fast-native-dialogs") {
        fast::run();
        return;
    }
    rwg::Window::builder()
        .title("rwg - dialog and inert")
        .size(900.0, 640.0)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
