---
title: UA styles and compatibility
description: The built-in user-agent stylesheet, dark mode, known divergences from the standard, and the full CSS support summary.
---

## The UA stylesheet

rwg ships a small browser-style reset per platform: a shared structural base (`display` defaults, text defaults, form-control baselines) plus a platform theme (Windows 11 or macOS controls). It is written with CSS nesting, and it is ordinary CSS - inspect it in the engine sources (`rwg-css/src/ua/`), override any rule, or replace it wholesale per document with `Document::set_user_agent_css`. An app that wants another platform's look picks a theme with `Document::set_ua_theme` (the `ua-themes` feature builds in every theme).

What it gives you out of the box:

- block/inline defaults, hidden `head`/`style`/`script`/..., the `hidden` attribute;
- text defaults on `html`: `system-ui`; 16px with `line-height: 1.4` in the Windows theme, 13px with `line-height: 1.23` in the macOS theme;
- a `:focus-visible` outline (Windows: 2px with a 2px offset; macOS: 3px with no offset) for any focusable element; text fields and buttons also get a focus border;
- the control bindings ([forms and controls](/html/forms/)): `behavior:` for inputs, buttons, select, textarea, label, links, form, details, frameset;
- styled scrollbars, selection colors, dialogs, dropdowns, tooltips.

## Dark scheme

Dark mode is the page's own choice: declare `:root { color-scheme: light dark }` (or `dark`), and when the system is dark:

- `<html>` gets the [`:dark` state](/css/selectors/#state-pseudo-classes-rwg);
- the dark half of the UA sheet joins: page background and text, buttons, fields, select, checkboxes and radios, dialogs, splitters, scrollbars, selection, links, the focus ring.

A page without `color-scheme` stays light, as in browsers. Your own dark colors go in `:root:dark ...` rules or `@media (prefers-color-scheme: dark)` - with `color-scheme: light dark` declared, the two are equivalent. The window's frame follows the page's used scheme.

`color-scheme: dark` chooses a dark used scheme even with a light preference;
the media query still reads that preference, so it may not match `:dark`.

## Known divergences from the standard

Places where rwg deliberately works differently:

1. **`revert`** acts as `unset`, not a rollback to the UA value.
2. **`border-radius` corners are always circular:** `%` on a rectangle gives a "pill", not an ellipse; the `a / b` notation uses only `a`.
3. **`@supports`** doesn't evaluate its condition (the body always applies). **`@layer`** and other unknown blocks are skipped with their rules.
4. **`position: fixed`** always paints above the page, whatever its `z-index`; **`sticky`** doesn't stick inside a text line (an inline box) and honors only the nearest scrollable ancestor.
5. **`text-align: justify`** works as `start`; **`visibility: collapse`** as `hidden`.
6. **`box-shadow`:** only the first shadow paints; `inset` never paints.
7. **`:is()` / `:not()` / `:where()`** accept only compound selectors.
8. **`:focus-visible`** is not set on a mouse click, even in a text field (by design).

## Support summary

| Capability | Status |
|---|---|
| Selectors, cascade, specificity, `!important`, `inherit`/`initial`/`unset`/`all` | yes (no `:has()`; `::before`/`::after` generate boxes, `::selection` styles control selection; `revert` as `unset`) |
| Flex | yes |
| Grid | partial: tracks, `repeat()`, `fr`, line placement; no `minmax()`, areas, `auto-fill` |
| Custom properties `var()` | yes, everywhere, with inheritance and fallbacks |
| `calc()` / `min()` / `max()` / `clamp()` | yes, lengths and numbers; no `%` in painted lengths |
| Host-registered native CSS functions | yes (rwg extension) |
| Colors | hex, names, `rgb()`, `hsl()`, `hsv()` (rwg), `color-mix(in srgb)`, `currentcolor`; no `oklch()` etc. |
| Nesting | yes (nested `@container` and `@starting-style`; no nested `@media`) |
| `@media` | sizes in any units and ranges, orientation, theme, `prefers-reduced-motion`, `hover`/`pointer`, resolution |
| `@container`, `cq*` units | yes |
| Transitions, incl. `display` and `height: auto` | yes |
| `@keyframes`, `el.animate()` | yes |
| `@starting-style` | yes |
| View transitions | yes, script API |
| Backgrounds | color, `url()`, linear and radial gradients; no `background-size`/`-position`/`-repeat` |
| `transform` | 2D |
| `box-shadow` | one outer shadow |
| Overlay scrollbars | `scrollbar-gutter: overlay`, `scrollbar-reveal`, widen under the pointer |
| [External `<link>` stylesheets and `@import`](/guides/external-assets/#stylesheets-and-css-urls) | yes, via the resource pipeline (base URL needed); `@font-face` parsed, fonts not loaded |
| `@layer`, `@property`, `@scope` | no |
| RTL | `direction`, `dir`, mirrored boxes, scrolling, controls, bidi in a line; RTL editing in fields works |
| Logical properties | `margin-`/`padding-`/`inset-`/`border-` `inline`/`block` |
| `writing-mode` | no |
| `::before` / `::after` | strings and `attr()` in `content` |
| `position: sticky` / `fixed` | yes (fixed always above the page) |
| [Tables](/guides/tables/) | Enable `table` for HTML tables and CSS table display modes. The default build lays out table elements as blocks. |
| Floats, multi-column | no (use flex/grid) |

## Back

Back to the [CSS section start](/css/applying/), or the [HTML elements](/html/elements/) reference.
