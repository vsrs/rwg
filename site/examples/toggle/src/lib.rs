use rwg::dom::{NodeId, State, StateKind};
use rwg::events::{Event, EventKind, EventType, NamedKey};
use rwg::gfx::Corners;
use rwg::{Behavior, BehaviorCtx, Document, Rect, Value};
use rwg_engine::behavior::BehaviorPaintCtx;

pub const PAGE: &str = concat!(
    "<title>rwg - Rust and JavaScript toggle switches</title><style>",
    include_str!("switch.css"),
    "</style>",
    include_str!("page.html"),
    "<script>",
    include_str!("switch-component.js"),
    "\n",
    include_str!("switch.js"),
    "</script>"
);

/// Apply a real state change before notifying observers. Application code may
/// update a disabled switch; disabled only blocks user interaction.
pub fn set_checked(
    document: &mut Document,
    node: NodeId,
    on: bool,
    notify: bool,
) -> bool {
    if document.dom().get(node).is_none() {
        return false;
    }
    let changed = document.dom().has_state(node, StateKind::Checked) != on;
    document.set_state(node, StateKind::Checked, on);
    document.set_attribute(
        node,
        "aria-checked",
        if on { "true" } else { "false" },
    );
    if changed && notify {
        document.dispatch_dom_event(node, EventKind::Input);
        document.dispatch_dom_event(node, EventKind::Change);
    }
    changed
}

struct ToggleSwitch;

fn queue_toggle(node: NodeId, ctx: &mut BehaviorCtx<'_>) {
    // Leave the behavior borrow before committing and notifying observers.
    ctx.post(move |document| {
        if document.dom().get(node).is_some()
            && !document.dom().is_disabled(node)
        {
            let on = !document.dom().has_state(node, StateKind::Checked);
            set_checked(document, node, on, true);
        }
    });
}

impl Behavior for ToggleSwitch {
    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.set_state(node, State::custom("key-pressed"), false);
    }
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        if !ctx
            .dom()
            .has_state(node, State::custom("switch-initialized"))
        {
            let checked = ctx.dom().get_attribute(node, "checked").is_some();
            ctx.set_state(node, StateKind::Checked, checked);
            ctx.set_state(node, State::custom("switch-initialized"), true);
        }
        let checked = ctx.dom().has_state(node, StateKind::Checked);
        ctx.set_state(node, State::custom("key-pressed"), false);
        ctx.set_attribute(node, "role", "switch");
        ctx.set_attribute(
            node,
            "aria-checked",
            if checked { "true" } else { "false" },
        );
    }

    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::Click
                    | EventKind::KeyDown
                    | EventKind::KeyUp
                    | EventKind::Blur
                    | EventKind::MouseDown
            )
        )
    }

    fn on_event(
        &mut self,
        node: NodeId,
        event: &mut Event,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if matches!(event.kind(), Some(EventKind::Blur | EventKind::MouseDown))
        {
            ctx.set_state(node, State::custom("key-pressed"), false);
            return;
        }
        if ctx.dom().is_disabled(node) {
            ctx.set_state(node, State::custom("key-pressed"), false);
            return;
        }
        if event.is(EventKind::Click) {
            queue_toggle(node, ctx);
            return;
        }
        let Some(key) = event.key() else { return };
        if key.mods.ctrl || key.mods.alt || key.mods.meta {
            if event.is(EventKind::KeyUp) {
                ctx.set_state(node, State::custom("key-pressed"), false);
            }
            return;
        }
        let repeat = key.repeat;
        let named = key.key.named();
        if key.key.ch() == Some(' ') {
            event.prevent_default(); // Space must not scroll the page.
            if event.is(EventKind::KeyDown) {
                if !repeat {
                    ctx.set_state(node, State::custom("key-pressed"), true);
                }
            } else if ctx.dom().has_state(node, State::custom("key-pressed")) {
                ctx.set_state(node, State::custom("key-pressed"), false);
                queue_toggle(node, ctx);
            }
        } else if event.is(EventKind::KeyDown)
            && matches!(named, Some(NamedKey::ArrowLeft | NamedKey::ArrowRight))
        {
            let on = named == Some(NamedKey::ArrowRight);
            event.prevent_default();
            ctx.set_state(node, State::custom("key-pressed"), false);
            ctx.post(move |document| {
                if document.dom().get(node).is_some()
                    && !document.dom().is_disabled(node)
                {
                    set_checked(document, node, on, true);
                }
            });
        } else if named == Some(NamedKey::Escape) {
            ctx.set_state(node, State::custom("key-pressed"), false);
        }
    }

    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        _: Option<&str>,
        _: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if name == "disabled" {
            ctx.set_state(node, State::custom("key-pressed"), false);
        }
    }

    // `el.getChecked()` / `el.setChecked(on, notify)` in JavaScript.
    fn script_methods(&self) -> &'static [&'static str] {
        &["getChecked", "setChecked"]
    }

    fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        Some(Ok(match (method, args) {
            ("getChecked", []) => {
                Value::Bool(ctx.dom().has_state(node, StateKind::Checked))
            }
            ("setChecked", [Value::Bool(on), Value::Bool(notify)]) => {
                let on = *on;
                let notify = *notify;
                let changed =
                    ctx.dom().has_state(node, StateKind::Checked) != on;
                ctx.set_state(node, StateKind::Checked, on);
                ctx.set_attribute(
                    node,
                    "aria-checked",
                    if on { "true" } else { "false" },
                );
                if changed && notify {
                    ctx.post(move |document| {
                        if document.dom().get(node).is_some() {
                            document.dispatch_dom_event(node, EventKind::Input);
                            document
                                .dispatch_dom_event(node, EventKind::Change);
                        }
                    });
                }
                Value::Bool(changed)
            }
            ("getChecked" | "setChecked", _) => {
                return Some(Err(format!("{method}: unexpected arguments")));
            }
            _ => return None,
        }))
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        // Shared CSS animates padding-left; layout supplies the animated box.
        // Native and DOM thumbs therefore follow exactly the same geometry.
        let size = ctx.content_box.h.min(ctx.content_box.w).max(0.0);
        let thumb = Rect::new(ctx.content_box.x, ctx.content_box.y, size, size);
        ctx.canvas.fill_round_rect(
            thumb,
            Corners::uniform(size / 2.0),
            ctx.style.color,
        );
    }
}

pub fn install(document: &mut Document) {
    // Seed initial state before the first style pass, so mounting an On switch
    // does not look like a user-triggered Off -> On transition.
    for node in document.query_all(".native-switch") {
        if !document
            .dom()
            .has_state(node, State::custom("switch-initialized"))
        {
            let on = document.dom().get_attribute(node, "checked").is_some();
            set_checked(document, node, on, false);
            document.set_state(node, State::custom("switch-initialized"), true);
        }
    }
    document.register_behavior("toggle-switch", |_| ToggleSwitch);
    document.on_window(EventKind::Deactivate, |ctx, _| {
        let nodes: Vec<_> = ctx
            .dom()
            .descendants_iter(ctx.dom().document())
            .filter(|&node| {
                ctx.dom()
                    .get_attribute(node, "class")
                    .is_some_and(|classes| {
                        classes
                            .split_whitespace()
                            .any(|class| class == "native-switch")
                    })
            })
            .collect();
        for node in nodes {
            ctx.set_state(node, State::custom("key-pressed"), false);
        }
    });
}
