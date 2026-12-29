# rwg

rwg is a desktop UI engine written in Rust. It parses HTML, lays out
content with CSS and paints native windows. Use Rust to handle interactions
or add JavaScript and JSX with the embedded QuickJS runtime.

![rwg calculator plotting a wave between two sine curves, then zooming, panning and tracing all three curves.](.github/assets/calculator.gif)

The [graphing calculator](examples/calculator) uses HTML, CSS and JSX for
the interface. Rust evaluates expressions and draws the interactive graph.
To try this graph, choose **f(x) > Art > Envelopes**.

[Documentation](https://rwg.rs/) | [Examples](https://rwg.rs/examples/) |
[Rust API](https://rwg.rs/api/rwg/) | [Licensing](LICENSE.md)

## Run an example

Use Rust 1.98 or later. On Windows, install the MSVC Rust toolchain and
Visual Studio Build Tools with Desktop development with C++. On macOS
13 or later, install the Xcode Command Line Tools. On Linux, install the
[desktop libraries and fonts](crates/rwg-linux/README.md) first.

```sh
git clone https://github.com/vsrs/rwg.git
cd rwg
cargo run -p rwg-example-hello
```

The desktop hosts use Direct2D and DirectWrite on Windows, CoreGraphics and
CoreText on macOS, and OpenGL, HarfBuzz and FreeType on Linux. See the
[Linux setup instructions](crates/rwg-linux/README.md) for Ubuntu packages,
experimental Wayland support and X11 desktop integration.

| Try | Cargo package |
| --- | --- |
| [Controls](examples/inputs) | `rwg-example-inputs` |
| [JSX components](examples/reactor) | `rwg-example-reactor` |
| [Text editor](examples/editor) | `rwg-example-editor` |
| [Tables](examples/table) | `rwg-example-table` |
| [Trees](examples/tree) | `rwg-example-tree` |
| [Calculator](examples/calculator) | `rwg-example-calculator` |

## Use rwg in an application

```sh
cargo add rwg@0.1.2
```

```rust
fn main() {
    rwg::run_window("Hello", "<p>Hello, <b>world</b></p>").unwrap();
}
```

See [installation and features](https://rwg.rs/getting-started/installation/)
and the [complete first application](site/examples/hello).

## Repository

- [crates/](crates) contains the [public API](crates/rwg), engine, native hosts and dependencies.
- [examples/](examples) contains applications, tests and benchmarks.
- [site/](site) builds rwg.rs and the Rust API reference.
- [xtask/](xtask) provides development and verification commands.

See [Contributing](CONTRIBUTING.md) for build and test commands.

## Licensing

rwg is source-available. The [license terms](LICENSE.md) describe
PolyForm Noncommercial 1.0.0, PolyForm Free Trial 1.0.0 for evaluation,
and [commercial licensing](https://rwg.rs/licensing/).
See [third-party notices](THIRD-PARTY-NOTICES.md) for bundled components.

## Acknowledgments

rwg draws design inspiration from [HTMLayout](https://terrainformatica.com/htmlayout/)
and [Sciter](https://sciter.com/) by [c-smile](https://github.com/c-smile).
rwg is an independent Rust implementation with its own API.
