---
title: Motion
description: CSS transitions, @keyframes animations, reduced motion, and their cost model.
---

For practical examples and help choosing an animation mechanism, start with [Add motion to an interface](/guides/animation/).
Script-owned animations and view transitions are documented in [DOM API](/script/dom-api/#animation-and-view-transitions).

## Transitions

- **Properties:** `transition`; `transition-property` (`all`, `none`, a list), `-duration`, `-delay` (may be negative), `-timing-function`, `-behavior` (`normal` / `allow-discrete`). Not inherited.
- **Curves:**
  - standard: `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier()`, `steps(n, jump-start | jump-end | jump-none | jump-both)`, `step-start`, `step-end`, `linear(...)` with points;
  - rwg heritage: Robert Penner's easing equations - `quad`, `cubic`, `quart`, `quint`, `sine`, `expo`, `circ`, `back`, `elastic`, `bounce`, each with `-in` / `-out` / `-in-out` (e.g. `bounce-out`).
- **What animates** (everything else changes at once):
  - **without relayout:** `opacity`, `color`, `background-color`, `border-*-color`, `outline-color`, `scrollbar-color`, `caret-color`; `transform` (one form interpolates function-by-function, mixed forms through a 2D matrix); `box-shadow`, `border-radius`, `outline-width`, `outline-offset`; `visibility` - visible while a transition to or from `visible` runs;
  - **with relayout every frame:** `width` / `height` and `min-*` / `max-*`; `margin`, `padding`, `top` / `right` / `bottom` / `left`; `border-*-width`; `flex-grow` / `-shrink` / `-basis`, `row-gap` / `column-gap`; the inherited `font-size`, `font-weight`, `letter-spacing`, `line-height`, `text-indent`;
  - **`display` with `allow-discrete`:** on a transition to `display: none` the element stays visible and laid out until its transitions end; between two non-`none` values it flips at the midpoint.
- **Lengths** in one unit interpolate directly; px together with % goes through `calc()`.
- **`auto`** interpolates only for `width` / `height` and only with `interpolate-size: allow-keywords`: the engine measures what `auto` gives. Other keywords (`min-content`, ...) and `calc-size()` are not supported.
- **Browser rules:** a transition starts from the current value; a reversed transition shortens proportionally to the distance covered; `transition: none` mid-flight jumps to the end value; the *new* state's `transition` applies.
- **Events:** `transitionrun`, `transitionstart`, `transitionend`, `transitioncancel` (`e.propertyName`, `e.elapsedTime`).

## `@starting-style`

An element appearing - new, or leaving `display: none` - has no "before" style. With `@starting-style`, transitions run from those values (including at page load); without it, there is no transition. A top-level block and a block nested in the element's rule both work; a top-level block may contain `@media`.

Only the element whose own `display` changes from `none` receives its starting style. Descendants appearing because an ancestor becomes visible keep their previous styles.

## `@keyframes` and `animation`

- **`@keyframes`:** `from` / `to` / percentages, several comma-separated; `animation-timing-function` inside a frame sets that segment's curve.
- **`animation` and sub-properties:** `-name`, `-duration`, `-timing-function`, `-delay`, `-iteration-count` (a number or `infinite`), `-direction` (`normal`, `reverse`, `alternate`, `alternate-reverse`), `-fill-mode` (`none`, `forwards`, `backwards`, `both`), `-play-state` (`running`, `paused`).
- **Values:** the same property set as transitions. A missing `0%` or `100%` frame takes the element's own value. `var()` and `em` work in frames.
- **Lifecycle:** animations match by name - the same one keeps running, a new one starts, a removed one cancels; `display: none` stops an animation, and showing restarts it.
- **Stacking order:** style, then animations (a later one in the list wins), then transitions. A property an animation drives is left alone by transitions.
- **Events:** `animationstart`, `animationiteration`, `animationend`, `animationcancel` (`e.animationName`, `e.elapsedTime`).
- **Frames only on change:** the engine doesn't recompute style while a value isn't changing, and wakes the host exactly at the next change - in a delay, between `steps()`, on a plateau between equal keyframes, before a discrete flip. A `steps(12)` spinner costs 12 frames a second, not 60.
- **No:** `animation-composition`, `animation-timeline`, `@keyframes` inside `@media`.

## Reduced motion

The host maps the operating system's animation preference to `prefers-reduced-motion`. It affects only CSS rules that test it; it does not automatically cancel a JavaScript `animate()` call. Browser `matchMedia()` is not part of the current scripting API. See the [practical reduced-motion example](/guides/animation/#respect-reduced-motion).

## The cost model

Animating a paint-only property (color, opacity, transform) costs a repaint per frame; animating a geometry property (width, margin, font-size) costs a layout per frame. [The frame](/concepts/the-frame/) explains the pipeline; choose the property, choose the price.
