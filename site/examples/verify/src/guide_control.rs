use rwg::dom::NodeId;
use rwg::events::{Event, EventKind, EventType};
use rwg::{Behavior, BehaviorCtx, Document};

#[derive(Default)]
struct PressCounter {
    count: u32,
}

impl Behavior for PressCounter {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click)
    }

    fn on_event(
        &mut self,
        node: NodeId,
        _: &mut Event,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if ctx.dom().is_disabled(node) {
            return;
        }
        self.count = self.count.saturating_add(1);
        ctx.set_attribute(node, "data-count", &self.count.to_string());
        let text = format!("Presses: {}", self.count);
        ctx.post(move |document| {
            if let Some(status) = document.query("#status") {
                document.set_text(status, &text);
            }
        });
    }
}

pub fn install(document: &mut Document) {
    document.register_behavior("press-counter", |_| PressCounter::default());
}
