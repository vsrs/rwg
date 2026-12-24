---
title: Resources
description: Resource loading in rwg - scheme handlers, the app:// bundle, the shared cache, HTTP caching, and the worker pool.
---

Documents load more than HTML: stylesheets, scripts, images, fonts-to-come. All of it goes through one pipeline on the host: **scheme handlers** resolve URLs to bytes off the UI thread, results land in a **shared cache**, and documents pick them up at the next frame. The host-services overview is in [documents and the host](/concepts/documents-and-host/).

Scripts may be served as source or versioned QuickJS bytecode through this same
pipeline. The [debug information setting](/script/bytecode/#choose-debug-information)
affects the contents of the bytecode. Resource URLs and content types stay
the same across all three modes. See [precompiled JavaScript](/script/bytecode/)
for build helpers, single-file macros and directory packaging.

## Scheme handlers

A handler maps one or more URL schemes to bytes. This example serves a stylesheet from memory. It returns an explicit error for unknown paths.

```rust file="examples/bridge/examples/assets.rs" lines="1-29"
```

From `site/examples`, run `cargo run -p rwg-docs-bridge --example assets`.

- `schemes()` names what the handler serves; registering routes those schemes to it. Any time: loads already queued finish with the old routing, new requests use the new.
- `get(&self, url)` is blocking and runs on the worker pool. It must be `Send + Sync`.
- `revalidate(url, cached)` is the conditional-refresh hook (HTTP's `If-None-Match` / `If-Modified-Since`); the default reloads.

Built-in handlers:

| Scheme | Feature | Handler |
|---|---|---|
| `file://` | `scheme-file` (off by default) | `FileSchemeHandler` |
| `http(s)://` | `scheme-http` (off by default) | `UreqClient` (blocking, rustls) |
| `app://` | always, explicit | `AppSchemeHandler` over your `AppAssets` - an embedded or packed bundle |

`app://` is the engine's own mechanism for [bundled application assets](/guides/external-assets/#register-app-assets): an `AppAssets` implementation maps paths to embedded bytes, and the document's `<link>`, `<script src>`, and CSS `url(...)` load from it through the same pipeline as files. Pair it with a [document base URL](/guides/external-assets/#set-the-document-base-url) so relative paths resolve into the bundle.

## The pipeline

- **One worker pool** (4 threads) starts with the first load. A URL in flight or cached is fetched **once**, whichever documents ask; every waiting document is marked when it lands.
- **Completions arrive as frames.** Workers queue the result and wake the host's waker; whichever document pumps next drains the queue - a blocking `GetMessage` loop notices immediately, no polling.
- **`Document::resource(&url)`** reads an entry's state (`Loading` / `Ready` / `Failed`) and requests the load on first ask. `<img>` and CSS images use it from layout and paint automatically.
- A document's base URL (`WindowBuilder::base_url`, `Document::set_base_url`) anchors relative URLs.

## The cache

One entry per URL on the host, shared by every document: response bytes plus decoded images (decoded once, shared; animated formats arrive fully decoded from the worker).

- **Budget:** a soft limit, 64 MiB by default (`rwg::set_resource_cache_limit`). Past it, least-recently-used entries with no document users are evicted; pinned entries stay even over budget (with a diagnostic).
- **HTTP caching headers are followed:** a stale response is revalidated with a conditional request on first use while being served as-is; `no-store` responses go when unused.
- **Window close purges** entries no registered document uses (when it isn't the last window).

What the budget doesn't count: cache metadata, DOM/styles/JS, decoder temporaries, native image caches, rendering surfaces.
