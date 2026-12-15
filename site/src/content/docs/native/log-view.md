---
title: Log view
description: The rwg-logview component - a virtualized viewer for huge, asynchronously produced text, with highlighting, selection, and virtual parts.
---

`rwg-logview` is a virtualized viewer for **huge, live documents**. It reads text from a separate thread and attaches to one DOM element as the `log-view` behavior.

The [component](https://github.com/vsrs/rwg/tree/main/crates/rwg-logview) and
[example](https://github.com/vsrs/rwg/tree/main/examples/logview) live in
the repository. Run the example from the root of a checkout.

```sh
cargo run -p rwg-example-logview
```

## The model

- **The text lives outside the DOM.** The view calls `TextDocument` methods on the UI thread; those methods must return immediately. The implementation can do I/O on worker threads and send results through its `DocumentSink`. A million-line log is a million lines *not* in the DOM - the view renders only what's on screen.
- **The element is a behavior.** `<log-view>` (or any element with `behavior: log-view`) gets the viewer: scrolling, selection with two bookmarks, copy, line actions, and follow-the-tail.
- **The app binds a source and controls the view.** Call `rwg_logview::install(doc)` after `load_html` to register the behavior and its default stylesheet, then `LogViews::bind(doc, node, source)` to connect a `TextDocument`. The returned `LogViewHandle` controls scrolling, selection, wrapping, and follow mode. The source answers line requests through `DocumentSink`, not through the view handle.

## Styling

Plain CSS on the element, plus [virtual parts](/native/virtual-parts/):

```css
log-view { behavior: log-view; }          /* the crate's default sheet binds this */
log-view gutter { display: block; color: #888; }   /* line numbers */
log-view run.error { color: #c00; }                /* highlighted runs */
log-view::selection { background-color: #0a58ca55; }
```

Runs are highlighted by the source's `LinePart.runs`: each `TextRun.style` names a CSS class. A log pipeline can tag errors, timestamps, or sources and let CSS color them.

## Why it's a behavior, not a component

The viewer paints the visible lines from a potentially much larger changing source - exactly the workload its virtualized `on_frame` + `paint` implementation handles. It is the reference example for [custom behaviors](/native/controls/): virtual parts, frame hooks, selection, clipboard, and a script surface, all in one crate you can read.
