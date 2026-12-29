---
title: Events
description: The event object, listeners, custom events, and every event type rwg dispatches - with their fields.
---

The dispatch model (capture -> target -> bubble, behaviors before user listeners) is covered in [events and behaviors](/concepts/events-and-behaviors/). This page is the reference: the event object, the listener APIs, and the full type list.

## The event object

Every event carries:

| Field | Meaning |
|---|---|
| `type` | The event name (`"click"`). |
| `target` | The element the event was dispatched to. |
| `currentTarget` | The element whose listener is running. |
| `bubbles` | Whether it propagates past the target. |
| `cancelable` | Whether `preventDefault()` has an effect. |
| `defaultPrevented` | Set after a successful `preventDefault()`. |
| `detail` / `data` | Event-specific payload; for mouse events, the click count; for custom events, the `detail`/`data` option. |

Methods: `preventDefault()`, `stopPropagation()`, `stopImmediatePropagation()`. All three are honored in the native dispatch walk, so they work the same for JS and Rust listeners.

Type-specific fields:

| Events | Extra fields |
|---|---|
| mouse | `button`, `buttons`, `clientX` / `clientY`, `detail` (click count) |
| `wheel` | `deltaX`, `deltaY`, `deltaMode` |
| keyboard | `key`, `code`, `location`, modifier state, `repeat` |
| `input` / `beforeinput` | `inputType`, `data` |
| `copy` / `cut` / `paste` | `clipboardData` (with `setData`, as in browsers) |
| `transition*` | `propertyName`, `elapsedTime` |
| `animation*` | `animationName`, `elapsedTime` |
| `compositionupdate` | `detail` and `data` refer to the same object with `data`, `caret` and `target` fields. |
| `dragrequest` | `startX`, `startY`, `clientX`, `clientY`, button and modifier state. Call [window.performDrag](/native/drag-and-drop/#starting-a-drag) to start. |
| native drag and drop | `dataTransfer.preview` during the drag, `dataTransfer.data` at drop time. |
| custom | whatever the `detail` / `data` option held |

## Listeners

```js
el.addEventListener("click", fn, { capture: false, once: false, passive: false });
el.on("click", fn);                       // bubble-phase shorthand
el.on("click", ".item", fn);              // delegated: fn fires for clicks inside .item
el.once("click", fn);                     // one shot
el.off(listenerId);                       // remove by handle
el.removeEventListener("click", fn);
```

Every registration - `addEventListener`, `on`, `once` - **returns a listener id**. That's an rwg extension: browsers return `undefined` here. The id is what `el.off(id)` takes, and it's the only way to drop an anonymous closure: `removeEventListener(type, fn)` matches by the function reference (and `capture`), so it needs the same function object back.

```js
const lid = searchInput.on("input", () => scheduleSearch());
// ... later, when the panel closes:
searchInput.off(lid);
```

Keep the id when the listener outlives the code that created it (a component's `attached()` storing lids for `detached()` is the classic case); for named functions either removal style works.

Delegation (`on(type, selector, handler)`) matches the nearest ancestor of `event.target` that fits the selector, inside the listening element. Listeners can also be registered on `document` and on `window` (the outermost stop).

A native behavior sees the event **before** user listeners on the bubble path and may queue a default action that `preventDefault()` cancels - that is how "Esc closes the dialog unless a handler refuses" works.

## Custom events

```js
class SearchBox extends Element {
  ["on click at button.do"]() {
    this.post(new Event("do-search", { data: this.$("input.q").value }));
  }
}
document.querySelector("#sb").parentElement
  .on("do-search", (e) => console.log(e.data));
```

`new Event(type, options)` creates a script event: `bubbles` and `cancelable` default to **true**; `detail` / `data` set the payload (aliased). Other options become properties of this constructed object, but `dispatchEvent()` transfers only the type, propagation flags, and JSON-compatible `detail` / `data` to native dispatch.

`el.dispatchEvent(ev)` queues the event for the next deferred-action drain and returns `true` before listeners run. It does not synchronously report whether a listener prevented the default action. `el.post(ev)` first schedules a promise microtask and then uses the same deferred dispatch; neither API promises to wait for a new frame. A type the engine doesn't know is a custom type - fine to use freely.

## Event types

### Pointer and mouse

`click`, `auxclick`, `mousedown`, `mouseup`, `mousemove`, `mouseenter`, `mouseleave`, `mouseover`, `mouseout`, `wheel`; pointer capture: `gotpointercapture`, `lostpointercapture`. `click` is synthesized from down+up with a `detail` click count.

### Drag and drop

The `system-drag-drop` feature enables native drag events. Check
[platform support](/getting-started/platforms/) for starting and receiving drags.

| Event | Target and action |
| --- | --- |
| `dragrequest` | Bubbles once from the original press target when the pointer crosses the drag threshold. Call [window.performDrag](/native/drag-and-drop/#starting-a-drag) to start. Calling `preventDefault()` here vetoes the request. |
| `dragenter` | The pointer enters an element. Inspect `dataTransfer.preview` to decide what to highlight. |
| `dragover` | Call `preventDefault()` while the target can accept a copy at the current position. |
| `dragleave` | The pointer leaves an element. Check `relatedTarget` before clearing a parent zone's highlight. This event cannot be canceled. |
| `drop` | Check `dataTransfer.data` and call `preventDefault()` after consuming the data. |

`dragrequest` gives the press coordinates as `startX` and `startY` in DIPs.
The current coordinates are `clientX` and `clientY`. The source supplies
the data when it starts the drag. Only the receiving events share a
`dataTransfer` object, one per native session. Its `data` is `undefined`
until drop. A synthetic `new Event("drop")` has no native transfer.
See [accepting a file](/native/drag-and-drop/#the-js-side).

### Keyboard and text

`keydown`, `keyup` (`key`, `code`, `location`, modifiers); `textinput` - committed text (a typed character, an IME result); `beforeinput` - before an edit, cancelable (a mask or filter cancels it), with `inputType`; `input` - after an edit; `change` - on commit, not on every edit; `compositionstart` / `compositionupdate` / `compositionend` - IME composition.

During `compositionupdate`, `event.detail.data` holds the provisional text. `event.detail.caret` is an offset in UTF-16 code units within that text. `event.detail.target` is the target clause as a pair of offsets or `null`. The outer `event.target` is still the element. In Rust, the corresponding offsets use UTF-8 bytes.

```js
document.querySelector("input").on("compositionupdate", event => {
  const { data, caret, target } = event.detail;
  console.log(data.slice(0, caret), target);
});
```

### Focus

`focus`, `blur` (don't bubble), `focusin`, `focusout` (bubble). The focus model and Tab order: [events and behaviors](/concepts/events-and-behaviors/#focus).

### Controls and dialogs

`close` (a `<dialog>` closed; doesn't bubble), `cancel` (Esc / a cancel button asked it to close; cancelable), `toggle` (a `<details>` opened or closed; doesn't bubble), `navigate` (a link was activated; the host decides), `command` (a menu item activated, targeted at its split button: [popups](/html/popups/#menus)).

### Popups

`beforepopup` (before measurement; cancelable), `popupopened`, `popupclosed` - all bubble ([popups](/html/popups/#the-popup-model)).

### Clipboard

`copy`, `cut`, `paste` - before the operation, cancelable, with `clipboardData`.

Enable the optional `clipboard-watch` Cargo feature to receive
`clipboardchange` in every open window, including inactive ones. The event
targets the body, bubbles to the window and cannot be canceled. It carries
no clipboard contents.

```js
window.on('clipboardchange', () => {
    document.querySelector('#status').textContent = 'Clipboard has changed';
});
```

In Rust, use `EventKind::ClipboardChange` with `Document::on_window` or
`WindowBuilder::on_event`. Compare `rwg::clipboard::ClipboardVersion::current()`
with a saved version before using a deferred clipboard offer. Multiple
changes can share one notification on macOS. On X11, XFixes reports
selection changes. Without it, rwg checks the clipboard owner every
500 ms and can miss repeated copies from the same owner.

To inspect the available formats, enable `data-object` (included by
`system-drag-drop`) and call `rwg::clipboard::DataObject::from_clipboard()`.
Use `formats()` to list the offer before requesting a representation.

### Tooltips

`tooltiprequest` - asked when a tip shows; assign `e.tooltip` or `preventDefault()` ([tooltips](/html/popups/#tooltips)).

### Animation and scrolling

`transitionrun`, `transitionstart`, `transitionend`, `transitioncancel`; `animationstart`, `animationiteration`, `animationend`, `animationcancel` - all bubble, none cancelable. Scrolling uses `scroll` and `scrollend`.

- **`scroll`** is dispatched at most once per frame per container. An element's event does not bubble; page scrolling targets `<html>` and bubbles to `window`.
- **`scrollend`** is dispatched at the end of a smooth scroll, when the scrollbar thumb is released, or after 100ms without movement.

Scroll events with no listeners are not dispatched.

### Window

`activate`, `deactivate` - the window became / stopped being the active one.

### Images

An `<img>` sends `load` when its source decodes or `error` if loading or
decoding fails. Both events are non-bubbling and non-cancelable. Attach a
listener directly to the image. A cached image also sends its event during
a pump. Changing the source supersedes a pending request for the old URL.

```js
const img = document.querySelector("img");
img.on("load", () => console.log(img.naturalWidth, img.naturalHeight));
img.on("error", () => console.log("Cannot open", img.src));
img.src = "app:///photo.jpg";
```

### Document lifecycle

In order: `parsed` (DOM built, page scripts not yet run), `DOMContentLoaded` (initial scripts and styles settled), `complete` (initial resources settled, including failures), then at close: `closerequest` (cancelable - a veto keeps the document) and `unload`.
