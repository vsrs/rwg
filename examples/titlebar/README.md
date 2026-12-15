# Window title examples

The custom title bar uses HTML inside `<title>` for tabs, drag regions
and window buttons. On Windows 11, hover over the maximize button to
open Snap Layouts.

<img src="../../site/public/gallery/titlebar.png" width="800" alt="A custom dark title bar with three tabs and window controls">

## Run

```sh
cargo run -p rwg-example-titlebar --bin titlebar
```

## System title bar and themes

`cargo run -p rwg-example-titlebar --bin titlebar-theme` opens a system
caption over Mica on Windows or titlebar material on macOS. Light/Dark/Auto
buttons change a root attribute through JS; CSS sets `color-scheme`.
F6/F7/F8 do the same without changing the focused field. Type text first
to verify that focus and state survive. No Rust theme bridge is installed.

Use `-- --system-light` or `-- --system-dark` to check forced native frame
themes against opposite explicit CSS schemes. Caption foreground follows
the forced theme in these deliberate conflicts. Auto CSS follows the OS
preference unless a forced mode overrides that input (ADR-0300).
`--initial-light` and `--initial-dark` start with an explicit root scheme,
before the first native paint or input event.

F9 opens a dynamic `window.showModal` dialog; F9 inside it opens another.
Escape removes the inner dialog and restores the outer field's focus and
value. Reopen and cancel it again to check dynamic view cleanup (ADR-0307).

`cargo test -p rwg-example-titlebar --test theme` checks the page headlessly.
`cargo run -p xtask -- gui-smoke` also checks native Windows theme attributes,
frame geometry, hit codes, retained focus/value, activation, maximize/restore
and the native buttons for all three modes. Inspect live images to confirm
material composition and caption/button readability. Native material and
caption buttons are absent from headless rendered snapshots.
