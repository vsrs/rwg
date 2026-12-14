# Build-time JavaScript resources

This example combines rwg-js-compiler directory preparation, rwg::Embed over
rust-embed and per-file include_js macros. All forms use the same URLs.

```sh
cargo run -p rwg-example-bytecode
cargo run -p rwg-example-bytecode --release
cargo test -p rwg-example-bytecode
cargo test -p rwg-example-bytecode --features bytecode,debug-embed
cargo test -p rwg-example-bytecode --release --features source
```

Default Debug reads the original assets directory; Release prepares bytecode.
Features bytecode/source explicitly choose directory compilation policy;
source takes priority when both are enabled. debug-embed selects packaging independently of compilation.
The macro-served files independently demonstrate default, forced-bytecode and
forced-source inclusion. Their default Debug behavior is like include_str!.

Build.rs selects modules/scripts and filters ordinary HTML/CSS/PNG resources.
It publishes EXAMPLE_UI (bytecode plus private metadata, without copying ordinary
files). rwg::Embed merges selected JS and original
resources, with no duplicate replaced sources or public metadata. Assets::get
returns a Response; Assets::iter enumerates public paths.
The module source paths
are preserved, and import.meta.url reports app:///modules/main.js. A version
mismatch is a diagnostic error before QuickJS reads the payload. The host supplies
trusted artifacts for its engine. No bundling or alternate-extension search occurs.

Tests verify content types, profile selection, imported JSX, real click input,
local Rust registration and resetting JS state across three page replacements.
An ignored native-render test writes target/shots/bytecode-page.png.
