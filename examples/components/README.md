# Script components

The original tag-resolution sample:

```sh
cargo run -p rwg-example-components
```

The parent-input/local-state sample (headless, prints `Taps: 1`):

```sh
cargo run -p rwg-example-components -- --updates
cargo test -p rwg-example-components
```

Open the same canonical page interactively in the reactor example:

```sh
cargo run -p rwg-example-reactor -- --updates
```

`src/updates.html` contains Counter, Panel and UpdateDemo. Counter owns
its count; the parent owns its label. Panel owns its expanded flag; the
parent supplies a title and JSX content. Calling rename/addResult on the
parent keeps the child instances and their local state. The buttons use
delegated handlers, installed once at mount.

Render and inspect the page with the native text/graphics backend:

```sh
cargo test -p rwg-example-components render_parent_inputs -- --ignored
```

The PNG is written to `target/shots/components-inputs.png`. This is a
rendered snapshot, not a live-window test. See
[component updates](https://rwg.rs/script/components/updates/) for the update contract.
