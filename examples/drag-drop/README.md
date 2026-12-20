# Native file receiving

<img src="../../site/public/gallery/drag-drop.png" width="766" alt="A dashed drop zone for files and folders">

Run `cargo run -p rwg-example-drag-drop` and drag files or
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
wrapper is in `rwg-clipboard`; Windows exposes `formats()` and `native()`.
Prepare metadata once, materialize data in `read`, and release session
resources in `finish`. See ADR-0301.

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
