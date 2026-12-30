//! Input -> synthetic events + default actions: pointer, focus, keys,
//! access keys and labels. The host calls these with raw input.

use super::*;
use rwg_value::names::ident;

// ---------------------------------------------------------------------------
// Input -> synthetic events + default actions
//
// The window (`rwg-win`) calls these with raw pointer / key input; the engine
// hit-tests, fires the standard DOM events through `dispatch_event`, and - when
// a listener did not `preventDefault()` - performs the default action (`:hover`
// / `:active` state, scroll, `click` synthesis). Each returns whether a pump is
// now needed.
// ---------------------------------------------------------------------------

/// Pointer / focus / capture state - owned directly by [`Document`](crate::Document)
/// (not inside the `Rc<RefCell<DocInner>>`), so input synthesis mutates it
/// without the engine-wide borrow and it stays unit-testable in isolation
/// (review2 P2.2). Reset on `load_html`.
#[derive(Default)]
pub struct InteractionState {
    /// element under the pointer + its element ancestors (all carry `:hover`)
    pub(crate) hover_chain: NodeChain,
    /// element with `:active` (pointer pressed on it)
    pub(crate) active: Option<NodeId>,
    /// the control a hovered `<label>` labels: it matches `:hover` too while
    /// the pointer is over its label (HTML), without being in `hover_chain`
    /// (no `mouseenter` / `mouseleave` for it) - ADR-0071
    pub(crate) hover_via_label: Option<NodeId>,
    /// likewise for `:active` while its label is pressed
    pub(crate) active_via_label: Option<NodeId>,
    /// focused element (`:focus`)
    pub(crate) focus: Option<NodeId>,
    /// focused element + element ancestors (`:focus-within`)
    pub(crate) focus_within: NodeChain,
    /// was the current focus reached by keyboard (`:focus-visible`)
    pub(crate) focus_visible: bool,
    /// the last input was a key, not a pointer press: a script's
    /// `el.focus()` then shows the ring, as in browsers (ADR-0181)
    pub(crate) keyboard_last: bool,
    /// last pointer position, document px
    pub(crate) mouse: Point,
    /// target of the most recent unreleased primary **or middle** press (for
    /// `click` / `auxclick` synthesis)
    pub(crate) press_target: Option<NodeId>,
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    pub(crate) drag_requested: bool,
    pub(crate) split_press: Option<(NodeId, bool)>,
    /// element that captured the pointer: while set, pointer events route to it
    /// regardless of what's under the cursor (`setPointerCapture`)
    pub(crate) pointer_capture: Option<NodeId>,
    /// for multi-click (`detail`) synthesis: the last primary press's target,
    /// time, position, and running click count
    pub(crate) last_press: Option<(NodeId, std::time::Instant, Point, u32)>,
    /// an IME composition is in progress: entered text is its commit
    /// (`insertCompositionText`, ADR-0091)
    pub(crate) composing: bool,
    /// the last `keydown` was cancelled by a listener - a host drops the
    /// character it produces (ADR-0083)
    pub(crate) last_key_prevented: bool,
}

/// Max gap (ms) and movement (px) between two presses for the second to count
/// as a double / triple click. ~Windows `GetDoubleClickTime` default.
const MULTICLICK_MS: u128 = 450;
const MULTICLICK_SLOP: f32 = 4.0;

impl DocInner {
    fn update_pointer_hover(&mut self, id: NodeId, on: bool) {
        let restyle = self.has_native_paint(id)
            || !self.behavior_rules.is_empty()
            || crate::host::has_behavior_rules()
            || self.stylist.may_match_hover(self.dom.cursor(id));
        self.dom.set_hover(id, on, restyle);
    }

    /// Element under `pos` (viewport coords), accounting for page scroll and
    /// the pinned title strip (ADR-0059).
    fn hit(&self, pos: Point) -> Option<NodeId> {
        if !pos.is_finite() {
            return None;
        }
        let page = self.scroll_at(self.root);
        let r = self.hit_viewport(pos);
        if crate::trace_hover() {
            let tag = r
                .and_then(|n| self.dom.get(n))
                .and_then(|n| n.as_element())
                .map(|e| e.name.to_string())
                .unwrap_or_default();
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Trace,
                "engine.hover",
                format!(
                    "hit({pos:?}) page_scroll={page:?} -> {r:?} <{tag}>  id={:?}",
                    r.and_then(|n| self.dom.get_attribute(n, ident::ID))
                ),
            ));
        }
        r
    }
}

/// The `:hover` chain for `hit`: the element itself then its element ancestors,
/// leaf-first (`[]` if `None`).
fn hover_chain_of(dom: &Dom, hit: Option<NodeId>) -> NodeChain {
    let mut v = NodeChain::new();
    if let Some(h) = hit {
        v.push(h);
        for a in dom.ancestors(h) {
            if dom.node(a).is_element() {
                v.push(a);
            }
        }
    }
    v
}

fn mouse_data(
    pos: Point,
    button: MouseButton,
    held: u8,
    mods: Modifiers,
    detail: u32,
) -> EventData {
    EventData::Mouse(MouseData {
        pos,
        button,
        buttons: held,
        mods,
        detail,
    })
}

impl crate::Document {
    /// Where a pointer event goes: the pointer-capture element if one is set and
    /// still live, otherwise plain hit-testing. A stale capture (its node was
    /// removed) is dropped here.
    fn effective_target(&mut self, pos: Point) -> Option<NodeId> {
        if let Some(pc) = self.interaction.pointer_capture {
            if self
                .inner
                .borrow()
                .dom
                .get(pc)
                .is_some_and(|n| n.is_element())
            {
                return Some(pc);
            }
            self.interaction.pointer_capture = None;
        }
        self.inner.borrow().hit(pos)
    }

    /// `:hover` on `hit` + its element ancestors; clear it from anything no
    /// longer in that chain. Returns whether the chain changed.
    fn apply_hover(&mut self, hit: Option<NodeId>) -> bool {
        #[cfg(feature = "tree")]
        if !self.scrollbar_dragging() {
            self.tree_hover_at(hit.map(|_| self.interaction.mouse));
        }
        let next = hover_chain_of(&self.inner.borrow().dom, hit);
        if crate::trace_hover() {
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Trace,
                "engine.hover",
                format!(
                    "apply_hover: hit={hit:?} old_chain={:?} next={next:?}",
                    self.interaction.hover_chain
                ),
            ));
        }
        if next == self.interaction.hover_chain {
            return false;
        }
        {
            let mut d = self.inner.borrow_mut();
            for &n in &self.interaction.hover_chain {
                if !next.contains(&n) {
                    d.update_pointer_hover(n, false);
                }
            }
            for &n in &next {
                if !self.interaction.hover_chain.contains(&n) {
                    d.update_pointer_hover(n, true);
                }
            }
            // a hovered `<label>` hovers its control too (after the chain
            // update, which may just have cleared it)
            let via = label_control_of_chain(&d.dom, &next);
            if let Some(o) = self.interaction.hover_via_label
                && via != Some(o)
                && !next.contains(&o)
            {
                d.dom.set_state(o, StateKind::Hover, false);
            }
            if let Some(c) = via {
                d.dom.set_state(c, StateKind::Hover, true);
            }
            self.interaction.hover_via_label = via;
        }
        self.interaction.hover_chain = next;
        true
    }

    /// Drop any freed `NodeId` from the interaction state. A structural DOM
    /// change between input events - a component `render()` that removed a
    /// child, a `remove()` / `innerHTML` from a listener that ran on a
    /// deferred pump - can leave `hover_chain` / `press_target` / ... pointing
    /// at slots that no longer exist; the next `mouseleave` / `click`
    /// synthesis would then hand [`event_path`] a stale key. Cheap
    /// (chain length is a handful); run at every input entry point.
    pub(crate) fn prune_interaction(&mut self) {
        self.fix_up_focus();
        let d = self.inner.borrow();
        let dom = &d.dom;
        let it = &mut self.interaction;
        it.hover_chain.retain(|n| dom.get(*n).is_some());
        it.active = it.active.filter(|n| dom.get(*n).is_some());
        it.hover_via_label = it.hover_via_label.filter(|n| dom.get(*n).is_some());
        it.active_via_label = it.active_via_label.filter(|n| dom.get(*n).is_some());
        it.press_target = it.press_target.filter(|n| dom.get(*n).is_some());
        it.split_press = it.split_press.filter(|(n, _)| dom.get(*n).is_some());
        it.pointer_capture = it.pointer_capture.filter(|n| dom.get(*n).is_some());
        it.last_press = it.last_press.filter(|(n, ..)| dom.get(*n).is_some());
    }

    /// The focused element left the document (ADR-0274): a render that
    /// dropped it, a `remove()`, an `innerHTML`. Nothing has focus then, as
    /// in browsers' focus fixup - no `blur` / `focusout` is fired - and the
    /// ancestors still in the document lose `:focus-within`. Run after
    /// every pump pass and at every input entry point, so no reader (the
    /// host's caret timer, IME, accessibility) sees a freed node. Returns
    /// whether it changed anything.
    pub(crate) fn fix_up_focus(&mut self) -> bool {
        let Some(f) = self.interaction.focus else {
            return false;
        };
        let mut d = self.inner.borrow_mut();
        let in_doc = |dom: &rwg_dom::Dom, n: NodeId| {
            dom.get(n)
                .is_some_and(|n| n.flags.contains(rwg_dom::NodeFlags::IN_DOCUMENT))
        };
        if in_doc(&d.dom, f) {
            return false;
        }
        if d.dom.get(f).is_some() {
            d.dom.set_state(f, StateKind::Focus, false);
            d.dom.set_state(f, StateKind::FocusVisible, false);
        }
        for a in std::mem::take(&mut self.interaction.focus_within) {
            if d.dom.get(a).is_some() {
                d.dom.set_state(a, StateKind::FocusWithin, false);
            }
        }
        d.focused = None;
        drop(d);
        self.interaction.focus = None;
        self.interaction.focus_visible = false;
        self.dirty_flag.set(true);
        true
    }

    /// Capture the pointer for a scrollbar thumb on button-down. A thumb is
    /// painted by the host element, not a DOM event target. Keep the scroller
    /// hovered and send the usual leave events to the content underneath.
    /// Pair with [`Self::scrollbar_drag_end_at`] or [`Self::scrollbar_drag_end`]
    /// on release or loss of native capture.
    pub fn scrollbar_drag_start(&mut self, part: crate::ScrollbarPart, pos: Point) -> bool {
        self.prune_interaction();
        let target = {
            let mut d = self.inner.borrow_mut();
            if !part.on_thumb || d.dom.get(part.node).is_none() {
                return false;
            }
            d.animations.scroll_drag = Some(part.node);
            d.hold_overlay_bar(Some(part.node));
            (part.node != d.root).then_some(part.node)
        };
        self.interaction.mouse = pos;
        #[cfg(feature = "tree")]
        self.tree_hover_at(None);
        let old_chain = self.interaction.hover_chain.clone();
        let md = mouse_data(
            pos,
            MouseButton::None,
            buttons::LEFT,
            Modifiers::default(),
            0,
        );
        self.hover_transition(target, &old_chain, md);
        self.needs_pump()
    }

    fn scrollbar_dragging(&self) -> bool {
        self.inner.borrow().animations.scroll_drag.is_some()
    }

    /// Pointer moved to `pos` (document px). On a change of the element under
    /// the pointer: `mouseout` then `mouseover` (bubbling) on the old / new
    /// leaf, and `mouseleave` / `mouseenter` (non-bubbling) on **every** element
    /// left / entered - leaf -> root for leave, root -> leaf for enter (DOM
    /// semantics). Sends `mousemove` on the current target. During a scrollbar
    /// drag only remember the position for when capture ends.
    pub fn pointer_moved(&mut self, pos: Point, mods: Modifiers, held: u8) -> bool {
        self.interaction.mouse = pos;
        if self.scrollbar_dragging() {
            return self.needs_pump();
        }
        self.prune_interaction();
        let old_chain = self.interaction.hover_chain.clone();
        let target = self.effective_target(pos);
        if crate::trace_hover() {
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Trace,
                "engine.hover",
                format!(
                    "pointer_moved {pos:?} -> target={target:?} capture={:?}",
                    self.interaction.pointer_capture
                ),
            ));
        }
        let md = mouse_data(pos, MouseButton::None, held, mods, 0);
        self.hover_transition(target, &old_chain, md.clone());
        if let Some(t) = target {
            self.dispatch_event(
                Event::new(EventKind::MouseMove, t)
                    .not_cancelable()
                    .with_data(md),
            );
        }
        self.popup_pointer(target, pos);
        self.overlay_bars_follow_pointer(pos, held);
        self.needs_pump()
    }

    /// Fire `mouseout` / `mouseleave` / `mouseover` / `mouseenter` for a change
    /// of the hovered element and update the `:hover` chain. Shared by
    /// [`pointer_moved`](Self::pointer_moved) and the post-scroll
    /// [`refresh_hover`](Self::refresh_hover); does **not** fire `mousemove`.
    fn hover_transition(&mut self, target: Option<NodeId>, old_chain: &[NodeId], md: EventData) {
        let old_target = old_chain.first().copied();
        if crate::trace_hover() {
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Trace,
                "engine.hover",
                format!(
                    "hover_transition target={target:?} old_target={old_target:?}{}",
                    if target == old_target {
                        " (early-return)"
                    } else {
                        ""
                    }
                ),
            ));
        }
        if target == old_target {
            return;
        }
        let new_chain = hover_chain_of(&self.inner.borrow().dom, target);
        if let Some(o) = old_target {
            self.dispatch_event(Event::new(EventKind::MouseOut, o).with_data(md.clone()));
        }
        for &n in old_chain.iter().filter(|n| !new_chain.contains(n)) {
            self.dispatch_event(
                Event::new(EventKind::MouseLeave, n)
                    .no_bubble()
                    .not_cancelable()
                    .with_data(md.clone()),
            );
        }
        if let Some(t) = target {
            self.dispatch_event(Event::new(EventKind::MouseOver, t).with_data(md.clone()));
        }
        for &n in new_chain.iter().rev().filter(|n| !old_chain.contains(n)) {
            self.dispatch_event(
                Event::new(EventKind::MouseEnter, n)
                    .no_bubble()
                    .not_cancelable()
                    .with_data(md.clone()),
            );
        }
        if self.apply_hover(target) {
            self.dirty_flag.set(true);
        }
    }

    /// Re-resolve `:hover` at the last pointer position. Content moved under a
    /// stationary pointer (wheel / keyboard scroll), so a different element may
    /// now be under the cursor even though no `mousemove` occurred - without
    /// this, `:hover` sticks to the scrolled-away element.
    pub fn refresh_hover(&mut self) -> bool {
        if self.scrollbar_dragging() {
            return self.needs_pump();
        }
        self.prune_interaction();
        let pos = self.interaction.mouse;
        let old_chain = self.interaction.hover_chain.clone();
        let target = self.effective_target(pos);
        if crate::trace_hover() {
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Trace,
                "engine.hover",
                format!("refresh_hover {pos:?} -> target={target:?}"),
            ));
        }
        let md = mouse_data(pos, MouseButton::None, 0, Modifiers::default(), 0);
        self.hover_transition(target, &old_chain, md);
        self.needs_pump()
    }

    /// Pointer left the surface entirely (`WM_MOUSELEAVE`). Fires `mouseout` on
    /// the old leaf and `mouseleave` up the whole old chain, then clears
    /// `:hover`.
    pub fn pointer_left(&mut self) -> bool {
        if self.scrollbar_dragging() {
            // Capture survives leaving the window. A lost capture outside
            // must not restore hover at the last position inside.
            self.interaction.mouse = Point::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
            return self.needs_pump();
        }
        self.prune_interaction();
        let old_chain = self.interaction.hover_chain.clone();
        if let Some(o) = old_chain.first().copied() {
            self.dispatch_event(Event::new(EventKind::MouseOut, o));
        }
        for &n in &old_chain {
            self.dispatch_event(
                Event::new(EventKind::MouseLeave, n)
                    .no_bubble()
                    .not_cancelable(),
            );
        }
        if self.apply_hover(None) {
            self.dirty_flag.set(true);
        }
        self.inner.borrow_mut().hold_overlay_bar(None);
        self.needs_pump()
    }

    /// Pointer button pressed at `pos`. Fires `mousedown`; default sets
    /// `:active` on the target and remembers it for `click` synthesis.
    pub fn pointer_down(&mut self, pos: Point, button: MouseButton, mods: Modifiers) -> bool {
        #[cfg(all(
            any(windows, target_os = "macos", target_os = "linux"),
            feature = "system-drag-drop"
        ))]
        if button == MouseButton::Left {
            self.interaction.drag_requested = false;
        }
        #[cfg(feature = "table")]
        self.invalidate_table_navigation_on_input(false);
        self.prune_interaction();
        self.interaction.keyboard_last = false;
        let held = held_mask(button);
        self.interaction.mouse = pos;
        let target = self.effective_target(pos);
        self.popup_outside(target);
        let Some(t) = target else {
            // press on empty space -> blur (matches clicking the document
            // body) - but not on the inert page under a modal dialog, which
            // keeps its focus (ADR-0185)
            if button == MouseButton::Left && self.inner.borrow().modal.is_empty() {
                self.set_focus(None, false);
            }
            return self.needs_pump();
        };
        // multi-click detail: same target, soon after, near the last press
        let detail = if button == MouseButton::Left {
            let now = std::time::Instant::now();
            let n = match self.interaction.last_press {
                Some((pt, at, p, n))
                    if pt == t
                        && now.duration_since(at).as_millis() <= MULTICLICK_MS
                        && (p.x - pos.x).abs() <= MULTICLICK_SLOP
                        && (p.y - pos.y).abs() <= MULTICLICK_SLOP =>
                {
                    n + 1
                }
                _ => 1,
            };
            self.interaction.last_press = Some((t, now, pos, n));
            n
        } else {
            1
        };
        let prevented = self.dispatch_event(
            Event::new(EventKind::MouseDown, t)
                .with_data(mouse_data(pos, button, held, mods, detail)),
        );
        if !prevented && button == MouseButton::Left {
            self.interaction.split_press = self.inner.borrow().split_hit(t, pos);
            if self.interaction.active != Some(t) {
                let mut d = self.inner.borrow_mut();
                if let Some(a) = self.interaction.active {
                    d.dom.set_state(a, StateKind::Active, false);
                }
                d.dom.set_state(t, StateKind::Active, true);
                drop(d);
                self.interaction.active = Some(t);
            }
            // a pressed `<label>` makes its control `:active` too (ADR-0071)
            {
                let mut d = self.inner.borrow_mut();
                let chain = hover_chain_of(&d.dom, Some(t));
                let via = label_control_of_chain(&d.dom, &chain).filter(|&c| c != t);
                if let Some(o) = self.interaction.active_via_label.take() {
                    d.dom.set_state(o, StateKind::Active, false);
                }
                if let Some(c) = via {
                    d.dom.set_state(c, StateKind::Active, true);
                }
                self.interaction.active_via_label = via;
            }
            self.interaction.press_target = Some(t);
            self.dirty_flag.set(true);
            // default: focus the nearest focusable element - or, on a
            // `<label>`, the control it labels (so pressing the label of
            // the focused field doesn't blur it first) - or blur if none
            let focus_to = {
                let d = self.inner.borrow();
                let chain = hover_chain_of(&d.dom, Some(t));
                chain
                    .iter()
                    .copied()
                    .find(|&n| is_focusable(&d.dom, n))
                    .or_else(|| {
                        label_control_of_chain(&d.dom, &chain).filter(|&c| is_focusable(&d.dom, c))
                    })
            };
            self.set_focus(focus_to, false);
        }
        // a middle press is remembered too, for `auxclick` synthesis (no
        // `:active`, no focus move)
        if !prevented && button == MouseButton::Middle {
            self.interaction.press_target = Some(t);
        }
        self.needs_pump()
    }

    /// Pointer button released at `pos`. Fires `mouseup`; default clears
    /// `:active`, on a press+release over the same element fires `click`, and
    /// releases any implicit pointer capture.
    pub fn pointer_up(&mut self, pos: Point, button: MouseButton, mods: Modifiers) -> bool {
        self.release_button(pos, button, mods);
        self.needs_pump()
    }

    /// Release the middle button on a host with a primary selection. Only
    /// request text for an uncancelled auxiliary click on an editable field.
    pub fn middle_paste(
        &mut self,
        pos: Point,
        mods: Modifiers,
        read: impl FnOnce() -> Option<String>,
    ) {
        let Some(node) = self.release_button(pos, MouseButton::Middle, mods) else {
            return;
        };
        let editable = {
            let d = self.inner.borrow();
            d.behaviors.get(&node).is_some_and(|list| {
                list.iter()
                    .any(|a| a.ctl.text_input(node, &d.dom).is_some())
            })
        };
        if editable && let Some(text) = read() {
            self.set_focus(Some(node), false);
            if self
                .text_input_state()
                .is_some_and(|state| state.node == node)
            {
                self.clipboard_event(node, EventKind::Paste, Some(text));
            }
        }
    }

    // Return the target of an uncancelled auxclick for host default actions.
    fn release_button(
        &mut self,
        pos: Point,
        button: MouseButton,
        mods: Modifiers,
    ) -> Option<NodeId> {
        self.prune_interaction();
        self.interaction.mouse = pos;
        let target = self.effective_target(pos);
        let press = self.interaction.press_target.take();
        let split_press = if button == MouseButton::Left {
            self.interaction.split_press.take()
        } else {
            None
        };
        if let Some(t) = target {
            self.dispatch_event(
                Event::new(EventKind::MouseUp, t).with_data(mouse_data(pos, button, 0, mods, 1)),
            );
        }
        if button == MouseButton::Left {
            self.clear_active_press();
        }
        if let Some((owner, arrow)) = split_press {
            let release = target.and_then(|t| self.inner.borrow().split_hit(t, pos));
            if release == Some((owner, arrow)) {
                if arrow {
                    self.open_popup(owner);
                } else {
                    if let Some((active_owner, root, _)) = self.popup()
                        && active_owner == owner
                    {
                        self.close_popup(root);
                    }
                    self.dispatch_event(
                        Event::new(EventKind::Click, target.unwrap_or(owner))
                            .with_data(mouse_data(pos, button, 0, mods, 1)),
                    );
                }
            }
        } else if button == MouseButton::Left
            && let (Some(t), Some(p)) = (target, press)
            && t == p
            && !in_disabled_control(&self.inner.borrow().dom, t)
        {
            // `click` default actions (checkbox / radio toggle, ...) are
            // native controls now - the `checkbox` / `radio` behaviors
            // handle this event during dispatch (ADR-0031).
            let clicks = self
                .interaction
                .last_press
                .filter(|&(pt, ..)| pt == t)
                .map_or(1, |(_, _, _, n)| n);
            self.dispatch_event(
                Event::new(EventKind::Click, t).with_data(mouse_data(pos, button, 0, mods, clicks)),
            );
        }
        // middle button -> `auxclick` (never `click`), for hyperlink
        // "open elsewhere" semantics
        if button == MouseButton::Middle
            && let (Some(t), Some(p)) = (target, press)
            && t == p
        {
            let prevented = self.dispatch_event(
                Event::new(EventKind::AuxClick, t).with_data(mouse_data(pos, button, 0, mods, 1)),
            );
            return (!prevented).then_some(t);
        }
        // implicit pointer-capture release on button up
        if button == MouseButton::Left
            && let Some(pc) = self.interaction.pointer_capture
        {
            self.release_pointer_capture(pc);
        }
        None
    }

    pub(crate) fn clear_active_press(&mut self) {
        if let Some(a) = self.interaction.active.take() {
            let mut d = self.inner.borrow_mut();
            d.dom.set_state(a, StateKind::Active, false);
            if let Some(c) = self.interaction.active_via_label.take() {
                d.dom.set_state(c, StateKind::Active, false);
            }
            self.dirty_flag.set(true);
        }
    }

    // --- pointer capture -----------------------------------------------

    /// The element that currently has pointer capture, if any.
    pub fn pointer_capture_element(&self) -> Option<NodeId> {
        self.interaction.pointer_capture
    }

    /// Route subsequent pointer events to `node` regardless of what's under the
    /// cursor (`element.setPointerCapture`). Fires `gotpointercapture`.
    /// Released on the next `pointer_up`, by [`release_pointer_capture`], or if
    /// `node` leaves the tree.
    ///
    /// [`release_pointer_capture`]: Self::release_pointer_capture
    pub fn set_pointer_capture(&mut self, node: NodeId) -> bool {
        if !self
            .inner
            .borrow()
            .dom
            .get(node)
            .is_some_and(|n| n.is_element())
        {
            return false;
        }
        if self.interaction.pointer_capture == Some(node) {
            return true;
        }
        self.interaction.pointer_capture = Some(node);
        self.dispatch_event(Event::new(EventKind::GotPointerCapture, node).not_cancelable());
        true
    }

    /// Release pointer capture held by `node` (`element.releasePointerCapture`).
    /// Fires `lostpointercapture`. No-op if `node` isn't the capture element.
    pub fn release_pointer_capture(&mut self, node: NodeId) -> bool {
        if self.interaction.pointer_capture != Some(node) {
            return false;
        }
        self.interaction.pointer_capture = None;
        self.dispatch_event(Event::new(EventKind::LostPointerCapture, node).not_cancelable());
        true
    }

    /// Wheel at `pos`. Fires a cancelable `wheel` event; if not prevented, the
    /// default action scrolls the nearest container that can move.
    pub fn wheel(&mut self, pos: Point, delta_x: f32, delta_y: f32, mods: Modifiers) -> bool {
        self.wheel_impl(pos, delta_x, delta_y, mods, false)
    }

    /// [`wheel`](Self::wheel) for a mouse wheel turned by whole notches
    /// (ADR-0111): the default scroll animates over 150 ms, each notch
    /// adding to where an unfinished one is headed - unless
    /// [`set_smooth_wheel`](Self::set_smooth_wheel) turned that off. A
    /// touchpad's fine steps go to [`wheel`](Self::wheel): they're smooth
    /// already.
    pub fn wheel_notched(
        &mut self,
        pos: Point,
        delta_x: f32,
        delta_y: f32,
        mods: Modifiers,
    ) -> bool {
        let smooth = self.inner.borrow().smooth_wheel;
        self.wheel_impl(pos, delta_x, delta_y, mods, smooth)
    }

    fn wheel_impl(
        &mut self,
        pos: Point,
        delta_x: f32,
        delta_y: f32,
        mods: Modifiers,
        smooth: bool,
    ) -> bool {
        #[cfg(feature = "table")]
        self.invalidate_table_navigation_on_input(false);
        self.prune_interaction();
        self.interaction.mouse = pos;
        let target = self.inner.borrow().hit(pos);
        let mut prevented = false;
        if let Some(t) = target {
            let data = EventData::Wheel(WheelData {
                mouse: MouseData {
                    pos,
                    button: MouseButton::None,
                    buttons: 0,
                    mods,
                    detail: 0,
                },
                delta_x,
                delta_y,
            });
            prevented = self.dispatch_event(Event::new(EventKind::Wheel, t).with_data(data));
        }
        // Shift turns a vertical wheel sideways, as on Windows (ADR-0120);
        // the `wheel` event above keeps the deltas as they came
        let (delta_x, delta_y) = if mods.shift && delta_x == 0.0 {
            (delta_y, 0.0)
        } else {
            (delta_x, delta_y)
        };
        if !prevented
            && smooth
            && let Some(sc) = self.scroll_target_at(pos, delta_x, delta_y)
        {
            // the frames move it, and refresh `:hover` as they do
            let planned = self.inner.borrow_mut().smooth_scroll_by(
                sc,
                delta_x,
                delta_y,
                crate::animation::WHEEL_SCROLL_MS,
            );
            if planned != Point::ZERO {
                self.dirty_flag.set(true);
            }
        } else if !prevented && let Some(sc) = self.scroll_target_at(pos, delta_x, delta_y) {
            let moved = self.scroll_by(sc, delta_x, delta_y);
            if moved != Point::ZERO {
                // content slid under the (stationary) pointer
                self.refresh_hover();
            }
        }
        self.needs_pump()
    }

    /// Key pressed. Fires a cancelable `keydown` on the focused element (or the
    /// body); if not prevented, an arrow / page / home / end key scrolls the
    /// container under the pointer (or the page).
    pub fn key_down(
        &mut self,
        key: impl Into<Key>,
        code: Code,
        mods: Modifiers,
        repeat: bool,
    ) -> bool {
        let key = key.into();
        self.prune_interaction();
        self.interaction.keyboard_last = true;
        #[cfg(feature = "table")]
        self.invalidate_table_navigation_on_input(key.named().is_some_and(|k| {
            matches!(
                k,
                NamedKey::ArrowUp
                    | NamedKey::ArrowDown
                    | NamedKey::Home
                    | NamedKey::End
                    | NamedKey::PageUp
                    | NamedKey::PageDown
            )
        }));
        let mouse = self.interaction.mouse;
        let dst = self
            .interaction
            .focus
            .unwrap_or_else(|| self.inner.borrow().body());
        let mut event = Event::new(EventKind::KeyDown, dst).with_data(EventData::Key(KeyData {
            key: key.clone(),
            code,
            mods,
            repeat,
        }));
        if self.popup_is_composing(dst) {
            event.prevent_default();
        }
        let mut prevented = self.dispatch_event(event);
        if !prevented && self.split_popup_key(dst, &key, mods, repeat) {
            prevented = true;
        }
        if !prevented && self.popup().is_some() {
            prevented = self.popup_key(&key, mods);
        }
        self.interaction.last_key_prevented = prevented;
        // Alt alone shows the access keys while it's held (ADR-0133)
        if key.is(NamedKey::Alt) && !mods.ctrl && !mods.meta {
            self.show_access_keys(true);
        }
        // Alt+key: an `accesskey` (ADR-0133). Plain Alt only - AltGr
        // (Ctrl+Alt) types - and never in the middle of a composition
        if !prevented
            && !repeat
            && mods.alt
            && !mods.ctrl
            && !mods.meta
            && !self.interaction.composing
            && self.access_key(&key, code)
        {
            // the host drops the key's character (`WM_SYSCHAR`)
            self.interaction.last_key_prevented = true;
            return self.needs_pump();
        }
        // a printable key types into a focused text control - unless the
        // host delivers text on its own channel (`WM_CHAR`, IME), ADR-0083
        let printable = key.is_printable(mods);
        let typing = printable && self.text_input_state().is_some();
        if !prevented && typing && !self.host_text_input {
            self.text_input(key.as_str());
        }
        if !prevented && !typing {
            if key.is(NamedKey::Tab) {
                self.focus_next(!mods.shift);
            } else if !mods.alt && !mods.ctrl && !mods.meta && self.scope_key(&key) {
                // Enter / Esc pressed its scope's default / cancel button
                // (ADR-0189)
            } else {
                // a page step is a scrollport's worth - below the pinned
                // title strip, if any (ADR-0059)
                let vp = self.inner.borrow().page_port().size();
                // focus in a view the pointer isn't over: its keys scroll
                // there, from the focus up (ADR-0188)
                let focus = self.interaction.focus;
                let view = {
                    let d = self.inner.borrow();
                    focus
                        .and_then(|f| d.view_of(f))
                        .filter(|&v| d.pointer_view != Some(v))
                };
                let target = |doc: &Self, dx, dy| match view {
                    Some(v) => doc
                        .inner
                        .borrow()
                        .scroll_target_from(focus, dx, dy, Some(v)),
                    None => doc.scroll_target_at(mouse, dx, dy),
                };
                if let Some((dx, dy)) = scroll_key_delta(&key, vp)
                    && let Some(sc) = target(self, dx, dy)
                    && self.scroll_by_styled(sc, dx, dy) != Point::ZERO
                {
                    self.refresh_hover();
                }
            }
        }
        self.needs_pump()
    }

    /// Text the user entered: a typed character (`WM_CHAR`), an IME's
    /// committed string, the emoji panel's pick (ADR-0083). A `textinput`
    /// event at the focused element; a text control inserts it, replacing
    /// its selection.
    pub fn text_input(&mut self, text: &str) -> bool {
        self.prune_interaction();
        let dst = if self.interaction.composing {
            // IMM can deliver the final result after focus moved. Never type
            // that result into the new field or resurrect a removed editor.
            let d = self.inner.borrow();
            let Some(origin) = d.composition_origin.filter(|&n| d.dom.get(n).is_some()) else {
                return self.needs_pump();
            };
            origin
        } else {
            self.interaction
                .focus
                .unwrap_or_else(|| self.inner.borrow().body())
        };
        // the result of a composition in progress is the IME's commit
        let ty = if self.interaction.composing {
            InputType::InsertCompositionText
        } else {
            InputType::InsertText
        };
        self.insert_text(dst, text, ty);
        self.needs_pump()
    }

    /// `beforeinput`, then - unless a listener refused it, an input mask, a
    /// numeric field (ADR-0085) - `textinput`, which the control at `dst`
    /// inserts.
    pub(crate) fn insert_text(&mut self, dst: NodeId, text: &str, input_type: InputType) {
        if text.is_empty() {
            return;
        }
        let data = EventData::Input(InputData {
            input_type,
            data: Some(text.to_owned()),
        });
        if !self.dispatch_event(Event::new(EventKind::BeforeInput, dst).with_data(data.clone())) {
            self.dispatch_event(Event::new(EventKind::TextInput, dst).with_data(data));
        }
    }

    /// A deletion or an undo / redo a control at `node` was asked for (its
    /// `keydown` wasn't cancelled): `beforeinput`, then - unless refused -
    /// the control carries it out (ADR-0091).
    pub(crate) fn edit_input(&mut self, node: NodeId, input_type: InputType) {
        let data = EventData::Input(InputData {
            input_type,
            data: None,
        });
        if !self.dispatch_event(Event::new(EventKind::BeforeInput, node).with_data(data)) {
            self.run_edit(node, EditAction::Input(input_type));
        }
    }

    /// Copy / cut / paste at the control `node` (its `keydown` wasn't
    /// cancelled, ADR-0091). The `copy` / `cut` / `paste` event goes first:
    /// cancelled, a copy or cut puts what the listener set (if anything) on
    /// the clipboard instead of the selection, and a paste inserts nothing.
    /// Otherwise a copy copies the selection; a cut copies it and deletes
    /// it through `beforeinput` (`deleteByCut`); a paste inserts the
    /// clipboard's text through `beforeinput` (`insertFromPaste`).
    pub(crate) fn clipboard_action(&mut self, node: NodeId, ty: EventKind) {
        let text = if ty == EventKind::Paste {
            match self.with_clipboard(|c| c.text()) {
                Ok(Some(t)) => Some(t),
                _ => None,
            }
        } else {
            None
        };
        self.clipboard_event(node, ty, text);
    }
    fn clipboard_event(&mut self, node: NodeId, ty: EventKind, text: Option<String>) {
        let ev = self
            .dispatch(Event::new(ty, node).with_data(EventData::Clipboard(ClipboardData { text })));
        let text = match ev.data {
            EventData::Clipboard(c) => c.text,
            _ => None,
        };
        if ty == EventKind::Paste {
            if !ev.default_prevented
                && let Some(t) = text
            {
                self.insert_text(node, &t, InputType::InsertFromPaste);
            }
            return;
        }
        if ev.default_prevented {
            if let Some(t) = text {
                let _ = self.with_clipboard(|c| c.set_text(&t));
            }
            return;
        }
        if self.run_edit(node, EditAction::Copy) && ty == EventKind::Cut {
            self.edit_input(node, InputType::DeleteByCut);
        }
    }

    /// An IME composition's progress, from the host (ADR-0083): the focused
    /// text control shows the in-progress text inline and drops it at the
    /// end. The committed text arrives separately, as [`Self::text_input`].
    pub fn composition(&mut self, c: Composition) -> bool {
        self.prune_interaction();
        if matches!(c, Composition::Start)
            || !self.interaction.composing && !matches!(c, Composition::End)
        {
            self.inner.borrow_mut().composition_origin = self.interaction.focus;
        }
        let dst = self.inner.borrow().composition_origin;
        let ended = matches!(c, Composition::End);
        self.interaction.composing = !ended;
        if ended {
            self.inner.borrow_mut().composition_origin = None;
        }
        let Some(dst) = dst.filter(|&n| self.inner.borrow().dom.get(n).is_some()) else {
            return self.needs_pump();
        };
        let ev = match c {
            Composition::Start => Event::new(EventKind::CompositionStart, dst),
            Composition::Update(data) => Event::new(EventKind::CompositionUpdate, dst)
                .with_data(EventData::Composition(data)),
            Composition::End => Event::new(EventKind::CompositionEnd, dst),
        };
        self.dispatch_event(ev.not_cancelable());
        self.needs_pump()
    }

    /// The host delivers entered text itself - `WM_CHAR` and IME results
    /// through [`Self::text_input`] - so `key_down` no longer types a
    /// printable key (it would insert it twice). Off by default: a headless
    /// host or a test types with `key_down` alone.
    pub fn set_host_text_input(&mut self, on: bool) {
        self.host_text_input = on;
    }

    /// Whose conventions the text editors read their keys by - Windows' by
    /// default; a macOS host sets [`crate::KeyBindings::Mac`] (ADR-0243). The
    /// key events a page gets are the keys as pressed either way.
    pub fn set_key_bindings(&mut self, bindings: crate::KeyBindings) {
        self.inner.borrow_mut().key_bindings = bindings;
    }

    /// Whether a listener cancelled the last `keydown`: the host should then
    /// drop the character that key produces (`WM_CHAR`), as browsers do.
    pub fn last_key_default_prevented(&self) -> bool {
        self.interaction.last_key_prevented
    }

    /// Read the focused control's primary selection on a selection gesture.
    /// This does not fire a copy event or replace the regular clipboard.
    pub fn primary_selection(&self) -> Option<String> {
        let node = self.interaction.focus?;
        let d = self.inner.borrow();
        d.behaviors
            .get(&node)?
            .iter()
            .find_map(|a| a.ctl.primary_selection(node, &d.dom))
            .map(str::to_owned)
    }

    /// The focused element, if it takes text: its caret and whether it's a
    /// password field - for the host to switch the IME on / off and to
    /// place the IME's candidate window (ADR-0083). `None` when nothing
    /// that takes text is focused (or it's read-only / disabled).
    pub fn text_input_state(&self) -> Option<TextInputState> {
        let node = self.interaction.focus?;
        let d = self.inner.borrow();
        let info = d
            .behaviors
            .get(&node)?
            .iter()
            .find_map(|a| a.ctl.text_input(node, &d.dom))?;
        let off = d.viewport_offset_of(node);
        Some(TextInputState {
            node,
            caret: info.caret.map(|r| r.translate(Point::new(-off.x, -off.y))),
            password: info.password,
        })
    }

    /// Key released. Fires `keyup` on the focused element (or the body).
    pub fn key_up(&mut self, key: impl Into<Key>, code: Code, mods: Modifiers) -> bool {
        let key = key.into();
        self.prune_interaction();
        let dst = self
            .interaction
            .focus
            .unwrap_or_else(|| self.inner.borrow().body());
        self.dispatch_event(
            Event::new(EventKind::KeyUp, dst).with_data(EventData::Key(KeyData {
                key: key.clone(),
                code,
                mods,
                repeat: false,
            })),
        );
        if key.is(NamedKey::Alt) {
            self.show_access_keys(false);
        }
        self.needs_pump()
    }

    /// `:accesskeys` on the body while plain Alt is held (ADR-0133), for a
    /// stylesheet to underline the access-key letters. Only when a rule
    /// tests it: setting a state on the body restyles every element.
    fn show_access_keys(&mut self, on: bool) {
        let mut d = self.inner.borrow_mut();
        let body = d.body();
        if on && !d.stylist.uses_state(StateKind::AccessKeys) {
            return;
        }
        if d.dom.has_state(body, StateKind::AccessKeys) != on {
            d.dom.set_state(body, StateKind::AccessKeys, on);
            self.dirty_flag.set(true);
        }
    }

    /// Alt+`key` (ADR-0133): the elements whose `accesskey` is that
    /// character, in document order - matched without case against the
    /// layout's character, then against the physical key's Latin letter or
    /// digit, so a Latin access key works on any layout. Only enabled,
    /// rendered, visible elements count (a `<label>` also needs an enabled
    /// control). One match is activated; several take focus in turn,
    /// without activating, from the one holding focus. Whether `key` was
    /// an access key.
    fn access_key(&mut self, key: &Key, code: Code) -> bool {
        let Some(c) = key.ch() else {
            return false;
        };
        if c.is_whitespace() || c.is_control() {
            return false;
        }
        let found = {
            let d = self.inner.borrow();
            let by_char = access_key_matches(&d, c);
            match code.latin() {
                Some(l) if by_char.is_empty() && fold(l) != fold(c) => access_key_matches(&d, l),
                _ => by_char,
            }
        };
        let Some(&first) = found.first() else {
            return false;
        };
        if found.len() == 1 {
            self.access_key_action(first, true);
            return true;
        }
        let owner = {
            let d = self.inner.borrow();
            let focus = self.interaction.focus;
            found
                .iter()
                .position(|&n| focus.is_some() && access_key_target(&d.dom, n) == focus)
        };
        let next = owner.map_or(first, |i| found[(i + 1) % found.len()]);
        self.access_key_action(next, false);
        true
    }

    /// Carry out access key `n` (ADR-0133): focus what it stands for (a
    /// `<label>`: its control) with a focus ring, then, if `activate`,
    /// click it as a pointer would. A `<label>`'s click runs its own
    /// activation (ADR-0071): a checkbox toggles, a radio selects, a button
    /// is pressed. A text field or a `<select>` only takes focus.
    fn access_key_action(&mut self, n: NodeId, activate: bool) {
        let (target, focusable, clicks, label) = {
            let d = self.inner.borrow();
            let Some(t) = access_key_target(&d.dom, n) else {
                return;
            };
            let label = d
                .dom
                .node(n)
                .as_element()
                .is_some_and(|e| &*e.name == ident::LABEL);
            (t, is_focusable(&d.dom, t), !takes_text(&d.dom, t), label)
        };
        if focusable {
            self.set_focus(Some(target), true);
            self.scroll_into_view(target);
        }
        if activate && clicks {
            // a label runs its own activation; anything else is clicked
            // where it leads (a host: its target)
            self.dispatch_event(Event::new(EventKind::Click, if label { n } else { target }));
        }
    }

    // --- form value / checked (`input` / `change`) --------------------

    /// Set an element's `value` attribute and fire `input` (the "user typed"
    /// event) if it changed. `change` for a text field fires on commit (blur /
    /// Enter) - a job for the editing behaviour, not here.
    pub fn set_value(&mut self, node: NodeId, value: &str) -> bool {
        {
            let mut d = self.inner.borrow_mut();
            match d.dom.get(node).and_then(|n| n.as_element()) {
                Some(el) if el.attr(ident::VALUE) == Some(value) => return false,
                Some(_) => {}
                None => return false,
            }
            d.dom.set_attribute(node, ident::VALUE, value);
        }
        self.dirty_flag.set(true);
        self.dispatch_event(Event::new(EventKind::Input, node).not_cancelable());
        true
    }

    /// Toggle an element's `:checked` state, keeping a radio group exclusive,
    /// and fire `input` then `change`. Returns whether anything moved.
    pub fn set_checked(&mut self, node: NodeId, on: bool) -> bool {
        let (was, radio) = {
            let d = self.inner.borrow();
            if d.dom.get(node).and_then(|n| n.as_element()).is_none() {
                return false;
            }
            (
                d.dom.has_state(node, StateKind::Checked),
                is_radio(&d.dom, node),
            )
        };
        if was == on && !radio {
            return false;
        }
        self.inner.borrow_mut().check(node, on);
        self.dispatch_event(Event::new(EventKind::Input, node).not_cancelable());
        self.dispatch_event(Event::new(EventKind::Change, node).not_cancelable());
        true
    }

    /// Set a checkbox's `.indeterminate` flag (ADR-0056) - a DOM/IDL
    /// property, not a content attribute (real HTML has none; this engine's
    /// `attached()` hook reads a `indeterminate` attribute once, on
    /// load/attach, purely as a static-HTML convenience - see
    /// `behavior::Checkbox`). Fires **no** `input`/`change`: unlike
    /// `set_checked`, this isn't a value change, just a display hint, and is
    /// independent of `:checked` (a checkbox can be both at once - the
    /// built-in paint shows the dash either way). A user click through the
    /// `checkbox` behavior always clears it, matching real HTML.
    pub fn set_indeterminate(&mut self, node: NodeId, on: bool) -> bool {
        let mut d = self.inner.borrow_mut();
        if d.dom.has_state(node, StateKind::Indeterminate) == on {
            return false;
        }
        d.dom.set_state(node, StateKind::Indeterminate, on);
        drop(d);
        self.dirty_flag.set(true);
        true
    }

    /// Set an element's `value` attribute (if it actually changed) and fire
    /// `input` then `change` - the "discrete choice just committed" contract
    /// [`Self::set_checked`] and `<select>` need (both events fire together,
    /// unlike [`Self::set_value`]'s `input`-only "still typing" contract).
    pub(crate) fn set_value_fire_change(&mut self, node: NodeId, value: &str) -> bool {
        let changed = {
            let d = self.inner.borrow();
            d.dom.get_attribute(node, ident::VALUE) != Some(value)
        };
        if !changed {
            return false;
        }
        {
            let mut d = self.inner.borrow_mut();
            // Through `el_set_attr`, not a raw `dom.set_attribute` -- it also
            // runs `Behavior::attribute_changed` (`select`'s own hook is what
            // requests the incremental repaint that shows the new label;
            // `value` carries no selector any rule matches on, so nothing
            // else would ever mark this node's paint dirty, ADR-0028/-0057).
            d.el_set_attr(node, ident::VALUE, value);
        }
        self.dirty_flag.set(true);
        self.dispatch_event(Event::new(EventKind::Input, node).not_cancelable());
        self.dispatch_event(Event::new(EventKind::Change, node).not_cancelable());
        true
    }

    /// Open `node`'s (a `<select>`) dropdown: gather its `<option>` children
    /// and set the pending popup request the host polls after each pump
    /// (ADR-0057, [`Self::take_pending_select_popup`]). A no-op for a
    /// `<select>` with no options.
    pub(crate) fn request_select_popup(&mut self, node: NodeId) {
        self.request_select_popup_with_keyboard(node, self.interaction.keyboard_last);
    }

    pub(crate) fn request_select_popup_with_keyboard(&mut self, node: NodeId, keyboard: bool) {
        if self.inner.borrow().window_views {
            self.open_select_picker(node, keyboard);
            return;
        }
        let mut d = self.inner.borrow_mut();
        // a host with window views shows the dropdown as one (ADR-0222)
        let (options, selected) = crate::behavior::gather_options(&d.dom, node);
        if options.is_empty() {
            return;
        }
        d.pending_select_popup = Some(crate::behavior::PendingSelectPopup {
            anchor: node,
            options,
            selected,
        });
        drop(d);
        self.dirty_flag.set(true);
    }

    /// Take (clear) the pending select-popup request, if any (ADR-0057) - a
    /// window backend calls this once per pump and, when it gets `Some`,
    /// shows its own popup window built from `options` and eventually calls
    /// [`Self::resolve_select_popup`] with the outcome.
    pub fn take_pending_select_popup(&mut self) -> Option<crate::behavior::PendingSelectPopup> {
        self.inner.borrow_mut().pending_select_popup.take()
    }

    /// Take (clear) a pending custom-title-bar command, if any (ADR-0058) -
    /// a window backend calls this once per pump and turns `Some` into
    /// `ShowWindow(SW_MINIMIZE)` / `SW_MAXIMIZE`-or-`SW_RESTORE` /
    /// `PostMessage(WM_CLOSE)`.
    pub fn take_pending_chrome_command(&mut self) -> Option<PendingChromeCommand> {
        self.inner.borrow_mut().pending_chrome_command.take()
    }

    /// Make `node` a composite control's disabled scope, or stop (ADR-0134):
    /// with its own `disabled`, the form controls and nested scope hosts
    /// inside it are disabled too (`:disabled`, focus, clicks, label and
    /// access-key activation), at once and without a re-render copying the
    /// attribute onto them. One disabled on its own stays disabled when the
    /// host is enabled again.
    pub fn set_disabled_scope(&mut self, node: NodeId, on: bool) {
        self.inner.borrow_mut().dom.set_disabled_scope(node, on);
        self.dirty_flag.set(true);
    }

    /// Link composite control `host` to the control it stands for,
    /// `target` inside it, or drop the link with `None` (ADR-0134).
    /// Focusing the host, a `<label for>` naming it and an access key on it
    /// then reach `target`. The link doesn't make `target` part of a
    /// disabled scope: that's [`Self::set_disabled_scope`]. Whether it was
    /// set (`target` must be inside `host`).
    pub fn set_control_target(&mut self, host: NodeId, target: Option<NodeId>) -> bool {
        self.inner.borrow_mut().dom.set_control_target(host, target)
    }

    /// The control `host` stands for (ADR-0134), following nested hosts.
    pub fn control_target(&self, host: NodeId) -> Option<NodeId> {
        self.inner.borrow().dom.control_target(host)
    }

    /// Tell the engine whether the OS window is currently active/foreground
    /// (ADR-0058) - a window backend calls this from `WM_ACTIVATE`/
    /// `WM_NCACTIVATE`. Fires a bubbling, non-cancelable `"activate"` /
    /// `"deactivate"` window-level event (`add_window_listener`) and mirrors
    /// the state onto `:window-inactive` (the body element - there is no
    /// dedicated root-element handle yet), so the common "dim the custom
    /// title bar on deactivate" case needs no script at all. No-op (and no
    /// event) if the state didn't actually change.
    pub fn set_window_active(&mut self, active: bool) -> bool {
        let body = {
            let mut d = self.inner.borrow_mut();
            if d.window_active == active {
                return false;
            }
            d.window_active = active;
            // Keep focus and selection. Repaint the caret even when no
            // :window-inactive selector matches the field.
            if let Some(node) = self.interaction.focus
                && d.dom.get(node).is_some()
                && crate::behavior::has_text_caret(&d.dom, node)
            {
                if !d.paint_dirty.contains(&node) {
                    d.paint_dirty.push(node);
                }
                if active {
                    d.restart_caret(node);
                }
            }
            let body = d.body();
            d.dom.set_state(body, StateKind::WindowInactive, !active);
            // the Alt release goes to another window (ADR-0133)
            if !active {
                d.dom.set_state(body, StateKind::AccessKeys, false);
            }
            body
        };
        self.dirty_flag.set(true);
        self.dispatch_event(
            Event::new(
                if active {
                    EventKind::Activate
                } else {
                    EventKind::Deactivate
                },
                body,
            )
            .not_cancelable(),
        );
        true
    }

    /// Apply the outcome of a select popup shown for `req`: `chosen` is the
    /// index into `req.options` the user picked, or `None` (Escape /
    /// click-outside - the value is left unchanged). Fires `input` then
    /// `change` on `req.anchor` iff the value actually moved. Returns whether
    /// it did.
    pub fn resolve_select_popup(
        &mut self,
        req: &crate::behavior::PendingSelectPopup,
        chosen: Option<usize>,
    ) -> bool {
        let Some(opt) = chosen.and_then(|i| req.options.get(i)) else {
            return false;
        };
        let valid = {
            let d = self.inner.borrow();
            !d.dom.is_disabled(req.anchor)
                && d.dom
                    .select_options(req.anchor)
                    .nth(chosen.unwrap())
                    .is_some_and(|o| !d.dom.is_disabled(o) && d.dom.option_value(o) == opt.value)
        };
        if !valid {
            return false;
        }
        self.set_value_fire_change(req.anchor, &opt.value)
    }

    /// The focused element, if any.
    pub fn focused(&self) -> Option<NodeId> {
        self.interaction.focus
    }

    /// The effective pointer cursor for the element currently under the pointer -
    /// its computed `cursor` (already inheritance-resolved), mapped to a
    /// [`CursorIcon`](crate::CursorIcon). [`Default`](crate::CursorIcon::Default)
    /// when nothing is hovered or the value is `auto`. A window backend calls
    /// this on `WM_SETCURSOR`.
    pub fn cursor(&self) -> crate::CursorIcon {
        let d = self.inner.borrow();
        let Some(&n) = self.interaction.hover_chain.first() else {
            return crate::CursorIcon::Default;
        };
        // a behavior can pick a cursor per part of itself (ADR-0063)
        if let Some(list) = d.behaviors.get(&n) {
            let off = d.viewport_offset_of(n);
            let p = self.interaction.mouse;
            let dp = Point::new(p.x + off.x, p.y + off.y);
            if let Some(c) = list.iter().find_map(|a| a.ctl.cursor_at(n, dp)) {
                return c;
            }
        }
        d.styles
            .get(&n)
            .and_then(|s| s.inh().cursor.as_deref())
            .map(crate::CursorIcon::from_css)
            .unwrap_or(crate::CursorIcon::Default)
    }

    /// A `<label>`'s activation (ADR-0071, the `label` behavior's default
    /// action): focus the labelled control if it's focusable (a mouse focus -
    /// no ring), then click it, so a checkbox toggles, a radio selects and
    /// the control's own `click` listeners run.
    pub(crate) fn activate_label(&mut self, control: NodeId) {
        let focusable = {
            let d = self.inner.borrow();
            if d.dom.get(control).is_none() {
                return;
            }
            is_focusable(&d.dom, control)
        };
        if focusable {
            self.set_focus(Some(control), false);
        }
        self.dispatch_event(Event::new(EventKind::Click, control));
    }

    /// Move focus to `node` (or clear it). Fires `blur`/`focusout` on the old
    /// element and `focus`/`focusin` on the new, updates `:focus` /
    /// `:focus-within`, and `:focus-visible` iff `visible` (keyboard-driven -
    /// for every element, text fields included; ADR-0056). Returns whether
    /// focus actually moved.
    ///
    /// Re-focusing the element that already has focus can only *add*
    /// `:focus-visible` (a keyboard focus over a mouse one), never drop it:
    /// a mouse click on a keyboard-focused control keeps its ring, as in
    /// browsers. The ring goes when focus moves elsewhere or is cleared.
    pub fn set_focus(&mut self, node: Option<NodeId>, visible: bool) -> bool {
        // a composite control host that can't take focus itself hands it to
        // its control target (ADR-0134)
        let mut node = node
            .filter(|&n| {
                self.inner
                    .borrow()
                    .dom
                    .get(n)
                    .is_some_and(|n| n.is_element())
            })
            .map(|n| {
                let d = self.inner.borrow();
                match d.dom.control_target(n) {
                    Some(t) if !is_focusable(&d.dom, n) => t,
                    _ => n,
                }
            });
        let old = self.interaction.focus;
        if old == node {
            if node.is_some() && visible && !self.interaction.focus_visible {
                self.interaction.focus_visible = true;
                if let Some(n) = node {
                    self.inner
                        .borrow_mut()
                        .dom
                        .set_state(n, StateKind::FocusVisible, visible);
                }
                self.dirty_flag.set(true);
            }
            return false;
        }
        if let Some(o) = old {
            self.dispatch_event(Event::new(EventKind::Blur, o).no_bubble().not_cancelable());
            self.dispatch_event(Event::new(EventKind::FocusOut, o).not_cancelable());
        }
        // A blur handler may remove the requested target before focus arrives.
        node = node.filter(|&n| {
            self.inner
                .borrow()
                .dom
                .get(n)
                .is_some_and(|n| n.is_element())
        });
        {
            let mut d = self.inner.borrow_mut();
            // A component patch may remove the old focus before a queued
            // focus request drains, ahead of the normal mutation cleanup.
            if let Some(o) = old
                && d.dom.get(o).is_some()
            {
                d.dom.set_state(o, StateKind::Focus, false);
                d.dom.set_state(o, StateKind::FocusVisible, false);
            }
            let mut chain = NodeChain::new();
            if let Some(n) = node {
                d.dom.set_state(n, StateKind::Focus, true);
                if visible {
                    d.dom.set_state(n, StateKind::FocusVisible, true);
                }
                chain.push(n);
                for a in d.dom.ancestors(n) {
                    if d.dom.node(a).is_element() {
                        chain.push(a);
                    }
                }
            }
            // `:focus-within` changes only off the shared ancestors: clearing
            // and re-setting those (`html`, `body`, ...) restyled and repainted
            // the whole document on every focus move (ADR-0077)
            let old_chain = std::mem::take(&mut self.interaction.focus_within);
            for &a in old_chain.iter().filter(|a| !chain.contains(a)) {
                if d.dom.get(a).is_some() {
                    d.dom.set_state(a, StateKind::FocusWithin, false);
                }
            }
            for &a in chain.iter().filter(|a| !old_chain.contains(a)) {
                d.dom.set_state(a, StateKind::FocusWithin, true);
            }
            self.interaction.focus_within = chain;
        }
        self.interaction.focus = node;
        self.inner.borrow_mut().focused = node;
        self.interaction.focus_visible = visible && node.is_some();
        self.dirty_flag.set(true);
        if let Some(n) = node {
            self.dispatch_event(Event::new(EventKind::Focus, n).no_bubble().not_cancelable());
            self.dispatch_event(Event::new(EventKind::FocusIn, n).not_cancelable());
        }
        true
    }

    /// Tab / Shift-Tab: move focus to the next / previous element in the
    /// sequential focus order (wrapping), or its first / last element if
    /// nothing is focused. Ordering follows the HTML spec: elements with a
    /// **positive** `tabindex` come first, sorted by that value; then
    /// `tabindex="0"` and natively-focusable elements in DOM order.
    /// `tabindex` &lt; 0 is not in the sequence.
    pub(crate) fn focus_next(&mut self, forward: bool) {
        let (mut order, cur) = {
            let d = self.inner.borrow();
            let body = d.body();
            let mut v: Vec<(i32, usize, NodeId)> = std::iter::once(body)
                .chain(d.dom.descendants_iter(body))
                .enumerate()
                .filter_map(|(pos, n)| tab_index(&d.dom, n).map(|ti| (ti, pos, n)))
                // not rendered: no box, or `visibility: hidden` (ADR-0181);
                // or inert (ADR-0185)
                .filter(|&(_, _, n)| {
                    d.layout.get(n).is_some()
                        && d.styles.get(&n).is_some_and(|s| {
                            s.visibility == rwg_css::properties::Visibility::Visible
                                && s.inh().interactivity == rwg_css::properties::Interactivity::Auto
                        })
                })
                .collect();
            // positive tabindex first (ascending), then 0s in DOM order
            v.sort_by_key(|&(ti, pos, _)| (if ti > 0 { (0, ti) } else { (1, 0) }, pos));
            (
                v.into_iter().map(|(_, _, n)| n).collect::<Vec<_>>(),
                self.interaction.focus,
            )
        };
        if order.is_empty() {
            return;
        }
        if !forward {
            order.reverse();
        }
        let next = match cur.and_then(|c| order.iter().position(|&n| n == c)) {
            Some(i) => order[(i + 1) % order.len()],
            None => order[0],
        };
        self.set_focus(Some(next), true);
        // reveal the newly focused control if a scroll container (or the page)
        // has it clipped - "nearest" alignment, no-op when already visible.
        self.scroll_into_view(next);
    }
}

/// Programmatically focusable: a `tabindex` attribute (any value, unless
/// `disabled`) or a natively-interactive tag.
pub(crate) fn is_focusable(dom: &Dom, n: NodeId) -> bool {
    #[cfg(feature = "tree")]
    if !dom.tree_item_shown(n) {
        return false;
    }
    let Some(el) = dom.node(n).as_element() else {
        return false;
    };
    // its own `disabled`, or a `<fieldset disabled>` around it (ADR-0118)
    if dom.is_disabled(n) {
        return false;
    }
    if el.attr(ident::TABINDEX).is_some() {
        return true;
    }
    if (el.name != ident::RWG_PICKER && dom.has_state(n, StateKind::Popup))
        || (crate::popup::menu_item(dom, n)
            && dom.ancestors(n).any(|a| dom.has_state(a, StateKind::Popup)))
    {
        return true;
    }
    native_tab_stop(dom, n)
}

// The reflected tabIndex keeps its default even while a control is disabled.
pub(crate) fn native_tab_stop(dom: &Dom, n: NodeId) -> bool {
    let Some(el) = dom.node(n).as_element() else {
        return false;
    };
    match &*el.name {
        // a `<frameset>`'s divider moves with the arrow keys (ADR-0184)
        ident::INPUT | ident::BUTTON | ident::SELECT | ident::TEXTAREA | ident::SPLITTER => true,
        ident::A => el.attr(ident::HREF).is_some(),
        // a `<details>`' summary (ADR-0264)
        ident::SUMMARY => dom.parent(n).and_then(|p| dom.details_summary(p)) == Some(n),
        _ => false,
    }
}

/// The control a `<label>` labels (HTML, ADR-0071): the element its `for`
/// names by `id`, if that is labelable; otherwise (no `for`) the first
/// labelable descendant. A composite control host stands for its control
/// target in both forms (ADR-0134). `None` for anything else.
pub(crate) fn labeled_control(dom: &Dom, label: NodeId) -> Option<NodeId> {
    let el = dom.get(label)?.as_element()?;
    if &*el.name != ident::LABEL {
        return None;
    }
    if let Some(id) = el.attr(ident::FOR) {
        let c = dom.element_by_id(id)?;
        let c = dom.control_target(c).unwrap_or(c);
        return is_labelable(dom, c).then_some(c);
    }
    // pre-order: a host comes before its own content, so its target wins
    dom.descendants_iter(label)
        .find_map(|c| match dom.control_target(c) {
            Some(t) => is_labelable(dom, t).then_some(t),
            None => is_labelable(dom, c).then_some(c),
        })
}

/// What access key `n` stands for (ADR-0133): a `<label>`'s control, a
/// composite control host's target (ADR-0134), or `n` itself.
fn access_key_target(dom: &Dom, n: NodeId) -> Option<NodeId> {
    let el = dom.node(n).as_element()?;
    if &*el.name == ident::LABEL {
        labeled_control(dom, n)
    } else {
        Some(dom.control_target(n).unwrap_or(n))
    }
}

/// The enabled, rendered, visible elements, in document order, whose
/// access key is `c` (ADR-0133): the first one-character token of
/// `accesskey`, as HTML assigns it, compared without case. A `<label>`
/// needs an enabled control, which may itself be hidden (a checkbox the
/// label draws).
fn access_key_matches(d: &DocInner, c: char) -> Vec<NodeId> {
    let body = d.body();
    std::iter::once(body)
        .chain(d.dom.descendants_iter(body))
        .filter(|&n| {
            let Some(el) = d.dom.node(n).as_element() else {
                return false;
            };
            let Some(k) = el.attr(ident::ACCESSKEY).and_then(first_access_key) else {
                return false;
            };
            if fold(k) != fold(c) || d.dom.is_disabled(n) || d.layout.get(n).is_none() {
                return false;
            }
            // a host whose target is disabled (ADR-0134)
            if d.dom
                .control_target(n)
                .is_some_and(|t| d.dom.is_disabled(t))
            {
                return false;
            }
            if !d.styles.get(&n).is_some_and(|s| {
                s.display != rwg_css::properties::Display::None
                    && s.visibility == rwg_css::properties::Visibility::Visible
            }) {
                return false;
            }
            &*el.name != ident::LABEL
                || labeled_control(&d.dom, n).is_some_and(|ctl| !d.dom.is_disabled(ctl))
        })
        .collect()
}

/// HTML's assigned access key: the first token of `accesskey` that is one
/// character.
fn first_access_key(v: &str) -> Option<char> {
    v.split_ascii_whitespace().find_map(|t| {
        let mut cs = t.chars();
        match (cs.next(), cs.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    })
}

/// `c` without case, for comparing access keys.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// A control an access key focuses without clicking: a text field, a
/// number field, a `<textarea>`, a `<select>` (ADR-0133).
fn takes_text(dom: &Dom, n: NodeId) -> bool {
    let Some(el) = dom.node(n).as_element() else {
        return false;
    };
    match &*el.name {
        ident::TEXTAREA | ident::SELECT => true,
        ident::INPUT => dom
            .input_kind(n)
            .is_some_and(|k| k.is_text() || k == InputKind::Number),
        _ => false,
    }
}

/// `n` or an ancestor is a disabled control (a form control or a disabled
/// scope host, ADR-0134): a pointer click there isn't dispatched, as
/// HTML says for disabled form controls.
fn in_disabled_control(dom: &Dom, n: NodeId) -> bool {
    std::iter::once(n)
        .chain(dom.ancestors(n))
        .any(|a| dom.is_disableable(a) && dom.is_disabled(a))
}

/// A radio: `<input type=radio>`, or rwg's `<button type=radio>`.
impl DocInner {
    /// Set `node`'s `:checked`, a radio's clearing the rest of its `name`
    /// group - no events (what script's `el.checked = v` does, as in
    /// browsers; [`Document::set_checked`] fires them). Whether its own
    /// state changed.
    pub(crate) fn check(&mut self, node: NodeId, on: bool) -> bool {
        let was = self.dom.has_state(node, StateKind::Checked);
        if on && is_radio(&self.dom, node) {
            let name = self
                .dom
                .get_attribute(node, ident::NAME)
                .unwrap_or_default()
                .to_string();
            let body = self.body();
            let group: Vec<NodeId> = std::iter::once(body)
                .chain(self.dom.descendants_iter(body))
                .filter(|&n| {
                    n != node
                        && is_radio(&self.dom, n)
                        && self.dom.get_attribute(n, ident::NAME).unwrap_or_default() == name
                })
                .collect();
            for g in group {
                self.dom.set_state(g, StateKind::Checked, false);
            }
        }
        self.dom.set_state(node, StateKind::Checked, on);
        self.dirty_flag.set(true);
        was != on
    }
}

fn is_radio(dom: &Dom, n: NodeId) -> bool {
    dom.input_kind(n) == Some(InputKind::Radio)
        || dom.button_kind(n) == Some(rwg_dom::ButtonKind::Radio)
}

/// HTML's *labelable elements* (`input` other than `type=hidden`).
fn is_labelable(dom: &Dom, n: NodeId) -> bool {
    let Some(el) = dom.node(n).as_element() else {
        return false;
    };
    match &*el.name {
        ident::BUTTON
        | ident::SELECT
        | ident::TEXTAREA
        | ident::METER
        | ident::OUTPUT
        | ident::PROGRESS => true,
        ident::INPUT => dom.input_kind(n) != Some(InputKind::Hidden),
        _ => false,
    }
}

/// The control labelled by the innermost `<label>` in `chain` (a target and
/// its ancestors, innermost first) - what shares that label's `:hover` /
/// `:active`.
fn label_control_of_chain(dom: &Dom, chain: &[NodeId]) -> Option<NodeId> {
    let label = chain.iter().copied().find(|&n| {
        dom.node(n)
            .as_element()
            .is_some_and(|e| &*e.name == ident::LABEL)
    })?;
    labeled_control(dom, label)
}

/// Interactive content a click on which is that element's own (HTML): a
/// `<label>` doesn't forward a click that landed on one of these.
pub(crate) fn is_interactive(dom: &Dom, n: NodeId) -> bool {
    let Some(el) = dom.node(n).as_element() else {
        return false;
    };
    match &*el.name {
        ident::BUTTON | ident::SELECT | ident::TEXTAREA | ident::LABEL => true,
        ident::A => el.attr(ident::HREF).is_some(),
        ident::INPUT => dom.input_kind(n) != Some(InputKind::Hidden),
        _ => false,
    }
}

/// Position of `n` in the sequential focus order: `Some(i)` where `i > 0` is an
/// explicit positive `tabindex`, `Some(0)` is `tabindex="0"` or a natively
/// focusable element with no `tabindex`, `None` = not in the order
/// (`tabindex` &lt; 0, not focusable, or `disabled`).
pub(crate) fn tab_index(dom: &Dom, n: NodeId) -> Option<i32> {
    let el = dom.node(n).as_element()?;
    if dom.is_disabled(n) {
        return None;
    }
    if el.attr(ident::TABINDEX).is_none()
        && crate::popup::menu_item(dom, n)
        && dom
            .ancestors(n)
            .find(|&a| dom.has_state(a, StateKind::Popup))
            .is_some_and(|root| crate::popup::command_menu(dom, root) || !is_interactive(dom, n))
    {
        return None;
    }
    match el.attr(ident::TABINDEX) {
        Some(t) => match t.trim().parse::<i32>() {
            Ok(v) if v < 0 => None,
            Ok(v) => Some(v),
            Err(_) => Some(0), // present but unparseable -> treat as 0
        },
        None => is_focusable(dom, n).then_some(0),
    }
}

fn held_mask(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => buttons::LEFT,
        MouseButton::Right => buttons::RIGHT,
        MouseButton::Middle => buttons::MIDDLE,
        _ => 0,
    }
}

/// Scroll delta for the standard navigation keys, or `None`.
fn scroll_key_delta(key: &Key, vp: rwg_geom::Size) -> Option<(f32, f32)> {
    const LINE: f32 = 40.0;
    if key.ch() == Some(' ') {
        return Some((0.0, vp.h * 0.9));
    }
    Some(match key.named()? {
        NamedKey::ArrowDown => (0.0, LINE),
        NamedKey::ArrowUp => (0.0, -LINE),
        NamedKey::ArrowRight => (LINE, 0.0),
        NamedKey::ArrowLeft => (-LINE, 0.0),
        NamedKey::PageDown => (0.0, vp.h * 0.9),
        NamedKey::PageUp => (0.0, -vp.h * 0.9),
        NamedKey::Home => (0.0, -1.0e9),
        NamedKey::End => (0.0, 1.0e9),
        _ => return None,
    })
}
