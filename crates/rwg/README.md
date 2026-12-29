# rwg

Build desktop applications in Rust with HTML and CSS. rwg lays out and
paints the interface in a native window without a browser or WebView.
Handle events in Rust or use the optional QuickJS runtime for JavaScript
and JSX.

![The rwg calculator plotting, zooming and tracing three curves](https://raw.githubusercontent.com/vsrs/rwg/main/.github/assets/calculator.gif)

[Calculator source](https://github.com/vsrs/rwg/tree/main/examples/calculator)
| [Examples](https://rwg.rs/examples/)
| [Rust API](https://rwg.rs/api/rwg/)

## Getting started

Use Rust 1.98 or later. On Windows, use the MSVC toolchain and Visual
Studio Build Tools with Desktop development with C++. On macOS 13 or
later, install the Xcode Command Line Tools. On Linux, install the [native libraries and fonts](https://rwg.rs/getting-started/installation/#prerequisites).
The experimental Linux host uses desktop OpenGL 3.3 and tries X11
(including XWayland) before native Wayland.

```sh
cargo add rwg@0.1.2
```

```rust
fn main() {
    rwg::run_window("Hello", "<p>Hello, <b>world</b></p>").unwrap();
}
```

See the [installation and feature guide](https://rwg.rs/getting-started/installation/)
to choose which parts of the engine to include in your application.

## Licensing

rwg is source-available. See the [license terms](https://github.com/vsrs/rwg/blob/main/LICENSE.md)
for PolyForm Noncommercial 1.0.0, PolyForm Free Trial 1.0.0 and
[commercial licensing](https://rwg.rs/licensing/).
