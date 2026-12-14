---
title: Drag and drop
description: Native drag and drop in rwg - drop handlers with typed payloads, the default file handler, and the JS events.
---

With the `system-drag-drop` feature (on by default), an rwg window accepts native drops - files from the OS, and custom data with a typed Rust pipeline. The feature is independent of scripting: Rust use needs no `script`.

## The drop pipeline

A `DropHandler` drives a drop in three steps, all on the UI thread but **without** a document or window-state borrow (use `Window::post` for UI updates from them):

```rust
pub trait DropHandler: 'static {
    type Payload: 'static;
    // the drop was offered: look at the DataObject, decide, prepare
    fn prepare(&mut self, source: &DataObject) -> Result<Self::Payload, DropError>;
    // what the drag preview shows while over the window
    fn preview(&self, payload: &Self::Payload) -> Value;
    // the drop happened: read the data
    fn read(&mut self, source: &DataObject, payload: &mut Self::Payload)
        -> Result<Value, DropError>;
    // exactly once per successful prepare, however it ended
    fn finish(&mut self, source: &DataObject, payload: Self::Payload, outcome: DropOutcome);
}
```

- **`DataObject`** is the native offer: `has_files()`, `files()`, and custom formats.
- **`DropOutcome`** reports how it ended: `Dropped { accepted }`, `Aborted` (leave or cancel - some platforms can't tell them apart), `Failed(DropError)`, `WindowClosed`.
- Register per window: `Window::builder().drop_handler(MyHandler)`.

## Files, out of the box

The default handler, `FileDropHandler`, prepares a `Vec<DroppedFile>` from a native file offer: path, name, and a best-effort `DroppedFileKind` - file, directory, or unknown. Missing metadata and linked entries remain `unknown`; the handler does not guarantee that a path exists or is safe to use later. Its script-facing preview and drop data are arrays of objects with `path`, `name`, and `kind`. Replace it with your own `drop_handler(...)` to change the preparation, the preview, or the completion.

## The JS side

A native drag sends `dragenter`, `dragover`, then `dragleave` or `drop`. All listeners in the same drag session see the same `event.dataTransfer` object. Inspect `preview` to decide whether to accept the offer. Its `data` property stays `undefined` until the drop handler reads the data.

With the default file handler, a target can accept a single file and display its name. Cancel `dragover` to allow a drop. Cancel `drop` when you accept the delivered data.

```html
<div id="zone">Drop one file here</div>
<script>
  const zone = document.querySelector("#zone");
  function singleFile(items) {
    return items && items.length === 1 && items[0].kind === "file";
  }
  zone.on("dragover", event => {
    if (singleFile(event.dataTransfer?.preview)) event.preventDefault();
  });
  zone.on("drop", event => {
    const files = event.dataTransfer?.data;
    if (!singleFile(files)) return;
    event.preventDefault();
    zone.textContent = files[0].name;
  });
</script>
```

The file handler reads the offer again at drop time, so check the delivered data even if the preview matched. A [script-created event](/script/events/#drag-and-drop) has no native transfer session.
