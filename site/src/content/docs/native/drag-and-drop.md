---
title: Drag and drop
description: Copy data between rwg windows, offer native formats to other applications, and receive files from the desktop.
---

An rwg window can receive files and folders from the desktop. Where the
[platform supports starting a drag](/getting-started/platforms/), you can
also drag an item within a window, between rwg windows, or into another
application. rwg supports **Copy**. A successful drop leaves the original
item in place.

The `system-drag-drop` feature is on by default. Rust handlers work without
`script`. In JavaScript, check `typeof window.performDrag === "function"`
before showing a drag source.

Try the [drag and drop example](/examples/#drag-drop) from the repository root.

```sh
cargo run --package rwg-example-drag-drop --bin drag-drop
```

Drop a file from the desktop into the dashed box. If the blue note is
visible, drag it into the box, then repeat and press Esc to cancel.
The file comes from the system. The note stays inside the application.

## Starting a drag

When the pointer crosses the drag threshold with the primary
button held, rwg sends one bubbling `dragrequest` to the element where
the press began. A parent can handle the request for all its children.
Windows uses the system threshold. macOS uses four points along either axis.

Call `window.performDrag(options)` during the handler, before the first
`await`. You can await the returned Promise. If nobody calls
`performDrag`, pointer handling continues normally. Setting
`draggable="true"` alone does not start a drag.

```html
<div id="note">Review the release notes</div>
<div id="inbox">Drop a note here</div>
<script>
  const note = document.getElementById("note");
  const inbox = document.getElementById("inbox");

  note.on("dragrequest", async () => {
    try {
      const effect = await window.performDrag({
        preview: { kind: "note" },
        data: { id: 42, text: note.textContent },
        image: note
      });
      console.log(effect);
    } catch (error) {
      console.log(String(error));
    }
  });

  inbox.on("dragover", e => {
    if (e.dataTransfer?.preview?.kind === "note") e.preventDefault();
  });
  inbox.on("drop", e => {
    const transfer = e.dataTransfer;
    if (transfer?.preview?.kind !== "note") return;
    if (typeof transfer.data?.text !== "string") return;
    inbox.textContent = transfer.data.text;
    e.preventDefault();
  });
</script>
```

The two calls to `preventDefault()` have different jobs. On `dragover`
the target tells the system it can accept the offer at this position.
On `drop` it confirms that it consumed the delivered data. The Promise
resolves to `"copy"` on success or `"none"` on refusal or cancellation.
An invalid request or a native error rejects it.

On the source, `preventDefault()` on `dragrequest` **vetoes** a queued
drag. A control with its own threshold can call `performDrag` from a
primary-button `mousemove` instead. Only one request can start per press.
Starting a drag releases pointer capture and suppresses the click for that
press. See [drag event fields](/script/events/#drag-and-drop).

### Choosing the data to offer

Supply at least one of `data`, `text`, `html` or `files`. You can combine
local and system formats in the same request.

| Option | Who can read it | Value |
| --- | --- | --- |
| `data` | rwg windows on the same UI thread | A local value delivered on `drop`. Objects, arrays, `ArrayBuffer` and `Uint8Array` contents are copied. |
| `preview` | Same local receivers | Optional metadata for deciding whether to accept `data`. |
| `text` | Native targets | A string offered as Unicode text. |
| `html` | Native targets | An HTML fragment in `HTML Format` on Windows, `public.html` on macOS or `text/html` on X11 and Wayland. |
| `files` | Native targets | An array of absolute paths to existing files or folders, offered as `CF_HDROP` on Windows, file URLs on macOS or `text/uri-list` on X11 and Wayland. |

For example, add `text` to let a text editor receive the note's title while
the ID stays in rwg. Use this handler in place of the source handler above.

```js
note.on("dragrequest", () => {
  const text = note.textContent;
  window.performDrag({
    preview: { kind: "note" },
    data: { id: 42, text },
    text
  }).catch(error => console.log(String(error)));
});
```

When `data` is present, local receivers use it directly and bypass their
`DropHandler`. Other applications can read only the system formats.
Without `data`, even another rwg window uses its [native drop handler](#the-drop-pipeline).
The default handler accepts file lists. A text-only or HTML-only offer
requires a custom receiver in rwg.

### Drag image

By default, a copy of the pressed element follows the pointer.
Pass another element as `image` to show a whole row when the user grabs
its icon. rwg draws the element and its children on a transparent
background, preserving rounded corners.

Run the [drag and drop example](/examples/#drag-drop). Grab the blue note
and hold it over the dashed border without releasing the mouse button.

![The translucent blue note overlaps the dashed border of the highlighted drop zone.](/images/drag-image.png)

In the [example source](https://github.com/vsrs/rwg/blob/main/examples/drag-drop/src/page.html),
`image: source` draws the note under the pointer. The drop zone reads
`preview.kind` to decide whether to show "Copy note".

For a custom bitmap, pass `image: { width, height, rgba, x, y }`.
Each dimension can be 1 to 4096 pixels. Supply a `Uint8Array` or
`ArrayBuffer` with four RGBA bytes per pixel and unpremultiplied alpha.
The pointer offset `x, y` is measured in pixels from the top left of the
image and defaults to `0, 0`.

### Rust sources and IDataObject

Call `Window::perform_drag` from the same input events.
`Drag::local` takes ownership of a `'static` payload. It can hold a type
that implements neither `Clone` nor `Send`. Rust listeners borrow it with
`event.drop_payload::<T>()`. Use a local `rwg::Value` when JavaScript also
needs to read `dataTransfer.data`.

This window accepts its own typed notes. Other applications can receive
the same note as plain text or HTML.

```rust
use rwg::{DataObject, Drag, Window, events::EventKind};

struct Note(String);

fn main() {
    Window::builder()
        .html("<div id=note>Drag me</div><div id=inbox>Drop here</div>")
        .on_ready(|window, doc| {
            let note = doc.query("#note").unwrap();
            let inbox = doc.query("#inbox").unwrap();

            doc.on(note, EventKind::DragRequest, move |_, _| {
                let drag = Drag::new()
                    .local(Note("Note 42".into()))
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

            doc.on(inbox, EventKind::DragOver, |_, event| {
                if event.drop_payload::<Note>().is_some() {
                    event.prevent_default();
                }
            });
            doc.on(inbox, EventKind::Drop, move |ctx, event| {
                let Some(text) = event.drop_payload::<Note>().map(|n| n.0.clone()) else {
                    return;
                };
                ctx.post(move |doc| doc.set_text(inbox, &text));
                event.prevent_default();
            });
        })
        .open();
    rwg::run().unwrap();
}
```

`perform_drag` returns `Result<(), DropError>` immediately. An `Ok(())`
means the request was queued. Use `on_finish` to observe `DragResult::Copy`,
`DragResult::Cancelled` or `DragResult::Failed(error)`. The enum is
non-exhaustive.

For common formats, `Drag::text`, `Drag::html` and `Drag::files` build
the offer directly. Use `Drag::preview` for local metadata and
`Drag::image` or `Drag::bitmap` for the pointer image.

For more control, choose how to supply the native data object.

- Pass a prepared object to `Drag::data_object`, or supply a closure to
  `Drag::data_object_factory`. The factory runs once after input dispatch,
  before the native session starts.
- `DataObject::empty()` creates a writable offer independent of the general
  clipboard. Add representations with `set_text`, `set_html`, `set_files`
  and `set_bytes`. Supply the full file list in one call.
- On Windows and macOS, `DataObject::new(native)` wraps an existing object. Use `native()` to
  borrow it and `formats()` to inspect its advertised types.

On Windows, `native` is an `IDataObject`. Use a numeric clipboard format ID
with `set_bytes` for a custom `HGLOBAL` format. A provider can render data
on demand. The Shell drag image requires support for private formats.

On macOS, `native` is a retained `NSPasteboard`. Use a dedicated pasteboard
and keep its contents valid until the session ends. AppKit requests data
from its items on demand. For example, `object.set_bytes("org.example.note",
&[1, 2, 3])?` adds a custom type. Text, HTML and custom bytes share the
first item with the first file URL. Each additional file gets its own item.

On Linux, use `set_bytes` with a MIME type for a custom representation.
The file handler accepts local file URLs, with at most 4096 paths and
4 MiB per list. X11 sends and receives Copy drags through XDND versions 3
through 5.

[Native Wayland](/getting-started/platforms/#native-wayland-experimental)
also supports Copy in both directions. Starting a drag requires a left
button press and version 3 of the Wayland data device. rwg copies up to
64 MiB across all outgoing public formats before the drag starts. Local
values stay in the application. On receipt, read external bytes in
`DropHandler::read` while the offer is valid.

## The drop pipeline

Register a custom handler with `Window::builder().drop_handler(handler)` to support
other formats or control which data reaches scripts.

| `DropHandler` method | When it runs |
| --- | --- |
| `prepare(&mut self, source)` | On entry. Inspect the `DataObject` and return a typed payload or `DropError::Rejected` to decline. |
| `preview(&self, payload)` | Once after preparation. Return a lightweight `Value` for hover events. |
| `read(&mut self, source, payload)` | After the final accepted `dragover`. Read the current offer and return the `Value` to deliver on `drop`. |
| `finish(&mut self, source, payload, outcome)` | Once per successful preparation, including cancellation, read failure and window closure. |

The handler chooses its own `type Payload: 'static`. Both `prepare` and
`read` return a `Result` with `DropError` on failure. `read` receives the
final `&DataObject` and a mutable borrow of the payload. `finish` takes
ownership of the payload.

The hooks run on the UI thread without holding a document borrow.
Use [Window::post](/native/application/#the-window-handle) for UI changes.
`DropOutcome` reports `Dropped { accepted }`, `Aborted`, `Failed(error)`
or `WindowClosed`. Leaving a window and entering it again starts a fresh
receiving session, even during the same drag.

## Files, out of the box

The default `FileDropHandler` uses `DataObject::has_files()` and
`DataObject::files()` to prepare a `Vec<DroppedFile>`. It reads paths and
filesystem metadata without opening the file contents. Rust listeners can
borrow the list with `event.drop_payload::<Vec<DroppedFile>>()`.

JavaScript sees an array of objects with `name`, `path` and `kind`.
The kind is `"file"`, `"folder"` or `"unknown"`. Missing metadata and
symbolic links produce `"unknown"`. Validate the path again when using it.

## The JS side

Within one receiving session, `dragenter`, `dragover`, `dragleave` and
`drop` share the same `event.dataTransfer` object. Inspect `preview` while
hovering. `data` stays `undefined` until the drop. A target should validate
the delivered value again because the file list can change after entry.

This target accepts one regular file and displays its name.

```html
<div id="zone">Drop one file here</div>
<script>
  const zone = document.querySelector("#zone");
  function singleFile(items) {
    return Array.isArray(items) && items.length === 1 && items[0]?.kind === "file";
  }
  zone.on("dragover", event => {
    if (singleFile(event.dataTransfer?.preview)) event.preventDefault();
  });
  zone.on("drop", event => {
    const files = event.dataTransfer?.data;
    if (!singleFile(files)) return;
    zone.textContent = files[0].name;
    event.preventDefault();
  });
</script>
```

When a drop zone contains child elements, moving between them can trigger
`dragleave`. Keep the zone highlighted while `event.relatedTarget` is still
inside it. Clear the highlight when the pointer leaves the zone or the
drop succeeds. A [script-created event](/script/events/#drag-and-drop)
has no native transfer session.
