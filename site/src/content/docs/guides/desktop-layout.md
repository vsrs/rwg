---
title: Build a resizable desktop layout
description: Lay out a sidebar, editor, and independent scroll areas that survive narrow windows and long content.
---

A desktop window can be resized while the application is running. Give each region an explicit sizing role: a stable sidebar, a flexible main panel, and a scroll area whose height is actually constrained.

For property-by-property support and limitations, see [Flexbox layout](/guides/flexbox/) and [Grid layout](/guides/grid/).

## Size the window to the page

A form or a tool window can ask for a window that fits it, instead of a host-chosen size, through `<html>`:

```css
html { size: fit-content; min-width: 320px; }
```

`size` is rwg's shorthand for `width` and `height` at once: one value for both, or `size: 480px fit-content` for width, then height. Writing the two longhands works the same.

- `width` / `height` on `<html>`: `fit-content` (its content's size, at most the monitor's work area), `max-content`, `min-content`, or a length in px. `auto`, the default, keeps the window's `size(...)` from its builder.
- `min-width` / `max-width` / `min-height` / `max-height` on `<html>` (px) bound it.
- The height is the page's at the chosen width, `<body>`'s margins included.
- The window opens centred on the monitor under the cursor. The size is worked out once, when the window is created; it doesn't follow later content changes.
- `.size_to_content(false)` on the window's builder turns this off; from Rust, `Document::content_size(measure, limits)` answers the same question.

A dialog shown in a window of its own sizes that window the same way; see [Dialogs](/html/dialogs/).

## Divide the window into regions

For a draggable HTML window caption with native or custom window buttons, see [Window title and chrome](/html/window-chrome/). Its pinned strip reserves space above the body's layout and stays visible during page scrolling.

```html
<style>
  * { box-sizing: border-box; }
  body { margin: 0; }

  .workspace {
    display: flex;
    height: 100vh;
  }

  .sidebar {
    width: 240px;
    flex-shrink: 0;
    padding: 16px;
    overflow: auto;
    background-color: #f1f5f9;
  }

  .editor {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
    padding: 20px;
  }

  .preview {
    flex: 1;
    min-height: 0;
    overflow: auto;
    white-space: pre-wrap;
  }
</style>

<div class="workspace">
  <aside class="sidebar">Notes and filters</aside>
  <main class="editor">
    <h1>Current note</h1>
    <div class="preview">The selected note appears here.</div>
  </main>
</div>
```

`min-width: 0` allows a flex child to become narrower than its longest content. Without it, an unwrapped path or log line can force the whole window layout wider. `min-height: 0` plays the corresponding role in a flex column with a scrollable child.

`overflow: auto` needs a size constraint to produce useful scrolling. Here the window-height workspace bounds the editor, and the preview takes the remaining height.

## Adapt at a useful breakpoint

```css
@media (max-width: 640px) {
  .workspace {
    flex-direction: column;
  }

  .sidebar {
    width: auto;
    height: 140px;
  }
}
```

Use top-level media rules for the clearest supported pattern. Choose a breakpoint by testing the actual controls rather than assuming a particular monitor size. The desktop host converts physical display scaling to the document's logical layout units.

## Keep text and scrolling intentional

Use `white-space: pre-wrap` for read-only note content that must retain line breaks and spaces. For an event log whose lines should remain unwrapped, use `white-space: pre` and constrain its container so scrolling can handle long lines.

For script-controlled scrolling, rwg exposes `scrollTop`, `scrollLeft`, `scrollTo`, `scrollBy`, and `scrollIntoView`:

```js
const selected = document.querySelector(".note.selected");
if (selected) selected.scrollIntoView({ behavior: "smooth" });
```

This surface is smaller than the full browser scrolling API; consult [DOM API](/script/dom-api/) for supported options.

## Verify the awkward sizes

Resize to the smallest window you intend to support, then try a long title, an empty list, a large font, and a scrolled selection. Also test maximization and a monitor-scale change. Check that focus rings and buttons remain visible at the edges.

Continue with [Flexbox layout](/guides/flexbox/) and [Layout properties](/css/layout-properties/).
