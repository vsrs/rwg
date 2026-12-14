---
title: Add motion to an interface
description: Choose transitions, keyframes, script animations, or view transitions and respect reduced-motion preferences.
---

Choose the mechanism by what causes the change:

- use a CSS transition when an element moves between two states;
- use `@keyframes` for an authored sequence or repeating indicator;
- use `element.animate()` when JavaScript must own and control one animation;
- use `startViewTransition()` when arbitrary content or layout changes between two snapshots.

The exact property lists, timing grammar and API limits are in the [Motion reference](/css/motion/).

## Animate a state change

Keep the element and change its state. CSS carries an interrupted transition forward from the value currently on screen.

```css
.card {
  background-color: #ffffff;
  transform: translateY(0px);
  transition: background-color 160ms ease, transform 160ms ease-out;

  &:hover {
    background-color: #eff6ff;
    transform: translateY(-3px);
  }
}

.panel {
  opacity: 0;
  transform: translateY(6px);
  transition: opacity 180ms ease-out, transform 180ms ease-out;

  &.expanded {
    opacity: 1;
    transform: translateY(0px);
  }
}
```

```js
const panel = document.querySelector("#panel");
document.querySelector("#toggle").on("click", () => {
  panel.classList.toggle("expanded");
});
```

Opacity makes an element transparent but does not remove its layout space or stop pointer interaction. Use the appropriate state, such as `display` or `pointer-events`, when those behaviors must change too.

A transition can finish, be interrupted, or never start. If you listen for `transitionend`, filter the property and do not make essential application progress depend only on that event:

```js
panel.on("transitionend", event => {
  if (event.propertyName === "opacity") console.log("Panel transition finished");
});
```

## Animate appearance and removal

An element inserted into the document or returning from `display: none` has no previous visible style. Give it a starting style for its entrance, and allow the discrete `display` transition to keep it laid out while it leaves:

```css
.notice {
  display: none;
  opacity: 0;
  transform: translateY(-6px);
  transition: opacity 180ms ease-out,
              transform 180ms ease-out,
              display 180ms allow-discrete;

  &.open {
    display: block;
    opacity: 1;
    transform: translateY(0px);

    @starting-style {
      opacity: 0;
      transform: translateY(6px);
    }
  }
}
```

Toggling `open` now animates both directions. Without `allow-discrete`, `display: none` would apply immediately on exit and cancel the visible transition.

## Animate an automatic size

`auto` can be measured for a width or height transition when `interpolate-size` opts in:

```css
:root { interpolate-size: allow-keywords; }

.details {
  height: 0;
  overflow: hidden;
  transition: height 240ms ease-in-out;

  &.open { height: auto; }
}
```

This performs layout on every changing frame. Prefer a transform when the effect can move or scale pixels without changing surrounding layout.

## Define a repeating sequence

```css
@keyframes pulse {
  from { opacity: 1; }
  to { opacity: 0.35; }
}

.activity-dot {
  &.busy {
    animation: pulse 700ms ease-in-out infinite alternate;
  }

  &.paused {
    animation-play-state: paused;
  }
}
```

Remove the `busy` class, or apply `animation: none`, when the work finishes. A CSS animation is not returned as a script `Animation`, so `element.getAnimations()` cannot cancel it. A finite sequence emits `animationend`; an infinite one has no natural end.

## Control an animation from JavaScript

Use `element.animate()` for a one-off effect whose instance JavaScript needs to pause, finish or cancel:

```js
const notice = document.querySelector("#notice");
const motion = notice.animate(
  [
    { opacity: 0, transform: "translateY(8px)" },
    { opacity: 1, transform: "translateY(0px)" }
  ],
  { duration: 180, easing: "ease-out", fill: "forwards" }
);

motion.onfinish = () => console.log("Notice is visible");
// Available controls: motion.pause(), motion.play(), motion.finish(), motion.cancel().
```

For a component-owned animation, keep the handle and call `cancel()` from `detached()`. The focused Web Animations subset and its cancellation semantics are documented in [DOM API](/script/dom-api/#script-animations).

## Animate a content replacement

A view transition snapshots an element, runs any synchronous update, then animates from the old drawing commands to the new ones:

```js
const deck = document.querySelector("#deck");
let card = 1;

document.querySelector("#next").on("click", () => {
  deck.startViewTransition(() => {
    card += 1;
    deck.textContent = `Card ${card}`;
  }, { effect: "slide-left", duration: 250, ease: "ease-out" });
});
```

Use `document.startViewTransition()` instead when the update changes the whole page. These methods return whether the transition started; their update callback runs either way.

## Respect reduced motion

```css
@media (prefers-reduced-motion: reduce) {
  .card, .panel, .notice, .details { transition: none; }
  .activity-dot { animation: none; }
}
```

The host supplies the operating system's preference to CSS. This rule does not cancel animations created by `element.animate()`. For optional script-driven effects, provide an application setting or take a nonanimated path in your own logic.

## Keep the cost intentional

Opacity, colors and transforms repaint while changing. Width, height, spacing and font geometry perform layout on every changing frame. rwg does not promise a browser-style compositor or GPU-only path, so prefer small paint-only effects and verify the actual interface at its busiest state.

Run `cargo run -p rwg-example-anim` from the repository root to explore the native animation gallery. The engine's scheduling and sleep behavior are described in [The frame](/concepts/the-frame/).
