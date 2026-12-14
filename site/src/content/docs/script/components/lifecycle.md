---
title: Component lifecycle and cleanup
description: Mount, update, detach, and failure handling for rwg script components.
---

A stateful component owns one host element for its entire lifetime. The engine creates the instance when the host mounts, reuses it when the parent re-renders, and destroys it when the host leaves the tree. Lifecycle hooks let you respond to those transitions.

## First mount

When the host mounts, the optional hooks run in this order:

1. `constructor(nodeId)`, including class field initializers;
2. `this(props, kids)` for parent inputs;
3. `attached()`;
4. declarative event-handler subscription;
5. `render()` and a patch of its result into the host.

The base `Element` constructor receives the node identity; you generally do not need to replace it. Initialize persistent local state in class fields, not unconditionally in `this()`, because `this()` runs again on every matching parent patch.

```jsx
class WorldClock extends Element {
  timer = null;
  offset = 0;

  this(props) {
    this.offset = props.offset || 0;
  }

  attached() {
    this.update();
    this.timer = setInterval(() => this.update(), 1000);
  }

  attributeChanged(name, oldValue, newValue) {
    if (name === "offset") {
      this.offset = parseInt(newValue || "0", 10);
      this.update();
    }
  }

  update() {
    const now = new Date();
    const utc = now.getTime() + now.getTimezoneOffset() * 60000;
    const local = new Date(utc + this.offset * 3600000);
    this.textContent = local.toLocaleTimeString();
  }

  detached() {
    clearInterval(this.timer);
  }
}
```

Do not assume nested components have attached by the time the parent's `attached()` runs: its first render has not run yet. Several pump passes may be needed to settle the subtree. In headless code, pump before calling instance methods.

## Hooks

| Hook | When it runs |
| --- | --- |
| `this(props, kids)` | Mount and matching parent JSX patches. |
| `attached()` | When the component is mounted. Use it for subscriptions and initial DOM setup. |
| `attributeChanged(name, oldValue, newValue)` | When an attribute changes. Missing old or new values are normalized to `null`. |
| `render()` | Mount, parent delivery, and scheduled local updates. |
| `componentDidUpdate()` | After a scheduled local update has patched the result. |
| `detached()` | During component detachment. Release timers and external subscriptions here. |

`attributeChanged()` does not automatically call `render()`. When rendered content depends on an attribute, schedule an update from the hook:

```js
attributeChanged(name, oldValue, newValue) {
  if (name === "label") this.componentUpdate();
}
```

## render()

When present, `render()` returns the component's children as JSX. The engine patches that description into the host element on mount, on parent delivery, and after a scheduled local update. It receives no arguments; read instance fields and attributes set by `this()` or `attributeChanged()`.

`render()` is optional. A component can manage its element's content directly through `attached()`, `attributeChanged()`, event handlers, `this.textContent`, or `this.patch()`. Choose one style and stick to it: if you define `render()`, the engine owns the element's children, and any manually created content can be replaced by the first render.

The [JSX reference](/script/jsx/) covers the rendering syntax, keyed children, and reconciliation rules.

Parent inputs, local updates, and `componentUpdate()` are covered in [Inputs and local state](/script/components/updates/).

## Cleanup

Node-bound listeners are removed when the native node is reaped. Timers and window subscriptions have different owners. Store their handles and release them in `detached()`:

```js
class SessionClock extends Element {
  attached() {
    this.timer = setInterval(() => {
      this.textContent = new Date().toLocaleTimeString();
    }, 1000);
  }

  detached() {
    clearInterval(this.timer);
  }
}
```

For a removed subtree, `detached()` is deferred until after native removal. Its host is then no longer live DOM, so cleanup should use stored handles rather than querying children. Detachment caused by behavior rebinding is different: the host can still exist. An exception in one detached hook does not stop sibling cleanup.

A queued local job checks host liveness when it executes. If a parent job removes or replaces the child first, the child's render and `componentDidUpdate()` are skipped, even before deferred detach finishes.

## Whole-page replacement and window closure

`load_html()` sends the old page `unload`, then finishes native behaviors and calls each existing component instance's `detached()` before resetting page subscriptions and replacing the DOM. Window closure uses the same cleanup. The `detached()` hook above therefore handles both subtree removal and whole-page teardown; it needs no additional `unload` listener.

During whole-page teardown the old DOM still exists when cleanup begins. Store the handles needed for cleanup and do not depend on a parent/child callback order. Each instance is detached once, including an instance whose `attached()` or initial render failed. A cleanup hook should tolerate partial initialization. A throwing hook is reported and sibling cleanup continues. No new components are mounted while the page is unloading.

After cleanup, page timers, animation-frame callbacks, observers, and JS listeners are cleared. Replacement creates a new JavaScript environment; old globals, module instances, wrappers, and queued Promise jobs are discarded. Keep native asynchronous work's cancellation policy explicit: teardown does not wait for async hooks or cancel arbitrary I/O. Custom hosts must call `finish_unload()` before dropping a document; dropping a Rust value alone does not execute script cleanup.

Query the new page for its elements. State that must survive replacement belongs in Rust; see [ES modules and page replacement](/script/modules/#page-replacement-and-rust-services).

## Failed updates

Rendering is not transactional. If an input hook, render, or patch throws, earlier field/attribute/DOM changes can remain. A mounted child that throws during parent delivery retains its instance and can recover on a later valid parent patch or local update; it is not automatically reconstructed. To retry a render with unchanged state, call `componentUpdate()` without data.

Mount failures appear in `Document::component_failures()` and diagnostics. Parent-delivery exceptions reach the enclosing patch caller. A local `componentUpdate()` job catches and logs its failure; it does not call `componentDidUpdate()` after a failed render/patch. Fresh partial subtrees that never reach their parent are freed, but mutations to existing nodes are not rolled back. Avoid reentrant patches of a parent or your own host from input/render hooks.
