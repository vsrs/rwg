//! A window that opens where and as big as it was closed: its page's size
//! comes from a CSS function reading a file, and closing the window saves
//! its position and size there.
//!
//!   cargo run -p rwg-example-remember-window          # or: --bin remember-window
//!   cargo run --bin remember-window -- some\file.txt  # another file
//!
//! The file is `%APPDATA%\rwg-example-remember-window\window.txt` unless a
//! path is given. The logic is in `src/lib.rs`, tested by `tests/smoke.rs`.

use std::path::PathBuf;

use remember_window::{PAGE, Remember};

fn main() {
    let (path, restored) = window_file();

    rwg::Window::builder()
        .html(PAGE)
        // position, maximized, `saved()`, saved again when it closes
        .remembered(&path)
        .on_ready(move |window, doc| {
            if let Some(forget) = doc.query("#forget") {
                let path = path.clone();
                doc.on(forget, rwg::events::EventKind::Click, move |_, _| {
                    if let Err(e) = std::fs::remove_file(&path)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        eprintln!("deleting {}: {e}", path.display());
                    }
                    // `close` asks no hook, so `remembered` doesn't save
                    // the window again on its way out
                    window.close();
                });
            }
            if let Some(path_id) = doc.query("#path") {
                let shown = path.to_str().unwrap_or("ups");
                doc.set_text(path_id, shown);
            }
            if let Some(state_id) = doc.query("#state") {
                doc.set_text(
                    state_id,
                    if restored {
                        "Opened where it was closed."
                    } else {
                        "Nothing saved yet: the window fits the page."
                    },
                );
            }
        })
        .open();

    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}

/// The file the window is remembered in - the first argument, else
/// `%APPDATA%\rwg-example-remember-window\window.txt` - and whether it
/// exists yet.
fn window_file() -> (PathBuf, bool) {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("rwg-example-remember-window")
                .join("window.txt")
        });
    let restored = path.exists();
    (path, restored)
}
