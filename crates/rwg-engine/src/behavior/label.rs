//! The `label` behavior: a `<label>` forwards activation to its control
//! (ADR-0071).

use super::*;

/// `<label>` (ADR-0071): HTML's activation behavior. A click on the label -
/// not on the control it labels, nor on other interactive content inside
/// it, which handle their own clicks - focuses the labelled control and
/// clicks it (`Document::activate_label`): a checkbox toggles, a radio
/// selects, a field takes focus. A `preventDefault()` on the label's click
/// cancels that. (`:hover` / `:active` sharing lives in the engine's
/// pointer handling, `events/input.rs`.)
pub(crate) struct Label;

impl Behavior for Label {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click)
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let dom = ctx.dom();
        let Some(control) = crate::events::labeled_control(dom, node) else {
            return;
        };
        if dom.is_disabled(control) {
            return;
        }
        // from the click's target up to the label: the control itself (the
        // synthetic click we send comes back through here too), or any
        // other interactive element, owns this click
        let mut n = Some(event.target);
        while let Some(x) = n {
            if x == node {
                break;
            }
            if x == control || crate::events::is_interactive(dom, x) {
                return;
            }
            n = dom.parent(x);
        }
        ctx.post_default_action(move |doc| doc.activate_label(control));
    }
}
