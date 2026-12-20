# Linux desktop host

The default rwg build on Linux uses X11, desktop OpenGL 3.3, Fontconfig,
HarfBuzz and FreeType. XWayland also provides an X11 display. For an
Ubuntu 22.04 development environment, install the following packages.

```sh
sudo apt install build-essential pkg-config libx11-dev libgl1 libgl1-mesa-dri \
  libfontconfig-dev libharfbuzz-dev libfreetype-dev libglib2.0-dev libxfixes3 \
  fonts-dejavu-core fonts-noto-color-emoji xkb-data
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

## Choosing features on the rwg crate

- With default features disabled, enable `linux` for the base host. It
  includes XKB, XIM, text selections, window management, select lists
  and SplitButton popups. Scrollbar thumbs drag in both directions.
  Clicking the track moves by 90% of the local track length.
  `RWG_SCALE` overrides Xft.dpi with a scale between 0.5 and 4.
  Use `rwg::linux::set_icon` on a live X11 window for a taskbar icon.
- `linux-desktop` enables `linux`, reads GNOME preferences when creating
  a window and exposes `rwg::linux::notify`. Call this synchronous
  notification API from a worker. Missing settings leave defaults intact.
- `a11y` connects AccessKit to AT-SPI. The accessibility bus and an
  active client are required to inspect the tree and perform actions.
- `system-dialogs` uses the session D-Bus FileChooser portal. Install
  xdg-desktop-portal and the backend for your desktop. Prefer async
  open, save and folder requests to keep the UI responsive. Results
  must have local paths. Both desktop services and dialogs use GIO.
- `system-drag-drop` receives local files via XDND copy. A single
  text/uri-list property can contain up to 4096 paths and 4 MiB.
- `wayland` also builds an experimental native EGL host. Install
  libwayland-dev, libegl-dev and libxkbcommon-dev. With this feature
  `RWG_BACKEND=auto` tries an advertised Wayland display first.
  Set `RWG_BACKEND=x11` to use the desktop services described above.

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
Without an XIM server the host tries local Compose. Password fields
bypass IME composition and never export PRIMARY.

Ctrl+C and Ctrl+V use CLIPBOARD. Selecting text and middle-clicking use
PRIMARY. X11 text transfers support INCR with a 64 MiB limit. Paste
waits synchronously with a deadline. Retaining copied text after exit
requires a clipboard manager that supports SAVE_TARGETS.
