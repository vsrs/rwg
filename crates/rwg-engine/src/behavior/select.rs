//! The `select` behavior: `<select>` value, keys and the popup request.

use super::*;
use rwg_value::names::ident;

/// One `<option>` as the `select` behavior and its popup see it: the value
/// that ends up in the `<select>`'s `value` attribute, and the text shown
/// (in the closed box when selected, and as a row in the popup list).
#[derive(Clone, Debug, PartialEq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

/// A `<select>` asking the host to show its dropdown list (ADR-0057) - set by
/// the `select` behavior on click / an activating key, taken once per pump by
/// a host that doesn't show views in windows of their own. Deliberately just
/// data: `rwg-engine` never touches a window or creates a popup itself
/// (ADR-0008 keeps the engine platform-agnostic) - the host shows the list
/// its own way and hands the outcome back through
/// [`crate::Document::resolve_select_popup`]. A host with window views
/// (ADR-0188), `rwg-win` among them, gets the dropdown as a view instead:
/// [`crate::ViewRequest::Picker`] (ADR-0222).
#[derive(Clone, Debug)]
pub struct PendingSelectPopup {
    /// the `<select>` element that asked for its popup
    pub anchor: NodeId,
    pub options: Vec<SelectOption>,
    /// Index into `options` matching the value, or None for an unmatched value.
    pub selected: Option<usize>,
}

/// Direct/grouped options of `select`, in document order, plus which one
/// currently matches `select`'s `value` attribute. A value with no matching
/// option (author edited `<option>`s after the fact without updating
/// `value`) resolves to `None`, same as a real `<select>`.
pub(crate) fn gather_options(dom: &Dom, select: NodeId) -> (Vec<SelectOption>, Option<usize>) {
    let options: Vec<SelectOption> = dom
        .select_options(select)
        .map(|c| {
            let text = dom.text_content(c);
            let label = dom
                .get_attribute(c, ident::LABEL)
                .filter(|s| !s.is_empty())
                .unwrap_or(text.trim())
                .to_owned();
            let value = dom
                .get_attribute(c, ident::VALUE)
                .unwrap_or(text.trim())
                .to_owned();
            SelectOption { value, label }
        })
        .collect();
    let selected = dom
        .get_attribute(select, ident::VALUE)
        .and_then(|v| options.iter().position(|o| o.value == v));
    (options, selected)
}

/// `<select>` - a closed, CSS-styleable box (UA sheet) showing the selected
/// option's label plus a native dropdown-arrow glyph (`paint`, since CSS has
/// no chevron primitive). With window views it builds a generated list and
/// asks the host to show it (ADR-0222, ADR-0291); legacy hosts receive a
/// data request ([`PendingSelectPopup`]).
///
/// `<option>` children carry no visual behavior of their own -
/// [`rwg_layout`]'s replaced-element handling already excludes them from
/// normal child layout, so they never render inline under the closed box;
/// this behavior reads them directly off the DOM ([`gather_options`]) on
/// demand. An open picker retains a row/original mapping and closes when
/// the original choices change, rather than choosing by an obsolete index.
#[derive(Default)]
pub(crate) struct Select {
    /// a right-to-left select's label width, measured each frame: the
    /// label is set against the right (ADR-0202); `None` in a
    /// left-to-right one, which measures nothing
    label_w: Option<f32>,
    /// the virtual part `arrow` (ADR-0256), when a rule sizes it
    /// (`select arrow { width: 16px }`): a box of its own - background,
    /// border, radius - at the inline end, its `color` the glyph's and
    /// `arrow-shape: chevron | updown` the glyph; `None` draws the bare
    /// chevron in the select's colour
    arrow: Option<Rc<rwg_css::ComputedStyle>>,
}
impl Select {
    fn pick_later(row: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let instance = ctx.d.picker.as_ref().unwrap().instance;
        ctx.post(move |doc| {
            if doc.is_popup_instance(instance.root, instance.serial) {
                doc.pick_from_picker_row(row);
            }
        });
    }
    /// `<option selected>` (last one wins, matching the HTML spec for a
    /// single-select) picks the initial value; otherwise the first option,
    /// same as a real `<select>`. No-op once `value` is already set - a
    /// re-attach (e.g. toggling `behavior:` off and back on) must not stomp
    /// an in-progress choice.
    fn init_value(node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        if ctx.dom().get_attribute(node, ident::VALUE).is_some() {
            return;
        }
        let dom = ctx.dom();
        let mut chosen: Option<String> = None;
        for c in dom.select_options(node) {
            let Some(el) = dom.node(c).as_element() else {
                continue;
            };
            if el.name != ident::OPTION {
                continue;
            }
            let value = dom.option_value(c).into_owned();
            if chosen.is_none() {
                chosen = Some(value.clone());
            }
            if el.attr(ident::SELECTED).is_some() {
                chosen = Some(value);
            }
        }
        if let Some(v) = chosen {
            ctx.set_attribute(node, ident::VALUE, &v);
        }
    }
    /// An event while the `<select>`'s dropdown is open (ADR-0222).
    fn on_picker_event(event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if ctx.d.picker.as_ref().is_some_and(|p| p.invalid) {
            ctx.d.close_picker();
            return;
        }
        let target = event.target;
        match event.kind() {
            Some(EventKind::Click) => match ctx.d.picker_row_at(target) {
                Some(row) => {
                    Self::pick_later(row, ctx);
                }
                // the box itself, as a native one: it closes
                None => ctx.d.close_picker(),
            },
            Some(EventKind::MouseMove) => {
                // only a real move: a window shown, scrolled or repainted
                // under a still pointer reports one too, and it mustn't
                // take the current row back from the keyboard
                let pos = event.mouse().map(|m| m.pos);
                let Some(p) = ctx.d.picker.as_mut() else {
                    return;
                };
                if pos == p.pointer {
                    return;
                }
                p.pointer = pos;
                let row = ctx
                    .d
                    .picker_row_at(target)
                    .filter(|&r| !ctx.dom().is_disabled(r));
                ctx.d.set_picker_row(row);
            }
            Some(EventKind::Blur) => ctx.d.close_picker(),
            Some(EventKind::KeyDown) => {
                let Some(k) = event.key() else { return };
                let named = k.key.named();
                let alt = k.mods.alt;
                let rows = ctx.d.picker_rows().len();
                let cur = ctx.d.picker_current();
                // Pointer opening has no highlight. The first navigation key
                // still starts from the selected value (ADR-0290).
                let start = cur.or_else(|| ctx.d.picker.as_ref()?.selected);
                // a page of rows for Page Up / Down
                const PAGE: usize = 8;
                let to = match named {
                    Some(NamedKey::ArrowDown) if !alt => {
                        Some((start.map_or(0, |c| (c + 1).min(rows - 1)), true))
                    }
                    Some(NamedKey::ArrowUp) if !alt => {
                        Some((start.map_or(0, |c| c.saturating_sub(1)), false))
                    }
                    Some(NamedKey::Home) => Some((0, true)),
                    Some(NamedKey::End) => Some((rows - 1, false)),
                    Some(NamedKey::PageDown) => {
                        Some((start.map_or(0, |c| (c + PAGE).min(rows - 1)), true))
                    }
                    Some(NamedKey::PageUp) => {
                        Some((start.map_or(0, |c| c.saturating_sub(PAGE)), false))
                    }
                    _ => None,
                };
                if let Some((i, forward)) = to {
                    event.prevent_default();
                    if let Some(row) = ctx
                        .d
                        .set_picker_current(i, forward)
                        .or_else(|| ctx.d.set_picker_current(i, !forward))
                    {
                        ctx.post(move |doc| doc.scroll_into_view_as(row, Some(false)));
                    }
                    return;
                }
                let space = k.key.ch() == Some(' ');
                match named {
                    Some(NamedKey::Enter) => {
                        event.prevent_default();
                        if let Some(i) = cur {
                            Self::pick_later(ctx.d.picker_rows()[i].row, ctx);
                        } else {
                            ctx.d.close_picker();
                        }
                    }
                    _ if space => {
                        event.prevent_default();
                        if let Some(i) = cur {
                            Self::pick_later(ctx.d.picker_rows()[i].row, ctx);
                        }
                    }
                    // Esc closes the list, not the dialog it's in
                    Some(NamedKey::Escape | NamedKey::F4) => {
                        event.prevent_default();
                        event.stop_propagation();
                        ctx.d.close_picker();
                    }
                    Some(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                        event.prevent_default();
                        ctx.d.close_picker();
                    }
                    // Tab closes it and moves on, as a native list
                    Some(NamedKey::Tab) => ctx.d.close_picker(),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    /// Move the current selection by `delta` (+/-1, clamped) without opening
    /// the popup - a real `<select>`'s focused Up/Down behaviour.
    fn step(node: NodeId, delta: i32, ctx: &mut BehaviorCtx<'_>) {
        let (options, selected) = gather_options(ctx.dom(), node);
        if options.is_empty() {
            return;
        }
        let cur = selected.unwrap_or(0);
        let next = {
            let dom = ctx.dom();
            let mut originals = dom.select_options(node).enumerate();
            if delta > 0 {
                originals.find(|&(i, n)| i > cur && !dom.is_disabled(n))
            } else {
                originals
                    .take(cur)
                    .filter(|&(_, n)| !dom.is_disabled(n))
                    .last()
            }
        };
        let Some((next, _)) = next else { return };
        let value = options[next].value.clone();
        // Plain `post`, not `post_default_action`: the caller already calls
        // `event.prevent_default()` to block arrow/space's *competing*
        // default action (page scroll, `events::scroll_key_delta`) - since
        // both consumers read the same `defaultPrevented` flag
        // (`dispatch_event`'s `drain_deferred(prevented)`), gating this
        // closure on it too would mean it never runs at all.
        ctx.post(move |doc| {
            doc.set_value_fire_change(node, &value);
        });
    }
}
impl Behavior for Select {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        Self::init_value(node, ctx);
    }
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let w = ctx.style().filter(|s| s.direction.is_rtl()).map(|s| {
            let (options, selected) = gather_options(ctx.dom(), ctx.node);
            let label = selected
                .and_then(|i| options.get(i))
                .map(|o| o.label.as_str())
                .unwrap_or("");
            ctx.measure.measure(label, &s, None).w
        });
        if w != self.label_w {
            self.label_w = w;
            ctx.request_paint_subtree();
        }
        let arrow = ctx
            .virtual_style(ident::ARROW, &[])
            .filter(|s| matches!(s.width, rwg_css::values::LengthValue::Dip(_)));
        let same = match (&arrow, &self.arrow) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.arrow = arrow;
            ctx.request_paint_subtree();
        }
    }
    // `value` carries no selector any UA/author rule matches on (unlike
    // `:checked`'s state, whose match-set change is what gets checkbox/radio
    // repainted for free) -- an outside `value` write (`resolve_select_popup`,
    // script) needs an explicit incremental repaint request (ADR-0028),
    // exactly [`Edit::attribute_changed`]'s reason for existing.
    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        _old: Option<&str>,
        _new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if name == ident::VALUE {
            ctx.request_paint_subtree(node);
        }
    }
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(EventKind::Click | EventKind::KeyDown | EventKind::MouseMove | EventKind::Blur)
        )
    }
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if ctx.dom().is_disabled(node) {
            return;
        }
        // its dropdown, open as a view (ADR-0222): a row's click chooses
        // it, the pointer moves the current row, the keys navigate, and
        // losing focus closes it
        if ctx
            .d
            .picker
            .as_ref()
            .is_some_and(|p| p.instance.owner == node)
        {
            Self::on_picker_event(event, ctx);
            return;
        }
        match event.kind() {
            Some(EventKind::Click) => {
                ctx.post_default_action(move |doc| doc.request_select_popup(node))
            }
            Some(EventKind::KeyDown) => {
                let Some(k) = event.key() else { return };
                // Every key handled here (`Space`/arrows are also the
                // default page-scroll shortcuts, `events::scroll_key_delta`)
                // must call `preventDefault` - otherwise the un-prevented
                // `keydown` still runs its default action *too*, so opening
                // or navigating the dropdown also silently scrolled the page
                // out from under it. That rules out `post_default_action`
                // here (it shares that same `defaultPrevented` flag, so it
                // would then never run at all) - plain `post` instead.
                let space = k.key.ch() == Some(' ');
                match (k.key.named(), k.mods.alt) {
                    (Some(NamedKey::Enter | NamedKey::F4), _)
                    | (Some(NamedKey::ArrowDown), true) => {
                        event.prevent_default();
                        ctx.post(move |doc| doc.request_select_popup(node));
                    }
                    (None, _) if space => {
                        event.prevent_default();
                        ctx.post(move |doc| doc.request_select_popup(node));
                    }
                    (Some(NamedKey::ArrowDown), false) => {
                        event.prevent_default();
                        Self::step(node, 1, ctx);
                    }
                    (Some(NamedKey::ArrowUp), _) => {
                        event.prevent_default();
                        Self::step(node, -1, ctx);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let content = ctx.content_box;
        if content.w <= 0.0 || content.h <= 0.0 {
            return;
        }
        let (options, selected) = gather_options(ctx.dom, ctx.node);
        let label = selected
            .and_then(|i| options.get(i))
            .map(|o| o.label.as_str())
            .unwrap_or("");
        let cs = ctx.style;
        let part = self.arrow.as_deref().and_then(|s| {
            let rwg_css::values::LengthValue::Dip(w) = s.width else {
                return None;
            };
            let h = match s.height {
                rwg_css::values::LengthValue::Dip(h) => h,
                _ => w,
            };
            Some((s, w, h))
        });
        let arrow_w = match part {
            Some((_, w, _)) => w,
            None => (content.h * 0.5).clamp(6.0, 12.0),
        };
        let gap = 6.0;
        let text_area_w = (content.w - arrow_w - gap).max(0.0);
        // a right-to-left select has its arrow on the left and its label
        // against the right (ADR-0202)
        let rtl = cs.direction.is_rtl();
        let area_x = if rtl {
            content.x + arrow_w + gap
        } else {
            content.x
        };
        let text_x = match self.label_w {
            Some(w) if rtl => content.right() - w.min(text_area_w),
            _ => area_x,
        };
        if !label.is_empty() && text_area_w > 0.0 {
            ctx.canvas.push_clip_rect(
                Rect::new(area_x, content.y, text_area_w, content.h),
                rwg_gfx::Corners::uniform(0.0),
            );
            let mut run = rwg_paint::text_run(cs, label, None, 0);
            run.color = cs.color;
            let y = content.y + (content.h - cs.line_height_px()) * 0.5;
            ctx.canvas.draw_text(rwg_geom::Point::new(text_x, y), &run);
            ctx.canvas.pop_clip();
        }
        // dropdown chevron -- a native glyph CSS can't express, same
        // rationale as the checkbox mark (ADR-0056).
        let ax = if rtl {
            content.x
        } else {
            content.x + content.w - arrow_w
        };
        // the styled part: its box, then its glyph in it (ADR-0256)
        if let Some((s, w, h)) = part {
            let r = Rect::new(ax, content.y + (content.h - h) / 2.0, w, h);
            let radius = s.corner_radii(r.w, r.h).tl.min(r.w / 2.0).min(r.h / 2.0);
            let corners = rwg_gfx::Corners::uniform(radius);
            if s.background_color.a > 0 {
                ctx.canvas.fill_round_rect(r, corners, s.background_color);
            }
            let spec = rwg_paint::border_spec(s);
            if !spec.is_empty() {
                ctx.canvas.stroke_border(r, corners, &spec);
            }
            let updown = s
                .raw()
                .iter()
                .any(|(k, v)| k == "arrow-shape" && v.trim().eq_ignore_ascii_case("updown"));
            paint_arrow(ctx.canvas, r, updown, s.color);
            return;
        }
        let ay = content.y + (content.h - arrow_w * 0.5) / 2.0;
        let t = (arrow_w * 0.16).max(1.0);
        let mid = rwg_geom::Point::new(ax + arrow_w / 2.0, ay + arrow_w * 0.5);
        stroke(ctx.canvas, rwg_geom::Point::new(ax, ay), mid, t, cs.color);
        stroke(
            ctx.canvas,
            rwg_geom::Point::new(ax + arrow_w, ay),
            mid,
            t,
            cs.color,
        );
    }
}

/// The `arrow` part's glyph in `r`: a chevron down, or the pop-up
/// button's pair - up over down (`updown`).
fn paint_arrow(canvas: &mut dyn rwg_gfx::Canvas, r: Rect, updown: bool, color: rwg_value::Color) {
    let c = r.center();
    let half = (r.w.min(r.h) * 0.22).max(2.0);
    let t = (r.w.min(r.h) * 0.11).max(1.0);
    let chevron = |canvas: &mut dyn rwg_gfx::Canvas, tip_y: f32, dy: f32| {
        let tip = rwg_geom::Point::new(c.x, tip_y);
        stroke(
            canvas,
            rwg_geom::Point::new(c.x - half, tip_y - dy),
            tip,
            t,
            color,
        );
        stroke(
            canvas,
            rwg_geom::Point::new(c.x + half, tip_y - dy),
            tip,
            t,
            color,
        );
    };
    if updown {
        // their tips a little apart, about the middle
        let dy = half * 0.75;
        let gap = half * 0.35;
        chevron(canvas, c.y - gap - dy, -dy);
        chevron(canvas, c.y + gap + dy, dy);
    } else {
        let dy = half * 0.6;
        chevron(canvas, c.y + dy / 2.0, dy);
    }
}

// ---------------------------------------------------------------------------
// Script components (ADR-0032)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Code, Document};
    use std::cell::RefCell;

    #[test]
    fn select_defaults_value_to_the_selected_or_first_option() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<select id=a><option value=x>X</option><option value=y selected>Y</option></select>\
             <select id=b><option value=p>P</option><option value=q>Q</option></select>",
        );
        d.pump(&mut crate::CrudeText);
        let (a, b) = (d.query("#a").unwrap(), d.query("#b").unwrap());
        assert_eq!(d.dom().get_attribute(a, "value"), Some("y"));
        assert_eq!(d.dom().get_attribute(b, "value"), Some("p"));
    }

    #[test]
    fn select_click_requests_a_popup_with_the_gathered_options() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<select id=a><option value=x>X</option><option value=y selected>Y</option></select>",
        );
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        assert!(d.take_pending_select_popup().is_none());
        d.dispatch_dom_event(a, EventKind::Click);
        let req = d
            .take_pending_select_popup()
            .expect("click opens the popup");
        assert_eq!(req.anchor, a);
        assert_eq!(
            req.options,
            vec![
                crate::SelectOption {
                    value: "x".into(),
                    label: "X".into()
                },
                crate::SelectOption {
                    value: "y".into(),
                    label: "Y".into()
                },
            ]
        );
        assert_eq!(req.selected, Some(1));
        // consumed -- a second take sees nothing until another request
        assert!(d.take_pending_select_popup().is_none());
    }

    #[test]
    fn select_disabled_never_requests_a_popup() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<select id=a disabled><option value=x>X</option></select>");
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        d.dispatch_dom_event(a, EventKind::Click);
        assert!(d.take_pending_select_popup().is_none());
    }

    #[test]
    fn select_arrow_keys_cycle_without_opening_the_popup_and_fire_change() {
        use crate::events::Modifiers;
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html(
            "<select id=a><option value=x>X</option><option value=y>Y</option>\
             <option value=z>Z</option></select>",
        );
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        let events = Rc::new(RefCell::new(Vec::new()));
        let e1 = events.clone();
        d.on(a, EventKind::Input, move |_, _| {
            e1.borrow_mut().push("input".to_string())
        });
        let e2 = events.clone();
        d.on(a, EventKind::Change, move |_, _| {
            e2.borrow_mut().push("change".to_string())
        });

        d.key_down(
            NamedKey::ArrowDown,
            Code::ArrowDown,
            Modifiers::default(),
            false,
        );
        assert_eq!(
            d.dom().get_attribute(a, "value"),
            Some("x"),
            "not focused: no-op"
        );

        d.set_focus(Some(a), true);
        d.key_down(
            NamedKey::ArrowDown,
            Code::ArrowDown,
            Modifiers::default(),
            false,
        );
        assert_eq!(d.dom().get_attribute(a, "value"), Some("y"));
        assert!(
            d.take_pending_select_popup().is_none(),
            "arrow keys never open the popup"
        );
        d.key_down(
            NamedKey::ArrowUp,
            Code::ArrowUp,
            Modifiers::default(),
            false,
        );
        assert_eq!(d.dom().get_attribute(a, "value"), Some("x"));
        // clamps at the ends rather than wrapping
        d.key_down(
            NamedKey::ArrowUp,
            Code::ArrowUp,
            Modifiers::default(),
            false,
        );
        assert_eq!(d.dom().get_attribute(a, "value"), Some("x"));
        assert_eq!(*events.borrow(), vec!["input", "change", "input", "change"]);
    }

    #[test]
    fn select_keys_do_not_also_scroll_the_page() {
        // Regression guard: `ArrowUp`/`ArrowDown`/`Space` are also the
        // default page-scroll shortcuts (`events::scroll_key_delta`) --
        // Select's keydown handling must call `preventDefault` or an
        // un-prevented `keydown` runs that default action *too*, silently
        // scrolling the page out from under the dropdown it just
        // opened/navigated.
        use crate::events::Modifiers;
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 100.0));
        d.load_html(
            "<select id=a><option value=x>X</option><option value=y>Y</option></select>\
             <div style='height:2000px'></div>",
        );
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        d.set_focus(Some(a), true);

        let scroll = |d: &Document| d.scroll_offset(d.document());
        assert_eq!(scroll(&d), rwg_geom::Point::ZERO);
        d.key_down(
            NamedKey::ArrowDown,
            Code::ArrowDown,
            Modifiers::default(),
            false,
        );
        assert_eq!(
            scroll(&d),
            rwg_geom::Point::ZERO,
            "ArrowDown must not scroll the page"
        );
        d.key_down(
            NamedKey::ArrowUp,
            Code::ArrowUp,
            Modifiers::default(),
            false,
        );
        assert_eq!(
            scroll(&d),
            rwg_geom::Point::ZERO,
            "ArrowUp must not scroll the page"
        );
        d.key_down(' ', Code::Space, Modifiers::default(), false);
        assert_eq!(
            scroll(&d),
            rwg_geom::Point::ZERO,
            "Space must not scroll the page"
        );
        assert!(
            d.take_pending_select_popup().is_some(),
            "Space still opens the popup"
        );
    }

    #[test]
    fn select_enter_and_f4_request_a_popup() {
        use crate::events::Modifiers;
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<select id=a><option value=x>X</option><option value=y>Y</option></select>");
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        d.set_focus(Some(a), true);
        d.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
        assert!(d.take_pending_select_popup().is_some());
        d.key_down(NamedKey::F4, Code::F4, Modifiers::default(), false);
        assert!(d.take_pending_select_popup().is_some());
    }

    /// ADR-0222: with window views the dropdown is a view - `<rwg-picker>`
    /// with a copy of each option, the host asked for a window; the keys
    /// move the current row past a disabled one and Enter chooses it; Esc
    /// closes without a choice; a click on a row in its window chooses it;
    /// losing focus closes it.
    #[test]
    fn with_window_views_the_dropdown_is_a_picker_view() {
        use crate::ViewRequest;
        use crate::events::{Modifiers, MouseButton};
        let m = Modifiers::default();
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(300.0, 300.0));
        d.set_window_views(true);
        d.load_html(
            "<select id=s><option>a</option><option value=bv>b</option>\
             <option disabled>c</option><option>d</option></select><input id=i>",
        );
        d.pump(&mut crate::CrudeText);
        let s = d.query("#s").unwrap();
        let log = std::rc::Rc::new(RefCell::new(Vec::<&str>::new()));
        for ev in [EventKind::Input, EventKind::Change] {
            let l = log.clone();
            d.on(s, ev, move |_, e| {
                l.borrow_mut().push(if e.is(EventKind::Input) {
                    "input"
                } else {
                    "change"
                })
            });
        }
        d.set_focus(Some(s), true);
        let key = |d: &mut Document, k: NamedKey, c: Code| {
            d.key_down(k, c, m, false);
            d.pump(&mut crate::CrudeText);
        };
        let current = |d: &Document| {
            let (_, root) = d.select_picker().unwrap();
            d.dom()
                .children(root)
                .position(|r| d.dom().has_state(r, rwg_dom::State::custom("kbd-hover")))
        };

        key(&mut d, NamedKey::Enter, Code::Enter);
        let (sel, root) = d.select_picker().expect("open");
        let serial = d.inner.borrow().picker.as_ref().unwrap().instance.serial;
        assert_eq!(sel, s);
        assert_eq!(d.dom().parent(root), Some(s), "inside the select");
        assert_eq!(
            d.take_view_requests(),
            [ViewRequest::Picker {
                root,
                anchor: s,
                serial
            }]
        );
        assert!(d.take_pending_select_popup().is_none(), "no data request");
        let rows: Vec<NodeId> = d.dom().children(root).collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(d.dom().get_attribute(rows[1], "value"), Some("bv"));
        assert!(d.dom().has_state(rows[0], StateKind::Checked));
        assert_eq!(current(&d), Some(0));

        key(&mut d, NamedKey::ArrowDown, Code::ArrowDown);
        assert_eq!(current(&d), Some(1));
        key(&mut d, NamedKey::ArrowDown, Code::ArrowDown);
        assert_eq!(current(&d), Some(3), "past the disabled row");
        key(&mut d, NamedKey::Enter, Code::Enter);
        assert_eq!(d.dom().get_attribute(s, "value"), Some("d"));
        assert_eq!(*log.borrow(), ["input", "change"]);
        assert!(d.select_picker().is_none(), "closed");
        assert!(d.dom().get(root).is_none(), "its element gone");
        assert_eq!(
            d.take_view_requests(),
            [ViewRequest::PopupClose { root, serial }]
        );

        log.borrow_mut().clear();
        key(&mut d, NamedKey::Enter, Code::Enter);
        key(&mut d, NamedKey::ArrowUp, Code::ArrowUp);
        key(&mut d, NamedKey::Escape, Code::Escape);
        assert!(d.select_picker().is_none());
        assert_eq!(d.dom().get_attribute(s, "value"), Some("d"), "no choice");
        assert!(log.borrow().is_empty());

        // a click on a row in the dropdown's window
        key(&mut d, NamedKey::Enter, Code::Enter);
        let (_, root) = d.select_picker().unwrap();
        d.set_view_size(root, rwg_geom::Size::new(120.0, 100.0));
        d.pump(&mut crate::CrudeText);
        let b = d.dom().children(root).nth(1).unwrap();
        let r = d.box_of(b).unwrap();
        let p = rwg_geom::Point::new(r.x + 5.0, r.y + r.h / 2.0);
        d.set_pointer_view(Some(root));
        d.pointer_moved(p, m, 0);
        d.pointer_down(p, MouseButton::Left, m);
        d.pointer_up(p, MouseButton::Left, m);
        d.pump(&mut crate::CrudeText);
        assert_eq!(d.dom().get_attribute(s, "value"), Some("bv"));
        assert!(d.select_picker().is_none());
        assert_eq!(d.focused(), Some(s), "the select keeps the focus");

        // a move that isn't one (a still pointer under a repainted window)
        // leaves the keyboard's row alone; a real one takes it
        key(&mut d, NamedKey::Enter, Code::Enter);
        let (_, root) = d.select_picker().unwrap();
        d.set_view_size(root, rwg_geom::Size::new(120.0, 200.0));
        d.pump(&mut crate::CrudeText);
        let rows: Vec<NodeId> = d.dom().children(root).collect();
        let at = |row: NodeId| {
            let r = d.box_of(row).unwrap();
            rwg_geom::Point::new(r.x + 5.0, r.y + r.h / 2.0)
        };
        let (pa, pb) = (at(rows[0]), at(rows[1]));
        d.set_pointer_view(Some(root));
        d.pointer_moved(pb, m, 0);
        assert_eq!(current(&d), Some(1));
        key(&mut d, NamedKey::ArrowDown, Code::ArrowDown);
        assert_eq!(current(&d), Some(3));
        d.pointer_moved(pb, m, 0);
        assert_eq!(current(&d), Some(3), "the pointer didn't move");
        d.pointer_moved(pa, m, 0);
        assert_eq!(current(&d), Some(0), "it did");
        key(&mut d, NamedKey::Escape, Code::Escape);

        // losing focus closes it
        key(&mut d, NamedKey::Enter, Code::Enter);
        assert!(d.select_picker().is_some());
        let i = d.query("#i").unwrap();
        d.set_focus(Some(i), true);
        d.pump(&mut crate::CrudeText);
        assert!(d.select_picker().is_none());
    }

    #[test]
    fn resolve_select_popup_applies_the_choice_and_fires_input_then_change() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
        d.load_html("<select id=a><option value=x>X</option><option value=y>Y</option></select>");
        d.pump(&mut crate::CrudeText);
        let a = d.query("#a").unwrap();
        let req = crate::PendingSelectPopup {
            anchor: a,
            options: vec![
                crate::SelectOption {
                    value: "x".into(),
                    label: "X".into(),
                },
                crate::SelectOption {
                    value: "y".into(),
                    label: "Y".into(),
                },
            ],
            selected: Some(0),
        };
        let events = Rc::new(RefCell::new(Vec::new()));
        let e1 = events.clone();
        d.on(a, EventKind::Input, move |_, _| {
            e1.borrow_mut().push("input".to_string())
        });
        let e2 = events.clone();
        d.on(a, EventKind::Change, move |_, _| {
            e2.borrow_mut().push("change".to_string())
        });

        // dismissal (Escape / click-outside): no change at all
        assert!(!d.resolve_select_popup(&req, None));
        assert!(events.borrow().is_empty());

        assert!(d.resolve_select_popup(&req, Some(1)));
        assert_eq!(d.dom().get_attribute(a, "value"), Some("y"));
        assert_eq!(*events.borrow(), vec!["input", "change"]);

        // picking the value that's already selected fires nothing
        events.borrow_mut().clear();
        assert!(!d.resolve_select_popup(&req, Some(1)));
        assert!(events.borrow().is_empty());
    }

    /// The page's CSS reaches the dropdown's rows: they inherit the
    /// select's font, and page rules for `select option` and the current
    /// row apply (ADR-0222).
    #[test]
    fn the_page_styles_the_dropdown() {
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(300.0, 300.0));
        d.set_window_views(true);
        d.load_html(
            "<style>select { font-size: 21px }\
             select option { padding-left: 17px }\
             rwg-picker option:kbd-hover { background-color: rgb(1, 2, 3) }</style>\
             <select id=s><option>a</option><option>b</option></select>",
        );
        d.pump(&mut crate::CrudeText);
        let s = d.query("#s").unwrap();
        d.set_focus(Some(s), true);
        d.key_down(NamedKey::Enter, Code::Enter, Default::default(), false);
        d.pump(&mut crate::CrudeText);
        let (_, root) = d.select_picker().expect("open");
        let rows: Vec<NodeId> = d.dom().children(root).collect();
        let (a, b) = (
            d.computed_style(rows[0]).unwrap(),
            d.computed_style(rows[1]).unwrap(),
        );
        assert_eq!(a.font_size, 21.0, "inherited from the select");
        assert_eq!(b.padding.left, rwg_css::values::LengthValue::Dip(17.0));
        let c = a.background_color;
        assert_eq!((c.r, c.g, c.b), (1, 2, 3), "the current row");
        assert_ne!(b.background_color, a.background_color);
    }

    /// The dropdown's other keys (ADR-0222): Home / End / Page Up / Page
    /// Down past disabled rows, Space picks, F4 / Alt+Down / Tab close
    /// without a choice, a click on the box closes, and Enter with no
    /// current row (a value no option has) closes.
    #[test]
    fn the_dropdowns_keys() {
        use crate::events::{Modifiers, MouseButton};
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(300.0, 300.0));
        d.set_window_views(true);
        let rows: String = (0..20)
            .map(|i| {
                let dis = if i == 0 || i == 19 { " disabled" } else { "" };
                format!("<option{dis}>r{i}</option>")
            })
            .collect();
        d.load_html(&format!("<select id=s value=r5>{rows}</select>"));
        d.pump(&mut crate::CrudeText);
        let s = d.query("#s").unwrap();
        d.set_focus(Some(s), true);
        let key = |d: &mut Document, k: NamedKey, c: Code, mods: Modifiers| {
            d.key_down(k, c, mods, false);
            d.pump(&mut crate::CrudeText);
        };
        let plain = Modifiers::default();
        let current = |d: &Document| {
            let (_, root) = d.select_picker()?;
            d.dom()
                .children(root)
                .position(|r| d.dom().has_state(r, rwg_dom::State::custom("kbd-hover")))
        };
        let value = |d: &Document| d.dom().get_attribute(s, "value").map(str::to_string);

        key(&mut d, NamedKey::Enter, Code::Enter, plain);
        assert_eq!(current(&d), Some(5));
        key(&mut d, NamedKey::Home, Code::Home, plain);
        assert_eq!(current(&d), Some(1), "past the disabled first row");
        key(&mut d, NamedKey::PageDown, Code::PageDown, plain);
        assert_eq!(current(&d), Some(9));
        key(&mut d, NamedKey::PageUp, Code::PageUp, plain);
        assert_eq!(current(&d), Some(1));
        key(&mut d, NamedKey::End, Code::End, plain);
        assert_eq!(current(&d), Some(18), "back from the disabled last row");
        key(&mut d, NamedKey::PageDown, Code::PageDown, plain);
        assert_eq!(current(&d), Some(18));
        let space = crate::Key::Character(" ".into());
        d.key_down(space.clone(), Code::Space, plain, false);
        d.pump(&mut crate::CrudeText);
        assert!(d.select_picker().is_none(), "Space picks");
        assert_eq!(value(&d).as_deref(), Some("r18"));

        let alt = Modifiers { alt: true, ..plain };
        for (k, c, mods) in [
            (NamedKey::F4, Code::F4, plain),
            (NamedKey::ArrowDown, Code::ArrowDown, alt),
            (NamedKey::Tab, Code::Tab, plain),
        ] {
            d.set_focus(Some(s), true);
            key(&mut d, NamedKey::Enter, Code::Enter, plain);
            assert!(d.select_picker().is_some());
            key(&mut d, NamedKey::ArrowUp, Code::ArrowUp, plain);
            key(&mut d, k, c, mods);
            assert!(d.select_picker().is_none(), "{k:?} closes");
            assert_eq!(value(&d).as_deref(), Some("r18"), "{k:?}: no choice");
        }

        // a click on the box closes it
        d.set_focus(Some(s), true);
        key(&mut d, NamedKey::Enter, Code::Enter, plain);
        let b = d.box_of(s).unwrap();
        let p = rwg_geom::Point::new(b.x + 3.0, b.y + 3.0);
        d.set_pointer_view(None);
        d.pointer_down(p, MouseButton::Left, plain);
        d.pointer_up(p, MouseButton::Left, plain);
        d.pump(&mut crate::CrudeText);
        assert!(d.select_picker().is_none(), "the box closes it");

        // a click on a disabled row is no choice: the list stays open
        d.set_focus(Some(s), true);
        key(&mut d, NamedKey::Enter, Code::Enter, plain);
        let (_, root) = d.select_picker().unwrap();
        assert_eq!(d.view_of(root), Some(root));
        d.set_view_size(root, rwg_geom::Size::new(120.0, 2000.0));
        d.pump(&mut crate::CrudeText);
        let first = d.dom().children(root).next().unwrap();
        assert_eq!(d.view_of(first), Some(root));
        let r = d.box_of(first).unwrap();
        let p = rwg_geom::Point::new(r.x + 5.0, r.y + r.h / 2.0);
        d.set_pointer_view(Some(root));
        assert_eq!(d.pointer_view(), Some(root));
        d.pointer_moved(p, plain, 0);
        d.pointer_down(p, MouseButton::Left, plain);
        d.pointer_up(p, MouseButton::Left, plain);
        d.pump(&mut crate::CrudeText);
        assert!(d.select_picker().is_some(), "still open");
        assert_eq!(value(&d).as_deref(), Some("r18"));
        key(&mut d, NamedKey::Escape, Code::Escape, plain);
        assert_eq!(d.pointer_view(), None, "the view's gone, so is its pointer");

        // a value no option has: no current row, Enter just closes
        d.set_attribute(s, "value", "none");
        d.pump(&mut crate::CrudeText);
        d.set_focus(Some(s), true);
        key(&mut d, NamedKey::Enter, Code::Enter, plain);
        assert_eq!(current(&d), None);
        key(&mut d, NamedKey::Enter, Code::Enter, plain);
        assert!(d.select_picker().is_none());
        assert_eq!(value(&d).as_deref(), Some("none"));
    }

    /// A `<select>` is as wide as its widest option's label, measured, plus
    /// its arrow (ADR-0224): wide letters fit, which counting characters
    /// missed. Each label is measured once, not on every layout.
    #[test]
    fn a_select_fits_its_widest_label() {
        use rwg_layout::{FontMetricsProvider, Shaped, TextMeasure, TextShaper};
        /// Crude text, but a letter past ASCII is a whole em wide; counts
        /// the labels it measures.
        struct Wide(usize);
        impl FontMetricsProvider for Wide {
            fn font_metrics(&mut self, s: &rwg_css::ComputedStyle) -> rwg_layout::FontMetrics {
                crate::CrudeText.font_metrics(s)
            }
        }
        impl TextShaper for Wide {
            fn shape(&mut self, t: &str, s: &rwg_css::ComputedStyle) -> Shaped {
                crate::CrudeText.shape(t, s)
            }
        }
        impl TextMeasure for Wide {
            fn measure(
                &mut self,
                t: &str,
                s: &rwg_css::ComputedStyle,
                avail: Option<f32>,
            ) -> rwg_geom::Size {
                let mut size = crate::CrudeText.measure(t, s, avail);
                let wide = t.chars().filter(|c| !c.is_ascii()).count() as f32;
                size.w += wide * s.font_size * 0.5;
                size
            }
            fn label_width(&mut self, t: &str, s: &rwg_css::ComputedStyle) -> f32 {
                self.0 += 1;
                self.measure(t, s, None).w
            }
        }
        let mut d = Document::new();
        d.set_viewport(rwg_geom::Size::new(600.0, 300.0));
        d.load_html(
            "<style>select { font-size: 20px; padding: 0; border: 0 }</style>\
             <select id=s><option>abcdefgh</option>\
             <option>\u{05D0}\u{05D1}\u{05D2}\u{05D3}\u{05D4}\u{05D5}</option></select>",
        );
        let mut m = Wide(0);
        d.pump(&mut m);
        let s = d.query("#s").unwrap();
        // the Hebrew label is the wider, though it has fewer letters
        let cs = d.computed_style(s).unwrap();
        let hebrew = Wide(0).measure(
            "\u{05D0}\u{05D1}\u{05D2}\u{05D3}\u{05D4}\u{05D5}",
            &cs,
            None,
        );
        let latin = Wide(0).measure("abcdefgh", &cs, None);
        assert!(hebrew.w > latin.w);
        // its label, a 6px gap, the arrow (12px at this height), a px of
        // slack
        let w = d.box_of(s).unwrap().w;
        assert_eq!(w, (hebrew.w + 6.0 + 12.0 + 1.0).ceil());
        assert_eq!(m.0, 2, "each label measured");
        d.set_viewport(rwg_geom::Size::new(500.0, 300.0));
        d.pump(&mut m);
        assert_eq!(m.0, 2, "remembered on the next layout");
    }
}
