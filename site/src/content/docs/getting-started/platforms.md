---
title: Platform support
description: Choose what to verify in a headless document and what needs a Windows, macOS or Linux window.
---

The same HTML, CSS and application logic can run in a [Document](/concepts/documents-and-host/) on all three platforms. Use a headless document for fast checks and the target operating system for the final interaction and appearance.

| Capability | Windows | macOS | Linux (X11) | Headless document |
| --- | --- | --- | --- | --- |
| Window and text rendering | Direct2D and DirectWrite | CoreGraphics and CoreText | GLX, HarfBuzz and FreeType | Layout and display list. CrudeText supplies deterministic metrics. |
| [Off-screen snapshots](/guides/testing-ui/#snapshots-the-rendered-pixels) | `rwg::win::snapshot` | `rwg::mac::snapshot` | `rwg::linux::snapshot` on a GLX display | Native pixels require a platform renderer. |
| [Keyboard and IME](/concepts/keyboard-and-ime/) | System input method | System input method | XKB and XIM | Feed keys, committed text and composition separately. |
| [Clipboard notifications](/script/events/#clipboard) with `clipboard-watch` | `WM_CLIPBOARDUPDATE` | One app timer checks the pasteboard version every 500 ms. | XFixes or owner polling every 250 ms | Dispatch a synthetic event. |
| [Accessibility](/guides/accessibility/) with `a11y` | UI Automation | VoiceOver | AT-SPI | Inspect the tree. Spoken output requires the screen reader. |
| [File and folder pickers](/html/dialogs/#system-file-and-folder-dialogs) with `system-dialogs` | Native picker | Returns `Unsupported` | FileChooser portal for local paths | Supply test values from the host. |
| [Receive drops](/native/drag-and-drop/#the-drop-pipeline) with `system-drag-drop` | Files, folders and custom offers | Files, folders and custom offers | XDND Copy, local files and named formats | A synthetic drop event has no native data. |
| [Start a drag](/native/drag-and-drop/#starting-a-drag) with `system-drag-drop` | Copy local data or offer system formats through `IDataObject` | Copy local data or offer system formats through `NSPasteboard` | XDND Copy with local data or public formats | The system drag loop requires a native window. |
| [Images](/guides/images/) | WIC by default | ImageIO by default | Rust `image` crate | Decoding depends on the target and enabled codecs. |
| [Window chrome](/html/window-chrome/) | Native caption and Windows materials | AppKit title bar and materials | Window manager decorations or a client title bar | Test document state separately from native hit testing. |

The default Cargo features include all three platform selections. Cargo builds the host for the current target. In a [minimal build](/getting-started/installation/#choosing-features) select `win` on Windows, `mac` on macOS or `x11` and/or `wayland` on Linux. A feature can expose a shared API even when the host returns an unsupported-operation error. For example, an application can offer a recent-document list when the system picker is unavailable.

On Linux the default build tries X11 (including XWayland) first, then native Wayland. Set `RWG_BACKEND=wayland,x11` to reverse the order or use a single name to require that backend. A minimal build with both features disabled supports headless documents. Native Wayland is experimental and lacks some of the X11 services in the table.

Both hosts need desktop OpenGL 3.3. Building the default host requires pkg-config and development files for X11, libxkbcommon, Fontconfig, FreeType, HarfBuzz and GLib. X11 follows GNOME preferences when available. `clipboard-watch` is opt-in.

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

The macOS capture path holds the last written frame. Use a separate run for each window you want to inspect. Compare text wrapping, focus rings and popup placement on each system before choosing reference images.

**Linux X11**

```sh
RWG_BACKEND=x11 RWG_SCALE=1.5 cargo run -p rwg-example-hello
```

Use `RWG_SCALE=1.5` to test fractional scaling independently of desktop settings. To test live DPI changes, leave `RWG_SCALE` unset. The host tracks `Xft.dpi` and optional per-monitor X resources such as `rwg.dpi.DP-1: 144`.
