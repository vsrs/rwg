---
title: DOM API
description: The JavaScript API in rwg documents - document, Element, window, timers, observers, and globals.
---

The scriptable surface follows the web API names you know, with the boundaries noted. Everything here runs on the UI thread inside the document's QuickJS runtime ([scripting](/concepts/scripting/)).

## `document`

| Member | Behavior |
|---|---|
| `querySelector(sel)` / `querySelectorAll(sel)` | First match / all matches, document-wide. `$` / `$$` are aliases. |
| `getElementById(id)` | The element with that `id`, or `null`. |
| `createElement(tag)` | A new element (unknown tags become ordinary elements). |
| `body` / `documentElement` | `<body>` / `<html>`. |
| `title` | The document title, read/write ([window chrome](/html/window-chrome/)). |
| `activeElement` | The focused element, else `<body>`. |
| `baseURI` | The document's configured base URL, or an empty string. |
| `elementFromPoint(x, y)` | Topmost element hit at viewport coordinates, or `null`. |
| `readyState` | The document's lifecycle state ([events](/script/events/#document-lifecycle)). |
| `startViewTransition(update, opts)` | A page-wide view transition ([details](#view-transitions)). |
| `addEventListener` / `on` / `once` / `off` | Listeners on the document node. |

## Element

### Tree

| Member | Description |
|---|---|
| `tagName` / `nodeName` | Element tag name / its uppercase form. |
| `parentElement` | Parent element, or `null` at the document node. |
| `parentNode` | Parent node (the document node included). |
| `children` | Child elements as an array. |
| `firstElementChild` / `lastElementChild` | First or last child element, or `null`. |
| `childElementCount` | Number of child elements, skipping text nodes. |
| `previousElementSibling` / `nextElementSibling` | Adjacent element in the same parent, or `null`. |
| `isConnected` | Whether the element belongs to the document tree. |
| `contains(other)` | Whether `other` is this element or a descendant. |

### Content

| Member | Description |
|---|---|
| `textContent` | Plain text, read/write. |
| `innerText` | Alias of `textContent`. |
| `innerHTML` | Markup, read/write (parsed on write). |
| `outerHTML` | The element with its markup, read. |

### Attributes and classes

| Member | Description |
|---|---|
| `getAttribute(name)` | The value, or `undefined` if absent. |
| `setAttribute(name, v)` | Set (value stringified). |
| `removeAttribute(name)` | Remove. |
| `hasAttribute(name)` | Presence test. |
| `getAttributeNames()` | Array of attribute names. |
| `toggleAttribute(name, force?)` | Toggle presence or force it on/off. Returns the new presence. |
| `hidden` / `disabled` / `readOnly` | Boolean attributes, read/write. |
| `name` / `title` / `placeholder` | String attributes, read/write. An assignment to a JSX component's `name` keeps local component state. |
| `tabIndex` | Integer tab index, read/write. Defaults to 0 for native tab stops and -1 otherwise. |
| `id` | Read/write. |
| `className` | The class string, read/write. |
| `classList` | `add` / `remove` / `toggle` / `contains`. |
| `dataset` | The `data-*` attributes as a proxy object. |

### Queries

| Member | Description |
|---|---|
| `querySelector(sel)` | First match in the subtree, or `null`. |
| `querySelectorAll(sel)` | All matches in the subtree. |
| `closest(sel)` | Nearest matching ancestor, self included. |
| `matches(sel)` | Whether the element matches. |
| `$(sel)` / `$$(sel)` | Aliases of `querySelector(All)`. |

### Mutation

| Member | Description |
|---|---|
| `appendChild(child)` | Append; returns `child`. |
| `append(...nodes)` | Append several. |
| `insertBefore(child, ref)` | Insert before `ref` (`null` = append). |
| `remove()` | Remove from the tree. |
| `patch(vnode)` | Reconcile children against a JSX tree ([components](/script/components/)). |

### Events

| Member | Description |
|---|---|
| `addEventListener(type, fn, opts)` | `opts`: `capture`, `once`, `passive`. Returns a listener id. |
| `removeEventListener(type, fn)` | Remove by function reference (and `capture`). |
| `on(type, fn)` | Bubble-phase shorthand; returns a listener id. |
| `on(type, selector, handler)` | Calls the handler with the event and returns a listener id. Use a regular function to access the matched element as `this`. |
| `once(type, fn)` | One shot; returns a listener id. |
| `off(listenerId)` | Remove by the id a registration returned ([details](/script/events/#listeners)). |
| `dispatchEvent(ev)` | Queue native dispatch for the next deferred-action drain; returns `true` before listeners run. |
| `post(eventOrFunction)` | Queue a microtask that dispatches the event or calls the function; it can run within the same pump. |

See [events](/script/events/) for the types and fields.

### Geometry and scrolling

| Member | Description |
|---|---|
| `getBoundingClientRect()` | Viewport-relative rect from the last completed layout; does not force layout. |
| `offsetWidth` / `offsetHeight` | Border-box size, rounded. |
| `offsetParent` | Nearest ancestor defining the offset origin, often a positioned element or the body. Can be `null`. |
| `offsetLeft` / `offsetTop` | Unscrolled border-box position relative to the offset parent's padding edge, or the initial origin. |
| `clientWidth` / `clientHeight` | Inner size including padding, excluding borders and reserved scrollbar space. On the document element, the viewport without reserved bars. |
| `clientLeft` / `clientTop` | Border and reserved gutter at the left or top edge. |
| `scrollWidth` / `scrollHeight` | Full extent including the part outside the scrollport. |
| `scrollLeft` / `scrollTop` | Scroll offsets, read/write. |
| `scrollTo(x, y)` / `scrollBy(dx, dy)` | Scroll; `{ behavior: "smooth" }` works. |
| `scrollIntoView(opts)` | Bring into view. |

Geometry reads use the last layout. They do not force a frame. For example,
`el.scrollHeight > el.clientHeight` detects vertical overflow.

### Images

Set `img.src` to change the source. Read `img.currentSrc` for the resolved URL.
`img.naturalWidth` and `img.naturalHeight` give the decoded dimensions
independently of CSS scaling. Both return zero until decoding succeeds.
`img.complete` is also true for an empty source or a failed request.
Listen directly on the image for [load and error](/script/events/#images).

### Focus and style

| Member | Description |
|---|---|
| `focus()` / `blur()` | Move / release focus. |
| `style` | `CSSStyleDeclaration`-like: `cssText`, `getPropertyValue`, `setProperty(n, v, priority)`, `removeProperty`, `item(i)`, camelCase access. |
| `getComputedStyle(el)` | Global: the resolved style from the last restyle; does not force a frame. |

### Control state

| Member | Description |
|---|---|
| `value` | Form value (text, number, or the control's). |
| `checked` / `indeterminate` | Checkable state. |
| `state(name, on)` | Set a [named state](/css/selectors/#named-states). |
| `disabledScope` / `controlTarget` | Composite-control wiring. |
| `overwrite` | Overwrite mode of a text field. |
| `selectionStart` / `selectionEnd` / `selectionDirection` | Text-field selection in UTF-16 units. |
| `setSelectionRange(start, end, direction)` / `select()` | Set a text-field selection. |
| `setRangeText(text, start, end)` | Replace a text-field range; start/end are optional. |
| `version` | Textarea text version used when applying marks. |
| `highlighter` | The textarea's highlighter function. |
| `setMarks(layer, version, marks)` / `clearMarks(layer)` | Textarea marks ([Multiline text editor](/guides/text-editor/#marks-and-inline-widgets)). |
| `closePopup()` | Close a popup root ([popups](/html/popups/)). |

### Animation and view transitions

| Member | Description |
|---|---|
| `animate(keyframes, options)` | Returns an `Animation`: `cancel`, `finish`, `pause`, `play`, `finished`, `onfinish`, `playState`. |
| `getAnimations()` | Live script-created animations of the element. |
| `startViewTransition(update, opts)` | A view transition around `update`. |

#### Script animations

`animate()` accepts keyframes as an array of property objects or a property-indexed object such as `{ opacity: [0, 1] }`. Options can be a duration in milliseconds, or an object with `duration`, `delay`, `easing`, `iterations`, `direction`, and `fill`. Array keyframes accept `offset` and per-segment `easing`. Use numbers for opacity and CSS strings for lengths and transforms; camelCase properties are converted to CSS property names.

The returned `Animation` exposes `playState`, `pause()`, `play()`, `finish()`, `cancel()`, `finished`, and `onfinish`. `finish()` does not finish an animation with infinite iterations. `element.getAnimations()` returns live script-created animation objects, not CSS transitions or `@keyframes` animations.

This is a supported subset of Web Animations. There is no public `currentTime`, `playbackRate`, effect timing API, or additive composition. Canceling does not reject `finished`; do not wait on that promise to detect cancellation.

#### View transitions

`element.startViewTransition(update, options)` captures one element; `document.startViewTransition(update, options)` captures the page. Both run the update callback synchronously and return whether the transition started.

Effects are `blend`, `blend-atop`; `slide-<dir>` / `scroll-<dir>`, `slide-over-<dir>`, and `remove-<dir>`, where `<dir>` is `left`, `right`, `top`, or `bottom`. The options also accept `duration` and `ease`. The "before" snapshot stores drawing commands rather than a bitmap.

There is no CSS `view-transition-name` integration or browser-style `ViewTransition` object with promises. See [Add motion to an interface](/guides/animation/) for practical examples and [Motion](/css/motion/) for CSS transitions and animations.

### Native behavior API

Attached native behaviors can extend an element with methods and read-only or writable properties. They appear as ordinary members of the element wrapper; see [Native behaviors as element APIs](/concepts/rust-bridge/#native-behaviors-as-element-apis) for the Rust side.

| Member | Description |
|---|---|
| `invoke(method, ...args)` | Call a method of the element's attached behavior. |
| `el.method(...args)` | Names listed by a behavior in `script_methods` are callable directly. |

**Stale elements.** A wrapper can outlive its native node. Many accessors then return empty or absent values, but this is not a blanket no-throw guarantee. Page replacement creates a new JS environment and discards old wrappers; query the elements of the new page. Pending `componentUpdate()` jobs have their own liveness checks and do not render a removed or retired host ([component lifetime](/script/components/lifecycle/#cleanup)).

## `window`

`window` is the global object. Beyond the globals below it carries:

- `addEventListener(type, fn, opts)` / `on` - window-level listeners, one stop above the document in the propagation path ([events](/script/events/)).
- `showModal(content, options)` - a dialog built on the fly ([dialogs](/html/dialogs/#windowshowmodalcontent-options)).
- [`performDrag(options)`](/native/drag-and-drop/#starting-a-drag) - start a copy during `dragrequest` or a primary-button `mousemove` with `system-drag-drop` on [supported platforms](/getting-started/platforms/). The Promise resolves to `"copy"` or `"none"` and rejects on error.
- `openFile` / `saveFile` / `openFolder` and their `*Async` forms - native file pickers, with the `system-dialogs` feature ([system dialogs](/html/dialogs/#system-file-and-folder-dialogs)).
- `scrollTo(x, y)` / `scrollBy(dx, dy)` - page scrolling.
- `innerWidth` / `innerHeight` - viewport dimensions including scrollbars.
- `scrollX` / `scrollY` - current page scroll offsets.

## Timers and async

`setTimeout(fn, ms, ...args)`, `setInterval`, `clearTimeout` / `clearInterval`, `requestAnimationFrame(fn)` (the callback receives the frame time), `cancelAnimationFrame`, `queueMicrotask(fn)`. Timers ride the engine's animation clock: a timer's wake is exact, and rAF fires once per frame.

Promises work as usual; the job queue drains every frame. Static [ES modules](/script/modules/) are supported. There is no `fetch` or Web Storage - application services come from Rust through [the bridge](/concepts/rust-bridge/).

## Observers

- `MutationObserver(callback)` - `observe(target, options)` (`childList`, `attributes`, `characterData`, `subtree`), `disconnect()`, `takeRecords()`. Use `attributeFilter` to watch a list of attribute names and `attributeOldValue` or `characterDataOldValue` to request previous values.
- `ResizeObserver(callback)` - `observe(target)`, `unobserve(target)`, `disconnect()`; reports content-box size changes.

## Other globals

- `Event` - script-authored events ([events](/script/events/#custom-events)).
- `Animation` - the class returned by `el.animate()`.
- `$` / `$$` - shortcuts for `document.querySelector(All)`.
- `console.log` / `info` / `warn` / `error` - diagnostics, not stdout ([where they go](/concepts/scripting/#running-scripts)).
