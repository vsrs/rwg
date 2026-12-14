---
title: Scripting
description: JavaScript in rwg - the embedded QuickJS runtime, the DOM API, timers, native JSX, and reusable components.
---

With the default `script` feature, a document can create its own **QuickJS-ng** runtime when scripting is first needed. A plain document does not eagerly allocate a VM just because the feature is compiled in. JavaScript in rwg is for UI glue: reading inputs, reacting to events, updating the DOM, managing component state. This section tours what is available - and what is intentionally not.

## Running scripts

Classic scripts run in document order: inline `<script>` blocks and [external `<script src="...">` files](/guides/external-assets/#scripts-and-modules). Static [ES modules](/script/modules/) use `<script type="module">`, with background dependency loading, imports/exports, and native JSX. Each `load_html()` starts a fresh JavaScript environment; Rust services registered with the engine remain available.

`console.log` / `info` / `warn` / `error` emit **diagnostics** into the host's diagnostics sink (source `script.console`), the same channel the engine itself uses for warnings. The default sink prints to stderr - keep a terminal open while developing - and `rwg::set_diagnostics(sink)` routes everything into your application's own logging instead.

## The DOM API

The scriptable surface follows the web API names you know:

```js
const el  = document.querySelector("#save");       // and querySelectorAll
const kid = document.createElement("div");
el.appendChild(kid);
kid.textContent = "Saved";                          // plain text
el.innerHTML = "<b>rich</b>";                       // parsed HTML
el.setAttribute("data-state", "ok");
el.classList.add("done");
el.remove();
```

Elements support `textContent`, `innerHTML`, `get/set/hasAttribute`, `classList` / `className`, tree mutation (`appendChild`, `remove`), events (`addEventListener`, `on`, `once`), and form state (`value`, `checked`, `disabled`). `document.body`, `document.title`, and `querySelector(All)` on both `document` and elements work as expected. Methods a control's behavior exposes are callable directly on the element. The full surface: [DOM API](/script/dom-api/).

Timers ride the engine's animation clock: `setTimeout`, `setInterval`, and `requestAnimationFrame` (whose callback receives the frame time). Details: [timers and async](/script/dom-api/#timers-and-async).

## Components

For anything beyond a page of glue, rwg has a built-in component model: a component is a JavaScript class extending `Element`, with a `render()` method and local state.

```jsx
class Counter extends Element {
  n = 0;
  ["on click"]() {
    this.componentUpdate({ n: this.n + 1 });
  }
  render() {
    return <span>{"clicked " + this.n + (this.n === 1 ? " time" : " times")}</span>;
  }
}
```

Key facts:

- **JSX is parsed by the engine itself.** rwg's QuickJS build understands JSX natively - no Babel, no build step, no bundler. A `<script>` block or file just contains JSX: [JSX reference](/script/jsx/). The QuickJS build is rwg's own: [modified upstream crates](/getting-started/installation/#modified-upstream-crates).
- **Components are tag-resolved.** Defining `class Counter extends Element` makes `<counter>` a usable tag in your markup (an optional `ns=` attribute resolves naming collisions). Unknown tags wait until a matching class appears.
- **Event handlers are declarative methods - the preferred style.** A method named `"on <event>"` is auto-subscribed on the component; add `at <selector>` for delegation: `["on click at .chip"](evt, chip)` fires only for clicks inside a matching descendant, the matched element passed as the second argument. The manual alternative, `this.on("click", fn)` in `attached()`, still has its uses - a dynamic event type or selector, a one-off subscription - and the host element survives every re-render, so one manual subscription is enough.
- **Two update routes.** Local state goes through `componentUpdate(data)`: assign fields that differ by `Object.is`, then request one microtask render if anything changed. `componentUpdate()` without data explicitly requests render. Parent inputs arrive through the parent's patch - `this(props, kids)`, then `render()` - while preserving local fields: [components](/script/components/).
- **Re-rendering is keyed.** `render()` runs again and the engine patches the existing DOM - lists reconcile by `key`, so nodes (and their state, focus, scroll positions) survive.
- **Components have a lifecycle.** `attached()` / `detached()` bracket the component's life in the document; attributes on the host tag are readable inputs (`this.getAttribute("name")`).
- **A component is a behavior.** Internally, script components attach through the same mechanism as native controls, so they compose with everything in [events and behaviors](/concepts/events-and-behaviors/).

The [components reference](/script/components/) describes the API; [component lifetime and updates](/script/components/lifecycle/) walks through Counter/Panel examples, both update routes, identity, and cleanup.

## Building without JavaScript

The `script` feature is on by default, but it is a feature like any other: build with `default-features = false` and leave it out, and the engine runs your UI with **no script runtime at all** - roughly 1 MB smaller, and one less language to audit for a fixed-function tool.

A no-JS application keeps the following capabilities when their independent feature switches remain enabled:

- the whole styling and layout pipeline, including transitions and `@keyframes`;
- every native control - the behaviors in [events and behaviors](/concepts/events-and-behaviors/) are Rust, not script;
- interactivity, driven from Rust: `doc.on(node, EventKind::Click, |ctx, ev| ...)` listeners, behavior methods, and DOM updates through `Document::set_text` / `set_attribute`;
- native [CSS functions](/concepts/styling/#native-css-functions) for design tokens and computed values.

What it gives up: `<script>` blocks are ignored, and with them components, JSX, script timers, and `el.animate()`. Logic a page would have scripted moves into the Rust host, next to the window setup.

`site/examples/native` is a complete no-JS application: a window whose button is wired to a Rust listener and whose spacing scale is a Rust CSS function.

## When to leave JavaScript

JavaScript is the right tool for: event handlers, DOM updates, validation, animation triggers, component state. Reach for Rust instead when you need: files, network, OS APIs, heavy computation, or anything that must be tested without a document. The boundary is one function call - [the Rust bridge](/concepts/rust-bridge/).

The no-JS build has its own audience: embedded systems and other targets with hard memory budgets, where dropping the script runtime removes about a megabyte of binary and the whole JS heap. That this build loses no controls is by design - **every built-in rwg control is a native behavior written in Rust**, not a script. The UI stack (controls, layout, styling, animation) never depended on JavaScript; the `script` feature only adds the language on top.

The trade is real, though. For ordinary desktop development - and especially for a GUI that changes shape at runtime - JavaScript is significantly simpler: a JSX component, a dynamic list, a quick edit-run iteration are all less code and less ceremony than the same in Rust. A pragmatic rule: build the dynamic interface in JS, and move the parts that measurements or constraints point at into Rust. The engine doesn't make you choose once for the whole app.
