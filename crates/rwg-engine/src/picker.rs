//! A `<select>`'s dropdown as a view (ADR-0222). When the host shows views
//! in windows of their own (ADR-0188), opening a `<select>` builds a
//! `<rwg-picker>` element inside it - a copy of each `<option>`, the
//! selected one `:checked` - and asks the host for a dropdown window to
//! show it in ([`ViewRequest::Picker`](crate::ViewRequest::Picker)). The
//! list is part of the page's one document: the page's CSS styles it
//! (`select option`, `rwg-picker option:kbd-hover` for the current row),
//! its keys reach the `<select>`, which keeps the focus, and a click on a
//! row bubbles to it. Closing it removes the element. Without window views the `<select>` asks for a
//! popup as data instead (`PendingSelectPopup`, ADR-0057). The window-view
//! lifecycle targets the original select (ADR-0291); native callbacks carry
//! instance serials, including across document replacement.
//!
//! Each row starts with an `<rwg-check>` (hidden from assistive
//! technologies), holding a check mark in the chosen row: a theme that
//! shows it - macOS's menus check the chosen item (ADR-0256) - does with
//! no `::before`, which would make every element of every page compute
//! one.

use crate::popup::{PopupInstance, PopupKind, connected, contains};
use crate::views::ViewRequest;
use crate::{DocInner, Document, Event, EventKind};
use rwg_dom::{NodeId, StateKind};
use rwg_geom::{Point, Size};
use rwg_value::names::ident;

pub(crate) struct PickerRow {
    pub row: NodeId,
    pub original: NodeId,
}

/// Cold, per-open data. The row/original mapping survives until logical close;
/// no temporary row vectors are constructed while moving through the list.
pub(crate) struct Picker {
    pub instance: PopupInstance,
    pub invalid: bool,
    pub pointer: Option<Point>,
    pub rows: Vec<PickerRow>,
    pub current: Option<NodeId>,
    pub selected: Option<usize>,
}

impl DocInner {
    pub(crate) fn picker_owner_valid(&self, owner: NodeId) -> bool {
        connected(&self.dom, owner)
            && !self.dom.is_disabled(owner)
            && !self.is_inert(owner)
            && self
                .dom
                .get(owner)
                .and_then(|n| n.as_element())
                .is_some_and(|e| e.name == ident::SELECT)
            && self.layout.get(owner).is_some()
            && self
                .styles
                .get(&owner)
                .is_some_and(|s| s.visibility == rwg_css::properties::Visibility::Visible)
    }

    pub(crate) fn open_picker(&mut self, select: NodeId, keyboard: bool) {
        if self.picker.is_some() || !self.picker_owner_valid(select) {
            return;
        }
        let (options, selected) = crate::behavior::gather_options(&self.dom, select);
        if options.is_empty() {
            return;
        }
        let originals: Vec<NodeId> = self.dom.select_options(select).collect();
        let root = self.dom.create_element(ident::RWG_PICKER);
        let mut rows = Vec::with_capacity(originals.len());
        let mut last_group = None;
        let mut group_root = root;
        for (i, &o) in originals.iter().enumerate() {
            let group = self.dom.parent(o).filter(|&p| p != select);
            if group != last_group {
                group_root = if let Some(group) = group {
                    let copy = self.dom.create_element(ident::OPTGROUP);
                    let attrs = self
                        .dom
                        .node(group)
                        .as_element()
                        .unwrap()
                        .attributes
                        .iter()
                        .filter(|(name, _)| &**name != ident::ID)
                        .map(|(name, value)| (name.to_string(), value.to_string()))
                        .collect::<Vec<_>>();
                    for (name, value) in attrs {
                        self.dom.set_attribute(copy, &name, &value);
                    }
                    let label = self
                        .dom
                        .get_attribute(group, ident::LABEL)
                        .unwrap_or("")
                        .to_owned();
                    if self.dom.get_attribute(copy, ident::ROLE).is_none() {
                        self.dom.set_attribute(copy, ident::ROLE, ident::GROUP);
                    }
                    if self.dom.get_attribute(copy, ident::ARIA_LABEL).is_none() {
                        self.dom.set_attribute(copy, ident::ARIA_LABEL, &label);
                    }
                    let heading = self.dom.create_element(ident::RWG_OPTGROUP_LABEL);
                    self.dom
                        .set_attribute(heading, ident::ARIA_HIDDEN, ident::TRUE);
                    let text = self.dom.create_text(label);
                    self.dom.append_child(heading, text);
                    self.dom.append_child(copy, heading);
                    self.dom.append_child(root, copy);
                    copy
                } else {
                    root
                };
                last_group = group;
            }
            let row = self.dom.create_element(ident::OPTION);
            // its attributes but `id`, which stays the original's
            let attrs: Vec<(String, String)> = self
                .dom
                .node(o)
                .as_element()
                .map(|e| {
                    e.attributes
                        .iter()
                        .filter(|(n, _)| &**n != ident::ID)
                        .map(|(n, v)| (n.to_string(), v.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            for (n, v) in attrs {
                self.dom.set_attribute(row, &n, &v);
            }
            let check = self.dom.create_element(ident::RWG_CHECK);
            self.dom
                .set_attribute(check, ident::ARIA_HIDDEN, ident::TRUE);
            if Some(i) == selected {
                let mark = self.dom.create_text("\u{2713}".to_string());
                self.dom.append_child(check, mark);
            }
            self.dom.append_child(row, check);
            let text = self.dom.create_text(options[i].label.clone());
            self.dom.append_child(row, text);
            if Some(i) == selected {
                self.dom.set_state(row, StateKind::Checked, true);
            }
            self.dom.append_child(group_root, row);
            rows.push(PickerRow { row, original: o });
        }
        self.dom.append_child(select, root);

        let mut instance = PopupInstance::new(select, root, PopupKind::Select);
        instance.parent = self.popup_parent_for(select).map(|p| (p.root, p.serial));
        self.picker = Some(Box::new(Picker {
            instance,
            invalid: false,
            pointer: None,
            rows,
            current: None,
            selected,
        }));
        if keyboard {
            let chosen = selected
                .filter(|&i| {
                    !self
                        .dom
                        .is_disabled(self.picker.as_ref().unwrap().rows[i].row)
                })
                .or_else(|| {
                    self.picker
                        .as_ref()
                        .unwrap()
                        .rows
                        .iter()
                        .position(|r| !self.dom.is_disabled(r.row))
                });
            // An unmatched value remains unselected; all-disabled lists have
            // no current row. Do not silently repair application values.
            if selected.is_some()
                && let Some(i) = chosen
            {
                self.set_picker_current(i, true);
            }
        }
        self.begin_popup_view(instance, Size::new(200.0, 100.0));
        self.view_requests.push(ViewRequest::Picker {
            root,
            anchor: select,
            serial: instance.serial,
        });
        self.dom.mark_restyle_subtree(select);
    }

    pub(crate) fn close_picker(&mut self) {
        self.close_picker_reaping(true);
    }

    fn close_picker_reaping(&mut self, remove_root: bool) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        let instance = picker.instance;
        self.end_popup_view(instance);
        if remove_root && self.dom.get(instance.root).is_some() {
            let mut doomed = self.dom.descendants(instance.root);
            doomed.push(instance.root);
            self.reap_nodes(&doomed);
            self.dom.remove(instance.root);
        }
        if self.dom.get(instance.owner).is_some() {
            self.dom.mark_restyle_subtree(instance.owner);
        }
    }

    pub(crate) fn close_invalid_picker(&mut self) {
        if self.picker.as_ref().is_some_and(|p| {
            p.invalid
                || !self.picker_owner_valid(p.instance.owner)
                || self.dom.parent(p.instance.root) != Some(p.instance.owner)
        }) {
            self.close_picker();
        }
    }

    pub(crate) fn picker_nodes_removed(&mut self, nodes: &[NodeId]) {
        let Some(p) = self.picker.as_ref() else {
            return;
        };
        let reaping_root = nodes.contains(&p.instance.root);
        if reaping_root
            || nodes.contains(&p.instance.owner)
            || p.rows.iter().any(|r| nodes.contains(&r.original))
        {
            self.close_picker_reaping(!reaping_root);
        } else if nodes
            .iter()
            .any(|&n| contains(&self.dom, p.instance.root, n))
        {
            // A generated descendant is being removed. Let that mutation
            // finish before discarding the root; reject choices meanwhile.
            self.picker.as_mut().unwrap().invalid = true;
        }
    }

    /// Original edits close immediately; edits to generated nodes defer
    /// destruction until the current mutation has finished.
    pub(crate) fn picker_content_changed(&mut self, node: NodeId) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        if contains(&self.dom, p.instance.root, node) {
            p.invalid = true;
        } else if contains(&self.dom, p.instance.owner, node) {
            self.close_picker();
        }
    }

    pub(crate) fn picker_attribute_changed(&mut self, node: NodeId, name: &str) {
        if self.picker.as_ref().is_some_and(|p| {
            node != p.instance.owner
                || matches!(
                    name,
                    ident::VALUE | ident::DISABLED | ident::HIDDEN | ident::INERT
                )
        }) {
            self.picker_content_changed(node);
        }
    }

    pub(crate) fn picker_rows(&self) -> &[PickerRow] {
        self.picker.as_ref().map_or(&[], |p| p.rows.as_slice())
    }

    pub(crate) fn picker_current(&self) -> Option<usize> {
        let current = self.picker.as_ref()?.current?;
        self.picker_rows().iter().position(|r| r.row == current)
    }

    pub(crate) fn set_picker_row(&mut self, row: Option<NodeId>) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        let old = p.current;
        if old == row {
            return;
        }
        p.current = row;
        for (node, on) in [(old, false), (row, true)] {
            if let Some(node) = node.filter(|&n| self.dom.get(n).is_some()) {
                self.el_set_state(node, StateKind::KeyboardHover, on);
            }
        }
    }

    pub(crate) fn set_picker_current(&mut self, i: usize, forward: bool) -> Option<NodeId> {
        let rows = self.picker_rows();
        let mut at = i.min(rows.len().checked_sub(1)?);
        while self.dom.is_disabled(rows[at].row) {
            at = if forward {
                (at + 1 < rows.len()).then_some(at + 1)?
            } else {
                at.checked_sub(1)?
            };
        }
        let row = rows[at].row;
        self.set_picker_row(Some(row));
        Some(row)
    }

    pub(crate) fn picker_row_at(&self, node: NodeId) -> Option<NodeId> {
        let root = self.picker.as_ref()?.instance.root;
        std::iter::once(node)
            .chain(self.dom.ancestors(node))
            .find(|&n| {
                contains(&self.dom, root, n)
                    && self
                        .dom
                        .get(n)
                        .and_then(|n| n.as_element())
                        .is_some_and(|e| e.name == ident::OPTION)
            })
    }
}

impl Document {
    pub(crate) fn open_select_picker(&mut self, owner: NodeId, keyboard: bool) {
        let previous_parent = {
            let mut d = self.inner.borrow_mut();
            if d.picker.as_ref().is_some_and(|p| p.instance.owner == owner)
                || !d.picker_owner_valid(owner)
                || d.popups.as_ref().is_some_and(|s| s.opening)
            {
                return;
            }
            d.popup_state().opening = true;
            d.popup_parent_for(owner)
        };
        let canceled = self.dispatch_event(Event::new(EventKind::BeforePopup, owner));
        {
            let mut d = self.inner.borrow_mut();
            d.popup_state().opening = false;
            if canceled
                || !d.picker_owner_valid(owner)
                || previous_parent.is_some_and(|p| {
                    d.popup_instance(p.root)
                        .is_none_or(|n| n.serial != p.serial)
                })
            {
                return;
            }
        }
        let parent = self.prepare_popup_parent(owner);
        let mut d = self.inner.borrow_mut();
        if parent.is_some_and(|p| {
            d.popup_instance(p.root)
                .is_none_or(|n| n.serial != p.serial)
        }) {
            return;
        }
        d.open_picker(owner, keyboard);
        let opened = d.picker.as_ref().is_some_and(|p| p.instance.owner == owner);
        drop(d);
        if opened {
            self.set_focus(Some(owner), keyboard);
        }
    }

    /// The select and its generated popup root, if any (ADR-0222, ADR-0291).
    pub fn select_picker(&self) -> Option<(NodeId, NodeId)> {
        self.inner
            .borrow()
            .picker
            .as_ref()
            .map(|p| (p.instance.owner, p.instance.root))
    }

    /// Close the select's popup without changing its value. The host must
    /// acknowledge native closure with popup_closed(root, serial).
    pub fn close_select_picker(&mut self) {
        self.inner.borrow_mut().close_picker();
    }

    #[cfg(test)]
    pub(crate) fn pick_from_picker(&mut self, i: usize) -> bool {
        let row = self.inner.borrow().picker_rows().get(i).map(|r| r.row);
        row.is_some_and(|row| self.pick_from_picker_row(row))
    }

    pub(crate) fn pick_from_picker_row(&mut self, row: NodeId) -> bool {
        let selection = {
            let d = self.inner.borrow();
            let Some(p) = d.picker.as_ref() else {
                return false;
            };
            if p.invalid {
                return false;
            }
            let Some(entry) = p.rows.iter().find(|r| r.row == row) else {
                return false;
            };
            let owner = p.instance.owner;
            let original = entry.original;
            if !d.picker_owner_valid(owner)
                || d.dom.option_select(original) != Some(owner)
                || d.dom.is_disabled(original)
                || d.dom.is_disabled(row)
            {
                return false;
            }
            let value = d.dom.option_value(original).into_owned();
            (owner, value)
        };
        self.inner.borrow_mut().close_picker();
        self.set_value_fire_change(selection.0, &selection.1)
    }
}

#[cfg(test)]
mod tests;
