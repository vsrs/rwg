//! Form controls in a real window - a gallery that grows as each control lands.
//!
//!   cargo run -p rwg-example-inputs      # or: cargo run --bin inputs
//!
//! Ready today:
//! * text `<input>` (text / search / password / email) - the `edit` behaviour
//!   (ADR-0038): typing, caret motion + blink, click / drag selection,
//!   `Ctrl+A` / word nav, `readonly` / `maxlength`, live `value`, `input` +
//!   `change` on every keystroke, placeholder, password masking; the
//!   system clipboard (ADR-0081), undo / redo (ADR-0084), `WM_CHAR` / IME
//!   text input with inline composition (ADR-0083), and a `beforeinput`
//!   digits-only filter (ADR-0085).
//! * `<input type=checkbox>` / `<input type=radio>` - `:checked`,
//!   `:indeterminate` (a real checkmark / dash / dot, ADR-0056), exclusive
//!   radio groups, `input` + `change`.
//! * `<button>` - `click`.
//! * `<a href>` - `#fragment` scroll and a cancelable `navigate` event.
//! * every focusable control shows a real keyboard focus ring (`outline`,
//!   ADR-0056) - Tab through them to see it; a mouse click doesn't trigger it.
//! * `<select>` - its dropdown is a `<rwg-picker>` element of the page,
//!   shown in an owned popup window and styled by the page's CSS (ADR-0222);
//!   Up/Down cycle the value directly while focused and closed. Placement is
//!   configurable (`WindowBuilder::select_popup_placement`) - this example
//!   runs with `Centered` (Windows 11's Settings-style dropdowns: the
//!   selected row lands on the anchor, growing both up and down); the
//!   classic flush-below/flip-above combo-box rule is `Adjacent` (the
//!   default when the field is left unset).
//!
//! Every control writes to the on-page event log. The markup + script live in
//! `src/page.html` so `tests/smoke.rs` can drive it headless.

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .title("rwg - inputs")
        .select_popup_placement(rwg::SelectPopupPlacement::Centered)
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
