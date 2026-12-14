//! A DWM caption with native buttons and Mica, without rwg: the reference
//! the Windows host's `type=system` chrome was built against (`app`).
//! Windows-only (ADR-0237).

#[cfg(windows)]
mod app;

fn main() {
    #[cfg(windows)]
    app::main();
    #[cfg(not(windows))]
    eprintln!("dwm-buttons shows DWM's own caption: it runs on Windows only");
}
