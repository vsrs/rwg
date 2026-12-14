---
title: Values and units
description: Lengths and container units, calc()/min()/max()/clamp(), custom properties, colors, and native CSS functions.
---

## Lengths

- **Absolute:** `px` and `dip` - the same thing, a device-independent pixel (1/96 inch; physical pixels are DIP times the monitor's scale). Also `pt`, `pc`, `in`, `cm`, `mm`, `q`, converted to DIP immediately.
- **Relative:** `em`, `rem` (the root element's font size; inside the `<html>` element's own declarations it is the initial 16px), `%`, `vw`, `vh`, `vmin`, `vmax`.
- **Container units:** `cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax` - resolved against the nearest query container (an ancestor with `container-type`), as of the last layout. See [`@container`](/css/at-rules/#container-and-container-units).
- **Not supported:** `ex`, `ch`, `lh`, `vb`/`vi`, `svh`/`lvh`/`dvh`.

An unknown unit invalidates the declaration (it does not fall back to `px`). A bare number is allowed only for `0`.

**Sizing keywords:** `auto` where allowed; `none` for `max-width`/`max-height` (no limit). `min-content`, `max-content`, `fit-content` work for `width`, `min-width`, `max-width`: the longest word, the unwrapped line, or the unwrapped line capped to the available space (container width minus `margin`) and floored at the longest word; an author's `max-width` still applies on top. On heights these keywords act as `auto`. **No:** the `fit-content(<length>)` function.

## Other value types

- **Angles:** `deg`, `rad`, `grad`, `turn` in `transform`; `deg`, `turn`, and `to <side>` in gradients.
- **Time:** `s`, `ms`.
- **Resolution:** `dppx`, `dpi`, `dpcm` (in `@media` only).
- **Fractions:** `fr` - in grid tracks only.
- **Numbers and percentages:** `opacity: 50%` = `0.5`.

## Math functions

`calc()`, `min()`, `max()`, `clamp()` work in lengths and numbers (`opacity`, `z-index`, `flex-grow`, `line-height`, ...). How they evaluate:

- a single-unit expression folds at parse time: `calc(100% / 4)` becomes `25%`;
- a mix of absolute and relative units evaluates in the cascade: `calc(1em + 2px)`, `max(10px, 2em)`;
- percentages mixed with other units finish in layout, against the container: `calc(100% - 2rem)`, `min(100%, 600px)`, `clamp(10em, 50%, 800px)`.

**No:** percentage expressions in painted lengths (except `border-radius`); percentages beyond +/-327.67% inside a linear `calc()`; `round()`, `mod()`, trigonometry, `calc-size()`.

## Custom properties

- `--name: value` inherits.
- `var(--name, fallback)` works in **every** property, including shorthands and function arguments (`color-mix()`, `calc()`); variable chains work.
- `:root { --x: ... }` applies page-wide: `<html>` is styled and `<body>` inherits from it.
- **No variable and no fallback** (or a cycle): the declaration is dropped with a `css.cascade` diagnostic.
- **Built-in variables (rwg):** `--rwg-check-size` (13px in the Windows theme, 14px in the macOS theme) sizes checkboxes and radios in both forms; `--rwg-check-gap` (default 6px) is the indicator-to-caption distance for `button[type=checkbox|radio]`.

```css
:root { --accent: #2675d9; --rwg-check-size: 16px; }
.button { background-color: var(--accent, #555); }
```

## Colors

- **Named:** all 148 standard CSS color names, plus `transparent`.
- **Hex:** `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`.
- **`rgb()` / `rgba()`:** comma form and modern `rgb(10 20 30 / 50%)`, with percentages.
- **`hsl()` / `hsla()`:** comma and space forms, `/ alpha`; the hue is a number or an angle (`deg`, `rad`, `grad`, `turn`).
- **`hsv()` / `hsva()` (rwg extension):** the HSV model of color-picker palettes, same syntax.
- **`color-mix(in srgb, A [p%], B [p%])`** (CSS Color 5): only the `srgb` space; premultiplied-alpha mixing per the standard (`color-mix(in srgb, X 15%, transparent)` is `X` at 15% opacity); inside, named colors, hex, nested `rgb()`/`hsl()`/`hsv()` (comma form only), and `var()`.
- **`currentcolor`** - in `color` (the parent's color), `background-color`, `border-color` and per-side, `outline-color`, and the `border*`/`outline` shorthands. A border or outline without a color takes the text color and follows it through a `color` animation; a shorthand without a color resets to `currentcolor`. Not yet inside `color-mix()` or `box-shadow`.
- **No:** `lab()`, `lch()`, `oklab()`, `oklch()`, `color()`; relative `rgb(from ...)`; `light-dark()`.

Transitions and animations mix colors in premultiplied sRGB, so a transition to `transparent` doesn't go grey.

## Native CSS functions

CSS functions are evaluated natively as typed values. The context-aware math evaluator handles `calc()` and mixed-unit expressions; the standard function registry contains `min`, `max`, `clamp` and the functions used for nested color evaluation. An application can extend that registry in Rust: `rwg::register_css_function("app-gap", Gap)` for every document on the UI thread, or `Document::register_css_function` for one.

A registered function works in typed properties of a sheet or `style=""` and composes with the built-ins: `padding: app-gap()`, `width: calc(100% - app-gap())`, `width: max(app-gap(), 10px)`, `color: app-brand()`.

- **Sizes:** in `width`, `height`, their `min-`/`max-`, and `size`, a function may return not only a length but a keyword as a string - `"fit-content"`, `"min-content"`, `"max-content"`, `"auto"`. In `size` it may return both axes at once - a two-value array.
- **Exception:** inside the `background` shorthand a host-registered function is not called - use `background-color`.
- **Built-in registry functions:** `min`, `max`, `clamp`, `color-mix`, `rgb`/`rgba`, `hsl`/`hsla`, `hsv`/`hsva`. Some top-level property grammars use specialized parsers for the same author-facing functions.
- **The registry is per `Document`** (with the host's shared one behind it); a function runs on the UI thread and may hold `Rc` state from the application.
- **Names** are case-insensitive; colliding with a registered or built-in name is an error. Prefer an app prefix (`app-`).
- **After changing captured state** a function depends on, trigger a related restyle. Registration invalidates styles, but later changes to the captured value do not.
- **A color function with its own syntax** implements `evaluate_color_source`: `source.text()` is the argument text after `var()` substitution (e.g. `60% 30 20 / 50%` for `app-color(60% 30 20 / 50%)`), both as a property value and nested (`color-mix(in srgb, app-color(... / 50%), white)`). `None` defers to `evaluate`; `Some(Err(..))` rejects the value.
- **Errors** from registered functions in color and length land in the document's diagnostics as a `css.functions` warning.

The [Native CSS functions](/guides/css-functions/) guide implements a complete spacing function and explains the evaluator and registration scopes. Its runnable version is `site/examples/native`.
