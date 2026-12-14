---
title: Debugging
description: Finding problems in an rwg app - the diagnostics sink, engine trace switches, and what to check first.
---

rwg's diagnostics are designed to be read, not stepped through. This page is the field guide.

## The diagnostics sink

Everything the engine and your scripts want to say goes to one channel: the document's **diagnostics sink**. The default prints to stderr; route it into your app's logging with `rwg::set_diagnostics(sink)` ([host services](/concepts/documents-and-host/)).

What lands there, by source:

| Source | Content |
|---|---|
| `script.console` | `console.log` / `warn` / `error` from pages |
| `css.parser` | a dropped selector, an unsupported nested at-rule |
| `css.cascade` | `var()` with no value and no fallback (declaration dropped) |
| `css.functions` | a host-registered CSS function's error |
| `engine.*` | engine warnings: `engine.title` (a title that can't be shown), `engine.pump` (a pump that hit its pass limit), `engine.window` (a native window failure), `host.material` (an unknown material name) |
| component reports | `rwg: component X render() threw`, handler wiring, `attributeChanged` |

**Silent by design:** an invalid value for a known property, an unknown property, an unknown pseudo-class. When a rule "does nothing", check spelling first - the engine drops it quietly.

**Keep a terminal open during development.** Windows PowerShell 5.1 redirection commonly writes UTF-16; newer PowerShell versions use different defaults. For a text log with an explicit encoding, use `... 2>&1 | Out-File -Encoding utf8 log.txt`.

## Engine trace switches

Set these environment variables before starting the application. The trace switches check for presence, so even `0` enables them. Unset the variable to turn tracing off.

| Variable | Crate | What it traces |
|---|---|---|
| `RWG_WIN_DEBUG` | `rwg-win` | per-frame: incremental vs full pump with restyle/layout/paint timings; every D2D frame's draw commands, clip, and damage |
| `RWG_TRACE_HOVER` | `rwg-engine` | hit-testing and the `:hover` chain: `hit(...)`, `pointer_moved`, `hover_transition`, `apply_hover` |
| `RWG_MAC_DEBUG` | `rwg-mac` | Frame damage, rendering time and opacity layers on stderr. |
| `RWG_MAC_DUMP` | `rwg-mac` | Set this to a writable PNG file path. Each window writes to the same file on subsequent frames, replacing the previous image. |

Use them when the question is "what did the engine *do*", not "what did my code do": a hover that doesn't apply, a repaint that covers the wrong rect, a frame that restyles the world.

## Script and component problems

- An unhandled page-script error is reported to diagnostics with its message; the document keeps running.
- Rendering is not transactional: a thrown `render()` or patch can leave earlier DOM/state changes in place. `Document::component_failures()` reports failed mounts, while `unresolved_tags()` lists tags waiting for a class. Local `componentUpdate()` failures are logged; parent-input/render failures propagate to the enclosing patch caller. See [component failures](/script/components/lifecycle/#failed-updates).
- Exposed-function errors (`Err(msg)` from `rwg::expose`) arrive in JS as an `Error` with that message - catch it or it lands in the diagnostics.

## Layout and style questions

- `Document::box_of(node)` / `viewport_rect_of(node)` - where the engine actually put a box.
- `Document::computed_style(node)` / `computed_value(node, "color")` - what the cascade produced.
- `Document::display_list()` - the drawing commands, when paint is the suspect.
