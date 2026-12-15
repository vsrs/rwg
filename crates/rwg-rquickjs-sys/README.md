# rwg-rquickjs-sys

rwg's copy of [`rquickjs-sys`](https://github.com/DelSkayn/rquickjs) 0.14.0:
the same QuickJS-NG sources and FFI bindings, with JSX added to the QuickJS
parser. JSX therefore works in `JS_Eval`, `rquickjs::Ctx::eval`, and loaded ES
modules; it is not a loader transform and needs no Babel, SWC, or build step.
The rwg extensions for static module graph compilation and page script policy
are documented in [ES modules](https://rwg.rs/script/modules/). They preserve the
default upstream loader behavior when the policy/compile flag is not used.
Deferred bytecode reading and runtime module URL binding extend that mechanism
in [Precompiled JavaScript](https://rwg.rs/script/bytecode/).
The idea of a QuickJS that parses JSX natively comes from c-smile's
[quickjspp](https://github.com/c-smile/quickjspp).

Its one user is [`rwg-rquickjs`](https://github.com/vsrs/rwg/tree/main/crates/rwg-rquickjs), rwg's copy of
`rquickjs-core`, which depends on it by path under the key `rquickjs-sys`,
so `rquickjs-core`'s code uses it unchanged. The library itself is
`rwg_rquickjs_sys`. Why rwg copies
both crates instead of patching the crates.io `rquickjs-sys` is in
[`rwg-rquickjs`'s README](https://github.com/vsrs/rwg/tree/main/crates/rwg-rquickjs#why-a-copy-not-patchcrates-io).

## JSX semantics

An element is compiled by the QuickJS-NG parser into a normal runtime call:

```jsx
<Button disabled title={label}>Save</Button>
// becomes conceptually:
__rwg_jsx(Button, { disabled: true, title: label }, ["Save"])
```

Intrinsic tags are strings (`<div>` becomes `"div"`). A simple tag starting
with an uppercase letter, `_`, or `$` is resolved as a JavaScript variable and
is suitable for a component function or constructor. The driver is looked up
at run time as `__rwg_jsx`, so define it before evaluating JSX:

```js
globalThis.__rwg_jsx = (tag, attributes, children) => ({ tag, attributes, children });
```

Supported syntax:

- intrinsic and component tags, nested elements, and self-closing elements;
- quoted and expression attributes, boolean attributes, and `{...props}`;
- JavaScript expressions in children: `{condition && <Item />}`.

Text nodes are passed through literally. This crate does not implement any
separate text-translation hooks, tag maps, or `@` markers, nor React's
automatic runtime/import transform. Those are host/runtime features, not
necessary for native parser support.

## Use from `rwg-rquickjs`

Through `rwg-rquickjs`, ordinary rquickjs evaluation accepts raw JSX:

```rust
use rwg_rquickjs::{Context, Runtime};

let runtime = Runtime::new()?;
let context = Context::full(&runtime)?;
context.with(|ctx| {
    ctx.eval::<(), _>(
        "globalThis.__rwg_jsx = (tag, attrs, kids) => ({ tag, attrs, kids });",
    )?;
    let json: String = ctx.eval("JSON.stringify(<div id=\"main\">Hello</div>)")?;
    assert_eq!(json, r#"{\"tag\":\"div\",\"attrs\":{\"id\":\"main\"},\"kids\":[\"Hello\"]}"#);
    Ok::<_, rwg_rquickjs::Error>(())
})?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Raw FFI example

Run the self-contained example:

```powershell
cargo run --manifest-path crates/rwg-rquickjs-sys/Cargo.toml --example jsx
```

It invokes `JS_Eval` directly and prints the JSON generated from a nested JSX
tree. The crate is intentionally `unsafe` FFI; applications use the safe
`rwg-rquickjs` API above.

## What differs from upstream

- **`quickjs/quickjs.c`** carries the JSX parser and a numeric Map/Set
  hash adjustment for slotmap handles (ADR-0337).
- **`build.rs`**:
  - `rerun-if-changed` for the C sources and `quickjs.bind.h`, so editing
    the patched `quickjs.c` rebuilds it;
  - `plain()`: the wasm32 include and library paths without Windows' `\\?\`
    prefix, which `canonicalize` adds there; clang otherwise doesn't find
    the vendored wasi-libc's nested headers, and a wasm32 build on a
    Windows host fails.
- **`Cargo.toml`**: the package name `rwg-rquickjs-sys` (the library is
  `rwg_rquickjs_sys` by Cargo's default), without the `[lib]` section and
  the `auto*` / `build` keys crates.io's normalized manifest spells out.
- QuickJS-NG's tests, docs and tools, which the build doesn't use, are left
  out.

## Updating to a new rquickjs

1. Copy the new release's `rquickjs-sys` over this crate: `src/`,
   `build.rs`, `quickjs.bind.h`, `Cargo.toml.orig`, `vendor/`, `wasm-shim/`
   and the `quickjs/` files this crate already has.
2. Reapply the JSX block and the `build.rs` changes above. Check
   `map_hash_key` for mixing high mantissa bits into low bucket bits.
   Keep the ADR-0337 change until upstream does this too. Compare the
   keyed JSX and listener benchmarks after each upgrade.
3. In `Cargo.toml`: the new version, the package name, the header comment;
   drop the `[lib]` section and the `auto*` / `build` keys.
4. Update `rwg-rquickjs` to the same release (its README), then run the
   checks listed there.

QuickJS-NG, rquickjs and this crate are MIT-licensed; keep `LICENSE` (rquickjs)
and `quickjs/LICENSE` (QuickJS-NG) when redistributing.
