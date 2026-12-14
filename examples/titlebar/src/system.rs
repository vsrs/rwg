//! Visual check for ADR-0058's **`type=system`** title bar: the drag strip
//! and its content (a brand label here) are ordinary author markup, same as
//! `type=custom`, but there is no `app-region: minimize/maximize/close`
//! markup at all - minimize/maximize/close are the *real* system buttons,
//! drawn and hit-tested entirely by `DwmDefWindowProc`/`DefWindowProc`
//! (`rwg-win` never intercepts `WM_NCLBUTTONDOWN`/`WM_NCMOUSEMOVE`/etc. for
//! `type=system`, unlike `type=custom` - see `window.rs`'s NC-mouse-bridging
//! match arms).
//!
//! The system's buttons keep their room (ADR-0253): the host tells the
//! engine how wide they are - Windows' caption buttons at the right, the
//! Mac's traffic lights at the left - and the `<title>`'s content lays out
//! beside them, never under them, at any window width.
//!
//! Deliberately **no `background`/`background-color` anywhere in
//! `.titlebar`** (ADR-0058 point 10): DWM always paints this entire strip
//! itself (Mica or its own solid color) and forces any author background
//! there back to transparent every frame regardless of what CSS says - one
//! is never actually shown, only ever a wasted rule (and `rwg-engine` emits
//! an `engine.chrome` diagnostic warning if this page tried to set one).
//! Only foreground content (the brand text's own color) is this page's to
//! style.
//!
//! Compare against `titlebar` (`main.rs`, `type=custom`) and `titlebar-plain`
//! (`plain.rs`, no chrome at all) in this same example.
//!
//! Bare `type="system"` (`ThemePreference::Auto`, ADR-0058 point 8): the
//! native button tint *and* this page's own brand text color both track the
//! live Windows app theme, from one `prefers-color-scheme` media query below -
//! no hardcoded color pinned to one theme regardless of the OS setting.
//! Compare `type="system-light"`/`"system-dark"` to force a choice instead.
//!
//! `material="mica-alt"` (ADR-0058 point 9) - without it, this page would
//! still be 100% DWM-painted, just with Windows' own plain default backdrop
//! for an extended-frame window (flat, no accent-color tint) instead of
//! actual Mica; the difference is which backdrop DWM was asked to use, not
//! whether it's DWM doing the painting. Each platform has its own names
//! (ADR-0270), so the list also names the Mac's: the first a host knows
//! is the one it takes - `mica-alt` on Windows, `titlebar` on a Mac.
//!
//!   cargo run -p rwg-example-titlebar --bin titlebar-system

const PAGE: &str = include_str!("system.html");

fn main() {
    // the page names the window: its <title> (ADR-0216)
    rwg::Window::builder().html(PAGE).open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
