---
title: Platform support
description: Choose what to verify in a headless document and what needs a native window on Windows, macOS or Linux with X11 or Wayland.
---

The same HTML, CSS and application logic can run in a [Document](/concepts/documents-and-host/) on all three platforms. Use a headless document for fast checks and the target operating system for the final interaction and appearance.

Linux support is experimental. The Linux column covers [X11](#linux-x11-experimental), including XWayland. See [native Wayland](#native-wayland-experimental) for clipboard, drag and drop and desktop integration.

<div class="platform-comparison">

| Capability | Windows | macOS | Linux (X11) | Headless document |
| --- | --- | --- | --- | --- |
| Window and text rendering | Direct2D and DirectWrite | CoreGraphics and CoreText | GLX, HarfBuzz and FreeType | Layout and display list. CrudeText supplies deterministic metrics. |
| [Off-screen snapshots](/guides/testing-ui/#snapshots-the-rendered-pixels) | <code>rwg::win::<wbr>snapshot</code> | <code>rwg::mac::<wbr>snapshot</code> | <code>rwg::linux::<wbr>snapshot</code> on a GLX display | Native pixels require a platform renderer. |
| [Keyboard and IME](/concepts/keyboard-and-ime/) | System input method | System input method | XKB and XIM | Feed keys, committed text and composition separately. |
| [Clipboard notifications](/script/events/#clipboard) with `clipboard-watch` | <code>WM_CLIPBOARD<wbr>UPDATE</code> | One app timer checks the pasteboard version every 500 ms. | XFixes events or owner polling every 500 ms | Dispatch a synthetic event. |
| [Accessibility](/guides/accessibility/) with `a11y` | UI Automation | VoiceOver | AT-SPI | Inspect the tree. Spoken output requires the screen reader. |
| [File and folder pickers](/html/dialogs/#system-file-and-folder-dialogs) with `system-dialogs` | Native picker | Native picker | FileChooser portal for local paths | Supply test values from the host. |
| [Receive drops](/native/drag-and-drop/#the-drop-pipeline) with `system-drag-drop` | Files, folders and custom offers | Files, folders and custom offers | XDND Copy, local files and named formats | A synthetic drop event has no native data. |
| [Start a drag](/native/drag-and-drop/#starting-a-drag) with `system-drag-drop` | Copy local data or offer system formats through `IDataObject` | Copy local data or offer system formats through `NSPasteboard` | XDND Copy with local data or public formats | The system drag loop requires a native window. |
| [Images](/guides/images/) | WIC by default | ImageIO by default | Rust `image` crate | Decoding depends on the target and enabled codecs. |
| [Window chrome](/html/window-chrome/) | Native caption and Windows materials | AppKit title bar and materials | Window manager decorations or a client title bar | Test document state separately from native hit testing. |

</div>

The default Cargo features include all three platform selections. Cargo builds the host for the current target. In a [minimal build](/getting-started/installation/#choosing-features) select `win` on Windows, `mac` on macOS or `x11` and/or `wayland` on Linux. A feature can expose a shared API even when the host returns an unsupported-operation error. For example, an application can offer a recent-document list when the system picker is unavailable.

## Linux X11 (experimental)

To try the X11 host, [install the Linux prerequisites](/getting-started/installation/#prerequisites) and [create your first window](/getting-started/first-window/). To run the bundled example instead, use the following command from the [repository](https://github.com/vsrs/rwg) root in a desktop session with `DISPLAY` set. The example opens a window with a click counter and a scrollable list.

```sh
RWG_BACKEND=x11 cargo run -p rwg-example-hello
```

X11 needs desktop OpenGL 3.3 through GLX. On a Wayland desktop, XWayland can provide the X11 display.

## Native Wayland (experimental)

To try native Wayland without XWayland, run the example in a Wayland session with desktop OpenGL 3.3 through EGL.

```sh
RWG_BACKEND=wayland cargo run -p rwg-example-hello
```

The host supports pointer input, keyboard repeat and Compose. For a plain window title, rwg asks the compositor for decorations and draws a title bar if the compositor declines. Use X11 for XIM, AT-SPI, file pickers and GLX snapshots.

- **Clipboard.** Copy and paste text directly. With `data-object`, use `DataObject::from_clipboard()` to list MIME types and read the selected format while the offer is current. Each external read has a two-second timeout and a 64 MiB limit. Writes are text-only.
- **Notifications.** With `clipboard-watch`, the compositor reports offers while the application has keyboard focus. It can offer the same content again when focus returns. Reacquire the clipboard object after a change.
- **Drag and drop.** With `system-drag-drop`, [send and receive Copy drags](/native/drag-and-drop/#the-drop-pipeline) between windows and applications. Local values stay inside rwg.

## Choosing a Linux backend

The default build includes both `x11` and `wayland`. Set `RWG_BACKEND` in the shell that starts your application to choose between them.

| `RWG_BACKEND` | Startup behavior |
| --- | --- |
| Unset, `auto` or `x11,wayland` | Try X11 first, then Wayland. |
| `wayland,x11` | Try Wayland first, then X11. |
| `x11` or `wayland` | Require that backend. |

Fallback applies while connecting to the display and creating the first graphics context. Once a window is running, it stays on that backend. Ordered preferences skip backends omitted at build time. Requesting a disabled backend by name fails at startup. With both features disabled, you can still use a headless `Document`.

### What to test on your desktop

CI runs native Wayland tests under Weston and X11 tests on Ubuntu 22.04 and 26.04 using Xvfb, Openbox and software OpenGL. Check your application's input method, display scaling and window decorations on the desktops you support.

- **X11 file pickers** need the session D-Bus, `xdg-desktop-portal` and a portal backend for your desktop. The picker returns local paths only.
- **X11 clipboard notifications** require the opt-in `clipboard-watch` feature. Without XFixes, polling can miss repeated copies from the same owner.
- **Desktop preferences** such as the GNOME color scheme and caret blink settings depend on GIO support at build time and the settings available at runtime.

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
