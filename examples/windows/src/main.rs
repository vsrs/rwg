//! Several windows on one loop (ADR-0214): notes in windows of their own,
//! a modal settings window, the main window's close asking every unsaved
//! note.
//!
//!   cargo run -p rwg-example-windows      # or: cargo run --bin windows
//!
//! The logic lives in `src/lib.rs`, so `tests/smoke.rs` can drive it
//! headless and `xtask gui-smoke` can drive the real windows.

fn main() {
    rwg_example_windows::install();
    rwg_example_windows::open_main();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
