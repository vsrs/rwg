---
title: Drag and drop
description: Native drag and drop in rwg - drop handlers with typed payloads, the default file handler, and the JS events.
---

With the `system-drag-drop` feature (on by default), an rwg window accepts native drops - files from the OS, and custom data with a typed Rust pipeline. The feature is independent of scripting: Rust use needs no `script`.

## Starting a drag on Windows

When the primary button moves beyond the Windows drag threshold, rwg sends
one bubbling `dragrequest` to the element where the press began. Its
`startX` and `startY` are the press coordinates in DIPs. `clientX` and
`clientY` give the current position. The event also has `button`, `buttons`
and the modifier flags.

Call `window.performDrag` synchronously in that handler. If nobody calls it,
normal pointer handling continues. Calling `preventDefault()` on
`dragrequest` vetoes a queued request. A control that uses its own threshold
can also start a drag during a primary-button `mousemove`. No attribute is
required. Once a drag starts, rwg releases pointer capture and suppresses
the click for that press.

```html
<div id="note">Drag this note</div>
<div id="inbox">Drop here</div>
<script>
  const note = document.getElementById("note");
  const inbox = document.getElementById("inbox");
  note.on("dragrequest", async () => {
    const effect = await window.performDrag({
      preview: { kind: "note" },
      data: { id: 42, text: note.textContent },
      image: note
    });
    console.log(effect);
  });
  inbox.on("dragover", e => {
    if (e.dataTransfer?.preview?.kind === "note") e.preventDefault();
  });
  inbox.on("drop", e => {
    if (e.dataTransfer?.preview?.kind !== "note") return;
    inbox.textContent = e.dataTransfer.data.text;
    e.preventDefault();
  });
</script>
```

The Promise resolves to `"copy"` on acceptance and `"none"` on cancellation
or refusal. An invalid request or native error rejects it. Only Copy is
offered. Keep the original data after a copy.

| Option | Meaning |
| --- | --- |
| `data` | Local value, available on drop in this window or another rwg window on the same UI thread. Values are copied, including ArrayBuffer and Uint8Array bytes. |
| `preview` | Optional local metadata for dragenter and dragover. |
| `image` | Shell drag image. Defaults to the pressed element. Pass an element or `{ width, height, rgba, x, y }` with straight RGBA bytes and a pointer offset in pixels. |
| `text`, `html`, `files` | Optional system formats for other applications. Supply a string, an HTML fragment or an array of absolute paths. |

Local data and preview stay out of the system formats. A local offer takes
precedence over the receiving window's native handler. A drag with only
system formats uses the regular drop pipeline, including in rwg.

### Rust sources and IDataObject

Use `Window::perform_drag` with `Drag::new().local(payload)`. The receiving
event can borrow the original type with `event.drop_payload::<T>()` without
requiring `Clone` or `Send`. A local `rwg::Value` is also exposed to JS.

```rust
use rwg::{DataObject, Drag, Window, events::EventKind};

let window = Window::builder()
    .html("<div id=note>Drag me</div>")
    .on_ready(|window, doc| {
        let note = doc.query("#note").unwrap();
        doc.on(note, EventKind::DragRequest, move |_, _| {
            let drag = Drag::new()
                .local(42_u64)
                .image(note)
                .data_object_factory(|| {
                    let object = DataObject::empty()?;
                    object.set_text("Note 42")?;
                    object.set_html("<b>Note 42</b>")?;
                    Ok(object)
                })
                .on_finish(|result| println!("{result:?}"));
            if let Err(error) = window.perform_drag(drag) {
                eprintln!("{error}");
            }
        });
    })
    .open();
```

The factory runs after input dispatch and before the OLE loop. The
`text`, `html` and `files` builders cover common formats. For custom
HGLOBAL data use `DataObject::set_bytes(format_id, bytes)`. For delayed
rendering pass your own `IDataObject` with
`Drag::data_object(DataObject::new(native))`. The Shell drag image needs
support for storing and retrieving its private formats. The drag can still
proceed if the Shell helper cannot create the image.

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
