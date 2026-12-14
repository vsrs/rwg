---
title: The layout model
description: How rwg turns a styled tree into geometry - boxes, block/flex/grid, inline text, positioning, and scrolling.
---

Layout answers one question: **where does every box go?** rwg's answer is mainstream CSS - the same block, flex, and grid you already know - computed by the [taffy](https://github.com/DioxusLabs/taffy) layout engine with rwg's own inline-text formatting on top. This section covers the model and, just as important, the boundaries.

## Coordinates and units

Geometry is in **device-independent pixels** (DIP, `1/96in`), as `f32`. The origin is the top-left of the viewport; y grows downward. The window host handles the OS scale factor, so `width: 100px` is 100 DIP on any monitor.

Length units you can use:

- `px` / `dip` (the same thing), `%`, `em`, `rem`
- `vw`, `vh`, `vmin`, `vmax` - relative to the viewport
- `cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax` - relative to the nearest **query container** (an ancestor with `container-type`), not the viewport
- `pt`, `pc`, `in`, `cm`, `mm`, `q`

`calc()`, `min()`, `max()`, `clamp()` are supported in length contexts. The exact value grammar: [values and units](/css/values/).

**Container-relative units matter on the desktop.** Desktop interfaces are built from resizable panes: a `<splitter>` dragged between two views, a sidebar the user widens, a details panel that appears and disappears. A component sized in `cqw` tracks its *pane*, not the window - the same card fills a narrow sidebar and a wide main view correctly, with no window-level breakpoints at all. They pair naturally with `@container` rules, which restyle a component when its container's size crosses a threshold: [media and container queries](/concepts/styling/#media-and-container-queries).

## The box model

Every element generates a box with the familiar four layers: **content**, **padding**, **border**, **margin**. The usual properties apply: `width`/`height` (content box by default; `box-sizing: border-box` works), `min-`/`max-`, `padding`, `margin`, `border` with per-corner radii.

Boxes stack in **paint order**: backgrounds and borders of ancestors first, then children, with `z-index` ordering positioned siblings.

## Display modes

The `display` property selects the layout algorithm per element:

| Mode | What it does |
|---|---|
| `block` | Vertical stacking, the default for most elements. |
| `flex` | Flexible rows/columns with `justify-content`, `align-items`, `gap`, `flex` weights. |
| `table`, `inline-table` | Shared column widths across rows. Enable the optional `table` feature for [tables and virtual rows](/guides/tables/). |
| `grid` | Two-dimensional tracks, `grid-template-columns/rows`, `gap`, spanning. Behind the default-on `grid` feature. |
| `inline` | Text-level boxes that flow in lines. |
| `inline-block`, `inline-flex`, `inline-grid` | Atomic boxes that sit *in* a line of text but lay out their contents independently. |
| `none` | No box at all. |

The exact `display` grammar and its boundaries: [layout properties](/css/layout-properties/).

An element whose children are all inline-level (text, `inline-*`) uses rwg's **inline formatting context**: runs are shaped once, broken into lines greedily at whitespace, aligned with `text-align` and `vertical-align`. Long words break under `overflow-wrap` / `word-break`; `white-space` selects collapsing behavior; tabs honor `tab-size`. Right-to-left and mixed-direction text is handled with `bidi`/`rtl` (on by default).

## Positioning

`position` works as you expect:

- `static` (default) and `relative` - normal flow, with optional offsets.
- `absolute` - out of flow, against the nearest positioned ancestor.
- `fixed` - against the viewport; stays put when the page scrolls.
- `sticky` - in flow until a scroll threshold, then pinned within its container.

## Replaced elements and images

An `<img>` is a **replaced element**: it has an intrinsic size from its decoded image. With no explicit CSS size it uses its natural dimensions; with one dimension set, the other follows the aspect ratio. `object-fit` beyond `fill` is not implemented yet.

## Scrolling

Scrolling is **engine-owned**, not a control: any element with `overflow: auto` or `overflow: scroll` becomes a scroll container with working mouse-wheel, keyboard, and scrollbar behavior. Scrollbars are styled with `scrollbar-*` properties. Gutter reservation depends on `scrollbar-gutter`: overlay bars take no space, while `predict` reserves space on the first layout and can avoid a correction pass. Programmatic scrolling (`scrollIntoView`, offsets) goes through the same engine path.

## What is deliberately not here

rwg targets desktop interfaces, not documents, so some CSS layout features are out of scope for now:

- **Floats** (`float: left`) - use flex or grid instead.
- **Multi-column layout and fragmentation/pagination.**
- **`writing-mode`** (vertical text).

These are absences, not bugs; the [compatibility mindset](/getting-started/what-is-rwg/#what-rwg-is-not) applies. When you hit a gap, the answer is usually a different composition of flex/grid, not a missing primitive.

## A worked example

The hello page from [Your first window](/getting-started/first-window/) uses three modes at once: `body` is a block container; the button is an `inline-block` box with padding and a border radius; the paragraph's text is an inline formatting context broken into lines. The UA stylesheet supplies those display defaults, and the engine infers text formatting from the children's kinds, per element.

## Layout guides

This page is the high-level model. The following guides walk through specific layout tasks:

- [Flexbox layout](/guides/flexbox/) - rows, columns, and toolbars.
- [Grid layout](/guides/grid/) - two-dimensional tracks.
- [Build a resizable desktop layout](/guides/desktop-layout/) - sidebar, editor, and scroll areas.
- [Media and container queries](/guides/responsive/) - adapt to window and pane size.
- [Scrolling and scrollbars](/guides/scrolling/) - scroll areas and scrollbar styling.
- [Right-to-left text and layout](/guides/rtl/) - bidirectional text and layout.
