---
title: The frame
description: How rwg turns changes into pixels - dirty flags, the pump, restyle/layout/paint, and the rules for code that runs inside a frame.
---

rwg is a **retained-mode** UI engine: it retains the document tree, computed styles, layout results, and drawing commands between frames, updating only what has changed.

A **frame** is the processing cycle in which document changes are translated into visual updates. Understanding the frame pipeline helps explain when changes become visible, how rendering is scheduled, and how application code affects performance.

## Turns and frames

The engine separates document mutations from rendering updates into two distinct phases:

- **A turn** processes an event or operation: mouse or keyboard input, a host call (such as `Document::load_html` or `Document::set_viewport`), a script-driven attribute change, or a timer callback. A turn **mutates** the document and **marks** what needs updating. Style recalculation and layout are deferred until the next frame.
- **A frame** (`Document::pump`) processes pending updates: restyle, relayout, repaint - and produces an updated display list and damage information identifying the regions that need to be redrawn.

This split is why rwg apps stay fast: a burst of fifty DOM mutations in one event handler costs one frame, not fifty.

The host uses `needs_pump()` - a cheap, O(1) check - to determine whether a frame is needed, and calls `pump` in response to input events, timers, resource completions, and paint messages. In a windowed application, this all happens for you; headless, you call `pump` yourself.

## How changes are marked

Every mutation sets the cheapest flag that covers it:

| Mark | Meaning |
|---|---|
| Restyle flags on a node | Its (or its subtree's) computed style is stale - an attribute, class, or state changed. |
| Layout flag | Geometry is stale - structure or text changed. Implies repaint. |
| Repaint flag | Only paint is stale - a color changed, say. |
| Document-level flags | A full restyle/layout/repaint - viewport, media, or stylesheet changes. |
| Paint-dirty list | Specific subtrees to repaint without restyle or layout. |

The engine tracks dirty nodes. For example, changing only a button background on `:hover` can limit the work to that button. A selector that also matches its siblings can widen the scope.

## What one pump does

In outline, a pump:

1. Runs **remote tasks** posted from other threads and any **due script timers** (`setTimeout`, `requestAnimationFrame`).
2. **Ticks animations** that are due - transitions, keyframes, smooth scrolls.
3. Runs up to four **passes** until nothing is left. One pass:
   - drains script microtasks and finished resource loads,
   - rescans for new script components,
   - **restyles** the dirty subtrees (selector matching + cascade),
   - **reconciles behaviors** - attaches/detaches the native controllers behind `behavior:` ([events and behaviors](/concepts/events-and-behaviors/)),
   - **relayouts** if geometry is stale,
   - runs **behavior frame hooks** (the one place controls measure text),
   - **paints**: records fresh drawing commands for the damaged subtrees into the retained display list.
4. Dispatches the events that belong after a frame: `transition*`/`animation*`, `scroll`.

More than one pass happens when the first pass leaves work behind - a component that builds its DOM when attached, a container query that changed. Four passes is the hard cap for this settling loop. It does not bound time spent inside a handler or an endlessly replenished microtask queue.

## Incremental paint and damage

Painting writes a **retained display list** of drawing commands grouped by element. When the geometry is stable, the engine can replace the commands for a dirty subtree and report a **damage rectangle** for the host to redraw. A layout change or a full paint request can require rebuilding the whole list.

## Animations and timers

A transition or `@keyframes` animation applies its current values during a frame. The host chooses when to wake according to the work due.

- Continuous animation uses a 16 ms timer in the default build. With the optional `vsync` feature, native windows follow the display clock by default. See [frame pacing](/guides/frame-pacing/) for the timer and uncapped modes.
- A stepped animation can sleep until its next change. `Document::next_timer_in()` reports the earliest deadline for timers, sleeping animation steps and animated image frames.
- A focused text field can wake the host for a caret blink even when the rest of the page is idle.

## Rules for code that runs in a frame

If you write behaviors or host code that runs inside a frame, these rules keep you safe (app-level JS and Rust closures almost never hit them, but they explain engine behavior you'll observe):

- **During a turn, only mark.** Handlers set flags or post work; they never restyle or lay out themselves.
- **A frame hook's DOM changes land in the next pass** of the same pump - they are not lost, they are deferred by design.
- **Listeners of frame-end events** (transition, animation, scroll) run after the frame; their changes wait for the next pump.
- **Never hold a borrow of the document across a script call or posted closure.** The engine follows this internally; host code must too.

## Why you care

- **Batch your mutations.** Ten `textContent` updates in one handler cost one frame. There is no need to debounce DOM writes yourself.
- **Cheap changes stay cheap.** A color change is a repaint; a geometry change is a layout. Choosing which CSS property to animate is choosing which pipeline stage runs.
- **"My change didn't appear"** almost always means "no frame ran yet" - in a windowed app the host pumps for you, so this reduces to "did the mutation actually mark anything?" (a misspelled selector is the classic cause).
