---
title: Application and windows
description: The Rust side of an rwg application - WindowBuilder, the Window handle, the shared event loop, and the close policy.
---

The concepts view of windows is in [documents and the host](/concepts/documents-and-host/#windows); this page is the Rust reference for building and driving them.

## Opening windows

`rwg::run_window(title, html)` is the one-window shortcut. A multi-window application builds windows and runs one loop:

```rust
let main = rwg::Window::builder()
    .title("Notes")
    .html(include_str!("ui/main.html"))
    .size(800.0, 600.0)
    .open();

rwg::Window::builder()
    .owner(main)
    .modal()
    .title("Settings")
    .html(include_str!("ui/settings.html"))
    .open();

rwg::run().unwrap();
```

`WindowBuilder` options:

| Method | Effect |
|---|---|
| `title(t)` / `html(src)` / `base_url(url)` | The window caption, the document source, and the [base for relative asset URLs](/guides/external-assets/#set-the-document-base-url). |
| `size(w, h)` / `size_to_content(on)` | Initial size in DIP; `false` opts out of [page-sized windows](/html/window-chrome/#page-sized-windows). |
| `position(x, y)` / `maximized(on)` | Outer corner (kept within the work area) and maximized state - restore both from `Window::placement()`. |
| `owner(w)` / `modal()` | An owned window (no minimize/maximize box, closes with its owner, centered over it); modal disables the owner. |
| `main()` | Make this the main window instead of the first-opened one. |
| `css_function(name, f)` / `expose(path, f)` | Document-local overrides of the host registrations. |
| `on_ready(fn)` | Once, after parsing and before the native window and first frame: `fn(Window, &mut Document)`. [External scripts and styles](/guides/external-assets/#readiness) may still be loading. |
| `on_close_requested(fn)` / `on_closed(fn)` | Veto a close request (`-> bool`); run after the window is gone. |
| `on_event(ty, fn)` | A native window-level capture listener that survives `load_html` replacement. |
| `drop_handler(h)` | Set a [native drop handler](/native/drag-and-drop/#the-drop-pipeline) for this window. Defaults to `FileDropHandler`. Local payloads bypass the handler. |
| `select_popup_placement(p)` | Where a `<select>` dropdown opens. |

`open()` returns the `Window` immediately: the document is created at once (`post` / `with_document` already work), the native window follows when the loop is free - so a click handler may open windows. A platform failure after `open` closes the window and reports to the diagnostics.

## The Window handle

`Window` is `Copy`, generational (a stale handle never reaches a new window), and `!Send`.

| Method | Behavior |
|---|---|
| `is_open()` | Whether the window is alive. |
| `close()` | Close now, asking nothing. |
| `request_close()` | As the close button: asks `on_close_requested`, then the application's. |
| `post(fn)` | Queue `FnOnce(&mut Document)` for the document's next frame - safe from anywhere on the UI thread, the window's own handlers included. |
| `with_document(fn)` | Run now, or `Err(WindowError::Busy)` while the document is in use up the stack. |
| `perform_drag(drag)` | Queue a [drag](/native/drag-and-drop/#rust-sources-and-idataobject) with `system-drag-drop`. Returns `Result<(), DropError>`. Use `Drag::on_finish` for the final effect. |
| `remote()` | A `DocumentRemote` - the `Send` handle for other threads ([background work](/native/background-work/)). |
| `set_title(t)` / `show()` / `hide()` / `focus()` | Window chrome and visibility. |
| `set_main()` / `is_main()` | Main-window membership. |
| `placement()` | Position, page size, maximized - to reopen the window as it was. |

Free functions: `rwg::main_window()`, `rwg::windows()`, `rwg::quit()`, `rwg::set_quit_when(...)`, `rwg::on_close_requested(|win| -> bool)` (the application-wide close hook).

## The close policy

The first window opened is the **main window** unless `.main()` / `set_main()` says otherwise. `rwg::set_quit_when` chooses how the loop ends:

- `MainWindowClosed` (default): closing the main window asks every other window (each may refuse); then all close and the loop ends.
- `LastWindowClosed`: the loop ends with the last window; the oldest remaining becomes main when the main one closes.
- `Explicit`: the loop runs until `rwg::quit()`.

A close *request* (the button, Alt+F4, `request_close()`) asks the window's `on_close_requested`, then the application's; either refuses. `close()` asks nothing. [Document lifecycle](/native/lifecycle/) events fire around all of this.
