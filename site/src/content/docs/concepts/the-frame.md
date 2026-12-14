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

A frame never walks the whole tree looking for work; dirty nodes are tracked in a list. Restyling a `:hover` color change touches one subtree and repaints one rectangle.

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

Painting writes into a **retained display list**: a flat list of drawing commands, bracketed per element. A frame that updates only one element **splices** that element's commands in place instead of repainting the page. The pump reports a **damage rectangle**; the window host invalidates just that region, and the rendering backend clips to it.

The result: hovering a button repaints the button, not the window.

## Animations and timers

Animations are first-class citizens of the frame pipeline, not a side channel. A running transition or `@keyframes` animation lays its current values over the element's style during the frame, and only elements whose next change is **due** cost any work. The host sleeps precisely:

- while something is animating, it wakes every 16 ms for a frame;
- otherwise it sets one wake-up for the next scheduled change (a timer, an animation's next step);
- a focused text field gets its own caret-blink timer.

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
