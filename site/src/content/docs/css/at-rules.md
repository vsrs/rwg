---
title: At-rules and nesting
description: "@media, @container, @supports, @import, unsupported at-rules, and CSS nesting in rwg."
---

## At-rules overview

| Rule | Status |
|---|---|
| `@media` | works, below |
| `@container` | works, below |
| `@supports` | the body applies **always**: the condition is not evaluated, `not (...)` applies too |
| `@keyframes` | works: [motion](/css/motion/#keyframes-and-animation) |
| `@starting-style` | works: a top-level block and nested in a rule, `@media` inside: [motion](/css/motion/#starting-style) |
| `@import` | works: imports load through the resource pipeline and expand once, even when some are invalid |
| `@font-face` | the body is stored, fonts are **not loaded** |
| `@layer`, `@property`, `@scope`, `@page`, `@namespace`, `@function` | not supported; **rules inside them are skipped entirely** |

## `@media`

- **Types:** `all`, `screen` match; `print`, `speech`, and any unknown type don't. `only` is allowed.
- **Logic:** `not`, `and`, `or`, `(not (...))`, comma lists. Nested `@media` combine with "and".
- **Sizes:** `width`, `height`, with `min-`/`max-` and range syntax (`(width >= 600px)`, `(400px < width <= 900px)`); also `aspect-ratio` (`16/9` or a number) and `orientation`.
- **Units:** any length unit. `em`/`rem` here equal 16px (the initial font size, per the standard, not the document's); `vw`/`vh` are the window's.
- **Environment - from the host:**

  | Feature | Value from |
  |---|---|
  | `prefers-color-scheme` | `Document::set_dark_mode`; the OS theme in the window host |
  | `prefers-reduced-motion` | `Document::set_reduced_motion`; the OS "animation effects" setting in the window host |
  | `hover` / `any-hover`, `pointer` / `any-pointer` | `MediaContext::hover` / `fine_pointer`; a mouse by default (`hover`, `fine`) |
  | `resolution`, `min-`/`max-resolution` | `dppx`, `dpi`, `dpcm`, `x`; the monitor's scale |
  | `prefers-contrast`, `forced-colors` | always `no-preference` / `none` |

- **Unknown is false:** a feature, value, or unit the engine doesn't know makes the rule not apply, as the standard requires.

The host sets the whole environment with `Document::set_media(MediaContext)`.

## `@container` and container units

- **Declaring a container:** `container-type: normal | inline-size | size`, `container-name` (one name), the `container: name / type` shorthand.
- **The query:** `@container [name] (condition)` - top-level and nested in a rule. The same grammar as `@media`: `width`, `height`, `inline-size`, `block-size`, `aspect-ratio`, `orientation`, with `min-`/`max-` and range syntax, in any units. `style()` is not supported.
- **Units:** `cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax` ([values](/css/values/#lengths)).
- **The container's size** comes from the last layout, as in browsers; if it changed, the engine runs another pass by itself.

```css
.card { container-type: inline-size; }
.card .title {
  font-size: 14px;
  @container (min-width: 400px) { font-size: 18px; }
}
```

## Nesting

Nested rules expand at parse time into ordinary flat selectors.

```css
.card {
  color: #333;
  & .title { color: #111; }   /* .card .title */
  .actions { display: flex; } /* same as & .actions */
  &:hover { color: #000; }    /* .card:hover */
  & > .icon { margin: 4px; }  /* .card > .icon */
  @container (min-width: 400px) { padding: 16px; }
  @starting-style { opacity: 0; }
}
```

- Declarations and nested rules interleave in any order.
- Selector lists expand fully: `.a, .b { &:hover, &:focus {} }` yields four selectors.
- A nested rule's specificity is the parent's plus the nested selector's.
- **Inside a rule** only `@container` and `@starting-style` work; other nested at-rules (e.g. `@media`) are skipped with a diagnostic. Top-level `@media` works as usual.
- `&` inside `:is()` / `:where()` / `:not()` is not substituted: such a selector doesn't match.
