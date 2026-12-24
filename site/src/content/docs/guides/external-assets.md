---
title: External assets
description: Load shared stylesheets, scripts, modules, and images through app://, file://, HTTP, or a custom resource scheme.
---

An HTML document does not have to contain all of its CSS and JavaScript. Initial `<link rel="stylesheet">`, `<script src>`, module graphs, images, and CSS `url(...)` references load through rwg's [resource pipeline](/native/resources/). The important part is giving the supplied HTML a URL and registering a handler for the resources behind it.

## Set the document base URL

Suppose `pages/main.html` contains paths to shared files:

```html
<link rel="stylesheet" href="../shared/theme.css">
<script type="module" src="../modules/main.js"></script>

<main id="app"></main>
```

The host still supplies the HTML as a string, but also gives it the logical URL `app:///pages/main.html`:

```rust
rwg::Window::builder()
    .base_url(rwg::Url::parse("app:///pages/main.html").unwrap())
    .html(include_str!("pages/main.html"))
    .open();
```

`base_url` does not fetch the HTML. It only supplies the URL used to resolve relative references inside that HTML. An HTML string has no implicit filesystem directory, and rwg does not interpret a `<base>` element. Without a configured base, resource URLs must be absolute.

Headless documents use the same model:

```rust
document.load_html_with_base(
    include_str!("pages/main.html"),
    rwg::Url::parse("app:///pages/main.html").unwrap(),
);
```

`Document::set_base_url` can configure the base before `load_html`. A base URL survives until it is changed; `load_html_with_base` changes it as part of replacing the page.

## Register app assets

`app://` is intended for application-owned files embedded in the binary or stored in an application package. Implement `AppAssets`, then register `AppSchemeHandler` before opening documents that use it:

```rust
use rwg::resources::{AppAssets, AppSchemeHandler, Response};

struct Assets;

impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        let (source, content_type) = match path {
            "shared/theme.css" => (include_str!("shared/theme.css"), "text/css"),
            "modules/main.js" => (include_str!("modules/main.js"), "text/javascript"),
            _ => return None,
        };
        Some(Response::new(
            source.as_bytes().to_vec(),
            Some(content_type.to_owned()),
        ))
    }
}

rwg::register_scheme(AppSchemeHandler::new(Assets));
```

The handler receives the URL path without a leading slash. Return `None` for a missing asset. `Response` carries bytes and an optional content type; versioned script and module bytecode use distinct executable content types.

For a directory of assets, the `rust-embed` integration avoids maintaining a large `match` by hand. The same bundle can serve [precompiled JavaScript](/script/bytecode/). Choose [debug information](/script/bytecode/#choose-debug-information) when compiling the scripts. The handler serves all three modes the same way.

Other URL schemes use the same document model:

- `file://` requires the optional `scheme-file` feature;
- `http://` and `https://` require `scheme-http`;
- an application can register its own `SchemeHandler`.

## Stylesheets and CSS URLs

HTML references resolve against the document base, but paths inside a stylesheet resolve against that stylesheet's own URL:

```css
@import "palette.css";
@import "wide.css" (min-width: 800px);

.icon { background-image: url("icons/document.png"); }
```

If this file is `app:///shared/theme.css`, both imports and the image start in `app:///shared/`, regardless of which page linked the stylesheet. The same rule applies recursively to imported sheets.

Keep `@import` rules before ordinary style rules. Imports are expanded before their parent sheet, media conditions apply to the imported subtree, and fetch completion cannot change cascade order. A root stylesheet joins the cascade atomically after its import subtree settles. Cycles are diagnosed and skipped; import expansion is limited to 32 levels and 256 stylesheet nodes.

## Scripts and modules

Classic scripts execute in document order. An unfinished external script, or an earlier stylesheet that has not settled, delays the following classic script. Scripts still see the complete parsed DOM because rwg parses the supplied HTML before executing the initial script queue.

```html
<script src="../shared/component.js"></script>
<script>
  // component.js has executed here.
</script>
```

A `src` script does not execute its inline body. Repeating a classic external script tag executes the script again, although fetched bytes may come from the shared resource cache.

Static ES modules use the same resource pipeline:

```html
<script type="module" src="../modules/main.js"></script>
```

Imports inside a module resolve relative to the importing module. A canonical URL identifies one module instance in a page, so shared dependencies execute once. Module scope, limits, page replacement, and unsupported dynamic `import()` are covered in [ES modules](/script/modules/).

Initial script and stylesheet elements are collected from the original HTML. Creating or changing `<script>` or stylesheet `<link>` elements later does not load them. Browser `async` scheduling is unsupported; classic `async` and `defer` scripts retain document order, and `defer` is unnecessary for module scripts.

## Readiness

Window creation does not wait for external assets. `WindowBuilder::on_ready` is immediate native host setup: external scripts and styles may still be loading.

Use one of these when code depends on initial files:

- `Document::is_ready()` from Rust waits for initial scripts, module graphs, and stylesheets to settle, including failures;
- `document.readyState` progresses from `loading` to `interactive` and then `complete`;
- `DOMContentLoaded` is posted after initial scripts and stylesheets settle and after a frame attaches components and establishes layout.

```js
document.on("DOMContentLoaded", () => {
  console.log("Initial scripts and styles are ready");
});
```

`complete` additionally waits for subscribed initial resources, including failed requests. Images can finish after `DOMContentLoaded` and change layout. Neither state means that a native window has already presented the frame. The complete event order is in [Lifecycle](/native/lifecycle/).

Failed stylesheets or scripts are reported through diagnostics but do not permanently block later independent work or readiness. Text resources must be UTF-8; classic scripts and stylesheets have an 8 MiB per-source limit. Modules have separate configurable [source budgets](/script/modules/#limits).

## A complete example

The repository's `rwg-example-external-assets` registers an `app://` bundle, gives two HTML pages a base URL, and lets both pages reuse one component and imported stylesheet while keeping independent document state:

```sh
cargo run -p rwg-example-external-assets
cargo run -p rwg-example-external-assets -- --modules
```

Its headless tests verify URL resolution, readiness, module imports, JSX component behavior, page replacement, and independent state.
