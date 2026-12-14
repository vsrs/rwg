---
title: Dialogs
description: The dialog element in rwg - modal and modeless dialogs, dialogs in their own OS window, and the dialog-as-form model.
---

`<dialog>` is rwg's modal window primitive: a page element that opens over the page (or in an OS window of its own), with focus management, Esc/Enter semantics, and a structured result. This page covers the element, its form model, and `window.showModal`.

## Basic usage

```html
<button id=delete type=button>Delete...</button>
<dialog id=confirm>
  <p>Delete the file?</p>
  <button id=no role=cancel autofocus>Cancel</button>
  <button id=yes role=default>Delete</button>
</dialog>
<script>
  const d = document.querySelector("#confirm");
  document.querySelector("#delete").on("click", () => d.showModal());
  d.on("close", () => console.log(d.returnValue));
</script>
```

## Methods and properties

| Member | Behavior |
|---|---|
| `show(options)` | Show non-modally: sets `open`; the rest of the page stays live. |
| `showModal(options)` | Show modally (below). Throws `InvalidStateError` if already open non-modally; a no-op if already modal. |
| `close(value)` | Close; `value` (if given) becomes `returnValue`. |
| `open` | Whether it is open (the `open` attribute). Writing `true` acts as `show()`, `false` as `close()`. |
| `returnValue` | String: the `close(value)` argument, or the JSON field object when a button closed the dialog (below). Cancel leaves it unchanged. |
| `value` | The dialog's fields as one object; writing fills the fields (below). |
| `closeReason` | How it last closed: `default` (a button), `cancel`, or `close`. |

Options: `{ window: true, title }` opens the dialog in its own OS window (below).

## Modal behavior

- **Immediate:** `open` is set in the same script turn.
- **The page under it is inert** (as [`inert`](/html/elements/)): pointer events pass nothing through, Tab cycles inside the dialog, clicking the page doesn't move focus out.
- **Focus** moves into the dialog after the script turn: the first `[autofocus]`, else the first focusable element, else the dialog itself. The focus ring shows if the last input was the keyboard.
- **Esc** presses the dialog's `role=cancel` button. Without one, the dialog gets a cancelable `cancel` event (`preventDefault()` keeps it open), then closes.
- **Closing** (`close()`, Esc, removing `open` from outside) returns focus to the element focused at open time (if it still exists), then fires `close` (does not bubble).
- **Stacking:** a modal opened over another makes the lower one inactive; Esc closes only the top one.

## Appearance

The UA sheet hides `dialog` without `open`, centers an open one horizontally at content width (capped to the window), and gives a modal `position: fixed`, a top offset of 15% of the window, a shadow, and `z-index: 100`. Useful selectors:

- `dialog[open]` - an open dialog;
- `dialog:modal` - the topmost modal;
- `html:rwg-modal` - the page while a modal is open.

There is no `::backdrop`; dim the page with a wide shadow instead:

```css
dialog:modal { box-shadow: 0 0 0 2000px rgba(27, 31, 35, .35); }
```

## In its own OS window

```js
dialog.showModal({ window: true });                  // the title attribute names the window
dialog.showModal({ window: true, title: "Rename" });
```

The dialog opens as a real window: title bar and close button, sized to the dialog's content, centered over the page's window. The owner window is disabled while it is open. It is still the same document - fields, handlers, `returnValue`, and focus behave exactly as in-page, and `close()` closes the window. The window's close button and Alt+F4 act like Esc (the `role=cancel` button, else the cancelable `cancel` event). In the window the dialog carries a `:window` state; the UA sheet strips the in-page positioning, so author rules for `dialog:modal` should scope page dimming with `dialog:modal:not(:window)`.

## The dialog is a form

A `<form>` inside a dialog is unnecessary: fields with a `name` attribute are its form.

```html
<dialog id=contact>
  <input name=name>
  <label><input type=checkbox name=favorite> favorite</label>
  <button role=cancel>Cancel</button>
  <button id=add role=default>Add</button>
</dialog>
```

- **Enter** presses the `role=default` element, **Esc** the `role=cancel` one. Both act within the focus's scope: the nearest `<form>`, else the nearest `<dialog>`, else the page. Enter does not press a button when the focused element takes it itself (textarea, button, link, select). "Pressing" is a `click`, so the button's handlers run.
- **Any button in the dialog closes it**: `<button>`, `input[type=submit]`, `role=default` - except `type=button` / `reset` / `checkbox` / `radio`. `preventDefault()` in the click handler keeps it open.
- **`returnValue` on a button close** is the JSON of the fields plus `$action` (the button's `id`, else its `name`, else `null`): `{"name":"Ann","favorite":false,"$action":"add"}`.
- **`role=cancel`** cancels like Esc: cancelable `cancel` event, then close; `returnValue` unchanged.
- **`dialog.value`** reads the fields as one object (same table as [form values](/html/forms/#form)); writing fills the fields without firing `input`/`change`.

## `window.showModal(content, options)`

A dialog without a `<dialog>` in the markup:

```js
const r = await window.showModal(`
    <input name=name>
    <button role=cancel>Cancel</button><button id=add role=default>Add</button>`,
  { window: true, title: "New contact", value: { name: "Ann" } });
// r: {"name":"Ann","$action":"add"}, or null on cancel
```

- **`content`** is markup or an element. An element moves into the dialog and back when it closes.
- **`options`:** `window`, `title` as above; `value` for initial field values; `id`, `class` for the dialog element.
- The dialog is created in `<body>` and removed after closing.
- **The promise resolves** to the field object with `$action` on a button close, `null` on cancel (Esc, `role=cancel`, the window's close button), or the `close(v)` value. The dialog element itself is `promise.dialog`.

## Not supported

`::backdrop`; vertical centering (a modal sits at 15% from the top); `<form method=dialog>` and form submission; the `closedby` attribute and light-dismiss; a top layer (a modal is a `position: fixed` block at `z-index: 100` - another fixed block with a higher `z-index` paints over it); opening anything but `<dialog>` in a window.

## System file and folder dialogs

For "open file", "save as", and "choose folder", rwg drives the OS's own pickers - enabled by the `system-dialogs` Cargo feature (on by default). The Windows host uses `IFileOpenDialog` / `IFileSaveDialog`, owned by the calling rwg window; other supplied hosts report `Unsupported`. The Rust API works without the `script` feature; with the feature off, these APIs are absent entirely.

### From JavaScript

```js
const file   = window.openFile({
  caption: "Open text",
  filter: "Text|*.txt;*.md|All files|*.*",
});
const files  = await window.openFileAsync({ multiple: true });
const folder = window.openFolder({ caption: "Choose a folder" });
const dest   = await window.saveFileAsync({
  name: "untitled.txt",
  extension: "txt",
  filter: "Text|*.txt",
});
```

- `openFile` / `saveFile` are synchronous; the `*Async` forms return promises.
- A successful single selection is a `file:` URL (properly encoded); `multiple: true` always returns an array, even for one file. Save accepts one path.
- **Cancel returns/resolves `null`.** Invalid options and native failures throw (or reject with) an Error named `SystemDialogError`.
- `openFolder` / `openFolderAsync` select existing directories; folder URLs end in `/`. File-only options (`name`, `extension`, `filter`) are invalid for folders.

| Option | Meaning |
|---|---|
| `caption` | The native dialog title. |
| `filter` | Label/pattern pairs: `Text|*.txt;*.md|All files|*.*`. |
| `extension` | Default suffix without a leading dot. |
| `path` | Absolute native path or `file:` URL (a folder, or an initial filename for file pickers; an existing directory for folder pickers). |
| `name` | Initial filename, overriding the filename in `path`. |
| `multiple` | Defaults to false; file open and folder selection, not save. |

The dialog **selects paths only** - it doesn't load a document or write a file (the app implements file access itself), and Save keeps the native overwrite confirmation.

### From Rust

```rust
use rwg::dialogs::{FileDialogOptions, FileFilter};

window.open_file_async(
    FileDialogOptions {
        filters: vec![FileFilter::new("Text", ["*.txt", "*.md"])],
        ..Default::default()
    },
    |result| {
        // Result<Option<Vec<PathBuf>>, SystemDialogError>; Ok(None) = cancelled
    },
);
```

`Window::open_file` / `save_file` are synchronous; their `_async` counterparts take a callback that runs once on the owner UI thread after the method returns (no async runtime needed). `Window::open_folder` / `open_folder_async` take `FolderDialogOptions { caption, path, multiple }`. Errors distinguish `Unsupported`, `NotReady`, `Closed`, `Busy`, `Aborted`, `InvalidOptions`, and `Native { code, message }`; a second pending request for the same owner is `Busy`.

### Modality and lifetime

Prefer the async forms when other documents and timers should keep working: **synchronous selection pauses rwg document processing across the UI thread** while the native modal loop runs, and resumes when the picker closes. Closing the owner window or replacing its page aborts its pending request (`Aborted` in Rust; an old JS promise is abandoned and never runs in the replacement document).
