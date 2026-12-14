---
title: Scrolling and scrollbars
description: Constrain scroll areas, configure reserved and overlay scrollbars, handle horizontal input, and use scroll events and script methods.
---

Scrolling needs a viewport smaller than its contents. The page has its own scroll area; an element with constrained dimensions can establish another. An HTML title-bar strip remains pinned above the page scroll area; see [Window title and chrome](/html/window-chrome/).

## Bound the scroll area

```html
<style>
  .panel { display: flex; flex-direction: column; height: 320px; }
  .toolbar { flex: none; padding: 8px; }
  .rows { flex: 1; min-height: 0; overflow: auto; }
  .row { height: 48px; padding: 8px; }
</style>
<div class="panel">
  <div class="toolbar">Recent activity</div>
  <div class="rows" id="rows">
    <div class="row">First</div><div class="row">Second</div>
    <div class="row">Third</div><div class="row">Fourth</div>
    <div class="row">Fifth</div><div class="row">Sixth</div>
    <div class="row">Seventh</div><div class="row">Eighth</div>
  </div>
</div>
```

In a flex column, `min-height: 0` lets the scrolling child shrink. In a row, use `min-width: 0` when a child must shrink horizontally. A region that keeps growing with its content has nothing to scroll inside itself.

| Overflow | Intended behavior |
| --- | --- |
| `visible` | Ordinary visible overflow; no independent scroll viewport. |
| `auto` | Scrollable when content exceeds the box; conditional bars. |
| `scroll` | Scroll container with reserved scrollbar space. |
| `hidden` | Clip overflow and hide bars; content is not scrollable. Use `hidden-scroll` for scrolling without bars. |
| `clip` | Clip without a normal scrollable overflow mode. |
| `hidden-scroll` | rwg extension for input/script scrolling without visible bars. |
| `scroll-indicator` | rwg extension for overlay scroll indicators. |

Use `overflow-x` and `overflow-y` to choose axes separately. Long unwrapped text (`white-space: pre`) can create horizontal overflow. The page scrolls both ways: content wider than the window gets a bar at the bottom, which takes its room off the window's height the way the vertical bar takes its room off the width. The Windows host supports horizontal wheel input and Shift+wheel. Wheel targeting considers nested scroll areas; no CSS `overscroll-behavior` contract is implemented.

## Reserve space or overlay the content

```css
.rows {
  overflow: auto;
  scrollbar-gutter: stable;
  scrollbar-width: 8px;
  scrollbar-color: #777777 #eeeeee;
}
```

| `scrollbar-gutter` | Behavior |
| --- | --- |
| `auto` | Reserve space when the scrollbar is needed. |
| `stable` | Keep a vertical gutter even before overflow to reduce width changes. |
| `stable both-edges` | Also reserve a matching gutter on the opposite side. |
| `overlay` | rwg extension: draw bars over content instead of taking layout space. |
| `predict` | rwg extension: start layout with a gutter, then drop it if unnecessary. This is a layout strategy, not a promise of permanently reserved space. |

Overlay bars can obscure content at the edge. Leave suitable padding if text or controls must remain clear of them. Reserved bars remain visible; reveal settings below target overlay bars.

```css
.rows {
  scrollbar-gutter: overlay;
  scrollbar-reveal: hover;
}
```

`scrollbar-reveal` accepts `edge`, `hover`, `scroll`, and `always`: reveal near the edge, over the scroll frame, through scrolling, or continuously. All modes show the bar during scrolling and keep it while hovered or dragged. Overlay bars fade after activity and widen under the pointer.

## Style scrollbar geometry

| Property | Values / purpose |
| --- | --- |
| `scrollbar-width` | `auto` (6px), `thin` (4px), `none` (0), or an explicit width. |
| `scrollbar-color` | Thumb then track color; one color leaves a transparent track. |
| `scrollbar-margin` | rwg extension: end margin, optional inner margin, optional outer margin. End `auto` follows the frame's corner radius. |
| `scrollbar-thumb-margin` | rwg extension: block and optional inline inset of the thumb within its track. |

These are rwg-painted scrollbars, not browser `::-webkit-scrollbar` pseudo-elements. A hidden bar does not itself make a long region discoverable; provide visible context and preserve keyboard access to its controls.

## Scroll from JavaScript

```js
const rows = document.querySelector("#rows");
rows.scrollTop = 0;
rows.scrollBy({ top: 120, behavior: "smooth" });
rows.scrollTo({ left: 0, top: 0, behavior: "instant" });
const selected = rows.querySelector(".selected");
if (selected) selected.scrollIntoView({ behavior: "smooth" });
```

`auto` follows `scroll-behavior`, `instant` moves immediately, and `smooth` schedules scrolling. Numeric offset setters are immediate. Global `scrollTo()`/`scrollBy()` target the page. `scrollIntoView()` currently supports `behavior`, not browser `block`/`inline` alignment options.

Use pixel `scroll-padding` on the container and `scroll-margin` on targets to leave room during reveal operations. Percentages and the full browser option set should not be assumed.

## Observe movement

```js
rows.on("scroll", () => {
  console.log("Offset:", rows.scrollTop);
});
rows.on("scrollend", () => {
  console.log("Scrolling settled");
});
```

Keep scroll listeners brief; query the element's offsets rather than relying on a browser event payload. `scrollend` describes completion, not a per-frame progress callback. Scroll snapping and CSS `overscroll-behavior` are not implemented. Test nested frames, both axes, resize, keyboard focus reveal and smooth-scroll interruption. See [Desktop layout](/guides/desktop-layout/) and [Motion](/css/motion/).
