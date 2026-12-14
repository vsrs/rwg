---
title: Build a calculator
description: The rwg tutorial - build a complete desktop calculator step by step, from an empty window to a polished, keyboard-driven application.
---

This planned tutorial builds a real application from nothing: a desktop calculator with a display, a button grid, keyboard input, history, and a native settings bridge. Each lesson adds one layer and ends with a runnable checkpoint, so you always have a working app.

The calculator is deliberately ordinary - that is the point. The skills transfer to any desktop UI: laying out a control surface, wiring events to state, keeping rendering and logic apart, and dropping to Rust where the platform is needed.

The lessons and checkpoints are still in development. To try the complete example today, run `cargo run -p rwg-example-calculator` from the repository root. See also [runnable examples](/examples/).

## What you will build

By the last lesson you will have a window with:

- a display showing the current expression and result;
- a full button grid (digits, operators, clear, equals) built with CSS grid;
- complete keyboard support, including Enter for equals and Escape for clear;
- a calculation history panel backed by a Rust-side store;
- dark-mode support and subtle transitions.

## Planned lessons

| # | Lesson | You learn |
|---|---|---|
| 3.1 | The shell | A window, a document, and the edit/run loop. Static markup for the display and buttons. |
| 3.2 | Styling the surface | CSS grid for the button pad, custom properties for the palette, `:hover`/`:active` states. |
| 3.3 | Wiring the buttons | Event listeners, a tiny expression evaluator in JS, updating the display. |
| 3.4 | Keyboard input | `keydown` handling, `key` vs `code`, focus, and why text input is a separate channel. |
| 3.5 | Components | Extracting the button pad and the history list into JSX components with keyed updates. |
| 3.6 | The Rust bridge | Moving the evaluator and history into Rust with `expose`; calling script from Rust. |
| 3.7 | Polish | Dark mode, transitions, window sizing to content, and packaging a release build. |
