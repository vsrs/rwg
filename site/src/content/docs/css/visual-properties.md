---
title: Visual properties
description: Borders and radii, outlines, backgrounds and gradients, box shadows - what rwg paints.
---

## Borders

| Property | Values and notes |
|---|---|
| `border`, `border-top` / `-right` / `-bottom` / `-left` | shorthands |
| `border-width` / `-style` / `-color` and per-side | styles `none`, `hidden`, `solid`, `dashed`, `dotted`, `double`, `groove`, `ridge`, `inset`, `outset`. A border without a color takes the text color ([currentcolor](/css/values/#colors)) |
| `border-radius`, `border-top-left-radius`, ... | 1-4 values, any lengths and `%`, `calc()`. Corners are always **circular**: `%` resolves against the box's smaller side - `50%` on a square gives a circle, on a rectangle a "pill" (CSS would draw an ellipse there). From an elliptical `a / b` notation only `a` is used. Background, gradient, and border round each corner by its own radius; for a rounded border with differing side widths or colors, the inner edge follows CSS (radius minus the side's width) |

## Outline

`outline`, `outline-width` / `-style` / `-color` / `-offset` - a real ring outside the border that doesn't affect layout; `auto` = `solid`. This is the focus ring the UA sheet uses.

## Backgrounds

| Property | Values and notes |
|---|---|
| `background-color` | a color |
| `background` | the shorthand takes a color and a `url()` or gradient |
| `background-image` | `url(...)` - the image at natural size, tiled from the top-left, clipped to the rounding; `linear-gradient()` (an angle, `to <side>`, or `to <corner>`, with color stops) and `radial-gradient()` with shape (`circle` / `ellipse`), size (keywords, px, %), and `at` position in one or two values. **No:** `background-size` / `-position` / `-repeat` / `-clip`, `conic-gradient()`, `repeating-*` |

A host-registered CSS function is not called inside the `background` shorthand - use `background-color` for it.

## Box shadow

`box-shadow` - a real Gaussian blur with offset, blur, spread, and color. **Only the first shadow is painted, and only an outer one:** `inset` and additional shadows parse (and animate) but don't paint. The blur is rasterized as a coverage mask and cached, so repeated shadows are cheap.

## Transforms

`transform` and `transform-origin` (stored as text, read by paint and animations):

- **functions:** `translate()`, `translateX()` / `translateY()`, `scale()`, `scaleX()` / `scaleY()`, `rotate()`, `skew()`, `skewX()` / `skewY()`, `matrix()` - composed in real CSS order;
- **`transform-origin`:** lengths, `%`, `left` / `center` / `right` / `top` / `bottom`.

**No:** 3D, `%` in `translate()`, the standalone `translate` / `rotate` / `scale` properties.

## Stored but inert

`filter`, `backdrop-filter`, `clip-path`, `mask`, `object-fit`, `aspect-ratio`, `user-select`, `will-change`, `table-layout`, `resize`, `appearance`, and other unlisted properties: parsed and kept verbatim (readable from `ComputedStyle::raw_get`), but paint and layout don't use them. (A `will-change` naming a containing-block property still contains fixed boxes, and `backdrop-filter` likewise - see [position](/css/layout-properties/#block-and-positioning).)
