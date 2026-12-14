use rwg::{Behavior, Color, Document};
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};

#[derive(Default)]
struct Swatch {
    fill: Color,
}

impl Behavior for Swatch {
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        if let Some(style) = ctx.virtual_style("swatch", &[])
            && style.background_color != self.fill
        {
            self.fill = style.background_color;
            ctx.request_paint_subtree();
        }
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        ctx.canvas.fill_rect(ctx.content_box, self.fill);
    }
}

pub fn install(document: &mut Document) {
    document.register_behavior("native-swatch", |_| Swatch::default());
}
