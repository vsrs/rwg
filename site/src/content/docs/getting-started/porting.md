---
title: Port a browser interface
description: Move a task entry widget to rwg, test it without a window and decide which services belong in Rust.
---

Start with one interaction. A task field, a button and a list exercise the DOM, input and rendering without depending on network access or storage.

## Move a widget

A browser implementation might append a text node or call `insertAdjacentHTML`. In rwg, create an element and assign its [textContent](/script/dom-api/#content). This preserves characters such as `<` in a task title. The button below adds a row and returns focus to the field.

```html file="examples/checkpoints/porting.html"
```

From the repository root, open the example or run its [headless test](/guides/testing-ui/).

```sh
cd site/examples
cargo run -p rwg-docs-host -- porting
cargo test -p rwg-docs-verify ported_list
```

Enter `Read <notes>` and click Add. The angle brackets should remain visible. A second click with an empty field should leave the list unchanged.

## Check the assumptions in existing code

| Browser code | How to port it |
| --- | --- |
| A live collection, or code that expects a NodeList | [querySelectorAll](/script/dom-api/#queries) returns an array. Query again after adding or removing elements. |
| `createTextNode`, `insertAdjacentHTML` | Use `textContent` for text. For structured content, use `createElement` and `appendChild`, or [patch a JSX tree](/script/jsx/). |
| `element.style` and a synchronous geometry read | Set a class or call `style.setProperty`. Geometry reflects the last layout. Pump the document before asserting a new size in Rust. |
| Observing a change | Use [MutationObserver or ResizeObserver](/script/dom-api/#observers) for DOM or size changes. For viewport visibility, measure the target after layout when the container scrolls or resizes. |
| `fetch`, XMLHttpRequest or Web Storage | Provide [Rust services](/concepts/rust-bridge/) for requests and persistence. Use [background work](/native/background-work/) for blocking operations. |
| Relative asset paths | Give the document a base URL and register the appropriate [scheme handler](/guides/external-assets/). |
| Immediate callbacks after `dispatchEvent` | [Dispatch is deferred](/script/events/). Wait for delivery before checking the result. |

## Keep data across reloads

Calling `load_html` creates a fresh script environment. To keep the list, move ownership of the task titles to Rust. Expose a short operation such as `tasks.add(title)` that updates an in-memory model, and a `tasks.list()` operation that returns the titles when the page loads. Rebuild the rows using the same DOM operations as above. If you also save to disk, send a snapshot to a worker so typing stays responsive.
