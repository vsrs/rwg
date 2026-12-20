# Linux desktop host

The default rwg build on Linux uses X11, desktop OpenGL 3.3, Fontconfig,
HarfBuzz and FreeType. XWayland also provides an X11 display. For an
Ubuntu 22.04 development environment, install the following packages.

```sh
sudo apt install build-essential pkg-config libx11-dev libgl1 libgl1-mesa-dri \
  libfontconfig-dev libharfbuzz-dev libfreetype-dev libglib2.0-dev \
  fonts-dejavu-core fonts-noto-color-emoji xkb-data
```

From the workspace root, run an example or the native smoke tests.

```sh
RWG_BACKEND=x11 cargo run -p rwg-example-anim
cargo run -p rwg-example-inputs
cargo run -p rwg-example-system-dialogs
cargo run -p rwg-example-drag-drop
cargo run -p xtask -- gui-smoke
```

## Choosing features on the rwg crate

- With default features disabled, enable `linux` for the base host. It
  includes XKB, XIM, text selections, window management and select popups.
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
