---
title: Lifecycle
description: Document lifecycle states and events - parsed, DOMContentLoaded, complete, and close negotiation - plus the window hooks around them.
---

A document has a lifecycle independent of its window: parsing, script/style settlement, resource settlement, and a negotiated close. This page puts the pieces in order. The window-side hooks (`on_ready`, `on_close_requested`, `on_closed`) are in [application and windows](/native/application/).

## States and events

`document.readyState` moves `loading` -> `interactive` -> `complete`. The events, in order:

| Event | Fires when |
|---|---|
| `parsed` | The HTML parse finished; page scripts have not run yet. |
| `DOMContentLoaded` | [Initial scripts and stylesheets](/guides/external-assets/#readiness) settled (external `<script src>` and `<link>` included), after the frame's component and layout work. |
| `complete` | Initial resources settled - **including failed requests**. |
| `closerequest` | A normal unload was requested; cancelable - `preventDefault()` vetoes it. |
| `unload` | The document is going away. |

Readiness is delivered **after a frame pass establishes component and layout readiness**, not at a provisional viewport: listeners that mutate the DOM are handled in the next pass of the same pump. `complete` follows once subscribed resources settle; later, dynamically added resources don't repeat it. Registering a listener late (after the event fired) doesn't replay it - check `readyState` instead.

## Close negotiation

Closing is a conversation, not an event:

1. A window close request arrives (the window's close button, Alt+F4, or `Window::request_close()`).
2. **Rust hooks vote first:** the window's `on_close_requested`, then the application's `rwg::on_close_requested` - either can refuse.
3. The document gets **`closerequest`** - script's veto (`preventDefault()`).
4. Only when every affected window approved does the final **`unload`** fire and the teardown run.

`Window::close()` and force-close paths skip the question - use them when the decision is already made. `Document::load_html()` also replaces the page without negotiation. Use `Document::request_load_html()` when the document's `closerequest` should be allowed to veto replacement; it does not run the window/application Rust close hooks. The default close policy (which windows closing ends the loop) is in [application and windows](/native/application/#the-close-policy).

After `unload`, native behaviors and script components receive `detached()`
before page subscriptions and resources are cleared. Component cleanup can
therefore live in one hook for removal, replacement, and window closure.
See [component lifetime and updates](/script/components/lifecycle/#whole-page-replacement-and-window-closure).
Cleanup is synchronous; returned promises are not awaited. A custom host
must call `Document::finish_unload()` before destroying its document.

## The window's hooks around it

- **`on_ready(window, doc)`** - once, after parsing and before the native window and first frame: the place to wire native listeners (`doc.on(...)`), query the initial DOM, and adjust the document before anyone sees it. Inline-only scripts have run, but external scripts/styles may still be loading; use `DOMContentLoaded` for their settlement and component/layout readiness.
- **`on_close_requested(window, doc) -> bool`** - the window's veto (the "unsaved changes?" prompt).
- **`on_closed(window)`** - after the window is gone: drop whatever the application kept for it.
