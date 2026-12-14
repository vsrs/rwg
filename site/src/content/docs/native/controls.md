---
title: Custom behaviors
description: Writing your own native controls - the Behavior trait, frame hooks, paint, script methods and properties, and registering.
---

A behavior is a native (Rust) controller attached to an element - the mechanism behind every built-in control ([events and behaviors](/concepts/events-and-behaviors/)). When HTML+JS components aren't enough - a custom editor, a virtualized viewer, a control that paints its own content - you write a behavior. This page is the authoring reference.

## The trait

All methods have defaults; implement what your control needs.

```rust
pub trait Behavior: 'static {
    // lifecycle
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>);
    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>);

    // events (bubble path, before the element's user listeners)
    fn wants_event(&self, ty: &EventType) -> bool;          // cheap pre-filter
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>);

    // change notification
    fn attribute_changed(&mut self, node: NodeId, name: &str,
                         old: Option<&str>, new: Option<&str>, ctx: &mut BehaviorCtx<'_>);
    fn style_changed(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>);

    // the frame
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>);  // after layout; the one place to measure text
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>);         // draw the control's own content

    // script surface
    fn invoke(&mut self, node: NodeId, method: &str, args: &[Value],
              ctx: &mut BehaviorCtx<'_>) -> Option<Result<Value, String>>;
    fn script_methods(&self) -> &'static [&'static str];
    fn script_properties(&self) -> &'static [ScriptProperty];
    fn get_property(&mut self, node: NodeId, name: &str, ctx: &mut BehaviorCtx<'_>) -> Option<Value>;
    fn set_property(&mut self, node: NodeId, name: &str, value: &Value,
                    ctx: &mut BehaviorCtx<'_>) -> Option<Result<(), String>>;

    // extras
    fn tooltip_at(&self, node: NodeId, p: Point) -> Option<TooltipHit>;
    fn describe(&self, node: NodeId) -> Option<Describe>;    // accessibility
}
```

The essentials:

- **`on_event`** sees the element's events before user listeners. Mutate through `ctx`; use `ctx.post(...)` for anything that re-enters dispatch (firing `input`/`change`, calling a `Document` method), and `ctx.post_default_action(...)` for an action `preventDefault()` should cancel.
- **`on_frame`** runs after layout in each pump pass, for every element with a behavior - the one place a control can measure text (`ctx.measure`) and compute internal geometry (caret, lines, scrollbars). A pump with several passes can call it more than once. `ctx.request_frame()` asks for more work (a drag held past an edge); DOM changes a hook makes belong to the next pass ([the frame](/concepts/the-frame/#rules-for-code-that-runs-in-a-frame)).
- **`paint`** is pure: replay what `on_frame` cached, into the element's span of the retained display list (`ctx` gives the `Canvas`, the content box, and `caret_on` for the blink phase).
- **`invoke` / `script_methods` / `script_properties`** are the script surface: `el.invoke("method", ...args)` reaches `invoke` directly; names in `script_methods()` also become `el.method(...args)`; `script_properties()` declares `el.name` getters/setters ([the JS side](/script/dom-api/#element)).

## Registering

```rust
// app-wide, by name; bind with `behavior: toggle-switch` in CSS
rwg::register_behavior("toggle-switch", |node| ToggleSwitch::new(node));

// or straight onto a selector - no `behavior:` property needed
rwg::attach_behavior("my-toggle", |node| ToggleSwitch::new(node));
```

`register_behavior` is app-wide and late-safe: live documents reconcile on their next frame. `attach_behavior` binds the factory to every element matching the selector. A document's own registrations (`Document::register_behavior`) win over the host's for that document.

## BehaviorCtx, in short

What a behavior may do to the document while it runs: `set_attribute` / `remove_attribute` / `set_state`, `request_paint_subtree`, `post(f)` (runs after the turn), `post_default_action(f)` (skipped when the event was `preventDefault()`ed), and read-only DOM access. The frame context adds `measure`, `now()`, `request_frame()`; the paint context adds the canvas and clip.

## Virtual parts

A control's internal pieces (a check box's indicator, a textarea's line numbers) aren't DOM - they're [virtual parts](/native/virtual-parts/), styled as descendant selectors (`my-toggle indicator { ... }`). A behavior reads a part's computed style with `ctx.virtual_style(tag, classes)` (e.g. `virtual_style("indicator", &[])`), so authors style parts with ordinary CSS and the behavior paints them accordingly. The [CSS selector reference](/css/selectors/#virtual-parts) lists the built-in parts.

## The reference example

`rwg-logview` is a complete third-party behavior: a virtualized log viewer with its own paint, virtual parts (`gutter`, `run.<class>`), selection, and a script surface. [Log view](/native/log-view/) walks through it.
