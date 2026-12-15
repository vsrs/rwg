# rwg-rquickjs

rwg's copy of [`rquickjs-core`](https://github.com/DelSkayn/rquickjs) 0.14.0,
the safe Rust bindings to the [QuickJS-NG](https://quickjs-ng.github.io/quickjs/)
JavaScript engine. The code follows upstream, with small static-module
compilation/policy wrappers described in [ES modules](https://rwg.rs/script/modules/).
Typed script bytecode and deferred module reading/URL binding are described in
[Precompiled JavaScript](https://rwg.rs/script/bytecode/).
What also differs is where
its QuickJS comes from: [`rwg-rquickjs-sys`](https://github.com/vsrs/rwg/tree/main/crates/rwg-rquickjs-sys),
rwg's copy of `rquickjs-sys`, with a native JSX parser added to QuickJS-NG.

`rwg-script` depends on it as

```toml
[dependencies.rwg-rquickjs]
workspace = true
features = ["loader"]
```

and its code reads `rwg_rquickjs::Ctx`, `rwg_rquickjs::Function` - the
crates.io API under rwg's name, so it's plain which QuickJS a file uses.
This crate depends on `rwg-rquickjs-sys` under the key `rquickjs-sys`, so
upstream's code still reads `rquickjs_sys::`. (The crates.io `rquickjs` is a
thin facade over `rquickjs-core` that adds proc-macros; rwg uses none, so it
isn't copied.)

## rwg and JSX

rwg's pages write components in JSX without a build step: the script engine
parses it itself. `rwg-rquickjs-sys` adds JSX to the QuickJS-NG parser, so an
element compiles to a plain call,

```jsx
<Button disabled title={label}>Save</Button>
// conceptually:
__rwg_jsx(Button, { disabled: true, title: label }, ["Save"])
```

and `rwg-script`'s prelude defines `__rwg_jsx` to build the virtual nodes its
components render and patch (ADR-0035). Through this crate, any
`Ctx::eval` - a page's `<script>`, `eval_script`, a loaded module - accepts
JSX. The syntax and its limits are in
[`rwg-rquickjs-sys`'s README](https://github.com/vsrs/rwg/tree/main/crates/rwg-rquickjs-sys#jsx-semantics);
the idea of a QuickJS that parses JSX natively comes from c-smile's
[quickjspp](https://github.com/c-smile/quickjspp).

## Why a copy, not `[patch.crates-io]`

Until rquickjs 0.14, rwg kept only the sys crate and swapped it in with a
Cargo patch at the workspace root:

```toml
[patch.crates-io]
rquickjs-sys = { path = "crates/rwg-quickjs-sys" }
```

It worked inside rwg's own workspace, and was awkward everywhere else:

- **A patch applies only in the workspace whose root manifest declares it.**
  It doesn't travel with the `rwg` dependency: every application built on
  rwg, and rwg's own site examples (a separate workspace), had to repeat it.
- **Forgetting it fails late.** Without the patch Cargo quietly builds the
  crates.io `rquickjs-sys`, which has no JSX. Everything compiles; the first
  page with a component then fails at run time with a syntax error.
- **It is pinned to one exact version.** The patched crate keeps the name
  `rquickjs-sys` and must match the version `rquickjs-core` asks for. When the
  two drift apart, Cargo only warns that the patch was "not used" and builds
  the crates.io one again - the previous point, after an update.
- **`Cargo.lock` lags behind.** After adding or changing the patch, an
  existing lock file keeps pointing at the registry until
  `cargo update -p rquickjs-sys`.

Two path dependencies under rwg's own names avoid all of it: `rwg-script`
depends on `rwg-rquickjs` by path, which depends on `rwg-rquickjs-sys` by
path. A consumer of `rwg` gets JSX with nothing to add, and no crates.io
`rquickjs` is in the build to be picked by mistake.

Both crates are excluded from rwg's workspace members (root `Cargo.toml`):
they build as dependencies, but the workspace's tests, clippy and rustfmt
leave upstream's code as it is.

## Updating to a new rquickjs

1. Copy `rquickjs-core`'s `src/`, `Cargo.toml`, `Cargo.toml.orig` and
   `README.md` from the new release over this crate.
2. In `Cargo.toml`: the package name `rwg-rquickjs` and the `rquickjs-sys`
   dependency as `package = "rwg-rquickjs-sys"`,
   `path = "../rwg-rquickjs-sys"`. Drop what crates.io's normalized
   manifest spells out - the `[lib]` section, `build = false`,
   `autolib = false` and the other `auto*` keys - so Cargo's defaults apply
   (the library is then `rwg_rquickjs`). Bring back the header comment.
3. Replace this README's upstream part below; keep the rwg part above.
4. Update `rwg-rquickjs-sys` to the same release (its README).
5. `cargo test --workspace --features rwg/script`, the site examples'
   tests and `cargo run -p xtask -- check-targets`.

---

*Upstream's README follows, without its badges.*

# rquickjs-core

This library is a high level bindings of the [QuickJS-NG](https://quickjs-ng.github.io/quickjs/) JavaScript engine, a fork of the [QuickJS](https://bellard.org/quickjs/) Javascript engine.
Its goal is to be an easy to use, and safe wrapper similar to the rlua library.

**QuickJS** is a small and embeddable JavaScript engine. It supports the _ES2020_ specification including modules, asynchronous generators, proxies and BigInt.
It optionally supports mathematical extensions such as big decimal floating point numbers (BigDecimal), big binary floating point numbers (BigFloat) and operator overloading.

## Main features of QuickJS

- Small and easily embeddable: just a few C files, no external dependency, 210 KiB of x86 code for a simple hello world program.
- Fast interpreter with very low startup time: runs the 75000 tests of the ECMAScript Test Suite in about 100 seconds on a single core of a desktop PC.
  The complete life cycle of a runtime instance completes in less than 300 microseconds.
- Almost complete ES2020 support including modules, asynchronous generators and full Annex B support (legacy web compatibility).
- Passes nearly 100% of the ECMAScript Test Suite tests when selecting the ES2020 features. A summary is available at Test262 Report.
- Can compile JavaScript sources to executables with no external dependency.
- Garbage collection using reference counting (to reduce memory usage and have deterministic behavior) with cycle removal.
- Mathematical extensions: BigDecimal, BigFloat, operator overloading, bigint mode, math mode.
- Command line interpreter with contextual colorization implemented in JavaScript.
- Small built-in standard library with C library wrappers.

## Features provided by this crate

- Full integration with async Rust
  - The ES6 Promises can be handled as Rust futures and vice versa
  - Easy integration with almost any async runtime or executor
- Flexible data conversion between Rust and JS
  - Many widely used Rust types can be converted to JS and vice versa
- Support for user-defined allocators
  - The `Runtime` can be created using custom allocator
  - Using Rust's global allocator is also fully supported
- Support for user-defined module resolvers and loaders which also
  can be combined to get more flexible solution for concrete case
- Support for bundling JS modules as a bytecode using `embed` macro
- Support for deferred calling of JS functions
- Full support of ES6 classes
  - Rust data types can be represented as JS classes
  - Data fields can be accessed via object properties
  - Both static and instance members is also supported
  - The properties can be defined with getters and setters
  - Support for constant static properties
  - Support for holding references to JS objects
    (Data type which holds refs should implement `Trace` trait to get garbage collector works properly)
  - Support for extending defined classes by JS

## Development status

This bindings is feature complete, mostly stable and ready to use.
The error handling is only thing which may change in the future.
Some experimental features like `parallel` may not works as expected. Use it for your own risk.

## License

This library is licensed under the [MIT License](LICENSE)
