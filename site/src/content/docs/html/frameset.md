---
title: Frameset and splitter
description: Resizable pane layouts with frameset and splitter - the desktop split view in rwg.
---

`<frameset>` lays out panes with draggable dividers - the classic desktop split view (a navigation pane, a content pane, a details pane). It is a layout container with a native `frameset` behavior, not a frame of separate documents: the panes are ordinary elements of the same page.

## Declaring panes

```html
<frameset cols="240px, *, 30%">
  <nav>...</nav>
  <splitter>
  <main>...</main>
  <splitter>
  <aside>...</aside>
</frameset>
```

- **`cols`** lays panes in a row, **`rows`** in a column. Sizes: `240px` (or a bare `240`), `30%` of the frameset's size along its axis, `*` / `2*` a share of what remains. An unparsable entry - and any pane beyond the list - is `*`.
- **Panes** are the child elements except `<splitter>`. A `<splitter>` between two panes makes their boundary draggable; without one the boundary is fixed. `<splitter>` is an empty element - no closing tag needed.
- **Nesting:** a frameset is an ordinary pane, so framesets nest (a column split inside a row split).

## Interaction

- **Dragging** captures the pointer and resizes the two neighboring panes, clamped by their `min-`/`max-width` (or height). Focus is untouched - an editor beside the splitter keeps its caret. Each pane keeps its own units: `px` stays `px`, `%` stays `%`, `*` takes the remainder (two `*` panes share by weight).
- **Keyboard:** Tab reaches a splitter; arrows move it by 10px, with Shift by 50px.
- **`change`** fires on the frameset after a drag finishes or a key step lands.
- **The state is an attribute.** After a drag, `cols`/`rows` is rewritten in place; setting it from script or Rust rebuilds the layout. Persisting a user's layout is `getAttribute("cols")` now, `setAttribute` on the next run.

## Styling

The UA sheet makes a splitter a 5px strip with a `col-resize`/`row-resize` cursor and a hover/active highlight - all ordinary CSS:

```css
frameset > splitter { width: 7px; background-color: #e1e4e8; }
frameset > splitter:hover { background-color: #0969da; }
```

Pair panes with [container queries and `cq*` units](/css/values/#lengths) so a component inside a resizable pane adapts to the pane, not the window.
