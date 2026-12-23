//! `rwg-mac` - the macOS host: an AppKit window that renders a
//! [`rwg_engine::Document`] with CoreGraphics and feeds it input, the
//! counterpart of `rwg-win` (`../../docs/macos.md`, ADR-0238, ADR-0241).
//!
//! - `platform`: the engine's [`rwg_engine::window::Platform`], the
//!   `NSApplication` loop, the waker, the app menu;
//! - `view`: `RwgView`, the `NSView` a page shows in and its window's
//!   delegate - mouse, wheel, resize, close;
//! - `window`: a window's state and what a frame does;
//! - `render`: the CoreGraphics [`rwg_gfx::Canvas`], drawing into a
//!   bitmap kept between frames;
//! - `text`: CoreText glyph runs for the renderer;
//! - `keyboard` (+ the generated `keyboard_gen`): key events as `key` /
//!   `code`; `ime`: text input and composition (`NSTextInputClient`);
//! - `system`: the settings a document follows (appearance, Reduce Motion,
//!   the caret's blink);
//! - `views`: views in windows of their own - a dialog, a `<select>`'s
//!   dropdown, a tip (ADR-0254); `tooltip`: when a tip shows.
//!
//! - `a11y` (feature `a11y`): VoiceOver, through AccessKit's macOS
//!   adapter.
//!
//! # Diagnostics
//!
//! `RWG_MAC_DEBUG` set (to anything) prints a line per drawn frame to
//! stderr: the damage rect (or `FULL`), the time to draw it, and the
//! opacity groups - how many were drawn without a layer, how many
//! unbounded, the biggest layer (ADR-0250). `RWG_MAC_DUMP=<file.png>`
//! writes the window after every frame (`snapshot`).

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
// macOS-only: empty on other hosts, so the workspace builds there
// (ADR-0237)
#![cfg(target_os = "macos")]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::fmt;

#[cfg(feature = "a11y")]
mod a11y;
#[cfg(feature = "system-drag-drop")]
mod drag;
#[cfg(feature = "vsync")]
mod frame_clock;
mod ime;
mod keyboard;
mod keyboard_gen;
mod materials;
mod platform;
mod render;
mod snapshot;
mod system;
#[cfg(feature = "system-dialogs")]
mod system_dialogs;
mod text;
mod tooltip;
mod view;
mod views;
mod window;

pub use platform::{run, run_window};
pub use snapshot::{Snapshot, snapshot};

/// Why the macOS host could not run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// AppKit runs on the main thread only, and `run` was called on another.
    NotMainThread,
    /// CoreGraphics couldn't make a bitmap (a [`snapshot`] too big).
    NoBitmap,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotMainThread => f.write_str("the macOS host runs on the main thread only"),
            Error::NoBitmap => f.write_str("CoreGraphics made no bitmap"),
        }
    }
}

impl std::error::Error for Error {}

/// The macOS host's result.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_off_the_main_thread_is_an_error() {
        // the test harness runs tests on threads of its own
        rwg_engine::Window::builder().html("<p>x</p>").open();
        assert_eq!(run(), Err(Error::NotMainThread));
        assert!(Error::NotMainThread.to_string().contains("main thread"));
    }

    #[test]
    fn run_with_no_window_returns_at_once() {
        assert_eq!(run(), Ok(()));
    }
}
