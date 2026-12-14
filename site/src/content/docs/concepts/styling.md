---
title: Styling and the cascade
description: Where styles come from in rwg - origins, specificity, inheritance, custom properties, selectors, states, media and container queries, and dark mode.
---

Every element's final style is the product of the **cascade**: several sources of rules, merged by well-defined rules. rwg implements the mainstream cascade - if you know CSS, you know most of this - with a few engine-specific sources and features worth knowing precisely. This section is the mental model; the exact grammar lives in the [CSS reference](/css/applying/).

## Where styles come from

In the order they join the cascade ([details](/css/applying/#sources)):

1. **The user-agent stylesheet.** rwg ships a UA sheet per platform (Windows, macOS), so basic controls and elements have sensible defaults before you write a line. It is an ordinary stylesheet; your rules beat it by origin. See [UA styles](/css/compatibility/).
2. **Application sheets**, added once for the whole app with `rwg::add_css(...)` - they come *before* every page's own styles, so a page can override the app's baseline.
3. **The page's styles**: `<style>` blocks, external `<link>` sheets, and CSS `@import`s, in document order.
4. **Inline `style="..."` attributes**, which outrank sheet rules at the same importance.

`!important` declarations outrank normal ones and reverse the priority of stylesheet origins; inline important declarations are strongest in rwg. Within each priority level, ties are broken by **specificity**, then by **source order**.

## Inheritance and custom properties

Inherited properties (`color`, `font-*`, `text-align`, ...) flow from parent to child unless set explicitly ([the full list](/css/applying/#inheritance)). **Custom properties** (`--brand: #b3541e;` read with `var(--brand)`) are supported in every property, including fallback values: `var(--gap, 8px)` ([details](/css/values/#custom-properties)). Custom properties inherit, which makes them the right tool for theming (below).

## Selectors

The selector engine covers the everyday set ([the full reference](/css/selectors/)):

- Type, class, ID, and attribute selectors (`[type="checkbox"]`, `[href^="https"]`).
- Combinators: descendant, child (`>`), adjacent and general siblings (`+`, `~`).
- Structural pseudo-classes: `:first-child`, `:last-child`, `:nth-child(An+B)`, and friends.
- Logical pseudo-classes: `:is()`, `:where()`, `:not()`.
- **State pseudo-classes**: `:hover`, `:active`, `:focus`, `:checked`, `:disabled`, and `:root`.
- The pseudo-elements `::before` and `::after`, with `content`.

State selectors deserve a note: `:hover`/`:active`/`:focus` are driven by the engine's input pipeline and cause **staged** restyles - hovering a button restyles the affected subtree, not the document. You can also define **custom states** from Rust or behaviors ([named states](/css/selectors/#named-states)) for control-specific styling.

## Media and container queries

`@media` supports the desktop-relevant features: `screen`/`all`, `(min-width:)`/`(max-width:)`, and `(prefers-color-scheme: dark/light)` ([the full grammar](/css/at-rules/#media)). `@container` queries (with `container-type` on the container) let a component respond to its own size rather than the window's - the right tool for reusable components and resizable split panes. The matching `cqw`/`cqh`/... length units are covered with the others: [coordinates and units](/concepts/layout/#coordinates-and-units).

## Dark mode

Dark mode is a first-class input, not a hack ([UA styles and dark scheme](/css/compatibility/#dark-scheme)):

- The page sees `prefers-color-scheme` and can style both schemes.
- `set_dark_mode` changes a document's dark preference for media queries; it does not override the root's `color-scheme` opt-in. The engine tracks the resulting used scheme (`dark_scheme()`) - the window frame follows it.
- The UA sheet has per-scheme system colors, so unstyled controls still look right.

## Motion

Transitions (`transition: ...`) and `@keyframes` animations are supported and integrate with the frame pipeline: animating a paint-only property (color, opacity) costs a repaint; animating a geometry property costs a layout ([what animates, and at what price](/css/motion/)). Running animations expose `transition*`/`animation*` events, and `el.animate()` / `getAnimations()` give script control. View-transition-style effects exist as `Document::start_view_transition`. [The frame](/concepts/the-frame/) explains the pipeline behind the cost model.

## The `behavior:` property

One declaration is unique to rwg: [`behavior: <name>`](/css/interaction/#the-behavior-property) attaches a **native controller** to an element, turning it into a working control - that is how `<input>` becomes editable. It is a CSS property so controls are styled and attached in one place, but it is covered with events: [events and behaviors](/concepts/events-and-behaviors/).

## Native CSS functions

CSS values are evaluated by native code. Standard math and color functions return typed lengths, numbers and colors, and an application can add its own functions to the same value pipeline from Rust:

```css
.card {
  padding: app-spacing(2) app-spacing(4);
  color: color-mix(in srgb, app-brand(), white 20%);
}
```

This is useful for application design tokens and values derived from native state. The practical [Native CSS functions](/guides/css-functions/) guide implements a complete function and explains registration scopes, evaluation and invalidation. [Values and units](/css/values/#native-css-functions) is the compact reference for supported contexts and limitations.

## Performance notes

- The cascade **interns and shares** computed styles. Siblings with identical styles can share one allocation. A local change can limit recalculation to a subtree. A stylesheet or viewport change can require a full restyle.
- Invalidation is conservative and staged: changing a class marks the smallest subtree that could be affected (a parent, for sibling selectors).
- You don't manage any of this - but it is why "set a class on the container" scales better than "set a style on every row".
