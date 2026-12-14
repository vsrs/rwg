//! Native-caption foreground fills and maximize/restore geometry (ADR-0294/0295).
use rwg::dom::StateKind;
use rwg::{Behavior, Color};
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};

struct CaptionAction(bool);
impl Behavior for CaptionAction {
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let hovered = ctx.dom().has_state(ctx.node, StateKind::Hover);
        if self.0 != hovered {
            self.0 = hovered;
            ctx.request_paint_subtree();
        }
    }
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        if self.0 {
            ctx.canvas
                .fill_rect(ctx.content_box, Color::rgba(0, 0, 0, 48));
        }
    }
}

fn main() {
    rwg::register_behavior("caption-action", |_| CaptionAction(false));
    rwg::Window::builder()
        .size(800.0, 500.0)
        .html(include_str!("controls.html"))
        .open();
    if let Err(error) = rwg::run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
