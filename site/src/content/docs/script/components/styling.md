---
title: Styling components
description: Give components a stable CSS contract with host selectors, named classes, and custom properties.
---

An rwg component participates in the same document and CSS cascade as surrounding markup. Style the host tag, give its internal elements clear class names, and expose a small set of custom properties for the application to override.

## Start with the host element

```html
<style>
  :root {
    --note-accent: #2563eb;
  }

  note-card {
    display: block;
    padding: 16px;
    border: 1px solid #d7dde5;
    border-radius: 10px;
    background-color: #ffffff;
  }

  note-card > .note-card__title {
    margin: 0 0 8px;
    font-size: 18px;
    color: var(--note-accent);
  }

  note-card.compact {
    padding: 8px;
  }
</style>

<note-card class="compact" title="Release notes"></note-card>
```

The example assumes the component creates a direct child with class `note-card__title`. Unknown custom tags should receive an explicit `display` value so their layout does not depend on an inline default.

Prefix internal classes consistently. A broad selector such as `.title` can accidentally change another component when everything shares one document. There is no automatic Shadow DOM style boundary here.

## Make visual states explicit

Use a class for an application-level state that changes appearance:

```css
note-card.selected {
  border-color: var(--note-accent);
  background-color: #eff6ff;
}
```

```js
const card = document.querySelector("note-card");
card.classList.add("selected");
// Later:
card.classList.remove("selected");
```

`classList.toggle` accepts a class name. To set a known boolean state, use an explicit add/remove branch instead of relying on the browser's optional second `toggle` argument.

For interactive states already managed by the engine, use selectors such as `:hover`, `:active`, `:focus-visible`, and `:disabled` rather than duplicating those states in JavaScript.

## Let the caller choose the theme

```css
.sidebar {
  --note-accent: #0f766e;
}

.sidebar note-card {
  background-color: #f0fdfa;
}
```

Custom properties follow normal inheritance. Exposing a few meaningful properties is easier to maintain than requiring every caller to know the component's entire internal tree.

For a visual state shared by several elements, change a class or attribute and let CSS apply it. For an individual value, use `element.style.setProperty("color", "navy")`. [getComputedStyle](/script/dom-api/#focus-and-style) reads the result of the last restyle. It does not force a frame.

Continue with the [Components overview](/script/components/), the [CSS section](/css/applying/), and [component lifecycle](/script/components/lifecycle/).
