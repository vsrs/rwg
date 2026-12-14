---
title: Events and behaviors
description: How input becomes events in rwg, and how behaviors - native controllers attached through CSS - turn elements into working controls.
---

Two mechanisms make a static document interactive: the **event system** delivers input to your code, and **behaviors** give elements native, built-in smarts. This section covers both, because they are designed to be used together.

## From input to event

When the OS delivers input (a mouse move, a key press), the window host translates it and hands it to the document. The engine then:

1. **Hit-tests** the point against the box tree (respecting z-order and `pointer-events`) to find the target element.
2. **Dispatches** the event along the propagation path: **capture** from the window down to the target, **at the target**, then **bubble** back up - the DOM model you know.
3. Honors `stopPropagation()` and `preventDefault()` **in the native walk**, so script and Rust listeners behave identically.

Synthetic events fill in the rest: `click` from down+up (with a `detail` click count), `mouseenter`/`mouseleave`, focus events, `input`/`change` from controls, `scroll`, and `transition*`/`animation*` after frames. The full type list with fields: [events reference](/script/events/).

Keyboard events carry the W3C `key`, `code`, and `location` values plus modifiers. **Text input is a separate path** from key events - through `WM_CHAR`/IME on Windows and AppKit's text-input interfaces on macOS. You listen for keys to drive shortcuts; you listen for `input` to observe text.

## Listening from JavaScript and from Rust

The same events reach both languages:

```js
// JavaScript
btn.on("click", (ev) => { ... });          // shorthand for addEventListener
btn.addEventListener("click", fn, { once: true });
```

```rust
// Rust: a bubble-phase listener on an element
use rwg::events::EventKind;
doc.on(node, EventKind::Click, |ctx, ev| { ... });
```

Listeners can be registered on any element, and at the **window** level (one stop above the document) for global shortcuts. Both kinds participate in the same capture/bubble walk, in registration order.

## Focus

The engine owns the focus model: one focused element per document, `:focus` styling, and **Tab navigation** in `tabindex` order (Tab also scrolls the focused element into view). Behaviors move focus as part of their interaction - clicking a text field focuses it.

## Behaviors: elements with native logic

A **behavior** is a native (Rust) controller attached to an element. It owns the element's interaction logic: what happens on click, what the element's value is, how it paints its own content. You have already used several - every built-in control is one:

| Control | Behavior |
|---|---|
| `<button>`, `<a href>` | `button`, `hyperlink` |
| `<input type=checkbox>`, `<input type=radio>` | `checkbox`, `radio` |
| `<input>` (text) | `edit` - single-line editing, selection, IME, clipboard |
| `<textarea>` | `textarea` - multi-line editor with highlighting and marks |
| `<select>` | `select` - with a real dropdown popup |
| `<label>` | `label` - forwards activation to its control |

The full control surface - input types, variants, form values - is the [forms and controls](/html/forms/) reference.

Which is the punchline: **the element set is not fixed.** A behavior attaches through the [`behavior:` CSS property](/css/interaction/#the-behavior-property) (the UA sheet binds the built-ins) or through a Rust-registered selector (`rwg::register_behavior` / `rwg::attach_behavior`), so your own tags can become controls with native logic. Script components attach through the same mechanism ([scripting](/concepts/scripting/)).

A behavior's lifecycle, from its Rust trait:

- `attached` / `detached` - the element gained or lost the behavior.
- `on_event` - sees the element's events **before** user listeners, and may queue a *default action* that `preventDefault()` can cancel.
- `on_frame` - after layout in each pump pass: the place a control measures text and computes internal geometry (caret, lines, scrollbars). It may run several times in one pump.
- `paint` - draws the control's own content into the display list.
- `invoke` / `script_methods` - expose named methods to script (`el.someMethod()`).
- `script_properties` / `get_property` / `set_property` - expose read-only or writable element properties ([the bridge example](/concepts/rust-bridge/#native-behaviors-as-element-apis)).

You write behaviors in Rust only when the built-ins and script components aren't enough - a custom editor, a virtualized viewer: [custom behaviors](/native/controls/). The `rwg-logview` crate's virtualized log view is the reference example of a third-party behavior: [log view](/native/log-view/).

## What is not a behavior

**Scrolling.** Any `overflow: auto/scroll` element scrolls because the engine scrolls it - offsets, wheel/keyboard routing, and paint-time translation are built into the pipeline, not attached per element.
