---
title: JSX
description: Native JSX syntax, virtual nodes, patching, keys, and rendering limits in rwg.
---

rwg's runtime parses JSX directly in its own QuickJS engine. JSX produces lightweight virtual nodes; `Element.patch()` reconciles those nodes with real children in the document. JSX is a rendering syntax, not React, and does not bring React hooks or a browser runtime.

```jsx
const preview = document.querySelector("#preview");
preview.patch(<p class="summary">A new note</p>);
```

The `<p>` becomes a child of `#preview`. `patch()` preserves the receiving element itself and returns that element.

:::caution[Runtime requirement]
With the `script` feature, rwg carries its own QuickJS, which parses JSX without a transform step (see [Modified upstream crates](/getting-started/installation/#modified-upstream-crates)). A build without `script` has no JSX runtime. Ordinary upstream QuickJS cannot evaluate JSX source directly.
:::

## Expressions and children

```jsx
const title = "Release checklist";
const selected = true;

document.querySelector("#preview").patch(
  <article class={selected ? "note selected" : "note"}>
    <h2>{title}</h2>
    <p>Tasks remaining: {3}</p>
    {selected ? <span class="badge">Selected</span> : null}
  </article>
);
```

Child arrays are flattened. `null`, `undefined`, `true`, and `false` render nothing; numbers and other scalar values become text. Adjacent text values are combined. Text and element siblings can coexist, so `<p>Read <strong>this</strong> next.</p>` is supported.

Whitespace between tags can also produce text children, including line breaks
in formatted JSX. Those nodes participate in positional matching and can
prevent the fully keyed route. For an element-only keyed list, pass an array
of keyed vnodes, as in the list example below.

`patch()` also accepts an array of virtual nodes, a string, or `null`. A string becomes text content; `null` clears the content.

## Attributes

Use `class` or `className`. Expressions and spread attributes are supported:

```jsx
const attrs = { "data-id": "note-17", title: "Open this note" };
const canSave = false;

const row = (
  <button {...attrs} className="note" disabled={!canSave}>Save</button>
);
```

Later spread or explicit attributes override earlier values. When applied to an element, values become strings; `true` sets an empty boolean attribute, while `false`, `null`, and `undefined` remove it. Attributes declared by the previous vnode that disappear in the next render are removed. Runtime-only attributes are preserved after JSX takes ownership of the element; the first patch adopting existing markup treats its current attributes as previous input.

An uncontrolled `<input id="name"/>` therefore retains its live text and
selection when reused, including during keyed moves. An explicit
`value={text}` still writes the value. Omitting a previously declared value
removes it once; later uncontrolled patches preserve live text.

An inline style must therefore be a CSS **string**, such as `style="color: #245c44"`, rather than a JavaScript style object. Prefer classes for reusable styling.

:::note[Element attributes and component inputs]
Ordinary element JSX applies props as attributes; `onClick={callback}` does
not install a listener. Class-valued JSX such as `<Editor model={data}/>`
passes typed inputs to the component's `this(props, kids)` method. Save
needed inputs in fields for rendering. Objects/functions retain identity and are not
reflected as attributes or automatically assigned to fields. Subscribe events
with `on()` or delegated methods; invoke callback inputs explicitly. See
[Components](/script/components/).
:::

The [rwg tag shorthands](/html/elements/#rwg-tag-shorthands) are also
available in JSX.

## Lists and keys

Use a stable, unique key for each sibling when list items can move, appear, or disappear:

```jsx
const notes = [
  { id: "a", title: "Release checklist" },
  { id: "b", title: "Design review" },
];

document.querySelector("#notes").patch(
  notes.map(note => (
    <button class="note" key={note.id} data-id={note.id}>
      {note.title}
    </button>
  ))
);
```

When **every** child in a list is an element/component vnode with a non-null key, reconciliation matches existing children by key and ordinary tag or exact component constructor, reuses them, and fixes their sibling order. Use stable string/number keys; they are stringified and written as `key` attributes. Objects and functions are typed component inputs, not reflected host attributes, and should not be used as keys.

Without a fully keyed child list, reconciliation matches by position and node kind/tag. Mixing text or unkeyed elements into the same sibling list disables the keyed route for that list. Do not use array indices as keys when items can reorder, or duplicate keys among siblings.

Keys help preserve DOM identity. They do not create a separate data store or guarantee that a controlled input's manually typed value survives a render that explicitly writes another value.

## Function components

A capitalized plain function is called with `(props, kids)` and returns renderable content:

```jsx
function Badge(props, kids) {
  return <span class="badge">{props.label}{kids}</span>;
}

document.querySelector("#status").patch(<Badge label="Saved"> ok</Badge>);
```

Function components are content generators. They have no mounted instance, lifecycle hooks, or independent state mechanism.

They run when the JSX expression is evaluated, before the returned content
is patched. There is no dedicated function-component host to retain a key:
if a function accepts `props.key` for a keyed list, forward that key onto
its returned root vnode (for example, `<span key={props.key}>...</span>`).

Stateful components use `class extends Element`. `<NoteCard/>` binds the
specific constructor to a dedicated host; local and anonymous classes work.
Matching parent patches preserve the instance, deliver fresh props/kids and
render the child. Keyed lists match by key and exact constructor, not class
name. A changed constructor replaces the host. Keep reusable constructors
outside render so they retain identity.

The lowercase markup form `<note-card>` remains available through global
tag-name resolution. Its class must be visible in global script scope. See
the [component reference](/script/components/) and
[component lifetime and updates](/script/components/lifecycle/).

## Rendering boundaries

Use one rendering strategy for a subtree. If `render()` describes an element's children, later manual child insertions may be removed by its next patch. Attach delegated listeners to the stable component root and express the changing children in its render result.

`componentUpdate()` combines same-turn updates asynchronously; it is not a synchronous `patch()` alias. See [Components](/script/components/) for its lifecycle and [Events](/script/events/) for subscriptions.

A failed patch frees new partial subtrees and newly staged keyed hosts that
were never inserted. Earlier changes to existing nodes and component state
remain; rendering is not transactional. A mounted child whose parent-input
hook throws can recover through a later parent patch or local update.
