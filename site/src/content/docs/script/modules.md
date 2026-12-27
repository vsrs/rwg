---
title: ES modules
description: Share JavaScript and JSX components through static imports, with background loading and a fresh script environment for each page.
---

ES modules split an interface into files with explicit dependencies. Each module has its own scope and exports the functions, values, and components other modules may use. rwg loads the dependencies itself; no bundler or transpiler is required.

## Start a module

Use `type="module"` for an external entry point:

```html
<main id="app"></main>
<script type="module" src="./main.js"></script>
```

Or import from an inline module:

```html
<main id="app"></main>
<script type="module">
  import { Counter } from "./counter.js";
  $("#app").patch(<Counter caption="Click me" />);
</script>
```

Both forms use the same native JSX parser as classic scripts. The global DOM helpers (`document`, `Element`, `$`, and `$$`) and exposed Rust functions are available inside modules.

Relative URLs need a [document base URL](/guides/external-assets/#set-the-document-base-url). Set it with `Document::load_html_with_base`, `Document::set_base_url`, or `Window::builder().base_url(...)`. An HTML string has no implicit filesystem directory. Resource schemes and loading are covered in [resources](/native/resources/).

## Import a component and a helper

For example, keep formatting in `labels.js`:

```js
export function label(count) {
  return "Clicked " + count + (count === 1 ? " time" : " times");
}
```

Import it into `counter.js`, which exports a reusable component:

```jsx
import { label } from "./labels.js";

export class Counter extends Element {
  count = 0;
  this(props) { this.caption = props.caption; }
  ["on click at button"]() {
    this.componentUpdate({ count: this.count + 1 });
  }
  render() {
    return <section class="counter">
      <button>{this.caption}</button>
      <span class="value">{label(this.count)}</span>
    </section>;
  }
}
```

The entry point `main.js` imports the component:

```jsx
import { Counter } from "./counter.js";

$("#app").patch(<Counter caption="Click me" />);
```

Run the complete example from the repository root:

```sh
cargo run -p rwg-example-external-assets -- --modules
```

Its HTML and JavaScript are in `examples/external-assets/src/modules.html` and `examples/external-assets/src/modules/`.

## Scope and shared state

Module declarations stay local by default. Ordinary module scripts can import and export `Counter` without creating `globalThis.Counter`. They support named exports, default exports, namespace imports, and re-exports.

```js
import { Counter } from "./counter.js";
import settings from "./settings.js";
import * as labels from "./labels.js";
export { Counter } from "./counter.js";
```

`Document::call` resolves global script names, rather than module exports. If Rust needs to call an imported function, publish that entry point explicitly, for example `globalThis.ui = { refresh }`, then call `ui.refresh` from Rust.

A canonical module URL identifies one module instance in a page. If two modules import `./labels.js` resolving to the same URL, it executes once and they share its exports. Imported bindings remain live when the exporting module updates them. Cyclic dependencies are supported; reading an uninitialized binding in a cycle still raises an error.

## Use module components in HTML

JSX uses the imported constructor directly. An HTML tag such as `<counter>` looks up its class in global script scope. Add the boolean `component` attribute to publish named exports that extend `Element`.

```html
<counter caption="Click me"></counter>
<script type="module" component src="./counter.js"></script>
```

After the module succeeds, rwg sets `globalThis.Counter` before mounting the HTML component. Helpers, default exports and private imports stay local. The attribute applies to this script only. To select classes from other modules, re-export them under the names you want HTML to use.

```html
<click-counter caption="Click me"></click-counter>
<script type="module" component>
  export { Counter as ClickCounter } from "./counter.js";
</script>
```

Publishing the same constructor again is harmless. If another value already occupies a global property, rwg reports the conflicting name and skips the group's registration. Later scripts can still run.

You can also publish an explicit namespace for tags with `ns`.

```html
<counter ns="Controls" caption="Click me"></counter>
<script type="module">
  import { Counter } from "./counter.js";
  globalThis.Controls = { Counter };
</script>
```

See [components](/script/components/) for HTML inputs and [JSX](/script/jsx/) for typed props.

## Paths and the current module URL

`./` and `../` imports resolve relative to the importing file, rather than the HTML page. Imports in an inline module resolve relative to the document base URL. Root-relative paths and absolute URLs are also supported through the registered resource schemes.

```js
import { Counter } from "./components/counter.js";
import { palette } from "app:///shared/palette.js";
console.log(import.meta.url);
```

`import.meta.url` is the external module's absolute URL, or the document base URL for an inline module. It identifies where the module lives and can be passed to application code that resolves adjacent assets. For an inline module without a configured document base, it is `about:blank`.

Specify the actual resource path. There is no automatic `.js` or `index.js` lookup, package-directory search, npm resolution, or import map. A bare specifier such as `"widgets"` is rejected; use `"./widgets.js"` or an absolute URL.

## Import Rust modules

With the optional `native-modules` feature, an application can expose a Rust module with `#[rwg::es_module]` and import it without a resource file:

```js
import { Counter, add } from "@app/counters";
```

`@app/counters` is the default name for a Rust module named `counters`; the attribute can assign an exact name. These modules are registered in the executable at link time, use the same static import syntax, and are instantiated separately in each page environment. See [Native ES modules](/concepts/rust-bridge/#native-es-modules) for functions, classes, type conversion, and generic-item rules.

An exported Rust function can request the calling window and its state
with [`#[context]`](/concepts/rust-bridge/#access-the-callers-window-and-state).
JavaScript callers omit this parameter.

## Loading and readiness

rwg fetches the static dependency graphs through the host's resource workers. Waiting for a file or network response does not block the UI thread. Compilation, linking, and execution run on the UI thread. Dependencies are discovered by QuickJS itself, including imports and re-exports; source text is not rewritten.

Classic scripts keep their existing document order. Module entry points execute after the initial classic scripts and stylesheets have settled, in module-tag order. A module executes after its dependencies. Repeated external module tags use the same module instance. Inline module tags are separate entries, even when their text matches.

`Document::is_ready` waits for the initial scripts and module graphs to settle, including failures. `DOMContentLoaded` is delivered after component attachment and layout, as described in [lifecycle](/native/lifecycle/). A graph that fails to load or link does not execute its entry point, and does not prevent independent module entries from running. Diagnostics identify the failing source.

Load all initial scripts through the original HTML. Inserting a `<script>` element later does not execute it. `async` scheduling is unsupported; `defer` is unnecessary for module scripts. Classic scripts marked `nomodule` are skipped.

## Page replacement and Rust services

Every `load_html()` starts a fresh JavaScript environment. The old page receives `unload` and component `detached()` hooks before replacement. Its globals, module instances, listeners, timers, observers, and queued Promise jobs are discarded. A page without scripts still avoids eagerly creating a VM.

The same module URL executes again in the new environment and starts with new module state. Another document also has independent module instances. Keep state that must survive page replacement in Rust and expose it through the [Rust bridge](/concepts/rust-bridge/).

Rust function registrations live outside the page's JS environment. `rwg::expose` registers an engine-wide function. `Document::expose` and builder `.expose` register a function only for that document, overriding the engine function at the same path there. Both kinds survive `load_html()` and are installed into the new environment with their Rust closure state preserved.

The host may retain resource bytes in its shared cache independently of JS module instances. Reusing cached bytes never reuses the previous page's module state. Old resource completions cannot execute a retired page's modules. Native application tasks have their own lifetime; destroying a page does not cancel arbitrary Rust work.

## Limits

The current version supports static JavaScript modules with JSX. It rejects dynamic `import()` and top-level `await` during parsing, before executing that script. Ordinary `async` functions and `await` inside them remain available. JSON/CSS modules and import attributes are unsupported.

Module loading has conservative defaults: 128 entries, 256 KiB per source, and 2 MiB of total source text per page. Exceeding a limit reports a diagnostic and fails the affected graph. Raise them explicitly for a larger application:

```rust
let limits = rwg::ModuleLimits {
    max_modules: 512,
    max_source_bytes: 1024 * 1024,
    max_total_source_bytes: 8 * 1024 * 1024,
};
doc.set_module_limits(limits);
```

For a window, set `.module_limits(limits)` on its builder before `.open()`. `doc.module_limits()` returns the configured settings. Limits are captured when `load_html()` collects the initial scripts; changing them during a load affects the next page. The settings survive page replacement. Setting `max_modules` to zero disables module entries.

These are source-loading budgets, separate from the host's resource cache limit. Explicitly raised module limits are not capped by the default text-source limit for classic scripts/stylesheets. Module instances remain alive for the page's environment; they are not evicted and re-executed by an LRU cache.
