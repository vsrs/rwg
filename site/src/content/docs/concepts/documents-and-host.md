---
title: Documents and the host
description: The two halves of every rwg application - documents (your pages) and the host (the shared services and windows around them).
---

An rwg application is built around two core concepts: the **document**, which manages the user interface, and the **host**, which provides the application environment. The distinction between them defines how the UI engine interacts with the rest of the application.

## The document

A **document** is one loaded page: its DOM tree, its styles, its layout results, its display list, and (with the `script` feature) its JavaScript runtime. You met it as "the HTML file in the window", but a document is a real engine object - `rwg::Document` - that you can also create and drive by hand:

```rust
use rwg::{Document, Size};

let mut doc = Document::new();
doc.set_viewport(Size::new(800.0, 600.0));
doc.load_html("<h1>Hi</h1>");
let mut measure = rwg::CrudeText;
doc.pump(&mut measure);            // restyle, lay out, paint
let list = doc.display_list();     // the drawing commands for the page
```

A window, when there is one, is a viewer for a document: it feeds the document input and viewport sizes, and paints whatever the document's latest frame produced. The document does not require a native window - which is exactly why headless testing works.

Useful things to know about a document:

- **It is single-threaded.** A document stays on the thread that created it; access its mutable UI state there and use `DocumentRemote` to post from other threads. Inside the engine, cheap `Rc`/`RefCell` sharing replaces locks and atomics.
- **It owns its own registrations.** CSS functions, behaviors, exposed Rust functions, and stylesheets can be registered per document, and they win over the host's shared ones for that document. Rust function registrations survive replacement of the page's JS environment.
- **It can outlive and outnumber windows.** Documents can exist without a window (tests, tools), and a window is always backed by exactly one document.

## The host

The **host** is everything every document of the UI thread shares. It is thread-local, not process-global: documents created on the same thread share one host. You never construct it; you configure it with free functions on the `rwg` crate, and each `Document::new()` finds it automatically.

What lives on the host:

| Service | Configure with |
|---|---|
| Resource schemes (`file`, `app`, `http(s)`, your own) and the shared resource cache ([details](/native/resources/)) | `rwg::register_scheme`, `rwg::set_resource_cache_limit` |
| The diagnostics sink (engine warnings, `console.*` from scripts) | `rwg::set_diagnostics` |
| Native CSS functions registered by the host | `rwg::register_css_function` |
| Native behaviors and selector rules that attach them | `rwg::register_behavior`, `rwg::attach_behavior` |
| Application stylesheets, prepended before every page's own | `rwg::add_css` |
| Rust functions callable from every document's scripts | `rwg::expose` |
| The clipboard | `rwg::set_clipboard` |
| The windows | `rwg::Window::builder()`, `rwg::run()` |

**Registration can happen at any time.** Register a CSS function or behavior while documents are already running, and every document picks it up on its next frame - no restart, no re-load. The host never borrows a document, so registering from inside an event handler is safe.

## Windows

A **window** on screen is represented by `rwg::Window` - a small, `Copy` handle. You create windows with a builder and run all of them on one event loop:

```rust
let settings = rwg::Window::builder()
    .title("Settings")
    .html(include_str!("settings.html"))
    .size(480.0, 320.0)
    .owner(main_window)   // optional: tied to another window
    .modal()              // optional: blocks its owner
    .on_ready(|window, doc| { /* the document exists now */ })
    .open();

rwg::run().unwrap();      // returns when the close policy ends the app
```

Things worth knowing:

- **Opening is queued.** `open()` creates the document immediately but the native window appears when the loop is free to create it - so a script handler may safely open windows.
- **The first window is the main window** unless you say otherwise with `.main()` or `window.set_main()`.
- **Closing follows a policy.** By default (`QuitWhen::MainWindowClosed`), closing the main window asks every other window (each may refuse via `on_close_requested` - your "unsaved changes?" hook) and then ends the loop. `set_quit_when` switches to `LastWindowClosed` or `Explicit`; `rwg::quit()` ends an explicit loop.
- **A handle to a closed window is inert.** Handles are generational: a stale handle never accidentally reaches a new window.
- **`window.post(|doc| ...)`** queues work on the window's document; **`window.with_document(...)`** runs it immediately if the document isn't busy. [The Rust bridge](/concepts/rust-bridge/) uses both. The full builder and handle reference: [application and windows](/native/application/).

## The mental model

Putting it together:

- The **host** is the application: one per UI thread, holding shared services and the window list.
- A **document** is a page: DOM + style + layout + script, living on the UI thread.
- A **window** is a frame on the screen showing one document, fed by the shared event loop.

Everything else in these docs - frames, layout, events, scripting - happens inside a document, orchestrated by the host.
