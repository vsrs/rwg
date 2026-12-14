---
title: Media and container queries
description: Adapt to the window, a named container, system theme and motion preferences using rwg's supported query grammar.
---

Use `@media` for the window environment and `@container` for the available space in a reusable region. They can change the same CSS properties, but measure different boxes.

## Window breakpoints

```css
.workspace { display: flex; gap: 16px; }
.sidebar { width: 240px; flex-shrink: 0; }

@media (max-width: 700px) {
  .workspace { flex-direction: column; }
  .sidebar { width: auto; }
}
```

Supported conditions include colon/min/max forms, comparisons such as `(width >= 700px)`, ranges such as `(400px < width <= 900px)`, comma alternatives, `not`, `only`, `and`, and `or`. Keep expressions simple: the implementation is not a complete arbitrary boolean-expression parser. Put `@media` at stylesheet top level.

| Feature | Current source |
| --- | --- |
| `width`, `height`, `inline-size`, `block-size` | Window/document viewport; inline equals width, block equals height in the current writing model. |
| `orientation`, `aspect-ratio` | The queried dimensions. Ratios accept forms such as `16/9`. |
| `resolution` | Host media context; `dppx`, `dpi`, `dpcm`, `x`. |
| `prefers-color-scheme` | Host theme; Windows tracks app-theme settings unless title mode forces a theme. |
| `prefers-reduced-motion` | Host setting; the operating system's animation preference. |
| `hover`, `any-hover`, `pointer`, `any-pointer` | Host capability model, not a live browser inventory of input devices. |
| `prefers-contrast`, `forced-colors` | Fixed defaults `no-preference` and `none`; no system high-contrast integration. |

Unknown features and unsupported values do not match. Relative `em` and `rem` query thresholds use the initial 16px font size, not the queried element's font size. Physical scaling is handled through the host's logical layout units.

## Query a region

```html
<style>
  .settings-pane { container-type: inline-size; container-name: settings; }
  .fields { display: grid; grid-template-columns: 120px 1fr; gap: 12px; }
  @container settings (max-width: 420px) {
    .fields { grid-template-columns: 1fr; }
  }
</style>
<section class="settings-pane">
  <div class="fields">
    <label for="name">Name</label><input id="name">
  </div>
</section>
```

Set `container-type: inline-size` for a width-driven region, or `size` when querying both dimensions. `container-name` chooses an explicit name; the shorthand `container: settings / inline-size` is also supported. Give the container a size through its surrounding layout. A descendant responds to an eligible ancestor; it does not query itself to choose its own size. rwg currently also permits height queries on an inline-size container.

Named queries select an eligible ancestor with that name. Keep names specific when nesting containers. Size/axis conditions, orientation and aspect ratio are available; `style()` queries are not supported.

## Container-relative lengths

```css
.settings-pane { container: settings / inline-size; }
.fields { padding: clamp(8px, 3cqw, 24px); }
```

`cqw`/`cqh` are one percent of container width/height; `cqi`/`cqb` use the corresponding inline/block dimensions; `cqmin`/`cqmax` choose the smaller/larger dimension. In rwg, without an eligible container these units resolve to zero, so provide a meaningful minimum when needed. Do not assume the browser fallback to small viewport units.

## Nest selectors deliberately

```css
.card {
  padding: 12px;
  &.selected { border-color: #2563eb; }
  .caption { font-size: 13px; }
  @container settings (max-width: 420px) {
    padding: 8px;
  }
}
```

Native CSS nesting expands to ordinary selectors. Nested `@container` and `@starting-style` work; keep `@media` top-level. `@supports` is not a feature test: its body currently applies without evaluating the condition. `@layer`, `@scope`, and `@property` blocks are skipped, so do not hide required fallback styles inside them.

Check both sides of each breakpoint, resize after content changes, and test nested containers independently. See [Flexbox layout](/guides/flexbox/), [Grid layout](/guides/grid/) and [Themes](/guides/themes/).
