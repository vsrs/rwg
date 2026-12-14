---
title: Layout properties
description: Display, positioning, box properties, lists, flex, and grid - what rwg supports and the exact boundaries.
---

## Block and positioning

| Property | Values and notes |
|---|---|
| `display` | `none`, `block`, `inline`, `inline-block`, `flex`, `inline-flex`, `grid`, `inline-grid`, `contents`, `flow-root` (= `block`), `list-item` (a block with a marker). `inline-block` / `inline-flex` / `inline-grid` and replaced elements in a text line are **atomic inline boxes**: they wrap whole and align by `vertical-align`; their content-based width is capped by the window, not the parent. A plain `inline` element paints its background and border on each of its lines; its horizontal `margin`/`border`/`padding` take space in the line, vertical ones overflow it without growing it; at a wrap the borderless side stays open (`box-decoration-break: slice`). **No:** `table*` (the UA sheet makes tables blocks), `ruby` |
| `position` | `static`, `relative`, `absolute` (against the nearest positioned ancestor, else the window), `sticky` (to the nearest scrollable ancestor or the window, within its parent), `fixed` (offsets, `%`, and content-based width are against the window without the page's scrollbar; doesn't scroll with the page). An ancestor with `transform`, `perspective`, `filter`, `backdrop-filter`, `contain: paint`/`layout`/`strict`/`content`, or such `will-change` contains a fixed box, as in browsers. **Differences:** a fixed box paints above the page whatever its `z-index` (z-index orders fixed boxes among themselves); an `auto` offset puts it at the window's edge, not its in-flow spot |
| `interactivity` | `auto`, `inert` (inherited): `inert` - the pointer passes through, Tab and `el.focus()` skip it; the look doesn't change. This is how the `inert` attribute and modal dialogs work |
| `top` / `right` / `bottom` / `left`, `inset` | lengths, `%`, `auto`, `calc()` |
| `z-index` | integer or `auto` |
| `box-sizing` | `content-box`, `border-box` |
| `width`, `height`, `min-*`, `max-*` | lengths, `%`, `auto`, `calc()` and friends; widths also take `min-content`, `max-content`, `fit-content` |
| `size` (rwg extension) | `size: <width> [<height>]` - both axes in one property; one value sets both: `html { size: fit-content }` |
| `margin`, `padding` and sides | 1-4 values; `margin: auto` centers |
| `overflow`, `-x`, `-y` | `visible`, `hidden`, `scroll`, `auto`, `clip`; plus `hidden-scroll` (clips, wheel/script scrolling works, no bar), `scroll-indicator` (an overlay bar that takes no space), `none` (= `clip`) |
| `visibility` | `visible`, `hidden`; `collapse` = `hidden` |
| `opacity` | number or `%` |
| `pointer-events` | `auto`, `none` |

## Lists

| Property | Values and notes |
|---|---|
| `list-style-type`, `list-style-position`, `list-style` | `disc`, `circle`, `square`, `decimal`, `decimal-leading-zero`, `lower-alpha`/`lower-latin`, `upper-alpha`/`upper-latin`, `lower-roman`, `upper-roman`, `disclosure-open`/`disclosure-closed` (small triangles, used by `<summary>`), `none`; inherited. `list-style-position: inside` puts the marker as the first thing in the first line (unless the item starts with a block). The `list-style` shorthand sets type and position |

Numbering honors `<ol start>`, `reversed`, `<li value>`. **No:** `list-style-image`, `::marker`, CSS counters.

## Flex and grid

Layout is computed by [taffy](https://github.com/DioxusLabs/taffy).

| Property | Values and notes |
|---|---|
| `flex-direction`, `flex-wrap` | all values |
| `flex`, `flex-grow`, `flex-shrink`, `flex-basis`, `order` | the `flex` shorthand with `none` / `auto` / numbers |
| `justify-content`, `align-items`, `align-self`, `align-content` | `start`, `end`, `flex-start`, `flex-end`, `center`, `baseline`, `stretch`, `normal` (= `stretch`), `space-between` / `-around` / `-evenly`, `auto`. `baseline` aligns by the first text line; a checkbox/radio `input` aligns by the middle of its box against the caption's cap-height |
| `gap`, `row-gap`, `column-gap` | `grid-gap` is an alias for `gap` |
| `grid-template-columns` / `-rows` | lengths, `%`, `fr`, `auto`, `min-content`, `max-content`, `repeat(N, ...)`. **No:** `minmax()`, `fit-content()`, `auto-fill`/`auto-fit`, named lines |
| `grid-auto-flow` | `row`, `column`, `row dense`, `column dense`, `dense` |
| `grid-column`, `grid-row` | `<start> [/ <end>]`: a line number, `span N`, `auto` |

`align-content` also works on a plain block (`block`, `inline-block`): taffy shifts child blocks, rwg shifts text lines (lines that don't fit aren't shifted up). The UA sheet gives `button` `align-content: center`, so a fixed-height button's label centers.

**No:** `justify-items`, `justify-self`, `place-*`, `grid-template-areas`, `grid-area`, `grid-auto-rows`/`-columns`. They are stored and have no effect.
