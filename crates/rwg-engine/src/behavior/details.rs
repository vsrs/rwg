//! The `details` behavior: a `<details>` opens and closes from its summary
//! (ADR-0264).

use super::*;
use rwg_value::names::ident;

/// `<details>` (ADR-0264). A click on its summary - not on interactive
/// content inside the summary, which owns its own clicks - toggles `open`,
/// unless a listener prevents it; Enter or Space on the focused summary
/// clicks it. Any change of `open` (a click, a script, the attribute) lays
/// the page out again - a closed one's content has no boxes
/// (`Dom::box_children`) - and fires a `toggle` at the element, which
/// doesn't bubble. In script, `el.open` reads and sets it.
pub(crate) struct Details;

/// `open` came or went: lay out again and tell the page.
fn toggled(node: NodeId, ctx: &mut BehaviorCtx<'_>) {
    // the content's boxes come or go: not a style change
    ctx.d.needs_layout = true;
    ctx.post(move |doc| {
        doc.dispatch_event(
            Event::new(EventKind::Toggle, node)
                .no_bubble()
                .not_cancelable(),
        );
    });
}

impl Behavior for Details {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click) || ty.is(EventKind::KeyDown)
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let dom = ctx.dom();
        let Some(summary) = dom.details_summary(node) else {
            return;
        };
        if event.is(EventKind::KeyDown) {
            let enter = event.key().is_some_and(|k| k.key.is(NamedKey::Enter));
            if event.target != summary || !(enter || is_space_key(event)) {
                return;
            }
            // `post`, not `post_default_action`: preventing the keydown
            // keeps Space from scrolling the page, and must not stop the click
            event.prevent_default();
            ctx.post(move |doc| {
                doc.dispatch_event(Event::new(EventKind::Click, summary));
            });
            return;
        }
        // from the click's target up to the summary: interactive content
        // inside it owns the click; outside the summary, nothing toggles
        let mut n = Some(event.target);
        loop {
            match n {
                Some(x) if x == summary => break,
                Some(x) if x == node => return,
                Some(x) if crate::events::is_interactive(dom, x) => return,
                Some(x) => n = dom.parent(x),
                None => return,
            }
        }
        ctx.post_default_action(move |doc| {
            let open = doc.dom().get_attribute(node, ident::OPEN).is_some();
            if open {
                doc.remove_attribute(node, ident::OPEN);
            } else {
                doc.set_attribute(node, ident::OPEN, "");
            }
        });
    }

    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if name == ident::OPEN && old.is_some() != new.is_some() {
            toggled(node, ctx);
        }
    }

    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[ScriptProperty::read_write(ident::OPEN)];
        PROPS
    }

    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        (name == ident::OPEN)
            .then(|| Value::Bool(ctx.dom().get_attribute(node, ident::OPEN).is_some()))
    }

    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        if name != ident::OPEN {
            return None;
        }
        // this behavior is out of the element's list while a property is
        // set, so `attribute_changed` doesn't hear its own change
        let open = truthy(value);
        if open != ctx.dom().get_attribute(node, ident::OPEN).is_some() {
            if open {
                ctx.set_attribute(node, ident::OPEN, "");
            } else {
                ctx.remove_attribute(node, ident::OPEN);
            }
            toggled(node, ctx);
        }
        Some(Ok(()))
    }
}
