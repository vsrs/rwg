//! The `radio` behavior: `<input type=radio>` and `<button type=radio>`,
//! one checked per group (ADR-0072).

use super::*;
use rwg_value::names::ident;

/// The dot of a checked radio inside box `b`.
fn radio_dot(canvas: &mut dyn Canvas, b: Rect, color: rwg_value::Color) {
    let r = b.w.min(b.h) * 0.22;
    let cx = b.x + b.w / 2.0;
    let cy = b.y + b.h / 2.0;
    let dot = Rect::new(cx - r, cy - r, r * 2.0, r * 2.0);
    canvas.fill_round_rect(dot, rwg_gfx::Corners::uniform(r), color);
}

/// `<input type=radio>` - a `click` selects it (and clears the rest of its
/// `name` group, in [`Document::set_checked`](crate::Document::set_checked)).
/// Paints its own centre dot when `:checked` (ADR-0056) - same rationale as
/// [`Checkbox`]'s mark: CSS has no way to express it, the UA sheet only
/// shapes/fills the outer circle.
#[derive(Default)]
pub(crate) struct Radio {
    indicator: Indicator,
}
impl Behavior for Radio {
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.indicator.refresh(ctx);
    }
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        if ctx.dom().get_attribute(node, ident::CHECKED).is_some() {
            ctx.set_state(node, StateKind::Checked, true);
        }
    }
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click) || ty.is(EventKind::KeyDown)
    }
    // `el.checked` (ADR-0056, ADR-0166): set from script without `input` /
    // `change`, the rest of the group cleared
    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[ScriptProperty::read_write(ident::CHECKED)];
        PROPS
    }
    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        (name == ident::CHECKED).then(|| Value::Bool(ctx.dom().has_state(node, StateKind::Checked)))
    }
    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        (name == ident::CHECKED).then(|| {
            ctx.d.check(node, truthy(value));
            Ok(())
        })
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        // disabled, itself or by a `<fieldset disabled>`: inert (ADR-0118)
        if ctx.dom().is_disabled(node) {
            return;
        }
        // Same rationale as `Checkbox::on_event`'s keydown branch (`ctx.post`
        // rather than `ctx.post_default_action`, since `prevent_default()`
        // here also has to suppress the page-scroll fallback): Space
        // selects a real radio button, never Enter.
        if event.is(EventKind::Click) && click_is_nested_interactive(ctx.dom(), node, event) {
            return;
        }
        if event.is(EventKind::KeyDown) {
            if !is_space_key(event) {
                return;
            }
            event.prevent_default();
            ctx.post(move |doc| {
                doc.set_checked(node, true);
            });
            return;
        }
        ctx.post_default_action(move |doc| {
            doc.set_checked(node, true);
        });
    }
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let checked = ctx.dom.has_state(ctx.node, StateKind::Checked);
        if let Some((inner, color)) = self.indicator.paint_box(ctx.canvas) {
            if checked {
                radio_dot(ctx.canvas, inner, color);
            }
            return;
        }
        if checked {
            radio_dot(ctx.canvas, ctx.content_box, ctx.style.color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Code, Document};

    #[test]
    fn space_key_selects_a_focused_radio_and_suppresses_the_page_scroll() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<input id=x type=radio name=g style='width:20px;height:20px'>\
             <input id=y type=radio name=g style='width:20px;height:20px'>\
             <div style='height:800px'></div>",
        );
        d.pump(&mut crate::CrudeText);
        let (x, y) = (d.query("#x").unwrap(), d.query("#y").unwrap());
        d.set_focus(Some(y), true);

        d.key_down(' ', Code::Space, crate::events::Modifiers::default(), false);
        assert!(d.dom().has_state(y, StateKind::Checked));
        assert!(
            !d.dom().has_state(x, StateKind::Checked),
            "the group stays exclusive"
        );
        assert_eq!(d.scroll_offset(d.document()).y, 0.0);
    }

    #[test]
    fn radio_group_stays_exclusive_via_behavior() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<input id=x type=radio name=g style='width:20px;height:20px'>\
             <input id=y type=radio name=g style='width:20px;height:20px'>",
        );
        d.pump(&mut crate::CrudeText);
        let (x, y) = (d.query("#x").unwrap(), d.query("#y").unwrap());
        assert_eq!(d.behaviors_of(x), vec!["radio"]);
        d.dispatch_dom_event(x, EventKind::Click);
        assert!(d.dom().has_state(x, StateKind::Checked));
        d.dispatch_dom_event(y, EventKind::Click);
        assert!(d.dom().has_state(y, StateKind::Checked));
        assert!(!d.dom().has_state(x, StateKind::Checked));
    }
}
