//! SplitButton regions, keyboard activation and native arrow styling (ADR-0288).

use super::*;
use rwg_value::names::ident;

#[derive(Default)]
pub(crate) struct SplitButton {
    hover_arrow: bool,
    pressed_arrow: bool,
    arrow: Option<Rc<ComputedStyle>>,
    bounds: Rect,
    border: rwg_geom::Edges,
    arrow_bounds: Rect,
}

impl Behavior for SplitButton {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.d.register_popup(node);
        ctx.d.normalize_popup_items();
    }

    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        if let Some(root) = ctx
            .d
            .popups
            .as_ref()
            .and_then(|s| s.stack.iter().find(|p| p.instance.owner == node).copied())
            .filter(|p| p.instance.owner == node)
            .map(|p| p.instance.root)
        {
            ctx.d.close_popup_logical(root);
        }
    }

    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::KeyDown
                    | EventKind::MouseMove
                    | EventKind::MouseLeave
                    | EventKind::MouseDown
                    | EventKind::MouseUp
                    | EventKind::Blur
            )
        )
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if ctx.dom().is_disabled(node) {
            return;
        }
        if event.is(EventKind::KeyDown) {
            if ctx
                .d
                .popups
                .as_ref()
                .is_some_and(|s| s.stack.iter().any(|p| p.instance.owner == node))
            {
                // The open menu owns Enter/Space even while pointer opening
                // leaves DOM focus on the owner (ADR-0290).
                return;
            }
            // Opening runs after full key dispatch, in the document default
            // path, so a user can cancel it without fighting our own flag.
            super::button::Button.on_event(node, event, ctx);
            return;
        }
        let before = (self.hover_arrow, self.pressed_arrow);
        let left = event.is(EventKind::MouseLeave) || event.is(EventKind::Blur);
        if left {
            self.hover_arrow = false;
            self.pressed_arrow = false;
            ctx.set_state(node, rwg_dom::StateKind::PrimaryHover, false);
            ctx.set_state(node, rwg_dom::StateKind::PrimaryActive, false);
        } else if let Some(mouse) = event.mouse() {
            let arrow = ctx
                .d
                .split_hit(node, mouse.pos)
                .is_some_and(|(_, arrow)| arrow);
            self.hover_arrow = arrow;
            ctx.set_state(node, rwg_dom::StateKind::PrimaryHover, !arrow);
            if event.is(EventKind::MouseDown) {
                self.pressed_arrow = arrow;
                ctx.set_state(node, rwg_dom::StateKind::PrimaryActive, !arrow);
            } else if event.is(EventKind::MouseUp) {
                self.pressed_arrow = false;
                ctx.set_state(node, rwg_dom::StateKind::PrimaryActive, false);
            }
        }
        if before != (self.hover_arrow, self.pressed_arrow) {
            ctx.request_paint_subtree(node);
        }
    }

    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let Some(style) = ctx.style() else { return };
        let Some(layout) = ctx.d.layout.get(ctx.node) else {
            return;
        };
        self.bounds = layout.border_box;
        self.border = layout.border;
        let width = (style.font_size * 1.75).min(self.bounds.w).max(0.0);
        self.arrow_bounds = Rect::new(
            if style.direction.is_rtl() {
                self.bounds.x
            } else {
                self.bounds.right() - width
            },
            self.bounds.y,
            width,
            self.bounds.h,
        );
        let active = self.pressed_arrow || ctx.dom().has_state(ctx.node, StateKind::OwnsPopup);
        let classes: &[&str] = match (self.hover_arrow, active) {
            (false, false) => &[],
            (true, false) => &[ident::HOVER],
            (false, true) => &[ident::ACTIVE],
            (true, true) => &[ident::HOVER, ident::ACTIVE],
        };
        let arrow = ctx.virtual_style(ident::ARROW, classes);
        let same = match (&self.arrow, &arrow) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.arrow = arrow;
            ctx.request_paint_subtree();
        }
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let cs = self.arrow.as_deref().unwrap_or(ctx.style);
        let rect = self.arrow_bounds;
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let radii = ctx.style.corner_radii(self.bounds.w, self.bounds.h);
        let b = self.border;
        // The root already painted the shared outer border. The arrow may
        // repaint only the padding box, including its inner corner curve.
        ctx.canvas.push_clip_rect(
            self.bounds.deflate(b),
            rwg_gfx::Corners {
                tl: (radii.tl - b.top.max(b.left)).max(0.0),
                tr: (radii.tr - b.top.max(b.right)).max(0.0),
                br: (radii.br - b.bottom.max(b.right)).max(0.0),
                bl: (radii.bl - b.bottom.max(b.left)).max(0.0),
            },
        );
        if cs.background_color.a > 0 {
            ctx.canvas.fill_rect(rect, cs.background_color);
        }
        let x = if ctx.style.direction.is_rtl() {
            rect.right() - 1.0
        } else {
            rect.x
        };
        ctx.canvas.fill_rect(
            Rect::new(x, rect.y + 4.0, 1.0, (rect.h - 8.0).max(0.0)),
            cs.border_color.top,
        );
        let center = rect.center();
        let half = (ctx.style.font_size * 0.2).max(2.0);
        let top = center.y - half * 0.4;
        let tip = Point::new(center.x, top + half);
        stroke(
            ctx.canvas,
            Point::new(center.x - half, top),
            tip,
            1.4,
            cs.color,
        );
        stroke(
            ctx.canvas,
            Point::new(center.x + half, top),
            tip,
            1.4,
            cs.color,
        );
        ctx.canvas.pop_clip();
    }
}
