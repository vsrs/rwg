---
title: Background work
description: Threads in an rwg application - the single UI thread, DocumentRemote for posting from workers, and the patterns that keep the UI responsive.
---

rwg is single-threaded **by design**: one UI thread owns every document, and inside the engine cheap `Rc`/`RefCell` sharing replaces locks. That is not a limitation on your application's parallelism - workers are welcome, they just don't touch the document. This page is the rulebook.

## The one rule

`Document` and `Window` are `!Send`. Use the `Send` handle `DocumentRemote` to post a closure into a document from another thread:

```rust
let remote = window.remote().expect("the window is open"); // Send + cloneable

std::thread::spawn(move || {
    let result = crunch();             // heavy work, any thread
    remote.post(move |doc| {           // runs on the UI thread
        doc.call("app.render", &[result.into()]).ok();
    });
});
```

`DocumentRemote::post(f)` queues `FnOnce(&mut Document) + Send`; it runs at the start of the document's **next frame**, before due script timers. Posting wakes the host's loop, so a sleeping `GetMessage` notices immediately - no polling, no timers.

## The standard pattern for slow exposed functions

An exposed Rust function runs synchronously inside the script call ([the bridge](/concepts/rust-bridge/)), so it must not block. The shape for "JS asks, Rust crunches, UI updates":

1. The exposed closure validates arguments, grabs a `DocumentRemote`, kicks off the worker, and **returns immediately** (a job id, `undefined`, whatever the script needs).
2. The worker computes.
3. The worker posts the result back; the posted closure updates the DOM - usually by calling a script function with `doc.call("app.done", &[...])`.

```rust
rwg::expose("app.analyze", move |call, args| {
    let remote = call.window().and_then(|w| w.remote()).ok_or("no window")?;
    let input = args.first().cloned().unwrap_or_default();
    std::thread::spawn(move || {
        let out = analyze(input);
        remote.post(move |doc| {
            doc.call("app.analyzed", &[out.into()]).ok();
        });
    });
    Ok(rwg::Value::Undefined)   // "started"; the result arrives via app.analyzed
})?;
```

## What already works this way

The resource pipeline ([resources](/native/resources/)) is built on exactly this: loads run on a worker pool, completions post back, and the next frame picks them up. Animated image decoding happens on the worker too. Your workers use the same mechanism - nothing extra to build.

## Rules of thumb

- **Never block the UI thread.** If a call would take longer than a frame's budget (~8 ms), it's worker material.
- **Keep posted closures small.** They run inside the frame's turn; heavy work in a post just moves the jank.
- **Posts are ordered.** Multiple posts to one document run in post order at the next frame.
- **A closed document drops its queue.** Posts to a gone document are discarded - don't rely on a post for cleanup that must happen; use `on_closed` on the window instead.
