---
title: Inputs and local state
description: Pass props and JSX content from a parent while preserving child state, identity, and lifecycle.
---

A component receives inputs from its parent and can also change its own
state. rwg gives these changes two distinct paths. Both end in `render()`,
but only a parent update supplies new `props` and `kids`.

| Trigger | Calls on the child |
| --- | --- |
| First mount | Constructor, `this(props, kids)`, `attached()`, handler wiring, `render()` |
| Parent renders the same child | `this(newProps, newKids)`, `render()` |
| Child calls `componentUpdate(data)` | Merge data, schedule `render()`, patch, `componentDidUpdate()` |

| Trigger | Input hook | `componentDidUpdate()` |
| --- | --- | --- |
| Mount | `this(props, kids)` | No |
| Matching parent patch | `this(newProps, newKids)` | No |
| Changed local patch or explicit update | None | After a successful local patch |
| Ordinary attribute write | `attributeChanged(name, old, new)` | No automatic call |

All hooks except the inherited constructor are optional. This article uses
class-valued JSX such as `<Counter/>`. rwg keeps a dedicated host element;
the content returned by `render()` becomes its children.

## A counter: input label, local count

```jsx
class Counter extends Element {
  count = 0;
  label = "";

  this(props, kids) {
    this.label = props.label ?? "";
  }

  increment() {
    this.componentUpdate({ count: this.count + 1 });
  }

  ["on click at button"]() {
    this.increment();
  }

  render() {
    return <button>{this.label}: {this.count}</button>;
  }
}

class CounterPage extends Element {
  caption = "Clicks";

  render() {
    return <Counter id="counter" label={this.caption}/>;
  }
}
```

Mount the parent with `<counter-page></counter-page>` in the page markup.
The global class resolves by name; its child JSX refers directly to Counter.
Style the hosts, for example:

```css
counter-page, counter { display: block; }
```

After three clicks, the button says `Clicks: 3`. Now update the parent:

```js
document.querySelector("counter-page").componentUpdate({
  caption: "Taps"
});
```

When that scheduled update runs, the parent returns a new Counter vnode.
The reconciler finds the existing child at that position, with the same
constructor, and delivers the new inputs. The button becomes `Taps: 3`.
The child constructor did not run again, so `count` was not initialized again.

For an already mounted child, input delivery and its render happen
synchronously inside the parent's patch. The parent's `componentUpdate()`
request is still asynchronous. A new child created by that patch still waits
for attachment. Matching parent patches deliver inputs even when their values
look unchanged; there is no props equality check or should-update hook.

`this(props, kids)` is an input receiver called on mount and every matching
parent patch. Putting `this.count = 0` there would reset the counter on each
parent render. Put initial local state in fields or the constructor. For an
intentional reset when a different record is selected, compare an input such
as `recordId` with its previously accepted value first.

## Local updates do not redeliver inputs

On the next click, `increment()` calls `componentUpdate({ count: 4 })`.
The field changes immediately. A microtask calls `render()` with zero
arguments, patches the result, and invokes `componentDidUpdate()` if defined.
The button becomes `Taps: 4`.

Neither the parent nor the child's `this()` method runs on this route.
Counter saves its input label so render can read it from the instance.
`render()` receives zero arguments on every route, including mount and
parent updates. Inputs are delivered only to `this(props, kids)`; the
runtime does not copy them onto the instance automatically.

Repeated local requests in one turn collapse into one render. Direct field
assignment does not request rendering; call `componentUpdate()` without data
to request it explicitly. A parent patch and a pending local update may both
render: they do not coalesce across routes.

`componentDidUpdate()` belongs to the scheduled local route. It is not called
for mount or parent delivery. It means reconciliation has completed, not
that layout or native screen presentation has completed. Keep `render()`
focused on describing content; install subscriptions once in `attached()`
and release external work in `detached()`.

## A panel: input content, local expanded state

```jsx
class Panel extends Element {
  expanded = true;
  title = "";
  content = [];

  this(props, kids) {
    this.title = props.title ?? "";
    this.content = kids;
  }

  toggle() {
    this.componentUpdate({ expanded: !this.expanded });
  }

  ["on click at button.toggle"]() {
    this.toggle();
  }

  render() {
    return <section>
      <h2>{this.title}</h2>
      <button class="toggle">Toggle</button>
      {this.expanded ? <div>{this.content}</div> : null}
    </section>;
  }
}

class ResultsPage extends Element {
  resultCount = 1;

  render() {
    return <Panel id="panel" title="Results">
      <p>Found: {this.resultCount}</p>
    </Panel>;
  }
}
```

Mount `<results-page></results-page>` and give `results-page` and `panel`
an explicit display style. If the user collapses Panel, then the parent
changes resultCount, Panel receives and saves the new content while staying
collapsed. Reopening uses the latest count.

For class-valued JSX, kids is a normalized array of text strings and vnode
descriptions supplied between the parent's opening and closing tags. It is
not the child's current DOM. The child decides where to render it, transform
it through ordinary JSX/function composition, or omit it. Treat input
descriptions as read-only.

A conditional removes real output. Stateful components inside content that
is removed are unmounted and recreated when it returns. If their state must
survive, keep the content mounted and change its CSS display/visibility.

## Identity decides which state survives

Unkeyed class children match by position and exact constructor object.
Fully keyed sibling lists match by key and constructor, so moving an item
preserves its instance, state and handlers:

```jsx
return this.items.map(item => (
  <Counter key={item.id} label={item.label}/>
));
```

A reused editor that renders `<input id={this.name}/>` also keeps the field's
text, focus and selection through keyed moves. Ordinary JSX removes only
attributes its previous vnode declared, preserving runtime-only attributes
such as an uncontrolled field's live value. Explicit `value={text}` still
writes the value. Removing a previously declared value clears it once;
subsequent uncontrolled patches preserve live text. Replacing the constructor
destroys the old field and clears its focus instead of transferring state.

Use stable unique keys. A changed constructor remounts the child even if
its key and constructor name are equal. Local and anonymous classes work;
they need not be visible in global script scope. Define reusable classes
outside render: defining a new class on each render creates a different
constructor and therefore fresh child state.

An `ns` input is an ordinary input on this route. Namespace-based class
lookup applies only to the markup route; changing ns on a JSX child does
not select a different constructor or reset its state.

The readable host tag is derived from the class name, with `jsx-component`
for an unnamed class. The tag name is not the binding mechanism. A class
vnode and an ordinary string-tag vnode do not reuse one another's hosts.
Plain function components remain inline content generators without an
instance or independent lifecycle.

## Typed inputs and DOM attributes

JSX component props retain their original JavaScript values:

```jsx
<Editor model={this.document} onSave={this.saveDocument}/>
```

Editor receives the original object/function references in props. It can
save selected values in `this(props, kids)` and explicitly call the callback.
The runtime does not copy all props onto the component or subscribe function
props as events. A callback needing its parent's `this` must be bound or
wrapped by that parent.

Scalar inputs also become host attributes. `className` reflects as `class`;
true sets an empty attribute; false, null and undefined remove it; other
scalar values become strings. Object/function inputs do not become DOM
attributes. Updates remove old parent-supplied attributes that disappear,
while preserving attributes created only by the component. Objects are
shared by reference, not deep-cloned or observed automatically.

There is no props equality shortcut: a matching parent patch delivers inputs
and renders even when the values look unchanged. Keep local initialization
out of the input receiver, and do not rely on render executing only once.

## Markup components and failure handling

`<counter>` in HTML still uses global tag-name resolution. At mount, its
props are string attributes and its kids are original DOM element wrappers.
Those wrappers are not JSX content descriptions for interpolation. Both
mount routes call `render()` without arguments after `attached()`. Later ordinary
attribute writes use `attributeChanged()` and do not trigger input delivery
or rendering automatically. This parent-update contract applies to
class-valued JSX, not lowercase string-tag vnodes.

Mount failures use the normal component diagnostics. A parent input/render
exception reaches the enclosing patch caller; earlier DOM changes are not
rolled back. The mounted instance remains available for later parent/local
updates. New partial subtrees and newly staged keyed hosts that were never
inserted are freed on failure. Avoid reentrant patch calls from input/render
hooks.

Pending local jobs check host liveness before rendering. If a parent job
removes or replaces the child first, the child's queued render and
`componentDidUpdate()` are skipped, even before deferred `detached()` runs.
A child job that runs before removal may complete normally. Replacing the
page also cancels local rendering through retained old wrappers. Timers and
external subscriptions still need cleanup in `detached()`. An exception in
one child's `detached()` does not stop sibling cleanup.

Scalar input reflection can also queue ordinary `attributeChanged()`
notifications. Avoid redundantly scheduling another render there when the
parent-input hooks already handle the change.

## Run the complete example

The repository's `examples/components/src/updates.html` combines Counter,
Panel and their parent, including rename/add-result buttons. Its headless
runner prints `Taps: 1` after a local increment and parent rename:

```sh
cargo run -p rwg-example-components -- --updates
cargo test -p rwg-example-components
cargo test -p rwg-example-components render_parent_inputs -- --ignored
```

The behavior test checks state, identity, updated content while collapsed,
and diagnostics.

Continue with [Components](/script/components/), [JSX](/script/jsx/), and
[component lifecycle](/script/components/lifecycle/).
