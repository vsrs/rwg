//! A script component bound by tag (ADR-0035): forwards its lifecycle
//! to the script engine.

use super::*;

/// A resolved `class X extends Element` bound to an unknown tag. Attached like
/// any other behavior; the JS side (`new Class(node)`, `attached()`, identity
/// in `__els`) runs deferred, on the live [`Document`](crate::Document), since
/// the script engine lives there and not on `DocInner`.
pub(crate) struct ScriptComponent {
    key: ComponentKey,
}

impl ScriptComponent {
    pub(crate) fn new(key: ComponentKey) -> Self {
        ScriptComponent { key }
    }
}

impl Behavior for ScriptComponent {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let key = self.key.clone();
        ctx.post(move |doc| doc.component_lifecycle(&key, node, ComponentPhase::Attached));
    }
    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        // Whole-page teardown delivers all JS instances in one bridge call,
        // before arbitrary deferred native callbacks can replace the page.
        if ctx.d.lifecycle.teardown_started {
            return;
        }
        let key = self.key.clone();
        ctx.post(move |doc| doc.component_lifecycle(&key, node, ComponentPhase::Detached));
    }
    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        // `inst.attributeChanged(name, old, new)` - deferred, the script engine
        // lives on `Document`.
        let (name, old, new) = (
            name.to_owned(),
            old.map(str::to_owned),
            new.map(str::to_owned),
        );
        ctx.post(move |doc| {
            doc.component_attr_changed(node, &name, old.as_deref(), new.as_deref())
        });
    }
}
