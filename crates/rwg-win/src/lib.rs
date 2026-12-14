//! `rwg-win` - Windows host: a Win32 window that renders a [`rwg_engine::Document`]
//! with Direct2D + DirectWrite and feeds it mouse / key input.
//!
//! v1 uses `ID2D1HwndRenderTarget` (D2D 1.0) for fewest moving parts - see
//! `../../docs/adrs/ADR-0010.md`.
//! Upgrading to a DXGI flip-model swapchain
//! with DirectComposition (per-pixel alpha, lower latency) is a breadth
//! follow-up and only touches the `render` module.
//!
//! Platform integration includes:
//!
//! * `WM_CHAR` text input and IMM32 inline IME composition, with the native
//!   candidate window positioned at the caret (ADR-0083).
//! * AccessKit UI Automation when the `a11y` feature is enabled (ADR-0201).
//!   The `rwg` facade enables it by default.
//! * Per-monitor DPI v2 setup and `WM_DPICHANGED` handling for the main
//!   window and view windows.
//! * Opt-in `system-drag-drop`: OLE receiving, typed preparation hooks and
//!   a default file-list handler (ADR-0301, ADR-0302).
//!
//! Remaining platform work: layered windows and native drag sources.
//!
//! # Diagnostics - `RWG_WIN_DEBUG`
//!
//! Presence enables tracing: `0`, `false` and an existing empty value all
//! count. The process environment is checked on each changed pump and render,
//! without a once-cached result. Trace diagnostics use the document's
//! [`DiagnosticSink`](rwg_diagnostics::DiagnosticSink) (ADR-0052), whose
//! default writes to stderr. A custom sink can route or suppress them, after
//! their messages have already been formatted. Two diagnostic targets, with
//! illustrative default-sink output:
//!
//! * **`win.pump`** - one per changed frame from
//!   `window`'s `pump_and_present`:
//!   ```text
//!   [rwg/win.pump/trace] pump -> incremental, damage Rect { ... } (restyle 54us, layout 0ns, paint 41us)
//!   [rwg/win.pump/trace] pump -> FULL repaint (restyle 93us, layout 2.4ms, paint 40us)
//!   ```
//!   `incremental` = the ADR-0028 damage-rect path (only that rect is
//!   invalidated); `FULL repaint` = the whole window. The three timings are the
//!   engine's restyle / layout / paint phases for that pump.
//!
//! * **`win.render`** (`[rwg/win.render/trace] render N cmds, ...`) - one per *actual D2D
//!   frame*, from `Renderer::render`, followed by a dump of every
//!   `DrawCmd`. `clip None` = whole surface; `clip Some(rect)` = that region
//!   only (a full-surface rect is treated as `None`). **Resize / `WM_PAINT`
//!   frames go through `render_now` and print this line but *no* `pump ->`
//!   line** - so a resize shows only `render ...` output.
//!
//! The `DrawCmd` dump is verbose (~130 chars each); a handful of frames fill a
//! screen. In Windows PowerShell 5.1, `2>` writes **UTF-16** -
//! `cargo run --bin reactor 2> log.txt` then read `log.txt` with a UTF-16-aware
//! tool, or `... 2>&1 | Tee-Object log.txt`, or run from Git Bash where `2>` is
//! UTF-8.
//!
//! The engine has a sibling var, `RWG_TRACE_HOVER`, that enables the
//! `engine.hover` target for hit-testing and the `:hover` chain. It caches
//! the first presence check, including absence, for the process lifetime.

// Windows-only: empty on other hosts, so the workspace builds there
// (ADR-0237)
#![cfg(windows)]
// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "a11y")]
mod a11y;
mod chrome;
#[cfg(feature = "system-drag-drop")]
mod drag_drop;
#[cfg(feature = "vsync")]
mod frame_clock;
mod ime;
mod keyboard;
mod keyboard_gen;
mod platform;
mod render;
mod shadow;
mod snapshot;
mod system;
#[cfg(feature = "system-dialogs")]
mod system_dialogs;
mod timers;
mod tooltip;
mod win_util;
mod window;

pub use platform::run;
pub use rwg_engine::SelectPopupPlacement;
pub use snapshot::{Snapshot, snapshot};
pub use window::run_window;

/// Re-export so hosts don't need a direct `windows` dependency for error types.
pub use windows::core::Result as WinResult;
