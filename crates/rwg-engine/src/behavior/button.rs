//! The `button` behavior: Enter / Space activate a focused button.

use super::*;

/// `<button>` - a real `<button>` has no dedicated click logic of its own
/// (an author's own `click` listener, or a `<form>` submit, is the whole
/// point); what it needs from a *behavior* is purely keyboard parity with a
/// native one: focus it and press Enter **or** Space to activate it exactly
/// as a mouse click would, with Space additionally never falling through to
/// `Document::key_down`'s page-scroll fallback the way an un-prevented Space
/// keydown otherwise would on any focused element. `<input type=submit>` /
/// `type=button` aren't real `<button>`s here - those are still bare `edit`-
/// less `<input>`s with no click behavior of their own attached today.
pub(crate) struct Button;
impl Behavior for Button {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::KeyDown)
    }
    /// A button `<input>` has no content: its label is painted here,
    /// centred (ADR-0189). A `<button>` paints its own children.
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let Some(label) = rwg_layout::input_button_label(ctx.dom, ctx.node) else {
            return;
        };
        let content = ctx.content_box;
        if label.is_empty() || content.w <= 0.0 || content.h <= 0.0 {
            return;
        }
        let cs = ctx.style;
        let run = rwg_paint::text_run(cs, &label, Some(content.w), 1);
        let y = content.y + (content.h - cs.line_height_px()) * 0.5;
        ctx.canvas
            .draw_text(rwg_geom::Point::new(content.x, y), &run);
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let is_enter = event.key().is_some_and(|k| k.key.is(NamedKey::Enter));
        if !is_enter && !is_space_key(event) {
            return;
        }
        // a focused button disabled since (its own attribute, a fieldset, a
        // disabled scope: ADR-0134) isn't pressed
        if ctx.dom().is_disabled(node) {
            return;
        }
        // `ctx.post`, not `ctx.post_default_action` - same reason as
        // `Checkbox`/`Radio`'s own keydown branch: `prevent_default()` here
        // also has to suppress `Document::key_down`'s page-scroll fallback
        // for Space, and reusing that same `default_prevented` flag to also
        // gate this default action would skip it too.
        event.prevent_default();
        ctx.post(move |doc| {
            doc.dispatch_event(
                Event::new(EventKind::Click, node).with_data(EventData::Mouse(MouseData {
                    pos: Point::ZERO,
                    button: MouseButton::Left,
                    buttons: 0,
                    mods: Modifiers::default(),
                    detail: 0,
                })),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Code, Document};
    use std::cell::RefCell;

    #[test]
    fn enter_or_space_activates_a_focused_button() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<button id=b>go</button><div style='height:800px'></div>");
        d.pump(&mut crate::CrudeText);
        let b = d.query("#b").unwrap();
        assert_eq!(d.behaviors_of(b), vec!["button"]);
        let clicks = Rc::new(RefCell::new(0u32));
        let c = clicks.clone();
        d.on(b, EventKind::Click, move |_, _| *c.borrow_mut() += 1);
        d.set_focus(Some(b), true);

        d.key_down(
            NamedKey::Enter,
            Code::Enter,
            crate::events::Modifiers::default(),
            false,
        );
        assert_eq!(*clicks.borrow(), 1);
        d.key_down(' ', Code::Space, crate::events::Modifiers::default(), false);
        assert_eq!(
            *clicks.borrow(),
            2,
            "Space activates a button too, unlike a checkbox"
        );
        assert_eq!(
            d.scroll_offset(d.document()).y,
            0.0,
            "Space on a focused button must not also scroll the page"
        );

        // a listener that prevents default on `click` doesn't stop the
        // keydown's own default (the button already activated) but is
        // otherwise an ordinary cancelable click -- not asserted further
        // here; covered by the generic click-dispatch tests instead.
        d.key_down('a', Code::KeyA, crate::events::Modifiers::default(), false);
        assert_eq!(*clicks.borrow(), 2, "an unrelated key does nothing");
    }
}
