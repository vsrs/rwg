use rwg::{Behavior, Color};
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};

#[derive(Default)]
pub struct Swatch {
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

pub fn install() {
    rwg::register_behavior("native-swatch", |_| Swatch::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg::{Document, Size};

    const HTML: &str = include_str!("../examples/virtual_parts.html");

    #[test]
    fn virtual_style_changes_without_creating_a_dom_child() {
        install();
        let mut document = Document::new();
        document.set_viewport(Size::new(320.0, 180.0));
        document.load_html(HTML);
        document.pump(&mut rwg::CrudeText);

        let sample = document.query("#sample").unwrap();
        assert_eq!(
            document
                .virtual_style(sample, "swatch", &[])
                .unwrap()
                .background_color,
            Color::rgb(37, 99, 235)
        );
        assert!(document.query("#sample swatch").is_none());

        document.set_attribute(sample, "class", "swatch warning");
        document.pump(&mut rwg::CrudeText);
        assert_eq!(
            document
                .virtual_style(sample, "swatch", &[])
                .unwrap()
                .background_color,
            Color::rgb(165, 76, 0)
        );
    }
}
