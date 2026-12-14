---
title: Components
description: Build reusable UI with lightweight function components and stateful Element classes.
---

rwg has two kinds of JavaScript components: stateless functions that generate
content and stateful classes that own host elements.

## Stateless function components

Function components are best understood as content generators. Each JSX
evaluation calls the function with `(props, kids)` and splices its returned
content directly into the surrounding tree. There is no mounted
function-component instance, host element, lifecycle, or independent state
mechanism.

```jsx
function Greeting({ name }) {
  return <h1>Hello, {name}</h1>;
}

// <Greeting name="World"/> runs the function and inserts its result.
```

Start a function component's JSX name with an uppercase letter. The JSX
parser uses that first character to choose between a JavaScript binding and a
string tag: `<TopPanel/>` evaluates the lexical `TopPanel` value, while
`<topPanel/>` creates an element named `toppanel` and does not call a
`topPanel` function. Names beginning with `_` or `$` are also treated as
bindings, but PascalCase is the clearest function component convention.

The component function does not need to be global and can be declared inside
another function:

```jsx
function renderToolbar(title) {
  function TopPanel({ title }, kids) {
    return <section class="top-panel">
      <h2>{title}</h2>
      {kids}
    </section>;
  }

  return <TopPanel title={title}><button>Save</button></TopPanel>;
}

document.querySelector("#toolbar").patch(renderToolbar("Document"));
```

## Stateful class components

Stateful components are JavaScript classes extending `Element`: they own a host element, keep local state, and receive lifecycle hooks.

```jsx
class NoteStatus extends Element {
  status = "New";
  changes = 0;

  this(props) {
    this.status = props.status || this.status;
  }

  ["on click"]() {
    this.componentUpdate({ changes: this.changes + 1 });
  }

  render() {
    return <button>{this.status}: {this.changes}</button>;
  }
}
```

Add the component host to the HTML and style that host by its tag name:

```html
<note-status status="Ready"/>

<style>
  note-status {
    display: block;
    color: #50605a;
    font-size: 13px;
  }
</style>
```

## Tag resolution

String-named tags are resolved after document scripts run. For example,
`<note-status>` looks for a global `NoteStatus` class. The resolved value must
extend `Element`; plain function components are used through capitalized JSX
such as `<StatusBadge/>`.

Declare component classes in the page's shared global script environment. Merely declaring a class inside an event callback or a private function scope does not make it visible to the resolver.

Namespaces use rwg's `ns` attribute when you need to group tags:

```html
<note-status ns="Widgets"></note-status>
<script>
  const Widgets = {
    NoteStatus: class extends Element {
      render() { return <span>Ready</span>; }
    },
  };
</script>
```

For nested namespaces, `ns="Widgets::Notes"` follows `Widgets.Notes`. Namespace segments are JavaScript identifiers and are case-sensitive. This is an rwg convention, not an XML namespace or browser custom-element registration API.

## Module imports

Imported functions and classes can be used directly in JSX. They do not need
to be published globally:

```jsx
// components.js
export function StatusBadge({ label }) {
  return <span class="status-badge">{label}</span>;
}

export class Counter extends Element {
  render() {
    return <button>{this.count || 0}</button>;
  }
}
```

```jsx
// main.js
import { StatusBadge, Counter } from "./components.js";

document.querySelector("#app").patch(
  <section>
    <StatusBadge label="Ready"/>
    <Counter/>
  </section>
);
```

`StatusBadge` is called inline as a content generator. `Counter` remains a
class-valued vnode: rwg creates its dedicated host and mounts the imported
constructor with the normal component lifecycle.

Exporting or importing a component does not publish it on `globalThis`.
Consequently, string-named markup such as `<counter>` cannot see an imported
class. Publish an explicit namespace when markup must use tag resolution:

```html
<counter ns="Controls"></counter>
<script type="module">
  import { Counter } from "./components.js";
  globalThis.Controls = { Counter };
</script>
```

This bridge applies only to `Element` subclasses. Publishing a plain function
does not make `<status-badge>` a function component because the tag resolver
accepts only component classes. See [ES modules](/script/modules/) for loading,
scope, and module lifetime details.

## Events in class components

Methods named `"on <event>"` or `"on <event> at <selector>"` are subscribed automatically during mount. This is the preferred style: the handler survives re-rendering of the matched descendant because it is delegated from the host.

```js
class NoteActions extends Element {
  ["on click at button.delete"](event, button) {
    this.dispatchEvent(new Event("delete-note", {
      detail: { id: button.getAttribute("data-id") },
    }));
  }
}
```

With a selector, the second argument is the nearest matching ancestor of the event target inside the component. Without one, it is the component instance.

The same handler can be attached manually in `attached()` when the event type or selector is dynamic:

```js
class NoteActions extends Element {
  attached() {
    this.on("click", "button.delete", (event, button) => {
      this.dispatchEvent(new Event("delete-note", {
        detail: { id: button.getAttribute("data-id") },
      }));
    });
  }
}
```

Declarative methods are usually clearer because the subscription and the handler live together in the class body and are automatically removed on detach. Use `this.on()` for dynamic cases, one-off subscriptions, or when the handler is registered conditionally.

Custom events are deferred and their detail is JSON-compatible data; see [Events](/script/events/). Use explicit public methods on a component instance if the caller needs a synchronous result.

## Next steps

- [Lifecycle and cleanup](/script/components/lifecycle/) covers mount, update, detach, removal, and failure handling.
- [Inputs and local state](/script/components/updates/) covers parent props, `componentUpdate`, keys, and identity.
- [Styling components](/script/components/styling/) covers host selectors, classes, and custom properties.
- The [JSX reference](/script/jsx/) covers rendering syntax and reconciliation.
