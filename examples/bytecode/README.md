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

## Debug information in bytecode

During the build, QuickJS compiles each selected script or module without
executing it or resolving imports. rwg adds a header with the artifact kind
and rwg and QuickJS versions. At runtime rwg checks the header and loads the
bytecode. A script runs in the document's global scope. Modules are linked
against the resource graph and then evaluated.

| Compiler and Assets | include_js! | Retained information |
| --- | --- | --- |
| `DebugInfo::Lines` (default) | `bytecode = lines` or `true` | Filenames and line/column mappings |
| `DebugInfo::None` | `bytecode = none` | No build filename, locations or function source |
| `DebugInfo::Full` | `bytecode = full` | Locations and function source for `Function.prototype.toString()` |

All three named macro options force precompilation, even in Debug.
`bytecode = false` embeds JavaScript source. Directory preparation uses
`.bytecode(true)` to force compilation and `.debug_info(...)` to choose
what the compiler retains. Setting debug information alone leaves the
directory's source/bytecode selection unchanged.

```rust
use rwg_js_compiler::{Assets, Compiler, DebugInfo, Mode};

let compiler = Compiler::new()?.debug_info(DebugInfo::None);
let bytes = compiler.compile("app.js", "globalThis.answer = 42", Mode::Script)?;
Assets::new("assets")
    .scripts("scripts/**/*.js")
    .bytecode(true)
    .debug_info(DebugInfo::Full)
    .prepare("MY_UI")?;
```

In the consuming application, use for example
`rwg::include_js!("assets/single.js", script, bytecode = none)`.
Executable names, string literals and import requests can appear in all
three modes. Modules acquire their runtime URLs when loaded, so
`import.meta.url` remains available even without debug information.

The engine always precompiles its own scripts, including in Debug.
The optional rwg feature `script-js-debug-none` switches these builtins
from Lines to None. It leaves application settings unchanged and does
not enable `script` on its own.

## Packaging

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
