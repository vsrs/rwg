---
title: Grid layout
description: Use supported grid tracks, numeric placement and auto flow, with explicit alternatives for unsupported browser grid features.
---

Use grid for shared rows and columns, such as a settings form or dashboard. Use [Flexbox layout](/guides/flexbox/) for a single row or column whose children size independently. Grid is enabled by default through rwg's `grid` Cargo feature. If the host disables that feature, grid containers fall back to block layout even though grid properties can still be parsed.

## Supported grid surface

| Property | Supported syntax |
| --- | --- |
| `display` | `grid`, `inline-grid`; atomic inline participation remains incomplete. |
| `grid-template-columns`, `grid-template-rows` | Space-separated tracks, or `none`. |
| Track sizes | Lengths, percentages, supported length calculations, `fr`, `auto`, `min-content`, `max-content`. |
| `repeat()` | Fixed integer count, for example `repeat(3, 1fr)` or `repeat(2, 80px 1fr)`. Counts from 1 to 1024. |
| `grid-column`, `grid-row` | Numeric line, `auto`, `span N`, or start/end separated by `/`. Lines are nonzero integers, including negative lines; span counts are positive. |
| `grid-auto-flow` | `row` (default), `column`, `row dense`, `column dense`, or `dense` for row-dense flow. |
| `gap`, `row-gap`, `column-gap` | Shared with flex. `gap: 8px 16px` means row then column gap. `grid-gap` is also accepted. |
| `align-items`, `align-self` | Vertical item alignment in the current horizontal writing model: start/end, flex-start/flex-end, center, stretch, normal, baseline; self auto uses the container setting. |
| `align-content`, `justify-content` | Track-group alignment/distribution: start/end, flex-start/flex-end, center, stretch, normal, space-between/around/evenly. |

The `min-content` and `max-content` keywords above apply to **grid tracks**. `width`, `min-width` and `max-width` take them too (and `fit-content`, see [Layout properties](/css/layout-properties/)); `flex-basis` doesn't.

## Shared columns in a settings form

```html
<style>
  .settings {
    display: grid;
    grid-template-columns: 140px 1fr;
    gap: 12px 16px;
    align-items: center;
    padding: 20px;
  }
  .settings input { min-width: 0; }
  .actions { grid-column: 1 / -1; }
</style>

<div class="settings">
  <label for="name">Name</label>
  <input id="name" type="text">
  <label for="email">Email</label>
  <input id="email" type="email">
  <div class="actions"><button>Save</button></div>
</div>
```

Auto placement puts successive children into the next cell. The first column has a fixed size; the `1fr` column takes a share of the remaining width. `grid-column: 1 / -1` spans the explicit columns from the first to the last line. `min-width: 0` lets the editor fit its column.

## Placement and implicit tracks

```css
.dashboard {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  grid-template-rows: 48px auto;
  gap: 12px;
}

.header { grid-column: 1 / 4; grid-row: 1; }
.wide { grid-column: span 2; }
```

Line numbers describe boundaries, not cells: three explicit columns have four lines. A span counts tracks. Unplaced children follow `grid-auto-flow`; extra content can create implicit tracks with the layout engine's automatic sizing. The engine does not expose `grid-auto-rows` or `grid-auto-columns` to customize those tracks.

`dense` flow may fill earlier holes with later items. It does not change DOM order or keyboard traversal. Use it only when that visual reordering is acceptable.

## Responsive columns without auto-fit

```css
.cards {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 16px;
}

@media (max-width: 800px) {
  .cards { grid-template-columns: repeat(2, 1fr); }
}

@media (max-width: 480px) {
  .cards { grid-template-columns: 1fr; }
}
```

Choose explicit column counts at breakpoints. Browser recipes such as `repeat(auto-fit, minmax(200px, 1fr))` are not supported. A plain `1fr` track can still be constrained by its items' content minimums; set `min-width: 0` on items that must shrink, and provide a suitable overflow rule.

## Current limits

| Feature | Status / alternative |
| --- | --- |
| `minmax()`, `fit-content()` | Not supported in track definitions. Use fixed lengths, `auto`, intrinsic track keywords or `fr`. |
| `repeat(auto-fill, ...)`, `repeat(auto-fit, ...)` | Not supported. Use fixed repeat counts and media queries. |
| Named lines and named areas | No `[name]`, `grid-template-areas`, or named placement. Use numeric lines and spans. |
| `grid`, `grid-template`, `grid-area` shorthands | Not implemented. Write supported template and row/column properties. |
| Placement start/end longhands | `grid-column-start/end` and `grid-row-start/end` are not implemented. Use `grid-column` and `grid-row`. |
| Implicit track sizing properties | No `grid-auto-rows` or `grid-auto-columns`. Extra tracks use automatic sizing. |
| Horizontal item alignment | No `justify-items` or `justify-self`. Use nested flex containers, explicit sizes or auto margins as appropriate. |
| `place-items`, `place-self`, `place-content` | Not implemented. Use supported explicit alignment properties. |
| Subgrid and masonry | Not implemented. A nested grid is independent of its parent's tracks. |
| `order` | Parsed, but not applied by layout. Keep the desired order in the DOM. |
| Advanced alignment | No safe/unsafe or first/last-baseline syntax. `baseline` aligns items on their first line of text. |
| RTL and inline embedding | rwg supports RTL layout ([Right-to-left text and layout](/guides/rtl/)); atomic inline-grid participation in running text is incomplete. `writing-mode` (vertical text) is not supported. |

A rejected track definition is not partially applied. Do not infer feature support from whether a declaration is retained internally. Start from these supported forms and verify the actual layout at the smallest intended window size.

See [Layout properties](/css/layout-properties/) for the full styling surface and [Desktop layout](/guides/desktop-layout/) for bounded scroll areas.
