# Linux desktop host

Linux builds include X11/GLX and experimental native Wayland/EGL by
default. Both use desktop OpenGL 3.3, Fontconfig, HarfBuzz and FreeType.
XWayland provides an X11 display. For Ubuntu 22.04 development, install
the following packages.

```sh
sudo apt install build-essential pkg-config libx11-dev libgl1 libgl1-mesa-dri \
  libfontconfig-dev libharfbuzz-dev libfreetype-dev libglib2.0-dev libxfixes3 \
  libxpresent1 libxrandr2 libxcursor1 fonts-dejavu-core fonts-noto-color-emoji xkb-data \
  libxkbcommon0 libwayland-egl1 libegl1
```

From the workspace root, run an example or the native smoke tests.

```sh
RWG_BACKEND=x11 cargo run -p rwg-example-anim
cargo run -p rwg-example-calculator
cargo run -p rwg-example-inputs
cargo run -p rwg-example-system-dialogs
cargo run -p rwg-example-drag-drop
cargo run -p xtask -- gui-smoke
```

## Native library versions

These are the Ubuntu amd64 package revisions used for verification on
2026-12-29. They identify reproducible test inputs. Cargo does not pin
system packages, and other revisions can work with the same APIs.

| C headers | Ubuntu 22.04 | Ubuntu 26.04 |
| --- | --- | --- |
| GLib and GIO (`libglib2.0-dev`) | `2.72.4-0ubuntu2.11` | `2.88.0-1ubuntu0.1` |
| Xlib (`libx11-dev`) | `2:1.7.5-1ubuntu0.4` | `2:1.8.13-1ubuntu0.1` |
| Fontconfig (`libfontconfig-dev`) | `2.13.1-4.2ubuntu5` | `2.17.1-3ubuntu1` |
| HarfBuzz (`libharfbuzz-dev`) | `2.7.4-1ubuntu3.2` | `12.3.2-2` |
| FreeType (`libfreetype-dev`) | `2.11.1+dfsg-1ubuntu0.4` | `2.14.2+dfsg-1ubuntu0.2` |

Ubuntu 26.04 supplies the GIO headers in `libgio-2.0-dev` at the same
revision as GLib. With these headers `g_free` can be a function-like
macro. The desktop bridge calls the dynamically loaded symbol directly.

The X11 CI matrix runs the full Rust and live X11 tests on both Ubuntu
versions. Each runner prints the installed package revisions and compiles
the desktop, portal, XIM and font bridges with its own headers. It also
compiles the desktop bridge without GIO. To repeat the compilation on an
Ubuntu installation, run the following command from the workspace root.

```sh
bash .github/actions/linux-setup/check-headers.sh
```

| Other native packages | Ubuntu 22.04 (local) | Ubuntu 26.04 (CI runner) |
| --- | --- | --- |
| OpenGL and EGL loaders (`libgl1`, `libegl1`) | `1.4.0-1` | `1.7.0-3` |
| Mesa (`libgl1-mesa-dri`) | `23.2.1-1ubuntu3.1~22.04.4` | `26.2.4-1ubuntu1~26.04.1` |
| `libxpresent1` | `1.0.0-2build1` | `1.0.1-1build1` |
| `libxrandr2` | `2:1.5.2-1build1` | `2:1.5.4-1build1` |
| `libxfixes3` | `1:6.0.0-1` | `1:6.0.0-2build2` |
| `libxcursor1` | `1:1.2.0-2build4` | `1:1.2.3-1build1` |
| `libxkbcommon-dev` | `1.4.0-1` | `1.13.1-1` |
| `libwayland-egl1` | `1.20.0-1ubuntu0.1` | `1.24.0-2` |

The local Weston tests used `libwayland-client0` and `libwayland-cursor0`
at `1.20.0-1ubuntu0.1`. The X11 job does not run a Wayland compositor.

## Choosing a backend

The `rwg` features `x11` and `wayland` are independent. With
`default-features = false`, enable either or both to open windows.
Leave both off to work with a headless `Document`. That build omits the
Linux host and its native dependencies. A desktop build reports a startup
error if no selected backend works.

| RWG_BACKEND | Connection order |
| --- | --- |
| `auto` or `x11,wayland` | X11, then Wayland |
| `wayland,x11` | Wayland, then X11 |
| `x11` | X11 only |
| `wayland` | Wayland only |

Without an environment override, the default is X11 first. To change it
on the UI thread, call this before `rwg::run` or `rwg::run_window`.

```rust
use rwg::linux::{BackendPreference, set_backend_preference};

set_backend_preference(BackendPreference::WaylandFirst);
```

Ordered preferences skip disabled backends. Strict requests for a disabled
backend return an error. Fallback covers connecting to the display and
creating the first rendering context. Once a platform owns documents,
an error ends that loop. A failed startup reports each attempted backend.

The Wayland host loads libxkbcommon.so.0, the Wayland client, Wayland
EGL and EGL 1.5 at runtime. Building it requires no XKB headers. A
dual-backend binary can start on X11 without libxkbcommon. Both hosts
share a poll loop and an eventfd for remote wakes. Wayland supports
windows, keyboard input including Compose and repeat, pointer input,
text clipboard and compositor frame callbacks. Copy needs an input
serial from the active seat. External paste waits up to two seconds
and accepts up to 64 MiB of UTF-8 text.

## Wayland clipboard and drag and drop

The text clipboard works without extra features. For richer transfers,
enable the same Cargo features as on X11. These use the existing Wayland
connection and add no runtime libraries.

- `data-object` lets `DataObject::from_clipboard()` list MIME types and
  read a selected payload as bytes. On Wayland, `DataFormat.target` is
  the MIME name and `atom` is zero. External reads have a two-second
  timeout and a 64 MiB limit per format. Read while the offer is current.
  Clipboard writes still use the text API.
- `clipboard-watch` reports selection offers while the application has
  keyboard focus. Returning to the window can report the same content
  again. Reacquire the object after a change. Watching fetches no bytes.
- `system-drag-drop` enables `data-object` and Copy in both directions.
  Starting a drag needs a left-button press and a version 3 data device.
  rwg snapshots up to 64 MiB across outgoing representations. Local
  values stay in the application. Read external data during the drop
  callback, before the offer expires.

Run `RWG_BACKEND=wayland cargo run -p rwg-example-drag-drop` from the
workspace to try a local drag or drop a file from a file manager.

## Window titles

A missing or text-only `<title>` uses the window manager frame on X11.
Wayland requests a server frame through xdg-decoration. If unavailable
or declined, rwg draws a 36 DIP title bar above the document. The
window name follows the document title, including an HTML
`role="label"` and later changes.

Both hosts draw HTML titles in the window's existing GL surface.
Custom titles use the page's CSS and `app-region` controls. With
`type="system"`, `system-light` or `system-dark`, rwg draws the three
Linux buttons and reserves 114 DIP on the right and at least 36 DIP
of height. Mark draggable areas with `app-region: drag`. Double-click
one to toggle maximization. On Wayland, a right click there requests
the compositor's window menu. After switching a live Wayland window
to HTML chrome, a later plain title uses the client frame until the
window closes.

Run the [titlebar examples](../../examples/titlebar) with
`RWG_BACKEND=wayland cargo run -p rwg-example-titlebar --bin titlebar-system`.
Use `titlebar` for custom controls and `titlebar-plain` for plain text.

## X11 features

- The `x11` feature includes XKB, XIM, text selections, window management,
  select lists and SplitButton popups. Scrollbar thumbs drag in both directions.
  Clicking the track moves by 90% of the local track length.
  Use `rwg::linux::set_icon` on a live X11 window for a taskbar icon.
- When GIO development files are present at build time, the host
  follows GNOME color scheme, animation and caret blink settings.
  Missing services leave defaults intact. Both hosts expose
  `rwg::linux::notify`. Call this synchronous API from a worker.
  It returns an error when notifications are unavailable.
- `a11y` connects AccessKit to AT-SPI. The accessibility bus and an
  active client are required to inspect the tree and perform actions.
- `system-dialogs` uses the session D-Bus FileChooser portal. Install
  xdg-desktop-portal and the backend for your desktop. Prefer async
  open, save and folder requests to keep the UI responsive. Results
  must have local paths. This feature requires GIO at build time and runtime.
- `data-object` enumerates CLIPBOARD targets and reads representations
  on demand. `clipboard-watch` reports changes through XFixes. Without
  XFixes, the host checks ownership every 500 ms and can miss copies by
  the same owner.
- `system-drag-drop` sends and receives Copy drags via XDND versions 3
  through 5, including proxy windows. Local application data stays in
  process. Other applications can exchange named formats. The file
  handler accepts local file URLs, up to 4096 paths and 4 MiB per list.

## Display scale and animation on X11

With RandR 1.5 the monitor covering the largest part of the window sets
its scale. A primary monitor wins a tie. The host tracks changes to
monitor geometry and X resources. The following settings take precedence
in the order shown.

1. `RWG_SCALE=1.5` fixes the application scale. Valid values are 0.5 to 4.
2. An optional X resource such as `rwg.dpi.DP-1: 144` sets 150% for one
   monitor. Find the monitor name with `xrandr --listmonitors`.
3. `Xft.dpi` sets the desktop DPI. Accepted DPI values are 48 to 384.
   The default is 96.

Changing scale keeps the client size in pixels and updates the logical
viewport. Auxiliary views of the same document share its scale. Without
RandR 1.5, the host uses the default screen and desktop scale.

`FramePacing::Vsync` uses X Present notifications when the server and
libXpresent support them. A missing extension or a 150 ms notification
timeout switches the window to 16 ms timer pacing. The host can rebuild
a lost GLX context once during retained rendering and redraw the display
list. It never retries application draw callbacks. Off-screen snapshots
with `rwg::linux::snapshot` also need an X display with GLX.

## Hover tips on X11

The host displays `title`, `tooltip`, `tooltipid` and behavior tips in a
view of the page. A `tooltiprequest` listener runs after the 500 ms hover
delay. The tip closes after five seconds, on input or when the pointer
leaves its region. It uses XFixes to pass clicks through to the owner.
If XFixes is unavailable, the host skips the tip.

Try `cargo run -p rwg-example-smoke` and hover over "hover me". In the
inputs example, hover over the button, click count or external link.

## Title bars on X11

Text-only `<title>` uses the window manager's decorations. With elements
inside `<title>`, rwg requests an undecorated managed window. Supply your
own `app-region` buttons in custom mode, or choose `type="system"` for
host-drawn minimize, maximize/restore and close buttons. The latter follows
the document's color scheme. Use `system-light` or `system-dark` to force
the caption theme. Platform-specific backdrop materials are ignored.

Drag an `app-region: drag` area to move the window or double-click it to
maximize or restore. The window manager must honor Motif decoration hints
and EWMH move/resize and state messages. Try the examples with
`cargo run -p rwg-example-titlebar --bin titlebar-system`.

## SplitButton popups on X11

The calculator's f(x) panel and the split-button example use native
popup windows. The menu stays in the original document, including its
event handlers and editable controls. Escape dismisses the innermost
panel. A click outside the chain dismisses all panels. The page retains
X11 keyboard focus while the document routes keys to the focused control.
With `a11y`, each popup has its own AT-SPI tree.

## HTML dialogs on X11

`dialog.showModal({ window: true })` and `window.showModal(markup, { window: true })`
use managed X11 windows. A nested modal blocks the previous dialog until
it closes. Each window uses the same document, its own input context and,
with `a11y`, its own AT-SPI tree. Escape and the title bar close button
use the document's cancellation path. Ordinary `showModal()` stays inline.

## Text input and clipboard

Use a UTF-8 session and the XIM server for your input method. For IBus,
start its X11 bridge and set `XMODIFIERS=@im=ibus`. On glibc with
single-threaded startup, the host initializes LC_CTYPE from the environment
if it is still C. Applications starting workers first should initialize
LC_CTYPE before starting them. Other locale categories remain unchanged.
Inline preedit uses the highlighted range supplied by XIM when available.
Physical key codes assume the standard XKB evdev mapping. Text and key
symbols follow the active layout.
Without an XIM server the host tries local Compose. Password fields
bypass IME composition and never export PRIMARY.

Ctrl+C and Ctrl+V use CLIPBOARD. Selecting text and middle-clicking use
PRIMARY. X11 text transfers support INCR with a 64 MiB limit. Paste
waits synchronously with a deadline. Retaining copied text after exit
requires a clipboard manager that supports SAVE_TARGETS.
