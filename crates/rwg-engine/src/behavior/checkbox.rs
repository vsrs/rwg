//! The `checkbox` behavior: `<input type=checkbox>` and the container
//! form `<button type=checkbox>` with its `indicator` part (ADR-0056,
//! ADR-0072).

use super::*;
use rwg_value::names::ident;

/// `<input type=checkbox>` - a `click` toggles `:checked` (always clearing
/// `:indeterminate`, matching real HTML - a user interaction always resolves
/// the tri-state ambiguity) and fires `input` + `change`. Migrated off the
/// hard-coded `default_click_action` in [`crate::events`]; the toggle is
/// `post`ed so `set_checked` can dispatch.
///
/// Paints its own checkmark / indeterminate dash natively (ADR-0056): the UA
/// sheet only gives the box itself (border/background/`:checked` fill) -
/// CSS has no way to express the mark's shape. `:indeterminate` wins over
/// `:checked` visually if both are set (matches the real HTML/CSS
/// convention: they're independent flags, but a mid-state dash is what a
/// user expects to see regardless of the underlying `checked` value).
#[derive(Default)]
pub(crate) struct Checkbox {
    indicator: Indicator,
}
impl Behavior for Checkbox {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        // Real HTML has no `indeterminate` *content* attribute (DOM/IDL
        // property only) - this is an rwg-specific convenience so static
        // HTML (no `script` feature) can still author a mid-state checkbox.
        // `checked` mirrors the real HTML boolean-attribute-as-initial-value
        // convention other checkbox-like widgets already follow.
        if ctx.dom().get_attribute(node, ident::CHECKED).is_some() {
            ctx.set_state(node, StateKind::Checked, true);
        }
        if ctx
            .dom()
            .get_attribute(node, ident::INDETERMINATE)
            .is_some()
        {
            ctx.set_state(node, StateKind::Indeterminate, true);
        }
    }
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click) || ty.is(EventKind::KeyDown)
    }
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.indicator.refresh(ctx);
    }
    // `el.checked` / `el.indeterminate` (ADR-0056, ADR-0166): set from
    // script without `input` / `change`, as in browsers
    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[
            ScriptProperty::read_write(ident::CHECKED),
            ScriptProperty::read_write(ident::INDETERMINATE),
        ];
        PROPS
    }
    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        let state = match name {
            ident::CHECKED => StateKind::Checked,
            ident::INDETERMINATE => StateKind::Indeterminate,
            _ => return None,
        };
        Some(Value::Bool(ctx.dom().has_state(node, state)))
    }
    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        match name {
            ident::CHECKED => {
                ctx.d.check(node, truthy(value));
            }
            ident::INDETERMINATE => ctx.set_state(node, StateKind::Indeterminate, truthy(value)),
            _ => return None,
        }
        Some(Ok(()))
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        // disabled, itself or by a `<fieldset disabled>`: inert (ADR-0118)
        if ctx.dom().is_disabled(node) {
            return;
        }
        let target = !ctx.dom().has_state(node, StateKind::Checked);
        if event.is(EventKind::Click) && click_is_nested_interactive(ctx.dom(), node, event) {
            return;
        }
        if event.is(EventKind::KeyDown) {
            // A real checkbox activates on Space, never Enter (Enter inside
            // a `<form>` submits it instead).
            if !is_space_key(event) {
                return;
            }
            // `prevent_default()` here does double duty: besides the usual
            // "an author can still cancel this" signal, it's also the only
            // way to stop `Document::key_down`'s own "nothing claimed this
            // key" scroll-key fallback from treating Space as page-down -
            // which means it fires *before* this toggle, not after. Queuing
            // the toggle through `ctx.post` (never skipped, unlike
            // `ctx.post_default_action` below) rather than reusing that same
            // now-`true` `default_prevented` flag is what keeps the two
            // concerns from cancelling each other out.
            event.prevent_default();
            ctx.post(move |doc| {
                doc.set_checked(node, target);
                doc.set_indeterminate(node, false);
            });
            return;
        }
        ctx.post_default_action(move |doc| {
            doc.set_checked(node, target);
            doc.set_indeterminate(node, false);
        });
    }
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let indeterminate = ctx.dom.has_state(ctx.node, StateKind::Indeterminate);
        let checked = ctx.dom.has_state(ctx.node, StateKind::Checked);
        if let Some((inner, color)) = self.indicator.paint_box(ctx.canvas) {
            if indeterminate || checked {
                check_mark(ctx.canvas, inner, indeterminate, color);
            }
            return;
        }
        if !indeterminate && !checked {
            return;
        }
        // the mark in the box's own `color`, as the `indicator` part's is
        // in the container form: the theme sets it white on the accent
        // fill and muted when disabled (ADR-0268)
        check_mark(ctx.canvas, ctx.content_box, indeterminate, ctx.style.color);
    }
}

/// The ok (or, `indeterminate`, a dash) inside box `b`.
fn check_mark(canvas: &mut dyn Canvas, b: Rect, indeterminate: bool, mark: rwg_value::Color) {
    let t = (b.w.min(b.h) * 0.14).max(1.0);
    if indeterminate {
        let y = b.y + b.h / 2.0;
        stroke(
            canvas,
            rwg_geom::Point::new(b.x + b.w * 0.2, y),
            rwg_geom::Point::new(b.x + b.w * 0.8, y),
            t,
            mark,
        );
    } else {
        // a short down-right leg then a long up-right leg -- ok
        let p0 = rwg_geom::Point::new(b.x + b.w * 0.20, b.y + b.h * 0.52);
        let p1 = rwg_geom::Point::new(b.x + b.w * 0.42, b.y + b.h * 0.74);
        let p2 = rwg_geom::Point::new(b.x + b.w * 0.80, b.y + b.h * 0.26);
        stroke(canvas, p0, p1, t, mark);
        stroke(canvas, p1, p2, t, mark);
    }
}

/// The indicator of a **container** checkbox / radio
/// (`<button type=checkbox>caption, any content</button>`, ADR-0072): the
/// box the mark sits in, drawn in the element's left padding, styled as the
/// virtual part `indicator` (ADR-0062) -
/// `button[type=checkbox]:checked indicator { background-color: ... }`.
/// Empty for the bare `<input>` form, which is its own box.
#[derive(Default)]
pub(crate) struct Indicator(Option<(Rect, Rc<ComputedStyle>)>);

impl Indicator {
    /// Re-resolve the part's style and place it (at the start of the
    /// inline-start padding, the right one in a right-to-left element,
    /// ADR-0202: the rest of it is the gap to the caption, ADR-0192; its
    /// middle on the middle of the capitals of the caption's first line,
    /// as the `input` form sits, ADR-0231 - centred in the padding box
    /// without a caption); repaint this
    /// frame if either changed - the element's own style may not have
    /// (`:checked` only restyles the part).
    pub(super) fn refresh(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let node = ctx.node;
        let is_input = ctx
            .dom()
            .node(node)
            .as_element()
            .is_some_and(|e| &*e.name == ident::INPUT);
        let geom = ctx.d.layout.get(node).map(|b| (b.border_box, b.border));
        let style = (!is_input)
            .then(|| ctx.virtual_style(ident::INDICATOR, &[]))
            .flatten();
        let (Some((bb, border)), Some(style)) = (geom, style) else {
            self.0 = None;
            return;
        };
        let len = |l: rwg_css::values::LengthValue| match l {
            rwg_css::values::LengthValue::Dip(v) => v,
            rwg_css::values::LengthValue::Em(v) => v * style.font_size,
            _ => 14.0,
        };
        // `width` / `height` size the content, the border goes around it -
        // the same box model as the `input` form (unless the part says
        // `box-sizing: border-box`)
        let (mut w, mut h) = (len(style.width), len(style.height));
        if style.box_sizing == rwg_css::properties::BoxSizing::ContentBox {
            let bw = rwg_paint::border_spec(&style).widths;
            w += bw.left + bw.right;
            h += bw.top + bw.bottom;
        }
        // at the inline start: the right in a right-to-left one (ADR-0202)
        let rtl = ctx.style().is_some_and(|s| s.direction.is_rtl());
        let x = if rtl {
            bb.right() - border.right - w
        } else {
            bb.x + border.left
        };
        let first_baseline = ctx.d.layout.first_baseline(&ctx.d.dom, node);
        let y = match (first_baseline, ctx.style()) {
            (Some(b), Some(own)) => {
                b - rwg_layout::checkable_baseline(&ctx.measure.font_metrics(&own)) - h / 2.0
            }
            _ => bb.y + border.top + (bb.h - border.top - border.bottom - h) / 2.0,
        };
        let rect = Rect::new(x, y, w, h);
        let changed = match &self.0 {
            Some((r, s)) => *r != rect || !Rc::ptr_eq(s, &style),
            None => true,
        };
        self.0 = Some((rect, style));
        if changed {
            ctx.request_paint_subtree();
        }
    }

    /// Paint the indicator box (background + border); returns its inner box
    /// and the mark colour (the part's `color`), or `None` in `input` form.
    pub(super) fn paint_box(&self, canvas: &mut dyn Canvas) -> Option<(Rect, rwg_value::Color)> {
        let (r, s) = self.0.as_ref()?;
        let r = *r;
        let radius = s.corner_radii(r.w, r.h).tl.min(r.w / 2.0).min(r.h / 2.0);
        let corners = rwg_gfx::Corners::uniform(radius);
        if s.background_color.a > 0 {
            canvas.fill_round_rect(r, corners, s.background_color);
        }
        let spec = rwg_paint::border_spec(s);
        if !spec.is_empty() {
            canvas.stroke_border(r, corners, &spec);
        }
        let bw = spec.widths;
        let inner = Rect::new(
            r.x + bw.left,
            r.y + bw.top,
            (r.w - bw.left - bw.right).max(0.0),
            (r.h - bw.top - bw.bottom).max(0.0),
        );
        Some((inner, s.color))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Code, Document};
    use std::cell::RefCell;

    #[test]
    fn checkbox_toggle_is_suppressed_by_prevent_default() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<input id=c type=checkbox style='width:20px;height:20px'>");
        d.pump(&mut crate::CrudeText);
        let c = d.query("#c").unwrap();
        d.on(c, EventKind::Click, |_, e| e.prevent_default());
        d.dispatch_dom_event(c, EventKind::Click);
        assert!(!d.dom().has_state(c, StateKind::Checked));
    }

    #[test]
    fn space_key_toggles_a_focused_checkbox_and_suppresses_the_page_scroll() {
        // Live bug report: a focused checkbox/radio/button didn't react to
        // Space/Enter at all, and Space fell all the way through to
        // `Document::key_down`'s own "nothing prevented it" scroll-key
        // fallback (`scroll_key_delta`), scrolling the page instead of
        // toggling the control -- exactly the real-browser-inverted
        // behavior a keyboard user would hit on every focused checkbox.
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<input id=c type=checkbox style='width:20px;height:20px'>\
             <div style='height:800px'></div>",
        );
        d.pump(&mut crate::CrudeText);
        let c = d.query("#c").unwrap();
        d.set_focus(Some(c), true);

        d.key_down(' ', Code::Space, crate::events::Modifiers::default(), false);
        assert!(
            d.dom().has_state(c, StateKind::Checked),
            "Space must toggle a focused checkbox"
        );
        assert_eq!(
            d.scroll_offset(d.document()).y,
            0.0,
            "Space on a focused checkbox must not also scroll the page"
        );

        // Enter does nothing (matches real `<input type=checkbox>`: only
        // Space activates it, Enter is a `<form>` submit key instead).
        d.key_down(
            NamedKey::Enter,
            Code::Enter,
            crate::events::Modifiers::default(),
            false,
        );
        assert!(
            d.dom().has_state(c, StateKind::Checked),
            "Enter must not toggle a checkbox"
        );

        d.key_down(' ', Code::Space, crate::events::Modifiers::default(), false);
        assert!(
            !d.dom().has_state(c, StateKind::Checked),
            "a second Space toggles it back off"
        );
    }

    #[test]
    fn checked_and_indeterminate_attributes_initialize_state_on_attach() {
        // ADR-0056: real HTML has no `indeterminate` content attribute (DOM
        // property only) -- this is an rwg-specific convenience so static
        // markup (no `script` feature) can still author a mid-state
        // checkbox. `checked` mirrors the ordinary HTML boolean-attribute
        // convention every other checkbox-like widget follows.
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<input id=a type=checkbox checked style='width:20px;height:20px'>\
             <input id=b type=checkbox indeterminate style='width:20px;height:20px'>\
             <input id=c type=checkbox style='width:20px;height:20px'>",
        );
        d.pump(&mut crate::CrudeText);
        let (a, b, c) = (
            d.query("#a").unwrap(),
            d.query("#b").unwrap(),
            d.query("#c").unwrap(),
        );
        assert!(d.dom().has_state(a, StateKind::Checked));
        assert!(d.dom().has_state(b, StateKind::Indeterminate));
        assert!(!d.dom().has_state(c, StateKind::Checked));
        assert!(!d.dom().has_state(c, StateKind::Indeterminate));
    }

    #[test]
    fn clicking_a_checkbox_always_clears_indeterminate() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<input id=c type=checkbox indeterminate style='width:20px;height:20px'>");
        d.pump(&mut crate::CrudeText);
        let c = d.query("#c").unwrap();
        assert!(d.dom().has_state(c, StateKind::Indeterminate));
        d.dispatch_dom_event(c, EventKind::Click);
        assert!(
            d.dom().has_state(c, StateKind::Checked),
            "the click still toggles :checked"
        );
        assert!(
            !d.dom().has_state(c, StateKind::Indeterminate),
            "a user click always resolves the tri-state ambiguity"
        );
    }

    #[test]
    fn set_indeterminate_fires_no_input_or_change() {
        // Unlike `set_checked`, `.indeterminate` is a display hint, not a
        // value change -- the real DOM fires nothing for it.
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<input id=c type=checkbox style='width:20px;height:20px'>");
        d.pump(&mut crate::CrudeText);
        let c = d.query("#c").unwrap();
        let fired = Rc::new(RefCell::new(false));
        let f = fired.clone();
        d.on(c, EventKind::Input, move |_, _| *f.borrow_mut() = true);
        let f = fired.clone();
        d.on(c, EventKind::Change, move |_, _| *f.borrow_mut() = true);
        assert!(d.set_indeterminate(c, true));
        assert!(d.dom().has_state(c, StateKind::Indeterminate));
        assert!(!*fired.borrow(), "indeterminate must not fire input/change");
        // setting to the same value is a no-op (returns false)
        assert!(!d.set_indeterminate(c, true));
    }

    #[test]
    fn a_state_from_markup_is_styled_after_the_first_pump() {
        // ADR-0199: the behavior sets `checked` / `indeterminate` as it
        // attaches, after that pass's restyle; the next pass restyles it
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 100.0));
        d.load_html(
            "<input type=checkbox id=a checked><input type=checkbox id=b indeterminate>             <input type=radio id=c checked><input type=checkbox id=u>",
        );
        d.pump(&mut crate::CrudeText);
        let accent = rwg_value::Color::rgb(0x0a, 0x58, 0xca);
        let bg = |d: &Document, s: &str| {
            d.computed_style(d.query(s).unwrap())
                .unwrap()
                .background_color
        };
        for s in ["#a", "#b", "#c"] {
            assert_eq!(bg(&d, s), accent, "{s}");
        }
        assert_ne!(bg(&d, "#u"), accent, "an unchecked one keeps its own");
    }
}
