---
title: Testing UI
description: Testing rwg interfaces without a window - headless documents, deterministic text measurement, event dispatch, and rendered snapshots.
---

The engine doesn't need a window, a display, or a GPU to run - the same `Document` that a window shows can be driven in a plain `#[test]`. That makes UI logic testable in CI like any other Rust code.

## The headless loop

```rust
use rwg::{Document, Size};

let mut doc = Document::new();
doc.set_viewport(Size::new(800.0, 600.0));
doc.load_html(include_str!("../ui/panel.html"));
let mut measure = rwg::CrudeText;   // deterministic stand-in for the OS text engine
doc.pump(&mut measure);

let save = doc.query("#save").expect("the button");
assert_eq!(doc.box_of(save).unwrap().w, 80.0);
```

- **`CrudeText`** is the portable, deterministic text measurer - same metrics on every machine, so geometry assertions don't flake. The windowed app uses the OS shaper; tests use `CrudeText` on purpose.
- **`pump(&mut measure)`** runs the frame: restyle, layout, paint. Call it after every mutation you want to observe.
- Assertions read the results: `query` / `query_all`, `box_of` / `viewport_rect_of` (geometry), `computed_style` / `computed_value` (the cascade), `display_list()` (paint commands).

The runnable version is `site/examples/headless`.

## Driving interaction

The same seams the window host uses are public: feed pointer and key input to the document, then pump and assert. Script logic is exercised the same way - load a page with its `<script>`, dispatch events, assert on the DOM (`textContent`, attributes, `query`). Behaviors (checkbox toggling, edit-field editing, select popups) all run headless; that's how the engine's own suite tests them.

## Snapshots: the rendered pixels

When geometry isn't enough and you want the actual pixels, `rwg::win::snapshot(doc, size, scale)` renders a document off-screen (through the real Direct2D path, no window) and returns the image - for golden-image comparisons of components and pages. On macOS use `rwg::mac::snapshot`. On Linux, `rwg::linux::snapshot` needs the `x11` feature and an X display with GLX, even for an off-screen image. For CI, use Xvfb with software OpenGL or run the document checks above without a display.

## What headless doesn't cover

Native window behavior - DWM title bars, IME candidate windows, popup window placement, real OS input - needs a live window. The repository's `xtask gui-smoke` drives a real app with synthetic OS input for exactly that layer; keep such tests few and focused on the native seams.

## A testing recipe

1. Logic in JS components: load, dispatch, assert DOM.
2. Layout and styling: pump with `CrudeText`, assert boxes and computed values.
3. Rendering: snapshot on the real backend for a handful of golden images.
4. Native integration: one live-window smoke scenario per window feature you ship.
