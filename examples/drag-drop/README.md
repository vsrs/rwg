# Native file receiving and local note dragging

<img src="../../site/public/gallery/drag-drop.png" width="766" alt="A dashed drop zone for files and folders">

Applications use rwg's default `system-drag-drop` feature. This example
forwards its own default `system-drag-drop` feature to the dependency.
`cargo run -p rwg-example-drag-drop --no-default-features` runs the same
page with receiving disabled; native offers are rejected. The flag does
not require `script` for Rust handlers; this sample uses JS for presentation.

On Windows, macOS, X11 and Wayland, drag the blue note into the box. Its `dragrequest` handler
calls `window.performDrag` with local metadata, a private payload and the
note as the native drag image. Press Esc to cancel. The Promise reports
`copy` or `none`. The note stays in place after a successful copy.

Run `cargo run -p rwg-example-drag-drop --bin drag-drop` and drag files or
folders from the system file manager onto the marked area. The default
`FileDropHandler` provides `{ name, path, kind }` entries without reading contents.
Kind is `file`, `folder` or `unknown`, using best-effort metadata (ADR-0305).
Cancel `dragover` to allow Copy; cancel `drop` after consuming its data.

The example uses rwg's defaults, including the native host,
`system-drag-drop` and `script`. Rust handlers can receive files without
`script`. This page uses JavaScript to display the preview and results.

`event.dataTransfer.preview` is prepared once for display while hovering.
`event.dataTransfer.data` becomes available only on drop. The transfer
object is shared across the session's events. This is rwg's receiving API,
not the browser's full DataTransfer API.

For other formats use `WindowBuilder::drop_handler` and implement
`DropHandler` with your own associated `Payload`. Its native `DataObject`
wrapper is in `rwg-clipboard`; the hosts expose `formats()` and `native()`.
Prepare metadata once, materialize data in `read`, and release session
resources in `finish`. See ADR-0301.

## Building a native offer in Rust

Run `cargo run -p rwg-example-drag-drop --example native-drag`. Drag
the card between the two windows to copy a typed Rust note. Drop it
in a text editor to receive its public text or HTML. Pass absolute file
paths after `--` to include files and folders in the native offer.

The [Rust source](examples/native-drag.rs) uses the same
`Drag::local` and `Drag::data_object_factory` calls on all four hosts.
You can also build a `DataObject` ahead of time and pass it to
`Drag::data_object`. For custom bytes use a clipboard format ID on
Windows, a pasteboard type such as `"org.example.note"` on macOS or a
target name such as `"application/x-example-note"` on X11 or Wayland.

Use `RWG_BACKEND=wayland` for native Wayland Copy. Starting a drag needs
a version 3 data device. X11 uses XDND v5 Copy. Only the application can read a
local payload. To test external transfers, drag the card from native-drag
to an editor or, with paths supplied, to the file drop example. Read
external formats with `DataObject::read` during drop. Use
`DataObject::snapshot` before returning if deferred access is required.

## Live checks

On macOS, `cargo run -p xtask -- gui-smoke` checks Esc, Copy, a typed
note between windows and a file and directory sent to another process.

Windows regression: `cargo run -p xtask -- gui-smoke` includes this example
and an independent [.NET OLE source](../../xtask/win/file-source.ps1). It sends a file and
directory, cancels, rejects outside the target and closes during hover.
It also runs the [disabled receiver](../../xtask/fixtures/drag-drop-disabled/Cargo.toml)
and checks for a native None result with no preview or drop events.
Run `cargo run -p rwg-test-drag-drop-disabled` to open the same page
without native receiving. Building this package separately keeps the
example's default features out of the test.
Set `RWG_GUI_SMOKE_FILTER=drag-drop` for a focused repeat. The helper owns
only its test windows and fixtures under target/gui-smoke/drop-fixtures.
