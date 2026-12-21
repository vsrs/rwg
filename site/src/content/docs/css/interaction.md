---
title: Interaction and scrolling
description: "Caret styling, cursors, the behavior: property, app-region, and the scrollbar/scroll property surface."
---

## Caret

| Property | Values and notes |
|---|---|
| `caret-color` | `auto` (default) and `currentcolor` - the element's text color; otherwise a color. Inherited, animatable |
| `caret-shape` | `auto` - a bar, and in overwrite mode (`:overwrite`) a block; `bar`, `block` (painted over the next character, opaque; the character under it uses `caret-foreground`), `underscore` (2px below it). A block and an underscore take the next character's width, a space's at end of line. Inherited. During IME input the caret is always a bar. The `caret` shorthand is not supported |
| `caret-foreground` (rwg) | the color of the character under a block caret, terminal-style: the block paints over it, the character repaints inside in this color. `auto` (default) - the field's `background-color`, or black/white for contrast if the background is transparent. `<color>` for your own; `currentcolor` not accepted. A translucent caret blends the character's color proportionally, so a `@keyframes`-faded block restores it exactly. Inherited |
| `caret-animation` | `auto` - the caret blinks; `manual` - always on (animate it yourself, e.g. `caret-color` in `@keyframes`). With `manual`, any field activity (key, click, input) restarts from 0% the element's animations that touch `caret-color` - the caret never dies mid-typing; other animations run on. Inherited |
| `caret-blink-time` (rwg) | `auto` (default) - the OS setting; `<time>` - on for that long, then off for the same; `0s` - no blink. After a keypress the caret stays on for a full interval. Inherited |

See [Carets and selections](/guides/carets-and-selections/) for examples shared by single-line inputs and textareas.

## Interaction

| Property | Values and notes |
|---|---|
| `tab-key` (rwg) | `focus` (default) - Tab in a `textarea` moves focus, as in browsers; `insert` - as in a code editor: Tab inserts a tab, with a multi-line selection indents the lines; Shift+Tab outdents (a tab or up to `tab-size` spaces); `spaces` - the same with spaces: Tab pads to the next tab stop, an indent is `tab-size` spaces; focus then moves with Ctrl+Tab, if the application hasn't taken it. Inherited |
| `cursor` | `default`, `auto`, `pointer`, `text`, `vertical-text`, `wait`, `progress`, `help`, `crosshair`, `cell`, `move`, `grab`, `grabbing`, `all-scroll`, `not-allowed`, `no-drop`, `*-resize`, `none`. Anything else is a plain arrow. `url()` cursors are not supported |

## The `behavior:` property

An rwg extension: `behavior: <name>...` attaches native controllers to the element, `none` clears the list. Built-in names: `edit`, `checkbox`, `radio`, `select`, `button`, `label`, `hyperlink`, `textarea` (with its feature), `form`, `dialog`, `details`, `frameset`, `split-button`, `progress`, `progress-indeterminate`, `meter`; `log-view` comes from `rwg-logview`. Register your own with `rwg::register_behavior` / `Document::register_behavior`. This is how an element becomes a control by CSS alone - the concept is covered in [events and behaviors](/concepts/events-and-behaviors/), the resulting controls in [forms and controls](/html/forms/).

## `app-region`

An rwg extension for custom title bars: `drag` (move the window), `minimize` / `maximize` / `close` (system caption buttons - `maximize` also gets Windows 11 snap layouts), `none`. Covered in [window title and chrome](/html/window-chrome/).

## Scrolling and scrollbars

| Property | Values and notes |
|---|---|
| `scroll-behavior` | `auto`, `smooth`: scripted, keyboard, and anchor scrolling animates over 250ms |
| `scrollbar-width` | `auto` (6px), `thin` (4px), `none`, a length. The initial bar is 12px |
| `scrollbar-color` | `<thumb> [<track>]` |
| `scrollbar-drag` (rwg) | `live` (default) or `deferred`. On virtual tables and trees with more than 256 records, `deferred` updates the content after a 120 ms pause or on release. Set it on the scroll container. It does not inherit. |
| `scrollbar-gutter` | `auto`, `stable`, `stable both-edges`; plus rwg's `predict` (the first layout reserves the bar's space at once, saving a layout pass) and `overlay` (the bar floats over content, taking no space) |
| `scrollbar-reveal` (rwg) | when an overlay bar shows (inherited): `edge` (default: on scroll and on hovering its strip), `hover` (on any movement over the area, Windows 11 style), `scroll` (only while scrolling, macOS style), `always` |
| `scrollbar-margin` (rwg) | `<edges> [<inward> [<outward>]]` - the bar's offsets; `auto` at the edges follows the border's rounding |
| `scrollbar-thumb-margin` (rwg) | `<along> [<across>]` - the thumb's inset within the track |

Overlay bar behavior: they appear on scroll, hold for 1s, and fade over 0.3s; the thumb is thin until the pointer is over it, then widens over 150ms (Windows 11 style).

The mouse wheel scrolls smoothly, 150ms per notch, notches accumulating; horizontal tilt and touchpad gestures scroll sideways, as does Shift+wheel. Touchpad steps apply immediately. With the OS "animation effects" off, the wheel scrolls instantly. `scroll` and `scrollend` events: [events](/script/events/#animation-and-scrolling).

`scroll-margin` (on the target) and `scroll-padding` (on the container) apply when scrolling brings an element into view: Tab, anchor, `scrollIntoView`. The two add up. Values are in px, like `margin` (1-4 values or `-top` etc.); `%` is not supported. `scroll-padding: auto` on the page equals `<body>`'s `padding`.

**No:** `scroll-snap-*`, `overscroll-behavior`.
