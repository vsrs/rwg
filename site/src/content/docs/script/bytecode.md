---
title: Precompiled JavaScript
description: Compile JS and JSX during a Rust build, choose which debug information to keep, and serve bytecode through host resources.
---

rwg can load JavaScript and JSX as source text or precompiled QuickJS bytecode.
Precompilation moves parsing into the Rust build. Each page still creates its
own JavaScript objects, closures and module instances when it executes the code.

The build-side `rwg-js-compiler` uses rwg's own QuickJS fork, including native
JSX. It compiles code without executing it or loading imported files. This is a
mechanism for preparing application resources; it does not bundle dependencies
or rewrite imports.

## Include one file

Enable the `js-macros` feature on `rwg`:

```toml
[dependencies]
rwg = { version = "{{rwgVersion}}", features = ["js-macros"] }
```

Choose the compilation mode explicitly:

```rust
let startup = rwg::include_js!("assets/startup.js", script);
let widget = rwg::include_js!("assets/widget.js", module);
```

Paths are relative to the application's `Cargo.toml`. The macro returns a
`JsAsset`; call `.into_response()` when serving it from an [`AppAssets` bundle](/guides/external-assets/#register-app-assets)
or another host resource handler. The result includes the correct content type.

In Debug, the macro embeds source like `include_str!`. In Release, it embeds
bytecode with file and line information. Rebuild the application after editing
the file. Neither profile needs the original file at runtime.

```rust
let compiled = rwg::include_js!("assets/widget.js", module, bytecode = true);
let source = rwg::include_js!("assets/startup.js", script, bytecode = false);
```

`true` compiles in either profile. `false` includes source in either profile.
The profile default follows the consuming crate's `debug_assertions` setting.
The `.js` extension alone does not identify classic scripts versus modules.

## Choose debug information

First choose whether to compile the file. For compiled files, choose how
much information QuickJS should keep for debugging. The same rules apply to
classic scripts, modules and JSX.

| `include_js!` option | `rwg_js_compiler::DebugInfo` | File, line and column | Original function source |
| --- | --- | --- | --- |
| `bytecode = lines` or `true` | `Lines` (default) | Yes | No |
| `bytecode = none` | `None` | No | No |
| `bytecode = full` | `Full` | Yes | Yes |

All three named options force precompilation, even in a Debug build.

```rust
let small = rwg::include_js!("assets/startup.js", script, bytecode = none);
let traced = rwg::include_js!("assets/widget.js", module, bytecode = lines);
let inspectable = rwg::include_js!("assets/widget.js", module, bytecode = full);
```

Use **Lines** for stack traces that point to the failing line. Choose **None**
when reducing the artifact size matters more than locating errors. Use **Full**
when code calls `Function.prototype.toString()` to read a function's original
body. QuickJS still executes precompiled bytecode in Full mode. To have
QuickJS parse source at runtime, use `bytecode = false`.

None removes the build filename and position data from the bytecode.
Identifiers, literal strings and import specifiers can still appear in it.
The host still needs resource paths to serve files, and modules still receive
their [runtime URLs](#modules-keep-their-urls).

### Built-in scripts

rwg precompiles its own scripts with Lines in both Debug and Release.
To omit their debug information, enable the optional feature on `rwg`.

```toml
[dependencies]
rwg = { version = "{{rwgVersion}}", features = ["script-js-debug-none"] }
```

`script-js-debug-none` applies only to rwg's built-in scripts. Application
scripts keep the settings selected by the macro or compiler. If you disable
default features, enable `script` separately to include the JavaScript runtime.

## Prepare a directory

For a directory, add the compiler as a build dependency:

```toml
[build-dependencies]
rwg-js-compiler = "{{rwgVersion}}"
```

Select module and classic-script files and filter ordinary resources in `build.rs`:

```rust
fn main() {
    rwg_js_compiler::Assets::new("assets")
        .modules("modules/**/*.js")
        .scripts("scripts/**/*.js")
        .include("**/*.html")
        .include("**/*.css")
        .include("images/**")
        .include("fonts/**")
        .exclude("**/*.psd")
        .exclude("**/*.bak")
        .prepare("MY_APP_ASSETS")
        .unwrap();
}
```

The `.modules()` and `.scripts()` rules select JS independently of the ordinary
resource filters. Selecting one file as both script and module is a build error.
`.include()` rules form a union; without them, all ordinary files are included.
`.exclude()` takes precedence over ordinary includes. Patterns are relative to
`assets`, use `/` separators and follow globset syntax. JS not selected by a
module/script rule is an ordinary resource, subject to the same filters.

For example, the rules above include CSS, HTML, images and fonts, omit ordinary
`.bak` and `.psd` files, and preserve selected modules/scripts even though the
ordinary includes do not mention JS. An ordinary exclusion such as
`.exclude("modules/**")` also leaves explicitly selected modules available.
These selection rules apply in source mode too.

The helper creates a directory under `OUT_DIR` and publishes its path as
`MY_APP_ASSETS`. It contains only compiled JS and a private `.rwg-assets.json`
metadata file. Ordinary resources and source-mode JS are not copied; the
original directory is not modified. Compiled files retain their relative paths
and `.js` extensions.

Default Debug leaves JS as source; default Release compiles selected JS.
`.bytecode(true)` enables compilation in either profile and `.bytecode(false)`
disables it. The automatic choice follows the consuming target's
`debug_assertions` configuration, including custom Cargo profiles.

Use `.debug_info(...)` to change what the compiler retains for every selected
script and module in a directory. This option leaves the choice of source or
bytecode alone. For example, to compile in both profiles and omit locations,
use the following in `build.rs`.

```rust
use rwg_js_compiler::{Assets, DebugInfo};

fn main() {
    Assets::new("assets")
        .scripts("scripts/**/*.js")
        .modules("modules/**/*.js")
        .bytecode(true)
        .debug_info(DebugInfo::None)
        .prepare("MY_APP_ASSETS")
        .unwrap();
}
```

The metadata records its format version, the absolute original directory,
selection/filter patterns, the effective compilation mode and a sorted table
of artifact paths/content types. `rwg::Embed` reads it during Rust compilation.
In source mode the prepared directory contains only metadata. Cargo tracks
directory and file changes; unchanged generated files are not rewritten, and
stale generated artifacts are removed.

Names come from the `prepare()` argument; multiple calls can prepare independent
bundles with different names. Each call publishes one directory variable, and
all packaging metadata is stored in its `.rwg-assets.json` file.

## Package with rust-embed

Enable the derive and resource adapter:

```toml
[dependencies]
rwg = { version = "{{rwgVersion}}", features = ["rust-embed"] }
```

Use the environment name selected in `build.rs`:

```rust
#[derive(rwg::Embed)]
#[folder = "$MY_APP_ASSETS"]
struct Assets;

fn install() {
    rwg::register_scheme(rwg::resources::AppSchemeHandler::new(Assets));
}
```

The derive accepts a unit struct and a `#[folder]` containing the prepared
directory, either a path relative to `Cargo.toml` or an environment reference
such as `$MY_APP_ASSETS` or `${MY_APP_ASSETS}`. It generates two private
`rust-embed` types: ordinary files from the original directory and selected JS
from either that directory or the prepared bytecode directory. Filters come
from metadata, so they do not need to be repeated on the struct.
A missing or incompatible metadata file is a compile-time error; point
`#[folder]` at the directory produced by `prepare()`, rather than the original
`assets` directory.

The public type implements `AppAssets` and exposes:

```rust
let page = Assets::get("page.html").unwrap(); // Response: bytes and content type
let html = std::str::from_utf8(&page.bytes).unwrap();
let paths: Vec<_> = Assets::iter().collect();
```

Selected JS files are served with source or bytecode content types as appropriate;
ordinary files retain their normal types. Replaced JS source is excluded from
the original bundle, avoiding duplicate source/bytecode packaging. Enumeration
contains public paths without duplicates or metadata. A missing prepared JS
does not fall back to its original source. Metadata is tracked as a compilation
dependency and is not exposed as an application resource.

The derive does not parse metadata at runtime or compile JS itself. It uses
`rust-embed` without a fork; its procedural-macro crate is independent of
QuickJS. The `rust-embed` feature can be used without scripting.

rust-embed normally reads files from disk in Debug and embeds them in Release.
Its `debug-embed` feature enables embedding in Debug too. To enable that option,
add a direct dependency:

```toml
rust-embed = { version = "8", features = ["debug-embed"] }
```

In Debug, `debug-embed` alone embeds source. With `.bytecode(true)` alone,
rust-embed reads prepared bytecode files from disk. Storage does not change
the [debug information](#choose-debug-information) inside those files.

| Build | JS compilation | Resource storage |
| --- | --- | --- |
| Debug, defaults | Source | Original files on disk |
| Release, defaults | Bytecode | Bytecode and ordinary resources embedded |
| Debug, `.bytecode(true)` | Bytecode | Prepared JS and original ordinary files on disk |
| Debug, `debug-embed` | Source | Original resources embedded |
| Debug, both options | Bytecode | Bytecode and ordinary resources embedded |
| Release, `.bytecode(false)` | Source | Original resources embedded |

For an existing plain `rust_embed::Embed` bundle, the lower-level
`RustEmbedAssets::new()` and `RustEmbedAssets::with_types(...)` adapters remain
available. Supply any content-type overrides explicitly. These adapters do not
merge the original and prepared directories; use `rwg::Embed` for that.

Disk-backed resources retain the host's existing cache behavior. Loading changed
files requires a fresh resource load or appropriate cache invalidation; directory
preparation does not add automatic live reload of an already running page.

## Compile directly

The compiler can be used by another packaging system:

```rust
use rwg_js_compiler::{Compiler, DebugInfo, Mode};

let compiler = Compiler::new()?.debug_info(DebugInfo::Full);
let bytes = compiler.compile("counter.js", source, Mode::Module)?;
compiler.compile_to_file("assets/startup.js", output, Mode::Script)?;
```

Omit `.debug_info(...)` for the default Lines mode. The same setting applies
to `compile`, `compile_file` and `compile_to_file`. Reuse a compiler for
multiple files. At runtime the host returns
`Response::module_bytecode(bytes)` or `Response::script_bytecode(bytes)`.
The corresponding content types are `application/x-rwg-quickjs-module` and
`application/x-rwg-quickjs-script`. Sources continue through the ordinary text
loading path.

Artifacts carry a header with their executable kind and the rwg and QuickJS
versions. Before reading native bytecode, rwg checks both versions against the
current engine. A mismatch reports a diagnostic and fails that resource; it
does not execute the artifact. Hosts supply trusted artifacts built for the
matching engine. Version checks are compatibility checks, not a bytecode verifier.

## Modules keep their URLs

An import uses the same URL whether the host returns source or bytecode:

```js
import { Counter } from "./modules/counter.js";
console.log(import.meta.url);
```

The actual resource URL determines module identity, relative dependencies and
`import.meta.url`. Build-directory names do not become module URLs. The same
artifact served under two distinct URLs creates distinct module instances.
Repeated imports of one canonical URL share one instance in that page.

Source and bytecode modules can share a graph, including cycles and re-exports.
Loading still uses the resource workers, followed by linking/execution on the UI
thread. Existing module limits count received artifact bytes, including the
header, for bytecode resources. Page replacement creates new instances as
described in [ES modules](/script/modules/).

Static-only syntax rules are the same at build time: dynamic import, top-level
await and import attributes are unsupported. Ordinary async functions remain
available. Inline HTML scripts are not automatically extracted or precompiled.

## Choose a macro or build.rs

Use `include_js!` for a few individually included files and a local declaration
of source versus bytecode policy. Use `build.rs` for directory preparation,
packaging integration or control over when compilation work is repeated.

Both use the same compiler. Cargo can skip a build script when its tracked
inputs and dependencies are unchanged. A macro also tracks its source input,
but compilation can repeat when that macro is expanded during a Rust rebuild.
Neither API adds a persistent per-file compilation cache.

For lower-level libraries, `rwg-js-macros` also exposes
`include_js_bytecode!(path, script_or_module)` returning versioned bytes and
`include_js_source!(path, script_or_module)` returning source. These work without
the `rwg` facade. Use the literal keyword `script` or `module` as the second
argument. The bytecode macro accepts an optional third argument, for example
`rwg_js_macros::include_js_bytecode!("assets/widget.js", module, none)`.

## Runnable example

From the repository root:

```sh
cargo run -p rwg-example-bytecode
cargo run -p rwg-example-bytecode --release
cargo test -p rwg-example-bytecode --features bytecode,debug-embed
cargo test -p rwg-example-bytecode --release --features source
```

`examples/bytecode` combines a prepared directory, single-file macros, imported
JSX components, CSS, an image and a document-local Rust function in its tests.
