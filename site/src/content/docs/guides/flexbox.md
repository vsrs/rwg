---
title: Flexbox layout
description: Build rows, columns and wrapping toolbars with the supported flex properties and understand rwg's current limits.
---

Use flexbox when children follow one main axis: a toolbar row, a sidebar beside an editor, or a vertical stack. Use [Grid layout](/guides/grid/) when rows and columns must share track sizes. Flexbox is always enabled in rwg's layout engine.

## Container and item properties

Only direct in-flow children become flex items. A nested container lays out its own children independently. `position: absolute` takes a child out of normal flex distribution.

| Property | Supported values and behavior |
| --- | --- |
| `display` | `flex`, `inline-flex`; see the inline-layout limitation below. |
| `flex-direction` | `row` (default), `row-reverse`, `column`, `column-reverse`. |
| `flex-wrap` | `nowrap` (default), `wrap`, `wrap-reverse`. |
| `flex-grow` | Numeric growth factor; default `0`. |
| `flex-shrink` | Numeric shrink factor; default `1`. |
| `flex-basis` | `auto`, supported lengths, percentages and length calculations. |
| `flex` | Numeric grow/shrink/basis forms, `none`, and `auto`. |
| `justify-content` | `start`, `end`, `flex-start`, `flex-end`, `center`, `space-between`, `space-around`, `space-evenly`, `stretch`, `normal`. Distribution is along the main axis; stretch does not make flex items grow. |
| `align-items`, `align-self` | `start`, `end`, `flex-start`, `flex-end`, `center`, `stretch`, `normal`, `baseline`; `align-self: auto` uses the container's alignment. |
| `align-content` | `start`, `end`, `flex-start`, `flex-end`, `center`, `stretch`, `normal`, `space-between`, `space-around`, `space-evenly`. Distributes wrapped lines along the cross axis. |
| `gap` | One value for both axes, or `row-gap column-gap`; lengths, percentages and supported calculations. |
| `row-gap`, `column-gap` | Set the gaps separately. |
| Auto margins | Consume free space on the corresponding axis. |
| `width`, `height`, `min-*`, `max-*` | Constrain item sizing. `box-sizing` determines how padding and borders contribute. |

Use nonnegative grow/shrink factors. `normal` is mapped to `stretch`; `start`/`end` are mapped to `flex-start`/`flex-end`. The alignment grammar is smaller than browser Box Alignment.

## A resizable workspace

```html
<style>
  * { box-sizing: border-box; }
  body { margin: 0; }
  .app { display: flex; height: 100vh; }
  .sidebar { width: 240px; flex-shrink: 0; overflow: auto; }
  .editor {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
  .toolbar { display: flex; align-items: center; gap: 8px; padding: 12px; }
  .save { margin-left: auto; }
  .preview { flex: 1; min-height: 0; overflow: auto; padding: 12px; }
</style>

<div class="app">
  <aside class="sidebar">Notes</aside>
  <main class="editor">
    <div class="toolbar">
      <button>New</button>
      <button class="save">Save</button>
    </div>
    <div class="preview">Current note</div>
  </main>
</div>
```

The sidebar keeps its width. The editor takes the remaining width. `min-width: 0` lets it shrink below its content's intrinsic minimum. The preview's `min-height: 0` lets the toolbar keep its space while the preview scrolls within the bounded column.

### Choose a flex shorthand deliberately

| Declaration | Expansion in rwg | Use |
| --- | --- | --- |
| `flex: 1` | `1 1 0px` | Share available space from a zero basis. |
| `flex: 2 1 160px` | Grow `2`, shrink `1`, basis `160px`. | Start from a preferred size, then distribute space. |
| `flex: auto` | `1 1 auto` | Grow and shrink from the automatic/content basis. |
| `flex: none` | `0 0 auto` | Keep the automatic/preferred size. |

The engine's `flex: 1` basis is zero pixels, not the browser shorthand's zero percentage. Use explicit longhands if that distinction matters. For an auto basis with custom factors, prefer `flex-grow`, `flex-shrink`, and `flex-basis: auto`: the current shorthand parser does not preserve that basis in mixed numeric/`auto` forms.

## Wrapping and alignment

```css
.tools {
  display: flex;
  flex-direction: row;
  flex-wrap: wrap;
  gap: 8px 12px;
  align-items: center;
}

.tools button { flex: none; }
```

`justify-content` distributes space along each line; `align-items` aligns items within a line; `align-content` distributes multiple wrapped lines when the container has spare cross-axis space. In a column, the main axis is vertical. Gaps remain row/column gaps, so choose them with the direction in mind.

## Current limits

| Feature | Status / alternative |
| --- | --- |
| `flex-flow` | Not implemented. Write `flex-direction` and `flex-wrap` separately. |
| `order` | Parsed and stored, but not applied by layout. Change DOM order when reordering is needed. |
| Intrinsic `flex-basis` keywords | `content`, `min-content`, `max-content`, and `fit-content()` are not supported as bases. Use `auto` or a length. |
| `place-*` | Not implemented. Use explicit supported alignment properties. |
| Advanced alignment | No `safe`/`unsafe`, `self-start`/`self-end`, or first/last-baseline syntax. `align-content: baseline` falls back to start. |
| Text baselines | `baseline` aligns items on their first line of text, mixed font sizes included; a checkbox or radio `<input>` aligns its middle with the middle of the caption's capitals. An item without text aligns on its bottom edge. |
| Reverse directions | `row-reverse`/`column-reverse` only reverse the axis; they are not a substitute for bidirectional layout. See [Right-to-left text and layout](/guides/rtl/) for full RTL support. |
| Inline flex inside running text | The flex box works as a layout container, but atomic inline participation is incomplete. Prefer block/flex parent layouts for UI controls. |

Changing visual direction does not rewrite DOM order or keyboard traversal. Keep the DOM meaningful for navigation. Percentage heights and scrolling still require a constrained containing size; flex does not make an unbounded `overflow: auto` region scroll by itself.

See [Desktop layout](/guides/desktop-layout/) for resizing and scrolling, and [Layout properties](/css/layout-properties/) for the full property surface.
