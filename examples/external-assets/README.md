# Shared external assets

<img src="../../site/public/gallery/external-assets.png" width="718" alt="The first of two windows with a shared counter component">

Run from the repository root:

```sh
cargo run -p rwg-example-external-assets
cargo test -p rwg-example-external-assets
```

`src/main.html` and `src/other.html` load the same `shared/card.js` and
`shared/theme.css`. The theme imports `palette.css` relative to its own URL.
Both windows have independent component state and display readiness once
initial JS/CSS settle. The Rust host registers embedded files as `app://`
resources and supplies the HTML's base URL; it does not concatenate JS/CSS
into page source. The complete markup lives in separate HTML files.

`WindowBuilder::on_ready` is immediate host setup. Observe initial resource
readiness with `Document::is_ready`, `document.readyState`, or
`DOMContentLoaded`. Readiness is posted after component attachment and layout;
images can finish later, and native presentation is separate. `readyState`
progresses through `loading`, `interactive`, then `complete` after resources
settle, including failures. See ADR-0284 for the lifecycle contract.
Static ES modules are demonstrated by a separate entry:

```sh
cargo run -p rwg-example-external-assets -- --modules
```

`src/modules.html` loads `modules/main.js`, which imports `Counter` and a
shared formatting helper. The component also imports that helper, exercising
shared dependency identity and native JSX. Every page replacement creates a
fresh JS environment; engine-wide and document-local Rust registrations
retain their scope and closure state outside that environment.
Dynamic import(), top-level await and dynamically inserted script elements
are unsupported. See ADR-0319 and book's Script / ES modules article.

Run `cargo run -p rwg-example-external-assets -- --lifecycle` to test native
close requests. With both vetoes checked, Rust rejects closure before JS runs.
Uncheck Rust to let JS veto; uncheck both to observe one final unload before
cleanup and the later Rust on_closed notification in the log.

To write the native rendered verification artifact:

```sh
cargo test -p rwg-example-external-assets render_loaded_external_component -- --ignored
```

The PNG is `target/shots/external-assets-snapshot.png`. Actual caption
composition and window/input behavior require a live-window check.
