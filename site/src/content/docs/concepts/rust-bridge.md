---
title: The Rust bridge
description: Connect JavaScript, CSS and native element behaviors to Rust, and move work between the UI thread and the rest of your app.
---

JavaScript is the right home for UI logic, but a desktop application also needs files, network, OS services, and heavy computation - Rust's home turf. The bridge is small and explicit: global functions cross between Rust and script, native behaviors can extend individual elements, CSS functions provide typed native values to stylesheets, and posted work returns to the UI thread safely.

## The dynamic currency: `Value`

The dynamic bridge APIs use `rwg::Value` - a variant type with `Undefined`, `Null`, `Bool`, `Int`/`Int64`/`Float`, `String`, `Bytes`, `Array`, `Map`, and engine types such as `Color`, `Length`, `Duration`, `Angle`, and `Date`. Numbers, strings, booleans, `null`, arrays, and plain objects round-trip naturally; `undefined` in either direction means "no result". Conversions from Rust primitives are `From` impls; reading goes through `as_str()`, `as_f64()`, `as_i64()`, and friends.

Native ES modules, described below, add a typed boundary for functions and classes. They still accept `Value` when a dynamic argument is useful, but do not require every call to unpack one by hand.

## Rust functions callable from scripts

`rwg::expose` registers a function under a dotted path, for every document of the application:

```rust
rwg::expose("app.greet", |_call, args| {
    let name = args.first().and_then(|v| v.as_str()).unwrap_or("world");
    Ok(rwg::Value::from(format!("Hello, {name}, from Rust.")))
})?;
```

The script just calls it - synchronously, like any function:

```js
const msg = app.greet("Ada");
```

The details that matter:

- **Paths are dotted identifiers.** `"save"` is a global function; `"app.files.save"` creates plain objects as needed. Registering the same path again replaces the function.
- **Errors cross as exceptions.** `Err("message".into())` throws an `Error` with that message in script.
- **It is synchronous.** The closure runs inside the script call, on the UI thread. Keep it fast; see "Heavy work" below for the pattern when it can't be.
- **`Call` tells you where it came from.** The first argument identifies the calling document's window (`call.window()`), so one exposed function can serve several windows.
- **Registration is app-wide and late-safe.** Expose before or after windows open; running documents pick the function up at their next frame. A window can override a path for its document alone with builder `.expose(...)`, or use `Document::expose` directly.
- **Exposed Rust functions survive page reloads** (`load_html`) because Rust retains the registrations independently of JS. Engine-wide and document-local registrations are installed again in the fresh page environment.

The complete, runnable version of this example is `site/examples/bridge`.

## Script functions callable from Rust

The other direction exists too: `Document::call(path, args)` invokes a script function by name and returns its result as a `Value`.

```rust
let total = doc.call("app.cart.total", &[Value::from("user-42")])?;
```

A path is looked up on the global object first, then among classic-script top-level `const`/`let`/`class` bindings, so `"app.ui.refresh"` reaches both `window.app.ui.refresh` and a top-level `const app = {...}`. A returned promise is not awaited - if you need the outcome of async script work, have the script call an exposed Rust function instead. For one-off snippets there is also `doc.eval_script(src)`, which returns the result as a string.

## Native ES modules

Enable the optional `native-modules` feature when a Rust API should look like a real imported module instead of a set of globals:

```toml
rwg = { version = "{{rwgVersion}}", features = ["native-modules"] }
```

The module is registered at link time. Its default specifier is `@app/` followed by the Rust module name:

```rust
#[rwg::es_module]
mod counters {
    pub fn add(a: i32, b: i32) -> i32 {
        a + b
    }

    pub struct Counter {
        pub value: i32,
    }

    impl Counter {
        pub fn new(value: i32) -> Self {
            Self { value }
        }

        pub fn increment(&mut self, amount: i32) -> i32 {
            self.value += amount;
            self.value
        }
    }
}
```

JavaScript imports the public function and class normally. Exported Rust classes can also be used as base classes for JavaScript subclasses:

```js
import { add, Counter } from "@app/counters";

class StepCounter extends Counter {}
const counter = new StepCounter(add(2, 3));
counter.increment(2);
```

Use `#[rwg::es_module(name = "counters")]` when the specifier should be exactly `"counters"`. Public inline Rust modules become namespace objects, public fields become writable properties, and public methods become instance or static methods. A class needs a public, non-generic `new` function. Use `#[rwg(skip)]` on a public item or method that should stay on the Rust side.

Generic functions, structs, and methods cannot produce one concrete JavaScript export, so the macro skips them and emits a compiler warning. Disable only these warnings for a module with `#[rwg::es_module(warn_skipped_generics = false)]`. Async functions, tuple structs, variadic functions, and `impl Trait` returns are not supported yet.

### Access the caller's window and state

Inside `#[rwg::es_module]`, mark a single `&rwg::Call` parameter with
`#[context]` to access the calling document. The module macro handles the
marker directly, so you need no extra import. You can place the parameter
anywhere in a function, method or constructor, including in nested modules.

In this example JavaScript passes two numbers. RWG supplies the middle
parameter and the function updates the total for the calling window.

```rust
#[rwg::es_module]
mod totals {
    use std::cell::Cell;

    pub fn add(a: i32, #[context] call: &rwg::Call, b: i32) -> Result<i32, String> {
        let total = call.state::<Cell<i32>>()?;
        total.set(total.get() + a + b);
        Ok(total.get())
    }
}

fn open() -> rwg::Window {
    rwg::Window::builder()
        .state(std::rc::Rc::new(std::cell::Cell::new(0_i32)))
        .html(r#"<script type="module">
            import { add } from "@app/totals";
            console.log(add(2, 3)); // 5
            console.log(add(1, 4)); // 10
        </script>"#)
        .open()
}
```

`WindowBuilder::state` registers an `Rc<T>` before loading the page.
`Document::set_script_state` also works on a headless document. Each
document keeps one value per type across page reloads. Registering the
same type again replaces its value. `call.state::<T>()` returns a cloned
`Rc<T>` or an error if that type is missing. Use `call.window()` when
a callback needs the owning window. It returns `None` without a window.
Without `#[context]`, all ordinary parameters come from JavaScript.
When an export returns `Err(e)`, JavaScript receives an exception whose
`message` is the display text of `e`.

### Typed arguments and results

The bridge converts values directly, without a JSON serialization step. It supports:

- Rust booleans, integer and floating-point types, `String`, and `()`;
- `Option<T>`, `Vec<T>`, `HashMap<String, T>`, and `Result<T, E>` results;
- `rwg::Value` for dynamic data;
- `Length`, `Duration`, `Angle`, and `Color` from either structured objects or strings such as `"12rem"`, `"250ms"`, `"0.5turn"`, and `"#336699"`;
- `Point`, `Size`, `Rect`, `Edges`, and `Affine` as plain objects;
- `Bytes` as `Uint8Array` or `ArrayBuffer`, and `DateTime` as a structured object;
- references to another exported class instance.

Application record types can derive the rwg-owned conversion traits:

```rust
#[derive(rwg::FromJs, rwg::IntoJs)]
pub(crate) struct SaveOptions {
    path: String,
    overwrite: bool,
}
```

The derives support named, non-generic structs. `rwg::script::{FromJs, IntoJs}` belong to rwg rather than the QuickJS crates, so application and foundational types do not need a dependency on `rwg-rquickjs`. Implement the traits directly only when the default record mapping is not enough.

`Value::Function`, `Value::Object`, and `Value::Symbol` are deliberately not transported by native modules. They would require realm-local handles that become invalid after page replacement; pass data or an exported class instead.

## Native behaviors as element APIs

An exposed function is global to a script environment. When an API belongs to one element, its native `Behavior` can give that element methods and properties instead:

```rust
use rwg::dom::NodeId;
use rwg::{Behavior, BehaviorCtx, ScriptProperty, Value};

#[derive(Default)]
struct Counter {
    value: i32,
}

impl Behavior for Counter {
    fn script_methods(&self) -> &'static [&'static str] {
        &["reset"]
    }

    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPERTIES: &[ScriptProperty] = &[
            ScriptProperty::read_write("value"),
        ];
        PROPERTIES
    }

    fn invoke(
        &mut self,
        _: NodeId,
        method: &str,
        args: &[Value],
        _: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        match (method, args) {
            ("reset", []) => {
                self.value = 0;
                Some(Ok(Value::Undefined))
            }
            ("reset", _) => Some(Err("reset() takes no arguments".into())),
            _ => None,
        }
    }

    fn get_property(
        &mut self,
        _: NodeId,
        name: &str,
        _: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        (name == "value").then_some(Value::Int(self.value))
    }

    fn set_property(
        &mut self,
        _: NodeId,
        name: &str,
        value: &Value,
        _: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        if name != "value" {
            return None;
        }
        let Some(value) = value.as_i64().and_then(|n| i32::try_from(n).ok()) else {
            return Some(Err("value must be an integer".into()));
        };
        self.value = value;
        Some(Ok(()))
    }
}

rwg::attach_behavior("native-counter", |_| Counter::default())
    .expect("a valid selector");
```

The attached element then has an ordinary-looking API:

```js
const counter = document.querySelector("native-counter");
counter.value = 3;
counter.reset();
```

Names from `script_methods()` route through `invoke()`; `script_properties()` declares read-only or writable properties backed by `get_property()` and `set_property()`. Calls are synchronous on the UI thread, use `Value` for arguments and results, and turn native errors into script exceptions. Rust can reach the same surface through `Document::invoke`, `get_property` and `set_property`.

The complete trait, conflict rules, registration choices and frame/paint hooks are in [Custom behaviors](/native/controls/).

## The bridge speaks CSS too

Scripts are not the only consumers of host functions. `rwg::register_css_function` adds a native function to the typed CSS value pipeline - useful for design tokens, computed lengths and colors derived from application state. It works without the script runtime and follows the same UI-thread rule as an exposed function.

See [Native CSS functions](/guides/css-functions/) for a complete implementation and [Values and units](/css/values/#native-css-functions) for the supported contexts and limitations.

## Driving a document from Rust

When Rust wants to change the UI - a timer fired, a file watcher noticed something, another window sent a message - it does not call the document directly from arbitrary code. It **posts**:

```rust
window.post(|doc| {
    // runs at the start of the document's next frame, on the UI thread
    doc.eval_script("app.refresh()").ok();
});
```

`Window::post` queues the closure; it runs on the UI thread at the document's next frame, and it is safe to call from anywhere on that thread - including inside that very window's event handlers. When you need an answer *now*, `window.with_document(|doc| ...)` runs synchronously, or reports `Busy` if the document is in use further up the stack.

## Heavy work and other threads

The UI thread must stay responsive, so long work goes to a worker thread. The bridge back is `Send`:

- **`window.remote() -> Option<DocumentRemote>`** gives a thread-safe handle to a live window's document, or `None` once the window is closed. After unwrapping it, post a closure from any thread; it runs on the UI thread at the next frame.
- Resource loading (the [host's services](/concepts/documents-and-host/)) already works this way: `http(s)` and `file` loads run on a worker pool, and completions arrive as frames.

The typical shape of a "slow" exposed function: the closure validates arguments, kicks off the worker, and returns immediately; when the worker finishes, it posts the result back, and the posted closure updates the DOM (usually by calling a script function with `doc.call`).

## The rules, collected

- Exposed closures run on the UI thread inside the script call: never block, never do I/O you wouldn't do in an event handler.
- To change a document from inside an exposed function, post to it (`window.post`) rather than reaching for the document directly.
- From any other thread, the only way in is `DocumentRemote`.
- Keep the boundary typed: pass `Value`s, not JSON strings you parse by hand.
