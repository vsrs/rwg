---
title: Platform support
description: Choose what to verify in a headless document and what needs the Windows or macOS window host.
---

The same HTML, CSS and application logic can run in a [Document](/concepts/documents-and-host/) on either platform. Use a headless document for fast checks and the target operating system for the final interaction and appearance.

| Capability | Windows | macOS | Headless document |
| --- | --- | --- | --- |
| Window and text rendering | Direct2D and DirectWrite | CoreGraphics and CoreText | Layout and display list. CrudeText supplies deterministic metrics. |
| [Off-screen snapshots](/guides/testing-ui/#snapshots-the-rendered-pixels) | `rwg::win::snapshot` | `rwg::mac::snapshot` | Native pixels require a platform renderer. |
| [Keyboard and IME](/concepts/keyboard-and-ime/) | System input method | System input method | Feed keys, committed text and composition separately. |
| [Clipboard notifications](/script/events/#clipboard) with `clipboard-watch` | `WM_CLIPBOARDUPDATE` | One app timer checks the pasteboard version every 500 ms. | Dispatch a synthetic event. |
| [Accessibility](/guides/accessibility/) with `a11y` | UI Automation | VoiceOver | Inspect the tree. Spoken output requires the screen reader. |
| [File and folder pickers](/html/dialogs/#system-file-and-folder-dialogs) with `system-dialogs` | Native picker | Returns `Unsupported` | Supply test values from the host. |
| [Receive drops](/native/drag-and-drop/#the-drop-pipeline) with `system-drag-drop` | Files, folders and custom offers | Files, folders and custom offers | A synthetic drop event has no native data. |
| [Start a drag](/native/drag-and-drop/#starting-a-drag) with `system-drag-drop` | Copy local data or offer system formats through `IDataObject` | Copy local data or offer system formats through `NSPasteboard` | The system drag loop requires a native window. |
| [Images](/guides/images/) | WIC by default | ImageIO by default | Decoding depends on the target and enabled codecs. |
| [Window chrome](/html/window-chrome/) | Native caption and Windows materials | AppKit title bar and materials | Test document state separately from native hit testing. |

The default Cargo features include both platform selections. Cargo builds the host for the current target. In a [minimal build](/getting-started/installation/#choosing-features) select `win` on Windows or `mac` on macOS. A feature can expose a shared API even when the host returns an unsupported-operation error. For example, an application can offer a recent-document list when the system picker is unavailable.

## Check one interaction on each host

From the repository root run `cargo run -p rwg-example-ime`. Focus the field and start a composition with an installed input method. Cancel once, then repeat and commit. Check that the provisional text disappears on cancel and the committed string appears once. Try moving the window between displays and verify the candidate window stays near the caret.

For a rendering problem, set [diagnostic variables](/guides/debugging/#engine-trace-switches) in the shell that starts the application.

**Windows PowerShell**

```powershell
$env:RWG_WIN_DEBUG = "1"
cargo run -p rwg-example-hello
Remove-Item Env:RWG_WIN_DEBUG
```

**macOS**

```sh
RWG_MAC_DEBUG=1 RWG_MAC_DUMP="$PWD/frame.png" cargo run -p rwg-example-hello
```

The macOS capture path holds the last written frame. Use a separate run for each window you want to inspect. Compare text wrapping, focus rings and popup placement on both systems before choosing reference images.
