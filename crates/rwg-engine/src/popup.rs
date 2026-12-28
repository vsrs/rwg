//! Shared select/SplitButton popup lifecycle and hierarchy (ADR-0291/0292), with interactive
//! SplitButton controls and command defaults (ADR-0288).

use rwg_value::names::ident;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use rwg_dom::{ButtonKind, Dom, NodeId, StateKind};
use rwg_geom::{Point, Size};

use crate::behavior::DeferredAction;
use crate::events::input::{is_focusable, is_interactive, tab_index};
use crate::views::View;
use crate::{
    CommandData, DocInner, Document, Event, EventData, EventKind, Key, Modifiers, NamedKey,
    ViewRequest,
};

#[derive(Clone, Copy)]
pub(crate) struct Popup {
    pub instance: PopupInstance,
    keyboard: bool,
    current: Option<NodeId>,
    pointer: Option<(Option<NodeId>, Point)>,
}

/// Cold storage, allocated when a select/SplitButton popup needs it.
#[derive(Default)]
pub(crate) struct PopupState {
    pub stack: Vec<Popup>,
    pub(crate) opening: bool,
    closing: Vec<PopupInstance>,
    roots: HashSet<NodeId>,
    automatic_disabled: HashSet<NodeId>,
    items_dirty: bool,
}

// A load replaces the DOM and can reuse its node IDs. Native callbacks must
// still identify their old instance, including across documents/windows.
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopupKind {
    Split,
    Select,
}

/// Shared native lifecycle; only controllers keep focus/selection state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PopupInstance {
    pub root: NodeId,
    pub owner: NodeId,
    pub serial: u64,
    pub opened: bool,
    closed: bool,
    pub kind: PopupKind,
    /// Parent root and serial; an old child cannot block a reopened parent.
    pub parent: Option<(NodeId, u64)>,
}

impl PopupInstance {
    pub(crate) fn new(owner: NodeId, root: NodeId, kind: PopupKind) -> Self {
        Self {
            owner,
            root,
            kind,
            parent: None,
            serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
            opened: false,
            closed: false,
        }
    }

    fn target(self) -> NodeId {
        match self.kind {
            PopupKind::Split => self.root,
            PopupKind::Select => self.owner,
        }
    }
}

pub(crate) struct PopupActivation {
    popup: Popup,
    value: String,
}

pub(crate) fn connected(dom: &Dom, node: NodeId) -> bool {
    dom.get(node).is_some()
        && (node == dom.document() || dom.ancestors(node).any(|n| n == dom.document()))
}

pub(crate) fn contains(dom: &Dom, root: NodeId, node: NodeId) -> bool {
    dom.get(node).is_some() && (root == node || dom.ancestors(node).any(|n| n == root))
}

fn immediate_item(dom: &Dom, node: NodeId) -> bool {
    dom.get(node)
        .and_then(|n| n.as_element())
        .is_some_and(|el| el.name == ident::LI)
        && dom
            .parent(node)
            .and_then(|p| dom.get(p))
            .and_then(|p| p.as_element())
            .is_some_and(|el| el.name == ident::MENU)
}

/// Fit an adjacent popup to a monitor work area, in one consistent coordinate
/// space. Align inline-start, flip above when it has more room, and clip size.
/// Hosts may pass physical pixels or DIPs (ADR-0288).
pub fn popup_placement(
    anchor: rwg_geom::Rect,
    desired: Size,
    work: rwg_geom::Rect,
    rtl: bool,
) -> rwg_geom::Rect {
    let width = desired.w.max(anchor.w).max(1.0).min(work.w.max(1.0));
    let below = (work.bottom() - anchor.bottom()).max(0.0);
    let above = (anchor.y - work.y).max(0.0);
    let up = desired.h > below && above > below;
    let room = if up { above } else { below };
    let height = desired.h.max(1.0).min(room.max(1.0)).min(work.h.max(1.0));
    let x = (if rtl {
        anchor.right() - width
    } else {
        anchor.x
    })
    .clamp(work.x, (work.right() - width).max(work.x));
    let y = (if up {
        anchor.y - height
    } else {
        anchor.bottom()
    })
    .clamp(work.y, (work.bottom() - height).max(work.y));
    rwg_geom::Rect::new(x, y, width, height)
}

pub(crate) fn menu_item(dom: &Dom, node: NodeId) -> bool {
    immediate_item(dom, node)
        || dom
            .get_attribute(node, ident::ROLE)
            .is_some_and(|r| r.eq_ignore_ascii_case(ident::MENUITEM))
}

pub(crate) fn command_menu(dom: &Dom, root: NodeId) -> bool {
    let role = dom.get_attribute(root, ident::ROLE).unwrap_or("");
    if role.eq_ignore_ascii_case(ident::DIALOG) || role.eq_ignore_ascii_case(ident::ALERTDIALOG) {
        return false;
    }
    role.eq_ignore_ascii_case(ident::MENU)
        || dom
            .get(root)
            .and_then(|n| n.as_element())
            .is_some_and(|e| e.name == ident::MENU)
}

impl DocInner {
    pub(crate) fn popup_instance(&self, root: NodeId) -> Option<PopupInstance> {
        self.popups
            .as_ref()
            .and_then(|s| s.stack.iter().find(|p| p.instance.root == root))
            .map(|p| p.instance)
            .filter(|p| p.root == root)
            .or_else(|| {
                self.picker
                    .as_ref()
                    .map(|p| p.instance)
                    .filter(|p| p.root == root)
            })
    }

    /// Ownership follows the opener's active DOM view, not the authored
    /// popup root's parentage (ADR-0292).
    pub(crate) fn popup_parent_for(&self, owner: NodeId) -> Option<PopupInstance> {
        std::iter::once(owner)
            .chain(self.dom.ancestors(owner))
            .find_map(|n| self.popup_instance(n))
    }

    pub(crate) fn popup_branch_after(&self, parent: Option<NodeId>) -> Option<NodeId> {
        let stack = &self.popups.as_ref()?.stack;
        let at = match parent {
            Some(root) => stack.iter().position(|p| p.instance.root == root)? + 1,
            None => 0,
        };
        stack.get(at).map(|p| p.instance.root)
    }

    pub(crate) fn begin_popup_view(&mut self, instance: PopupInstance, size: Size) {
        self.el_set_state(instance.owner, StateKind::OwnsPopup, true);
        self.el_set_state(instance.root, StateKind::Popup, true);
        self.views.push(View {
            root: instance.root,
            surface_frame: false,
            resized: false,
            size,
            #[cfg(feature = "a11y")]
            title: String::new(),
        });
        self.needs_layout = true;
        self.needs_paint = true;
        self.dirty_flag.set(true);
    }

    pub(crate) fn end_popup_view(&mut self, instance: PopupInstance) {
        self.popup_state().closing.push(instance);
        self.views.retain(|v| v.root != instance.root);
        for (node, state) in [
            (instance.root, StateKind::Popup),
            (instance.owner, StateKind::OwnsPopup),
        ] {
            if self.dom.get(node).is_some() {
                self.el_set_state(node, state, false);
            }
        }
        if self.pointer_view == Some(instance.root) {
            self.pointer_view = None;
        }
        self.view_requests.push(ViewRequest::PopupClose {
            root: instance.root,
            serial: instance.serial,
        });
        self.needs_layout = true;
        self.needs_paint = true;
        self.dirty_flag.set(true);
    }
    fn set_popup_current(&mut self, item: Option<NodeId>) {
        let Some(popup) = self.popups.as_mut().and_then(|s| s.stack.last_mut()) else {
            return;
        };
        let old = popup.current;
        if old == item {
            return;
        }
        popup.current = item;
        if let Some(old) = old.filter(|&n| self.dom.get(n).is_some()) {
            self.el_set_state(old, StateKind::KeyboardHover, false);
        }
        if let Some(item) = item {
            self.el_set_state(item, StateKind::KeyboardHover, true);
        }
    }

    pub(crate) fn popup_state(&mut self) -> &mut PopupState {
        self.popups.get_or_insert_with(Default::default)
    }

    pub(crate) fn popup_root_for(&self, owner: NodeId) -> Option<NodeId> {
        if self.dom.button_kind(owner) != Some(ButtonKind::Split) {
            return None;
        }
        let id = self.dom.get_attribute(owner, ident::MENU)?;
        self.dom
            .element_by_id(id)
            .filter(|&n| self.dom.get_attribute(n, ident::POPUP).is_some())
    }

    fn popup_pair_valid(&self, owner: NodeId, root: NodeId) -> bool {
        !self.dom.is_disabled(owner)
            && !self.is_inert(owner)
            && connected(&self.dom, owner)
            && connected(&self.dom, root)
            && !contains(&self.dom, owner, root)
            && !contains(&self.dom, root, owner)
            && self.popup_root_for(owner) == Some(root)
            && self.layout.get(owner).is_some()
            && self
                .styles
                .get(&owner)
                .is_some_and(|s| s.visibility == rwg_css::properties::Visibility::Visible)
    }

    pub(crate) fn close_invalid_popup(&mut self) {
        self.close_invalid_picker();
        let invalid = self.popups.as_ref().and_then(|s| {
            s.stack
                .iter()
                .find(|p| !self.popup_pair_valid(p.instance.owner, p.instance.root))
                .map(|p| p.instance.root)
        });
        if let Some(root) = invalid {
            self.close_popup_logical(root);
        }
        if let Some(p) = self.popups.as_ref().and_then(|s| s.stack.last().copied())
            && let Some(item) = p.current
            && (self.item_at(p.instance.root, item) != Some(item)
                || self.layout.get(item).is_none()
                || self.is_inert(item))
        {
            self.set_popup_current(None);
        }
    }

    pub(crate) fn register_popup(&mut self, owner: NodeId) {
        if let Some(root) = self.popup_root_for(owner) {
            let state = self.popup_state();
            state.roots.insert(root);
            state.items_dirty = true;
        }
    }

    /// Public author writes take ownership even when the attribute is unchanged.
    pub(crate) fn popup_attribute_written(&mut self, node: NodeId, name: &str) {
        if let Some(state) = &mut self.popups {
            state.items_dirty = true;
            if name.eq_ignore_ascii_case(ident::DISABLED) {
                state.automatic_disabled.remove(&node);
            }
        }
    }

    pub(crate) fn popup_structure_changed(&mut self) {
        if let Some(state) = &mut self.popups {
            state.items_dirty = true;
        }
    }

    /// Normalize only after content changes, never on every hover/frame.
    pub(crate) fn normalize_popup_items(&mut self) {
        self.close_invalid_popup();
        let Some(state) = &mut self.popups else {
            return;
        };
        if !state.items_dirty {
            return;
        }
        state.roots.retain(|&root| connected(&self.dom, root));
        let missing: HashSet<NodeId> = state
            .roots
            .iter()
            .flat_map(|&root| self.dom.descendants_iter(root))
            .filter(|&n| {
                immediate_item(&self.dom, n) && self.dom.get_attribute(n, ident::VALUE).is_none()
            })
            .collect();
        let release: Vec<_> = state
            .automatic_disabled
            .iter()
            .copied()
            .filter(|n| !missing.contains(n))
            .collect();
        for node in release {
            self.popups
                .as_mut()
                .unwrap()
                .automatic_disabled
                .remove(&node);
            if self.dom.get(node).is_some() {
                self.el_remove_attr(node, ident::DISABLED);
            }
        }
        for node in missing {
            if self.dom.get_attribute(node, ident::DISABLED).is_none() {
                self.el_set_attr(node, ident::DISABLED, "");
                self.popups
                    .as_mut()
                    .unwrap()
                    .automatic_disabled
                    .insert(node);
            }
        }
        self.popups.as_mut().unwrap().items_dirty = false;
    }

    pub(crate) fn close_popup_logical(&mut self, root: NodeId) -> bool {
        if self
            .picker
            .as_ref()
            .is_some_and(|p| p.instance.root == root)
        {
            self.close_picker();
            return true;
        }
        let Some(at) = self
            .popups
            .as_ref()
            .and_then(|s| s.stack.iter().position(|p| p.instance.root == root))
        else {
            return false;
        };
        let popup = self.popups.as_ref().unwrap().stack[at];
        let mut closed_roots = smallvec::SmallVec::<[NodeId; 2]>::new();
        if let Some(p) = &self.picker {
            closed_roots.push(p.instance.root);
            self.close_picker();
        }
        while self.popups.as_ref().unwrap().stack.len() > at {
            let closed = self.popups.as_mut().unwrap().stack.pop().unwrap();
            closed_roots.push(closed.instance.root);
            if let Some(item) = closed.current.filter(|&n| self.dom.get(n).is_some()) {
                self.el_set_state(item, StateKind::KeyboardHover, false);
            }
            self.end_popup_view(closed.instance);
        }
        let closed_focus = self
            .focused
            .filter(|&n| closed_roots.iter().any(|&r| contains(&self.dom, r, n)));
        self.deferred.push(DeferredAction {
            is_default_action: false,
            run: Box::new(move |doc| {
                doc.restore_popup_focus(popup.instance, closed_focus, popup.keyboard, &closed_roots)
            }),
        });
        self.dirty_flag.set(true);
        true
    }

    pub(crate) fn popup_nodes_removed(&mut self, nodes: &[NodeId]) {
        self.picker_nodes_removed(nodes);
        let popup = self.popups.as_ref().and_then(|s| {
            s.stack
                .iter()
                .find(|p| {
                    nodes
                        .iter()
                        .any(|&n| n == p.instance.root || n == p.instance.owner)
                })
                .copied()
        });
        if let Some(p) = popup {
            self.close_popup_logical(p.instance.root);
        }
        if let Some(state) = &mut self.popups {
            state.items_dirty = true;
            for node in nodes {
                state.roots.remove(node);
                state.automatic_disabled.remove(node);
            }
        }
    }

    /// A hit in the button's inline-end region, in viewport coordinates.
    pub(crate) fn split_hit(&self, target: NodeId, pos: Point) -> Option<(NodeId, bool)> {
        let owner = std::iter::once(target)
            .chain(self.dom.ancestors(target))
            .find(|&n| self.dom.button_kind(n) == Some(ButtonKind::Split))?;
        if self.dom.is_disabled(owner) {
            return None;
        }
        let layout = self.layout.get(owner)?;
        let style = self.styles.get(&owner)?;
        let offset = self.viewport_offset_of(owner);
        let bounds = layout
            .border_box
            .translate(Point::new(-offset.x, -offset.y));
        let arrow_width = (style.font_size * 1.75).min(bounds.w).max(0.0);
        let arrow = if style.direction.is_rtl() {
            pos.x < bounds.x + arrow_width
        } else {
            pos.x >= bounds.right() - arrow_width
        };
        Some((owner, arrow))
    }

    fn item_at(&self, root: NodeId, target: NodeId) -> Option<NodeId> {
        if !contains(&self.dom, root, target) {
            return None;
        }
        for node in std::iter::once(target).chain(self.dom.ancestors(target)) {
            if menu_item(&self.dom, node) {
                return (!self.dom.is_disabled(node)).then_some(node);
            }
            if node == root || is_interactive(&self.dom, node) {
                break;
            }
        }
        None
    }

    pub(crate) fn popup_activation(&self, event: &Event) -> Option<PopupActivation> {
        if !event.is(EventKind::Click) {
            return None;
        }
        if self.picker.is_some() {
            return None;
        }
        let root = std::iter::once(event.target)
            .chain(self.dom.ancestors(event.target))
            .find(|&n| self.dom.has_state(n, StateKind::Popup))?;
        let popup = self
            .popups
            .as_ref()?
            .stack
            .iter()
            .find(|p| p.instance.root == root)
            .copied()?;
        let item = self.item_at(popup.instance.root, event.target)?;
        Some(PopupActivation {
            popup,
            value: self
                .dom
                .get_attribute(item, ident::VALUE)
                .unwrap_or("")
                .to_owned(),
        })
    }
}

impl Document {
    pub(crate) fn prepare_popup_parent(&mut self, owner: NodeId) -> Option<PopupInstance> {
        let parent = self.inner.borrow().popup_parent_for(owner);
        self.close_select_picker();
        let close = self
            .inner
            .borrow()
            .popup_branch_after(parent.map(|p| p.root));
        if let Some(root) = close {
            self.close_popup(root);
        }
        parent
    }

    /// The active popup owning this popup, independently of DOM parentage.
    pub fn popup_parent(&self, root: NodeId) -> Option<NodeId> {
        self.inner
            .borrow()
            .popup_instance(root)
            .and_then(|p| p.parent.map(|(root, _)| root))
    }

    /// Dismiss every popup in this document, descendants before ancestors.
    pub fn close_popups(&mut self) {
        let root = {
            let d = self.inner.borrow();
            d.popups
                .as_ref()
                .and_then(|s| s.stack.first().map(|p| p.instance.root))
                .or_else(|| d.picker.as_ref().map(|p| p.instance.root))
        };
        if let Some(root) = root {
            self.close_popup(root);
        }
    }

    /// Whether this native popup callback belongs to the current instance.
    /// Shared by select and SplitButton; safe across document replacement.
    pub fn is_popup_instance(&self, root: NodeId, serial: u64) -> bool {
        self.inner
            .borrow()
            .popup_instance(root)
            .is_some_and(|p| p.serial == serial)
    }
    /// The top SplitButton popup: owner, root and instance serial (ADR-0292).
    /// A select list, when open, is reported separately by select_picker().
    pub fn popup(&self) -> Option<(NodeId, NodeId, u64)> {
        self.inner
            .borrow()
            .popups
            .as_ref()?
            .stack
            .last()
            .map(|p| (p.instance.owner, p.instance.root, p.instance.serial))
    }

    /// Open the connected root named by a SplitButton's menu ID. An already
    /// open owner toggles closed. Hosts must enable window views. Initial
    /// focus follows the last key/pointer input, as el.focus() does (ADR-0290).
    pub fn open_popup(&mut self, owner: NodeId) -> bool {
        self.open_popup_with_keyboard(owner, self.interaction.keyboard_last)
    }

    pub(crate) fn open_popup_with_keyboard(&mut self, owner: NodeId, keyboard: bool) -> bool {
        let (root, existing) = {
            let d = self.inner.borrow();
            if !(d.window_views || d.split_popup_views)
                || d.dom.is_disabled(owner)
                || d.popups.as_ref().is_some_and(|p| p.opening)
            {
                return false;
            }
            let Some(root) = d.popup_root_for(owner) else {
                return false;
            };
            if !d.popup_pair_valid(owner, root) {
                return false;
            }
            let existing = d.popup_instance(root);
            if d.is_view_root(root) && existing.is_none_or(|p| p.owner != owner) {
                return false;
            }
            (root, existing)
        };
        if existing.is_some() {
            self.close_popup(root);
            return false;
        }
        let parent = self.prepare_popup_parent(owner);
        self.inner.borrow_mut().register_popup(owner);
        self.inner.borrow_mut().popup_state().opening = true;
        let canceled = self.dispatch_event(Event::new(EventKind::BeforePopup, root));
        let mut d = self.inner.borrow_mut();
        d.popup_state().opening = false;
        if canceled
            || !d.popup_pair_valid(owner, root)
            || d.is_view_root(root)
            || parent.is_some_and(|p| {
                d.popup_instance(p.root)
                    .is_none_or(|n| n.serial != p.serial)
            })
        {
            return false;
        }
        d.normalize_popup_items();
        let mut instance = PopupInstance::new(owner, root, PopupKind::Split);
        instance.parent = parent.map(|p| (p.root, p.serial));
        let serial = instance.serial;
        let state = d.popup_state();
        if state.stack.capacity() == 0 {
            state.stack.reserve_exact(1);
        }
        state.stack.push(Popup {
            instance,
            keyboard,
            current: None,
            pointer: None,
        });
        d.begin_popup_view(instance, Size::new(240.0, 160.0));
        d.view_requests.push(ViewRequest::Popup {
            root,
            anchor: owner,
            serial,
        });
        true
    }

    /// Close a select or SplitButton popup. Authored DOM is preserved;
    /// select's generated list is discarded. Hosts acknowledge destruction
    /// with popup_closed. Repeated closes return false.
    pub fn close_popup(&mut self, root: NodeId) -> bool {
        let closed = self.inner.borrow_mut().close_popup_logical(root);
        if closed {
            self.drain_deferred(false);
        }
        closed
    }

    fn restore_popup_focus(
        &mut self,
        popup: PopupInstance,
        closed_focus: Option<NodeId>,
        keyboard: bool,
        roots: &[NodeId],
    ) {
        if self.inner.borrow().popup_instance(popup.root).is_some() {
            return;
        }
        let focus = self.focused();
        let restore = {
            let d = self.inner.borrow();
            focus.is_some_and(|n| {
                Some(n) == closed_focus || roots.iter().any(|&r| contains(&d.dom, r, n))
            })
        };
        if restore {
            let target = {
                let d = self.inner.borrow();
                (connected(&d.dom, popup.owner)
                    && !d.dom.is_disabled(popup.owner)
                    && !d.is_inert(popup.owner)
                    && d.layout.get(popup.owner).is_some()
                    && d.styles
                        .get(&popup.owner)
                        .is_some_and(|s| s.visibility == rwg_css::properties::Visibility::Visible))
                .then_some(popup.owner)
            };
            self.set_focus(target, keyboard);
        }
        if let Some(capture) = self.pointer_capture_element()
            && {
                let d = self.inner.borrow();
                d.dom.get(capture).is_none() || roots.iter().any(|&r| contains(&d.dom, r, capture))
            }
        {
            self.release_pointer_capture(capture);
        }
    }

    /// Host acknowledgment after the popup has a window, size and layout.
    /// Returns false for a stale or already closed instance.
    pub fn popup_opened(&mut self, root: NodeId, serial: u64) -> bool {
        let select = {
            let mut d = self.inner.borrow_mut();
            d.picker
                .as_mut()
                .filter(|p| {
                    p.instance.root == root && p.instance.serial == serial && !p.instance.opened
                })
                .map(|p| {
                    p.instance.opened = true;
                    p.instance.owner
                })
        };
        if let Some(select) = select {
            self.dispatch_event(Event::new(EventKind::PopupOpened, select).not_cancelable());
            return self.is_popup_instance(root, serial);
        }
        let keyboard = {
            let mut d = self.inner.borrow_mut();
            let Some(p) = d.popups.as_mut().and_then(|s| {
                s.stack
                    .iter_mut()
                    .find(|p| p.instance.root == root && p.instance.serial == serial)
            }) else {
                return false;
            };
            if p.instance.root != root || p.instance.serial != serial || p.instance.opened {
                return false;
            }
            p.instance.opened = true;
            p.keyboard
        };
        if keyboard
            && self.select_picker().is_none()
            && self.popup().is_some_and(|(_, r, _)| r == root)
        {
            let focus = {
                let d = self.inner.borrow();
                let usable = |n: NodeId| {
                    d.layout.get(n).is_some() && !d.dom.is_disabled(n) && !d.is_inert(n)
                };
                let nodes = || d.dom.descendants_iter(root).filter(|&n| usable(n));
                nodes()
                    .find(|&n| {
                        d.dom.get_attribute(n, ident::AUTOFOCUS).is_some()
                            && (is_focusable(&d.dom, n) || menu_item(&d.dom, n))
                    })
                    .or_else(|| nodes().find(|&n| is_focusable(&d.dom, n) || menu_item(&d.dom, n)))
                    .unwrap_or(root)
            };
            self.set_focus(Some(focus), true);
            let mut d = self.inner.borrow_mut();
            if d.popups
                .as_ref()
                .and_then(|s| s.stack.last().copied())
                .is_some_and(|p| p.instance.root == root && p.instance.serial == serial)
            {
                let item = d.item_at(root, focus);
                d.set_popup_current(item);
            }
        }
        self.dispatch_event(Event::new(EventKind::PopupOpened, root).not_cancelable());
        self.is_popup_instance(root, serial)
    }

    /// Host acknowledgment of one native popup's destruction. Stale and
    /// duplicate acknowledgments never close a newer popup instance.
    pub fn popup_closed(&mut self, root: NodeId, serial: u64) {
        if self.is_popup_instance(root, serial) {
            self.close_popup(root);
        }
        {
            let mut d = self.inner.borrow_mut();
            let Some(state) = &mut d.popups else { return };
            let Some(old) = state
                .closing
                .iter_mut()
                .find(|p| p.root == root && p.serial == serial)
            else {
                return;
            };
            old.closed = true;
        }
        loop {
            let target = {
                let mut d = self.inner.borrow_mut();
                let Some(state) = &mut d.popups else { return };
                let Some(at) = state.closing.iter().position(|p| {
                    p.closed
                        && !state
                            .closing
                            .iter()
                            .any(|child| child.parent == Some((p.root, p.serial)))
                }) else {
                    return;
                };
                let old = state.closing.remove(at);
                let target = old.target();
                let reopened = d
                    .popups
                    .as_ref()
                    .is_some_and(|s| s.stack.iter().any(|p| p.instance.target() == target))
                    || d.picker
                        .as_ref()
                        .is_some_and(|p| p.instance.target() == target);
                (old.opened && !reopened && connected(&d.dom, target)).then_some(target)
            };
            if let Some(target) = target {
                self.dispatch_event(Event::new(EventKind::PopupClosed, target).not_cancelable());
            }
        }
    }

    /// Roll back an instance whose host could not create its native view.
    pub fn popup_failed(&mut self, root: NodeId, serial: u64) {
        if self.is_popup_instance(root, serial) {
            self.close_popup(root);
        }
        self.popup_closed(root, serial);
    }

    pub(crate) fn finish_popup_activation(&mut self, activation: PopupActivation, canceled: bool) {
        let p = activation.popup;
        if self.is_popup_instance(p.instance.root, p.instance.serial) {
            self.close_popup(p.instance.root);
        }
        if !canceled && connected(&self.inner.borrow().dom, p.instance.owner) {
            self.dispatch_event(
                Event::new(EventKind::Command, p.instance.owner)
                    .with_data(EventData::Command(CommandData {
                        value: activation.value,
                    }))
                    .not_cancelable(),
            );
        }
    }

    /// Dismiss branches outside a host hit target. None denotes outside
    /// this document; a surviving ancestor keeps its popup and descendants
    /// below the hit are closed (ADR-0292).
    pub fn popup_outside(&mut self, target: Option<NodeId>) {
        let close = {
            let d = self.inner.borrow();
            let chain = d.picker.iter().map(|p| p.instance).chain(
                d.popups
                    .iter()
                    .flat_map(|s| s.stack.iter().rev().map(|p| p.instance)),
            );
            let mut close = None;
            for popup in chain {
                if target.is_some_and(|n| {
                    contains(&d.dom, popup.root, n) || contains(&d.dom, popup.owner, n)
                }) {
                    break;
                }
                close = Some(popup.root);
            }
            close
        };
        // Close one snapshotted branch. Focus/lifecycle handlers may open a
        // new instance; the same outside press must not dismiss that instance.
        if let Some(root) = close {
            self.close_popup(root);
        }
    }

    /// Pointer highlight is independent of DOM focus. Do not let a repeated
    /// native move after layout/scroll replace the keyboard's current row.
    pub(crate) fn popup_pointer(&mut self, target: Option<NodeId>, pos: Point) {
        let focused = self.focused();
        let owner = {
            let mut d = self.inner.borrow_mut();
            let pointer = (d.pointer_view, pos);
            if d.picker.is_some() {
                return;
            }
            let Some(popup) = d.popups.as_mut().and_then(|s| s.stack.last_mut()) else {
                return;
            };
            if !popup.instance.opened || popup.pointer == Some(pointer) {
                return;
            }
            popup.pointer = Some(pointer);
            popup.keyboard = false;
            let (root, owner) = (popup.instance.root, popup.instance.owner);
            let item = target.and_then(|n| d.item_at(root, n));
            d.set_popup_current(item);
            // Moving over a command must not take focus from an editor.
            focused
                .filter(|&n| menu_item(&d.dom, n) && contains(&d.dom, root, n))
                .map(|_| owner)
        };
        if let Some(owner) = owner {
            self.set_focus(Some(owner), false);
        }
    }

    /// An IME owns the editor's key stream until it ends composition. Still
    /// deliver DOM key events, but do not run edit/menu defaults (ADR-0288).
    pub(crate) fn popup_is_composing(&self, target: NodeId) -> bool {
        self.interaction.composing && self.inner.borrow().popup_parent_for(target).is_some()
    }

    pub(crate) fn split_popup_key(
        &mut self,
        target: NodeId,
        key: &Key,
        mods: Modifiers,
        repeat: bool,
    ) -> bool {
        if !(key.is(NamedKey::F4) || (mods.alt && key.is(NamedKey::ArrowDown)))
            || self.inner.borrow().dom.button_kind(target) != Some(ButtonKind::Split)
        {
            return false;
        }
        if !repeat {
            self.open_popup(target);
        }
        true
    }

    pub(crate) fn popup_key(&mut self, key: &Key, mods: Modifiers) -> bool {
        if self.select_picker().is_some() {
            if key.is(NamedKey::Escape) {
                self.close_select_picker();
                return true;
            }
            return false;
        }
        let Some((owner, root, _)) = self.popup() else {
            return false;
        };
        if key.is(NamedKey::Escape) {
            self.close_popup(root);
            return true;
        }
        let focus = self.focused().unwrap_or(root);
        if focus != owner && !contains(&self.inner.borrow().dom, root, focus) {
            return false;
        }
        if key.is(NamedKey::F4) || (mods.alt && key.is(NamedKey::ArrowDown)) {
            self.close_popup(root);
            return true;
        }
        if key.is(NamedKey::Tab) {
            let controls: Vec<_> = {
                let d = self.inner.borrow();
                let mut stops: Vec<_> = d
                    .dom
                    .descendants_iter(root)
                    .enumerate()
                    .filter_map(|(i, n)| tab_index(&d.dom, n).map(|tab| (tab, i, n)))
                    .filter(|&(_, _, n)| d.layout.get(n).is_some() && !d.is_inert(n))
                    .collect();
                stops.sort_by_key(|&(tab, i, _)| (if tab > 0 { (0, tab) } else { (1, 0) }, i));
                stops.into_iter().map(|(_, _, n)| n).collect()
            };
            let next = controls.iter().position(|&n| n == focus).and_then(|at| {
                if mods.shift {
                    at.checked_sub(1)
                } else {
                    (at + 1 < controls.len()).then_some(at + 1)
                }
            });
            if let Some(at) = next {
                self.set_focus(Some(controls[at]), true);
                self.scroll_into_view(controls[at]);
            } else if !controls.is_empty() && !controls.contains(&focus) {
                let at = if mods.shift { controls.len() - 1 } else { 0 };
                self.set_focus(Some(controls[at]), true);
            } else {
                self.close_popup(root);
                self.set_focus(Some(owner), true);
                self.focus_next(!mods.shift);
            }
            return true;
        }
        let (item, in_editor) = {
            let d = self.inner.borrow();
            (
                d.popups
                    .as_ref()
                    .and_then(|s| s.stack.last().copied())
                    .and_then(|p| p.current)
                    .filter(|&n| d.item_at(root, n) == Some(n)),
                focus != root && focus != owner && d.item_at(root, focus).is_none(),
            )
        };
        if in_editor {
            return key.is(NamedKey::Enter);
        }
        if let Some(p) = self
            .inner
            .borrow_mut()
            .popups
            .as_mut()
            .and_then(|s| s.stack.last_mut())
        {
            p.keyboard = true;
        }
        if key.is(NamedKey::Enter) || key.ch() == Some(' ') {
            if let Some(item) = item {
                self.dispatch_event(Event::new(EventKind::Click, item));
            }
            return true;
        }
        let forward = key.is(NamedKey::ArrowDown);
        if !forward
            && !key.is(NamedKey::ArrowUp)
            && !key.is(NamedKey::Home)
            && !key.is(NamedKey::End)
        {
            return false;
        }
        let items: Vec<_> = {
            let d = self.inner.borrow();
            d.dom
                .descendants_iter(root)
                .filter(|&n| {
                    menu_item(&d.dom, n)
                        && !d.dom.is_disabled(n)
                        && d.layout.get(n).is_some()
                        && !d.is_inert(n)
                })
                .collect()
        };
        if !items.is_empty() {
            let previous = items.iter().position(|&n| Some(n) == item);
            let at = if key.is(NamedKey::Home) {
                0
            } else if key.is(NamedKey::End) {
                items.len() - 1
            } else if forward {
                previous.map_or(0, |at| (at + 1) % items.len())
            } else {
                previous.map_or(items.len() - 1, |at| (at + items.len() - 1) % items.len())
            };
            self.set_focus(Some(items[at]), true);
            self.inner.borrow_mut().set_popup_current(Some(items[at]));
            self.scroll_into_view(items[at]);
        }
        true
    }
}

#[cfg(test)]
mod tests;
