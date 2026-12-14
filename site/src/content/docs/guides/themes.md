---
title: Themes and dark mode
description: Theming in rwg - color-scheme, the dark UA sheet, custom properties, platform themes, and window materials.
---

rwg themes at three levels: the page's own colors, the built-in control look, and the window itself. Dark mode is a first-class input, not a filter - here's how to wire all three.

## The page opts in

Dark mode starts with the page saying it accepts one:

```css
:root { color-scheme: light dark; }
```

With that declaration, when the OS goes dark:

- `<html>` gets the [`:dark` state](/css/selectors/#state-pseudo-classes-rwg);
- `@media (prefers-color-scheme: dark)` starts matching (the two are equivalent once `color-scheme` is declared);
- the **dark half of the UA sheet** joins: page background and text, buttons, fields, select, checkboxes, dialogs, splitters, scrollbars, selection, links, focus ring - unstyled controls still look right;
- the window's frame follows the page's used scheme.

A page without `color-scheme` stays light, as in browsers. `Document::set_dark_mode(...)` sets the dark preference used by media queries; it does not override that opt-in. With `color-scheme: light dark`, the used scheme follows the preference; `color-scheme: dark` chooses dark regardless of it. The engine tracks the used scheme and the frame follows.

## Your colors: custom properties

The maintainable pattern is tokens, not per-rule dark variants:

```css
:root {
  --bg: #f4f5f7;  --fg: #1b1f23;  --panel: #ffffff;
}
:root:dark {
  --bg: #17191d;  --fg: #e6e8eb;  --panel: #21242a;
}
body   { background-color: var(--bg); color: var(--fg); }
.panel { background-color: var(--panel); }
```

`:root:dark .x { ... }` and `@media (prefers-color-scheme: dark) { .x { ... } }` follow the same preference with `color-scheme: light dark`. They can differ with a forced `color-scheme: dark` or `light`: media queries still read the preference. `light-dark()` is not supported; the two-block pattern above is the way.

## The control look: UA themes

The built-in controls follow the platform's theme (Windows 11 or macOS). With the `ua-themes` feature an app can pick the *other* platform's look per document (`Document::set_ua_theme`) - a Windows-styled settings dialog inside a macOS app, say. The UA sheet is replaceable wholesale per document (`set_user_agent_css`), and app sheets (`rwg::add_css`) sit between it and the page's own styles.

System colors follow the OS (`Document::set_system_colors` lets a host supply them), and `prefers-contrast` / `forced-colors` currently report `no-preference` / `none`.

## The window itself

The title bar and materials are part of theming: `type="system"` title strips follow the document's effective scheme live, `system-light` / `system-dark` force a frame theme, and window materials (Mica, acrylic, macOS materials) sit behind it all - see [window title and chrome](/html/window-chrome/). Dim your chrome with `body:window-inactive`.

## Checklist

1. `:root { color-scheme: light dark; }` in the base sheet.
2. Colors as custom properties, with a `:root:dark` block.
3. No hard-coded control colors - let the UA sheet do its job.
4. Test with the OS dark setting *and* with `set_dark_mode` overrides.
