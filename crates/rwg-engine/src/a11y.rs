//! The accessibility tree (ADR-0201, feature `a11y`): the document as an
//! [`accesskit`] tree for a platform adapter (`rwg-win`'s, UI Automation)
//! to publish, and the actions an assistive technology asks for.
//!
//! The tree follows the DOM. An element becomes a node with a role from
//! its tag (or its `role` attribute), a name, its states and its box; one
//! that has no role of its own is a generic container, which the adapter
//! leaves out and lifts its children through. A text node is a label.
//! Controls, links, headings and images are leaves: their content is
//! their name. Nothing that isn't rendered is in the tree: `display:
//! none`, `aria-hidden="true"` and inert subtrees (a modal dialog's
//! background, ADR-0185) are left out.
//!
//! The tree is built whole, and only while an assistive technology is
//! listening: the adapter asks for it then, and after a pump that changed
//! something the host sends what differs from the tree it sent last
//! ([`AccessibilitySent`], ADR-0209). A document no one reads pays
//! nothing.

use rwg_value::names::ident;
use std::collections::HashMap;

use accesskit::{
    Action, ActionRequest, Affine, AriaCurrent, HasPopup, Live, Node, NodeId as AkId, Orientation,
    Rect as AkRect, Role, TextDirection, TextPosition, TextSelection, Toggled, TreeId, TreeInfo,
    TreeUpdate,
};
use rwg_css::properties::{Display, Visibility};
use rwg_dom::{ButtonKind, InputKind, NodeId, StateKind};
use rwg_geom::Size;
use slotmap::{Key, KeyData};
use unicode_segmentation::UnicodeSegmentation;

use crate::events::input::{is_focusable, labeled_control};
use crate::events::{Event, EventKind};
use crate::{DocInner, Document};

pub(crate) fn next_revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(PartialEq)]
struct Snapshot {
    revision: u64,
    dom: u64,
    scale: u64,
    view: Option<NodeId>,
    focus: Option<NodeId>,
}

struct Field {
    revision: u64,
    metadata: Node,
    reused: bool,
    visited: bool,
}

fn field_revision(d: &DocInner, n: NodeId) -> Option<u64> {
    let [a] = d.behaviors.get(&n)?.as_slice() else {
        return None;
    };
    a.ctl.field_text_revision()
}

/// The tree a host last sent its adapter (ADR-0209), so that
/// [`Document::accessibility_update`] sends only the nodes that changed.
/// One per adapter; [`whole`](Self::whole) records the tree the adapter
/// asked for first.
#[derive(Default)]
pub struct AccessibilitySent {
    /// each node sent, and the update that last saw it in the tree; by
    /// slot (no hashing: the diff is per node)
    nodes: slotmap::SecondaryMap<NodeId, (Node, u32)>,
    /// the same for text runs, whose ids aren't nodes' ([`run_id`])
    runs: HashMap<AkId, (Node, u32)>,
    generation: u32,
    fields: HashMap<NodeId, Field>,
    snapshot: Option<(Snapshot, AkId)>,
}

impl AccessibilitySent {
    /// Record `tree`, sent whole (the adapter's first), and hand it back.
    pub fn whole(&mut self, tree: TreeUpdate) -> TreeUpdate {
        self.snapshot = None;
        self.fields.clear();
        self.nodes.clear();
        self.runs.clear();
        self.generation = 0;
        for (id, node) in &tree.nodes {
            self.insert(*id, (node.clone(), 0));
        }
        tree
    }

    fn insert(&mut self, id: AkId, entry: (Node, u32)) {
        if is_run(id) {
            self.runs.insert(id, entry);
        } else {
            self.nodes.insert(node_id(id), entry);
        }
    }

    fn get_mut(&mut self, id: AkId) -> Option<&mut (Node, u32)> {
        if is_run(id) {
            self.runs.get_mut(&id)
        } else {
            self.nodes.get_mut(node_id(id))
        }
    }

    /// `tree` cut down to the nodes that differ from those sent. A node
    /// that left the tree needs nothing: its parent's children changed,
    /// and the adapter drops what no parent holds.
    fn changes(&mut self, tree: TreeUpdate) -> TreeUpdate {
        self.generation = self.generation.wrapping_add(1);
        let g = self.generation;
        let mut changed = Vec::new();
        let mut present = tree.nodes.len();
        self.fields.retain(|_, f| f.visited);
        for (id, field) in &self.fields {
            if field.reused
                && let Some((old, seen)) = self.nodes.get_mut(*id)
            {
                *seen = g;
                present += 1 + old.children().len();
            }
        }
        for (id, node) in tree.nodes {
            match self.get_mut(id) {
                Some((old, seen)) => {
                    *seen = g;
                    if *old != node {
                        changed.push((id, node.clone()));
                        *old = node;
                    }
                }
                None => {
                    changed.push((id, node.clone()));
                    self.insert(id, (node, g));
                }
            }
        }
        self.nodes.retain(|_, (_, seen)| *seen == g);
        // Avoid walking every run in a large unchanged field. When nodes
        // disappeared, preserve the runs owned by reused field slots.
        if self.nodes.len() + self.runs.len() != present {
            self.runs.retain(|id, (_, seen)| {
                *seen == g
                    || self
                        .fields
                        .iter()
                        .any(|(n, f)| f.reused && n.data().as_ffi() as u32 == id.0 as u32)
            });
        }
        TreeUpdate {
            nodes: changed,
            tree: None,
            ..tree
        }
    }
}

/// The accesskit id of `n`: its slot key, which a removed node never
/// hands on (the key's version changes).
fn ak_id(n: NodeId) -> AkId {
    AkId(n.data().as_ffi())
}

/// The node id an accesskit id is made of.
fn node_id(id: AkId) -> NodeId {
    NodeId::from(KeyData::from_ffi(id.0))
}

/// The node an accesskit id names, if it's still in the document.
fn node_of(d: &DocInner, id: AkId) -> Option<NodeId> {
    let n = node_id(id);
    d.dom.get(n).is_some().then_some(n)
}

impl Document {
    /// Native TreeItem selection intent. None replaces the selection; Some adds
    /// or removes one item without replacing the other selected identities.
    #[cfg(feature = "tree")]
    pub fn accessibility_tree_selection(&mut self, target: AkId, additive: Option<bool>) -> bool {
        #[cfg(feature = "vtree")]
        if let Some(changed) = self.virtual_tree_accessibility_selection(target, additive) {
            return changed;
        }
        let Some(node) = node_of(&self.inner.borrow(), target) else {
            return false;
        };
        self.tree_accessibility_selection(node, additive)
    }
    /// Effective accessibility focus, including an ARIA composite's active
    /// descendant. Hosts use it to publish keyboard movement without delay.
    pub fn accessibility_focus_node(&self) -> Option<NodeId> {
        let focus = self.focused()?;
        let d = self.inner.borrow();
        Some(
            d.dom
                .get_attribute(focus, ident::ARIA_ACTIVEDESCENDANT)
                .and_then(|id| d.dom.element_by_id(id))
                .filter(|&n| {
                    d.layout.get(n).is_some() && !d.is_inert(n) && d.view_of(n) == d.view_of(focus)
                })
                .unwrap_or(focus),
        )
    }
    /// The whole accessibility tree as an accesskit update (ADR-0201): the
    /// document node is its root, a window named by the `<title>`; boxes
    /// are in viewport DIPs, which the root's transform scales by `scale`
    /// (the host's DPI scale) into the window's client pixels.
    pub fn accessibility_tree(&self, scale: f64) -> TreeUpdate {
        self.tree_of(None, scale, None)
    }

    /// The accessibility tree of the view at `root`, shown in a window of
    /// its own (ADR-0188, ADR-0211): a window named by the view's title,
    /// the view in it, its boxes in the view's coordinates. The page's
    /// tree leaves the view out.
    pub fn accessibility_view_tree(&self, root: NodeId, scale: f64) -> TreeUpdate {
        self.tree_of(Some(root), scale, None)
    }

    /// [`accessibility_update`](Self::accessibility_update) for the view
    /// at `root`.
    pub fn accessibility_view_update(
        &self,
        root: NodeId,
        scale: f64,
        sent: &mut AccessibilitySent,
    ) -> TreeUpdate {
        self.tree_changes(Some(root), scale, sent)
    }

    /// Initialize an adapter and its revision cache with the page or a view.
    /// Use the same `sent` for subsequent incremental updates.
    pub fn accessibility_initial(
        &self,
        view: Option<NodeId>,
        scale: f64,
        sent: &mut AccessibilitySent,
    ) -> TreeUpdate {
        let mut fields = HashMap::new();
        let tree = sent.whole(self.tree_of(view, scale, Some(&mut fields)));
        sent.fields = fields;
        sent.snapshot = Some((self.accessibility_snapshot(view, scale), tree.focus));
        tree
    }

    /// The page's tree, or a view's.
    fn tree_of(
        &self,
        view: Option<NodeId>,
        scale: f64,
        fields: Option<&mut HashMap<NodeId, Field>>,
    ) -> TreeUpdate {
        let page_title = if view.is_none() { self.title() } else { None };
        let focus = self.interaction.focus;
        let mut d = self.inner.borrow_mut();
        let root = view.unwrap_or(d.root);
        // a view closed this frame: its node is gone now, its window only
        // when the host gets to the close - an empty window till then
        let gone = view.is_some_and(|r| !d.is_view_root(r));
        // someone reads: controls lay out what's beyond their view too, in
        // the next frame (ADR-0228)
        if !d.a11y_wanted {
            d.a11y_wanted = true;
            d.a11y_revision = next_revision();
            d.dirty_flag.set(true);
        }
        // a textarea's text lives in its behavior, not the DOM
        let textareas: Vec<NodeId> = if gone {
            Vec::new()
        } else {
            d.dom
                .descendants_iter(root)
                .filter(|&n| tag(&d, n) == Some(ident::TEXTAREA))
                .collect()
        };
        let mut values = HashMap::new();
        for n in textareas {
            if field_revision(&d, n).is_none()
                && let Some(v) = d.behavior_get_property(n, ident::VALUE)
            {
                values.insert(n, v.to_string());
            }
        }
        let d = &*d;
        let mut b = Builder {
            d,
            fields,
            labels: labels_of(d),
            values,
            nodes: Vec::new(),
            lang: None,
            view,
            #[cfg(feature = "table")]
            table_nodes: HashMap::new(),
            #[cfg(feature = "vtree")]
            tree_ids: HashMap::new(),
        };
        let (window_id, title, size, children) = match view {
            None => (ak_id(root), page_title, d.viewport, b.children(root)),
            Some(r) => {
                let v = d.views.iter().find(|v| v.root == r);
                (
                    view_window_id(r),
                    v.map(|v| v.title.clone()),
                    v.map_or(Size::ZERO, |v| v.size),
                    if gone {
                        Vec::new()
                    } else {
                        b.emit(r).into_iter().collect()
                    },
                )
            }
        };
        let mut window = Node::new(Role::Window);
        if let Some(t) = title.filter(|t| !t.is_empty()) {
            window.set_label(t);
        }
        window.set_transform(Affine::scale(scale));
        window.set_bounds(AkRect::new(0.0, 0.0, f64::from(size.w), f64::from(size.h)));
        window.set_children(children);
        #[cfg(feature = "vtree")]
        let focus = focus.map(|n| b.tree_ids.get(&n).copied().unwrap_or_else(|| ak_id(n)));
        #[cfg(not(feature = "vtree"))]
        let focus = focus.map(ak_id);
        let mut nodes = b.nodes;
        nodes.push((window_id, window));
        // the focus, if it's in the tree; the window otherwise
        let focus = focus
            .filter(|f| {
                nodes.iter().any(|(id, _)| id == f)
                    || b.fields.as_deref().is_some_and(|fields| {
                        fields
                            .iter()
                            .any(|(id, field)| field.reused && ak_id(*id) == *f)
                    })
            })
            .unwrap_or(window_id);
        let mut info = TreeInfo::new(window_id);
        info.toolkit_name = Some("rwg".into());
        info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate {
            nodes,
            tree: Some(info),
            tree_id: TreeId::ROOT,
            focus,
        }
    }

    /// What changed since the tree in `sent` (ADR-0209): the nodes that
    /// differ, and the focus. See ADR-0335 for snapshot reuse.
    pub fn accessibility_update(&self, scale: f64, sent: &mut AccessibilitySent) -> TreeUpdate {
        self.tree_changes(None, scale, sent)
    }

    fn accessibility_snapshot(&self, view: Option<NodeId>, scale: f64) -> Snapshot {
        let d = self.inner.borrow();
        Snapshot {
            revision: d.a11y_revision,
            dom: d.dom.layout_inputs_epoch(),
            scale: scale.to_bits(),
            view,
            focus: self.interaction.focus,
        }
    }

    fn tree_changes(
        &self,
        view: Option<NodeId>,
        scale: f64,
        sent: &mut AccessibilitySent,
    ) -> TreeUpdate {
        let snapshot = self.accessibility_snapshot(view, scale);
        if let Some((prev, focus)) = &sent.snapshot
            && snapshot == *prev
            && !self.needs_pump()
        {
            return TreeUpdate {
                nodes: Vec::new(),
                tree: None,
                tree_id: TreeId::ROOT,
                focus: *focus,
            };
        }
        for f in sent.fields.values_mut() {
            f.visited = false;
            f.reused = false;
        }
        let tree = self.tree_of(view, scale, Some(&mut sent.fields));
        sent.snapshot = Some((snapshot, tree.focus));
        sent.changes(tree)
    }

    /// Carry out an assistive technology's request (ADR-0201): focus,
    /// blur, click or scroll into view the element it names. A request
    /// for a node that's gone, or an action the tree didn't offer, does
    /// nothing. Whether the document needs a pump.
    pub fn accessibility_action(&mut self, req: &ActionRequest) -> bool {
        #[cfg(feature = "vtree")]
        if let Some(changed) = self.virtual_tree_accessibility_action(req) {
            return changed;
        }
        let (n, focusable, enabled) = {
            let d = self.inner.borrow();
            let Some(n) = node_of(&d, req.target_node) else {
                return false;
            };
            (n, is_focusable(&d.dom, n), !d.dom.is_disabled(n))
        };
        if req.action == Action::Click && enabled {
            self.popup_outside(Some(n));
        }
        #[cfg(feature = "table")]
        if enabled && self.table_accessibility_action(n, req.action) {
            return self.needs_pump();
        }
        #[cfg(feature = "tree")]
        if enabled && self.tree_accessibility_action(n, req.action) {
            return self.needs_pump();
        }
        match req.action {
            // type into a field, as the user would: `input`, then
            // `change` (ADR-0207)
            Action::SetValue if enabled => {
                let Some(accesskit::ActionData::Value(v)) = &req.data else {
                    return false;
                };
                let (is_textarea, read_only) = {
                    let d = self.inner.borrow();
                    (
                        tag(&d, n) == Some(ident::TEXTAREA),
                        d.dom.get_attribute(n, ident::READONLY).is_some(),
                    )
                };
                if read_only {
                    return false;
                }
                if is_textarea {
                    let set = self.inner.borrow_mut().behavior_set_property(
                        n,
                        ident::VALUE,
                        &rwg_value::Value::string(v),
                    );
                    if !matches!(set, Some(Ok(()))) {
                        return false;
                    }
                    self.dispatch_event(Event::new(EventKind::Input, n).not_cancelable());
                    self.dispatch_event(Event::new(EventKind::Change, n).not_cancelable());
                } else if !self.set_value_fire_change(n, v) {
                    return false;
                }
            }
            // put the caret or the selection where a reader asks
            // (ADR-0210)
            Action::SetTextSelection => {
                let Some(accesskit::ActionData::SetTextSelection(sel)) = &req.data else {
                    return false;
                };
                let (anchor, caret) = {
                    let d = self.inner.borrow();
                    let Some(ft) = field_text_of(&d, n) else {
                        return false;
                    };
                    let runs = runs_of(&ft);
                    match (
                        byte_at(&runs, n, &sel.anchor),
                        byte_at(&runs, n, &sel.focus),
                    ) {
                        (Some(a), Some(c)) => (a, c),
                        _ => return false,
                    }
                };
                if !self.select_field_text(n, anchor, caret) {
                    return false;
                }
            }
            Action::Expand
                if enabled && self.inner.borrow().dom.button_kind(n) == Some(ButtonKind::Split) =>
            {
                if !self.inner.borrow().dom.has_state(n, StateKind::OwnsPopup) {
                    self.open_popup_with_keyboard(n, true);
                }
            }
            Action::Collapse
                if enabled && self.inner.borrow().dom.button_kind(n) == Some(ButtonKind::Split) =>
            {
                let root = {
                    let d = self.inner.borrow();
                    d.popup_root_for(n)
                        .filter(|&r| d.popup_instance(r).is_some_and(|p| p.owner == n))
                };
                if let Some(root) = root {
                    self.close_popup(root);
                }
            }
            // a `<select>`'s list opens as for a click (ADR-0207)
            Action::Expand
                if enabled
                    && self
                        .inner
                        .borrow()
                        .dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| &*e.name == ident::SELECT) =>
            {
                self.request_select_popup_with_keyboard(n, true);
            }
            Action::Collapse
                if enabled && self.select_picker().is_some_and(|(owner, _)| owner == n) =>
            {
                self.close_select_picker();
            }
            // an option: picked
            Action::Click if enabled && self.pick_option(n) => {}
            // a slider / spin button steps as its arrow keys do
            Action::Increment | Action::Decrement if enabled => {
                let key = if req.action == Action::Increment {
                    crate::NamedKey::ArrowUp
                } else {
                    crate::NamedKey::ArrowDown
                };
                self.set_focus(Some(n), true);
                self.key_down(key, crate::Code::Unidentified, Default::default(), false);
            }
            Action::Focus if focusable => {
                self.set_focus(Some(n), true);
                self.scroll_into_view(n);
            }
            Action::Blur if self.focused() == Some(n) => {
                self.set_focus(None, false);
            }
            Action::Click if enabled => {
                self.dispatch_event(Event::new(EventKind::Click, n));
            }
            // a text node scrolls its element into view
            Action::ScrollIntoView => {
                let target = {
                    let d = self.inner.borrow();
                    std::iter::once(n)
                        .chain(d.dom.ancestors(n))
                        .find(|&a| d.layout.get(a).is_some())
                };
                if let Some(t) = target {
                    self.scroll_into_view(t);
                }
            }
            _ => return false,
        }
        self.needs_pump()
    }
}

impl Document {
    /// Have `n`'s control select `anchor..caret` (ADR-0210).
    fn select_field_text(&mut self, n: NodeId, anchor: usize, caret: usize) -> bool {
        let Some(mut list) = self.inner.borrow_mut().behaviors.remove(&n) else {
            return false;
        };
        let mut done = false;
        for a in &mut list {
            let mut d = self.inner.borrow_mut();
            let mut ctx = crate::BehaviorCtx {
                d: &mut d,
                dirty: &self.dirty_flag,
            };
            if a.ctl.select_text(n, anchor, caret, &mut ctx) {
                done = true;
                break;
            }
        }
        self.restore_behaviors(n, list);
        done
    }

    /// `n` is an `<option>` of a `<select>`: make it the select's value,
    /// firing `input` and `change` as the popup's pick does.
    fn pick_option(&mut self, n: NodeId) -> bool {
        let (select, value) = {
            let d = self.inner.borrow();
            let Some(select) = d.dom.option_select(n) else {
                return false;
            };
            if tag(&d, n) != Some(ident::OPTION) || d.dom.is_disabled(select) {
                return false;
            }
            let value = d.dom.option_value(n).into_owned();
            (select, value)
        };
        if self
            .select_picker()
            .is_some_and(|(owner, _)| owner == select)
        {
            self.close_select_picker();
        }
        self.set_value_fire_change(select, &value);
        true
    }
}

fn tag(d: &DocInner, n: NodeId) -> Option<&str> {
    d.dom.node(n).as_element().map(|e| &*e.name)
}

/// Each labelled control's `<label>`s, in document order (HTML, ADR-0071).
fn labels_of(d: &DocInner) -> HashMap<NodeId, Vec<NodeId>> {
    let mut out: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for n in d.dom.descendants_iter(d.root) {
        if tag(d, n) == Some(ident::LABEL)
            && let Some(c) = labeled_control(&d.dom, n)
        {
            out.entry(c).or_default().push(n);
        }
    }
    out
}

/// One pass over the DOM, collecting the tree's nodes.
struct Builder<'a> {
    #[cfg(feature = "vtree")]
    tree_ids: HashMap<NodeId, AkId>,
    #[cfg(feature = "table")]
    table_nodes: HashMap<NodeId, TableNode>,
    d: &'a DocInner,
    labels: HashMap<NodeId, Vec<NodeId>>,
    fields: Option<&'a mut HashMap<NodeId, Field>>,
    /// textareas' values
    values: HashMap<NodeId, String>,
    nodes: Vec<(AkId, Node)>,
    /// the `lang` in force: the nearest ancestor's (ADR-0208)
    lang: Option<String>,
    /// the view this is the tree of; `None` = the page's (ADR-0211)
    view: Option<NodeId>,
}

#[cfg(feature = "table")]
#[derive(Default)]
struct TableNode {
    row: Option<usize>,
    column: Option<usize>,
    row_span: Option<usize>,
    column_span: Option<usize>,
}

/// What a node's content is to the tree.
#[derive(PartialEq)]
enum Content {
    /// its children are nodes of their own
    Children,
    /// it's a leaf: its text is its name
    Name,
    /// it's a leaf named some other way (a field: by its label)
    Nothing,
}

impl Builder<'_> {
    #[cfg(feature = "table")]
    fn table_geometry(&mut self, n: NodeId, out: &mut Node) {
        if self.d.styles.get(&n).is_some_and(|s| s.display.is_table()) {
            let plan = rwg_layout::table::Topology::new(&self.d.dom, n, |id| {
                self.d.styles.get(&id).map_or(Display::None, |s| s.display)
            });
            let (count, rows) = crate::table::accessibility_rows(self.d, n, &plan);
            if let Some(count) = count {
                out.set_row_count(count);
            }
            out.set_column_count(plan.columns);
            if let Some(generation) = crate::table::accessibility_generation(self.d, n, &plan) {
                out.set_class_name(generation);
            }
            let owners: HashMap<_, _> = plan
                .row_tracks
                .iter()
                .copied()
                .zip(plan.rows.iter().copied())
                .collect();
            for (&node, &index) in &rows {
                self.table_nodes.insert(
                    node,
                    TableNode {
                        row: Some(index),
                        ..TableNode::default()
                    },
                );
            }
            for cell in &plan.cells {
                self.table_nodes.insert(
                    cell.node,
                    TableNode {
                        row: owners
                            .get(&cell.row)
                            .and_then(|owner| rows.get(owner))
                            .copied(),
                        column: Some(cell.column),
                        row_span: Some(cell.rows),
                        column_span: Some(cell.columns),
                    },
                );
            }
        }
        if let Some(info) = self.table_nodes.get(&n) {
            if let Some(row) = info.row {
                out.set_row_index(row);
            }
            if let Some(column) = info.column {
                out.set_column_index(column);
            }
            if let Some(rows) = info.row_span {
                out.set_row_span(rows);
            }
            if let Some(columns) = info.column_span {
                out.set_column_span(columns);
            }
        }
    }
    /// The tree nodes for `n`'s children, emitting them. A run of text and
    /// plain inline markup between them is one text node: a reader reads a
    /// sentence with a `<code>` in it as one, not piece by piece.
    fn children(&mut self, n: NodeId) -> Vec<AkId> {
        // a closed `<details>`' content isn't read (ADR-0264)
        let kids: Vec<NodeId> = self.d.dom.shown_children(n).collect();
        let mut out = Vec::new();
        // where the run of plain text started
        let mut start = 0;
        for (i, &c) in kids.iter().enumerate() {
            if self.is_plain_text(c) {
                continue;
            }
            self.text_run(n, &kids[start..i], &mut out);
            start = i + 1;
            out.extend(self.emit(c));
        }
        self.text_run(n, &kids[start..], &mut out);
        out
    }

    /// Text, or inline markup that only styles text: a formatting element
    /// with nothing that makes it a node of its own (an `id` a test finds
    /// it by, a role, a description, a language, a behavior, ...), all of
    /// it plain too.
    fn is_plain_text(&self, n: NodeId) -> bool {
        let d = self.d;
        let node = d.dom.node(n);
        if node.is_text() {
            return true;
        }
        let Some(el) = node.as_element() else {
            return false;
        };
        const MARKUP: &[&str] = &[
            ident::B,
            ident::I,
            ident::EM,
            ident::STRONG,
            ident::CODE,
            ident::SPAN,
            ident::SMALL,
            ident::SUB,
            ident::SUP,
            ident::U,
            ident::S,
            ident::MARK,
            ident::KBD,
            ident::SAMP,
            ident::VAR,
            ident::CITE,
            ident::Q,
            ident::DFN,
            ident::DEL,
            ident::INS,
            ident::BDI,
            ident::BDO,
        ];
        MARKUP.contains(&&*el.name)
            && el.attributes.iter().all(|(k, _)| {
                !matches!(
                    &**k,
                    ident::ID
                        | ident::ROLE
                        | ident::TITLE
                        | ident::LANG
                        | ident::TABINDEX
                        | ident::ACCESSKEY
                ) && !k.starts_with("aria-")
            })
            && d.styles.get(&n).is_some_and(|s| {
                s.display == Display::Inline && s.visibility == Visibility::Visible
            })
            && !d.behaviors.contains_key(&n)
            && d.dom.children(n).all(|c| self.is_plain_text(c))
    }

    /// Emit the text of `run` (children of `n`) as one node. A lone text
    /// node keeps its own id.
    fn text_run(&mut self, n: NodeId, run: &[NodeId], out: &mut Vec<AkId>) {
        let Some(&first) = run.first() else { return };
        if run.len() == 1 && self.d.dom.node(first).is_text() {
            out.extend(self.emit(first));
            return;
        }
        let mut raw = String::new();
        for &c in run {
            let node = self.d.dom.node(c);
            if node.is_text() {
                if self.visible(n) {
                    raw.push_str(node.text().unwrap_or(""));
                }
            } else {
                self.collect_text(c, &mut raw);
            }
        }
        let text = collapse(&raw);
        if text.is_empty() {
            return;
        }
        let mut label = Node::new(Role::Label);
        label.set_value(text);
        label.add_action(Action::ScrollIntoView);
        self.set_language(&mut label);
        if let Some(r) = self.bounds(n) {
            label.set_bounds(r);
        }
        self.nodes.push((ak_id(first), label));
        out.push(ak_id(first));
    }

    /// Emit `n` (and what's under it), if it's in the tree.
    fn emit(&mut self, n: NodeId) -> Option<AkId> {
        let d = self.d;
        let node = d.dom.node(n);
        if let Some(text) = node.text().filter(|_| node.is_text()) {
            let text = collapse(text);
            let parent = d.dom.parent(n)?;
            if text.is_empty() || !self.visible(parent) {
                return None;
            }
            let mut label = Node::new(Role::Label);
            label.set_value(text);
            label.add_action(Action::ScrollIntoView);
            self.set_language(&mut label);
            if let Some(r) = self.bounds(parent) {
                label.set_bounds(r);
            }
            self.nodes.push((ak_id(n), label));
            return Some(ak_id(n));
        }
        let el = node.as_element()?;
        #[cfg(feature = "tree")]
        if matches!(el.attr(ident::ROLE), Some(ident::ICON | ident::EXPANDER))
            && d.dom.tree_root(n).is_some()
            && !matches!(
                &*el.name,
                ident::BUTTON | ident::INPUT | ident::SELECT | ident::TEXTAREA
            )
        {
            return None;
        }
        let style = d.styles.get(&n)?;
        if style.display == Display::None
            || el.attr(ident::ARIA_HIDDEN) == Some(ident::TRUE)
            || d.is_inert(n)
        {
            return None;
        }
        // a view is in its own window's tree, not in the page's (ADR-0211)
        if Some(n) != self.view && d.is_view_root(n) {
            return None;
        }
        // a native control's own account of itself (ADR-0207)
        let described = d
            .behaviors
            .get(&n)
            .and_then(|list| list.iter().find_map(|a| a.ctl.describe(n)));
        let (role, content) = if style.visibility != Visibility::Visible {
            (Role::GenericContainer, Content::Children)
        } else if let Some(r) = described
            .as_ref()
            .and_then(|x| x.role)
            .filter(|_| el.attr(ident::ROLE).is_none())
            .and_then(aria_role)
        {
            r
        } else {
            self.role(n)
        };
        let mut out = Node::new(role);
        if style.overflow_x != rwg_css::properties::Overflow::Visible
            || style.overflow_y != rwg_css::properties::Overflow::Visible
        {
            out.set_clips_children();
        }
        // what a reader moves to, it can scroll into view (ScrollItem)
        out.add_action(Action::ScrollIntoView);
        let bounds = self.bounds(n);
        if let Some(r) = bounds {
            out.set_bounds(r);
        }
        // what UI Automation publishes besides (ADR-0208): the id (its
        // AutomationId, which UI tests find a control by), the language,
        // the access key
        if let Some(id) = el.attr(ident::ID).filter(|i| !i.is_empty()) {
            out.set_html_id(id);
        }
        let outer_lang = el
            .attr(ident::LANG)
            .map(|l| self.lang.replace(l.trim().to_string()));
        self.set_language(&mut out);
        if let Some(k) = el
            .attr(ident::ACCESSKEY)
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            out.set_access_key(k);
        }
        // as the page writes it: the format is the application's, for the
        // platforms it's for (ADR-0226)
        if let Some(k) = el
            .attr(ident::ARIA_KEYSHORTCUTS)
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            out.set_keyboard_shortcut(k);
        }
        let name = self.name(n, &content);
        if let Some(desc) = self.description(n, name.as_deref()) {
            out.set_description(desc);
        }
        if let Some(name) = name {
            out.set_label(name);
        } else if let Some(l) = described.as_ref().and_then(|x| x.label.clone()) {
            out.set_label(l);
        }
        #[cfg(feature = "table")]
        self.table_geometry(n, &mut out);
        self.states(n, role, &mut out);
        #[cfg(feature = "tree")]
        if d.trees.contains_key(&n) {
            out.set_class_name("rwg.tree");
        }
        if let Some(x) = &described {
            apply_described(x, &mut out);
        }
        // a live region (ADR-0209): its text is its name too, so that a
        // change to it is announced
        if let Some(live) = live_of(el.attr(ident::ARIA_LIVE), role) {
            out.set_live(live);
            if el.attr(ident::ARIA_ATOMIC).map(str::trim) == Some(ident::TRUE) {
                out.set_live_atomic();
            }
            if out.label().is_none() {
                let text = self.text(n);
                if !text.is_empty() {
                    out.set_label(text);
                }
            }
        }
        if content == Content::Children {
            #[cfg(feature = "vtree")]
            let virtual_tree = self.virtual_tree(n, &mut out);
            #[cfg(not(feature = "vtree"))]
            let virtual_tree = false;
            if !virtual_tree {
                let kids = self.children(n);
                out.set_children(kids);
            }
        } else if role == Role::ComboBox && tag(d, n) == Some(ident::SELECT) {
            let kids = self.options(n, bounds);
            out.set_children(kids);
        } else if is_text_input(role) || role == Role::MultilineTextInput {
            let revision = (role == Role::MultilineTextInput && tag(d, n) == Some(ident::TEXTAREA))
                .then(|| field_revision(d, n))
                .flatten();
            if let Some(revision) = revision
                && let Some(field) = self
                    .fields
                    .as_deref_mut()
                    .and_then(|fields| fields.get_mut(&n))
                && field.revision == revision
                && field.metadata == out
            {
                field.visited = true;
                field.reused = true;
                if let Some(outer) = outer_lang {
                    self.lang = outer;
                }
                return Some(ak_id(n));
            }
            if let Some(ft) = field_text_of(d, n) {
                if let Some(revision) = revision {
                    if let Some(fields) = self.fields.as_deref_mut() {
                        fields.insert(
                            n,
                            Field {
                                revision,
                                metadata: out.clone(),
                                visited: true,
                                reused: false,
                            },
                        );
                    }
                    out.set_value(ft.text.as_str());
                }
                let kids = self.text_runs(n, &ft, bounds, &mut out);
                out.set_children(kids);
                out.add_action(Action::SetTextSelection);
            }
        }
        if let Some(outer) = outer_lang {
            self.lang = outer;
        }
        self.nodes.push((ak_id(n), out));
        Some(ak_id(n))
    }

    #[cfg(feature = "vtree")]
    fn virtual_tree(&mut self, root: NodeId, out: &mut Node) -> bool {
        let Some(snapshot) = crate::tree::source::accessibility::snapshot(self.d, root) else {
            return false;
        };
        for item in snapshot.items {
            let mut node = item
                .dom
                .and_then(|dom| {
                    self.emit(dom)?;
                    self.tree_ids.insert(dom, item.id);
                    self.nodes.pop().map(|(_, node)| node)
                })
                .unwrap_or_else(|| Node::new(Role::TreeItem));
            let mut children = node.children().to_vec();
            children.extend(item.children);
            node.set_children(children);
            node.set_label(item.label);
            node.set_class_name(item.class);
            node.set_level(item.level.saturating_sub(1) as usize);
            node.set_selected(item.selected);
            if let Ok(index) = usize::try_from(item.index) {
                node.set_position_in_set(index);
            }
            if let Some(count) = item.count.and_then(|n| usize::try_from(n).ok()) {
                node.set_size_of_set(count);
            }
            node.add_action(Action::Focus);
            node.add_action(Action::Click);
            node.add_action(Action::ScrollIntoView);
            if let Some(expanded) = item.expanded {
                node.set_expanded(expanded);
                node.add_action(if expanded {
                    Action::Collapse
                } else {
                    Action::Expand
                });
            }
            self.nodes.push((item.id, node));
        }
        out.set_class_name(snapshot.class);
        out.set_children(snapshot.roots);
        out.clear_active_descendant();
        if let Some(active) = snapshot.active {
            out.set_active_descendant(active);
        }
        true
    }

    /// The language in force, on `out`: `lang=""` says it's unknown.
    fn set_language(&self, out: &mut Node) {
        if let Some(l) = self.lang.as_deref().filter(|l| !l.is_empty()) {
            out.set_language(l);
        }
    }

    /// `n`'s description (ADR-0208): the text of its `aria-describedby`
    /// elements, its `aria-description`, or its `title` when that isn't
    /// already its name (a tooltip on a labelled control).
    fn description(&self, n: NodeId, name: Option<&str>) -> Option<String> {
        let d = self.d;
        let el = d.dom.node(n).as_element()?;
        if let Some(ids) = el.attr(ident::ARIA_DESCRIBEDBY) {
            let text: Vec<String> = ids
                .split_ascii_whitespace()
                .filter_map(|id| d.dom.element_by_id(id))
                .map(|r| self.text(r))
                .filter(|t| !t.is_empty())
                .collect();
            if !text.is_empty() {
                return Some(text.join(" "));
            }
        }
        el.attr(ident::ARIA_DESCRIPTION)
            .or(el.attr(ident::TITLE))
            .map(collapse)
            .filter(|t| !t.is_empty() && Some(t.as_str()) != name)
    }

    /// `n` and its ancestors show: `visibility` is inherited, so its own is
    /// enough.
    fn visible(&self, n: NodeId) -> bool {
        self.d
            .styles
            .get(&n)
            .is_some_and(|s| s.display != Display::None && s.visibility == Visibility::Visible)
    }

    /// `n`'s border box in viewport DIPs, where it's drawn now; an inline
    /// element, which has no box of its own, takes its block's.
    fn bounds(&self, n: NodeId) -> Option<AkRect> {
        let d = self.d;
        let r = std::iter::once(n)
            .chain(d.dom.ancestors(n))
            .find_map(|a| d.viewport_rect_of(a))?;
        #[cfg(feature = "tree")]
        let r = if let Some(row) = d.layout.native_rows.get(&n) {
            let b = d.layout.get(n)?.border_box;
            row.row
                .translate(rwg_geom::Point::new(r.x - b.x, r.y - b.y))
        } else {
            r
        };
        Some(AkRect::new(
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.x + r.w),
            f64::from(r.y + r.h),
        ))
    }

    /// `n`'s role and what its content is: its `role` attribute's, when
    /// it's one this knows, else its tag's.
    fn role(&self, n: NodeId) -> (Role, Content) {
        let d = self.d;
        let el = d.dom.node(n).as_element().expect("an element");
        if let Some(r) = el.attr(ident::ROLE).and_then(aria_role) {
            return r;
        }
        use Content::*;
        match &*el.name {
            ident::MENU if d.dom.has_state(n, StateKind::Popup) => (Role::Menu, Children),
            ident::LI
                if crate::popup::menu_item(&d.dom, n)
                    && d.dom
                        .ancestors(n)
                        .any(|a| d.dom.has_state(a, StateKind::Popup)) =>
            {
                (Role::MenuItem, Name)
            }
            ident::BUTTON => match d.dom.button_kind(n) {
                Some(ButtonKind::Checkbox) => (Role::CheckBox, Name),
                Some(ButtonKind::Radio) => (Role::RadioButton, Name),
                _ => (Role::Button, Name),
            },
            ident::INPUT => match d.dom.input_kind(n).unwrap_or(InputKind::Text) {
                InputKind::Checkbox => (Role::CheckBox, Nothing),
                InputKind::Radio => (Role::RadioButton, Nothing),
                InputKind::Submit | InputKind::Reset | InputKind::Button | InputKind::Image => {
                    (Role::Button, Nothing)
                }
                InputKind::Password => (Role::PasswordInput, Nothing),
                InputKind::Search => (Role::SearchInput, Nothing),
                InputKind::Email => (Role::EmailInput, Nothing),
                InputKind::Tel => (Role::PhoneNumberInput, Nothing),
                InputKind::Url => (Role::UrlInput, Nothing),
                InputKind::Hidden => (Role::GenericContainer, Nothing),
                _ => (Role::TextInput, Nothing),
            },
            ident::TEXTAREA => (Role::MultilineTextInput, Nothing),
            ident::SELECT => (Role::ComboBox, Nothing),
            ident::RWG_PICKER => (Role::ListBox, Children),
            ident::OPTION => (Role::ListBoxOption, Name),
            ident::A if el.attr(ident::HREF).is_some() => (Role::Link, Name),
            ident::H1 | ident::H2 | ident::H3 | ident::H4 | ident::H5 | ident::H6 => {
                (Role::Heading, Name)
            }
            ident::IMG => match el.attr(ident::ALT) {
                // a decorative image
                Some("") => (Role::GenericContainer, Nothing),
                _ => (Role::Image, Nothing),
            },
            ident::SUMMARY => (Role::DisclosureTriangle, Name),
            ident::P => (Role::Paragraph, Children),
            ident::UL | ident::OL | ident::MENU => (Role::List, Children),
            ident::LI => (Role::ListItem, Children),
            ident::DL => (Role::DescriptionList, Children),
            ident::DT => (Role::Term, Children),
            ident::DD => (Role::Definition, Children),
            ident::TABLE => (Role::Table, Children),
            ident::THEAD | ident::TBODY | ident::TFOOT => (Role::RowGroup, Children),
            ident::TR => (Role::Row, Children),
            ident::TD => (Role::Cell, Children),
            ident::TH => match el.attr(ident::SCOPE) {
                Some(ident::ROW) => (Role::RowHeader, Children),
                _ => (Role::ColumnHeader, Children),
            },
            ident::CAPTION => (Role::Caption, Children),
            ident::DIALOG => (Role::Dialog, Children),
            ident::FORM => (Role::Form, Children),
            ident::FIELDSET => (Role::Group, Children),
            ident::LEGEND => (Role::Legend, Children),
            ident::NAV => (Role::Navigation, Children),
            ident::MAIN => (Role::Main, Children),
            ident::HEADER => (Role::Header, Children),
            ident::FOOTER => (Role::Footer, Children),
            ident::ASIDE => (Role::Complementary, Children),
            ident::ARTICLE => (Role::Article, Children),
            ident::SECTION if el.attr(ident::ARIA_LABEL).is_some() => (Role::Region, Children),
            ident::SEARCH => (Role::Search, Children),
            ident::FIGURE => (Role::Figure, Children),
            ident::FIGCAPTION => (Role::FigureCaption, Children),
            ident::BLOCKQUOTE => (Role::Blockquote, Children),
            ident::DETAILS => (Role::Details, Children),
            ident::PROGRESS => (Role::ProgressIndicator, Nothing),
            ident::METER => (Role::Meter, Nothing),
            // a calculation's result: a status, announced (HTML-AAM)
            ident::OUTPUT => (Role::Status, Children),
            ident::HR | ident::SPLITTER => (Role::Splitter, Nothing),
            ident::BR => (Role::LineBreak, Nothing),
            // inline markup (`<code>`, `<b>`, `<span>`, ...) is transparent:
            // UI Automation has no role for it, and its text reads in line
            _ => (Role::GenericContainer, Children),
        }
    }

    /// `n`'s accessible name: `aria-labelledby`, `aria-label`, then what
    /// its tag says (a field's `<label>`s, an image's `alt`, a button's
    /// text, ...), then `title`.
    fn name(&self, n: NodeId, content: &Content) -> Option<String> {
        let d = self.d;
        let el = d.dom.node(n).as_element()?;
        if let Some(ids) = el.attr(ident::ARIA_LABELLEDBY) {
            let text: Vec<String> = ids
                .split_ascii_whitespace()
                .filter_map(|id| d.dom.element_by_id(id))
                .map(|r| self.text(r))
                .filter(|t| !t.is_empty())
                .collect();
            if !text.is_empty() {
                return Some(text.join(" "));
            }
        }
        if let Some(l) = el
            .attr(ident::ARIA_LABEL)
            .map(collapse)
            .filter(|l| !l.is_empty())
        {
            return Some(l);
        }
        let own = match &*el.name {
            ident::TD | ident::TH => Some(self.text(n)),
            ident::TR => Some(
                d.dom
                    .child_elements(n)
                    .map(|c| self.text(c))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            ident::IMG => el.attr(ident::ALT).map(collapse),
            ident::INPUT
                if matches!(
                    d.dom.input_kind(n),
                    Some(InputKind::Submit | InputKind::Reset | InputKind::Button)
                ) =>
            {
                el.attr(ident::VALUE)
                    .map(collapse)
                    .or_else(|| match d.dom.input_kind(n) {
                        Some(InputKind::Submit) => Some("Submit".into()),
                        Some(InputKind::Reset) => Some("Reset".into()),
                        _ => None,
                    })
            }
            ident::INPUT if d.dom.input_kind(n) == Some(InputKind::Image) => {
                el.attr(ident::ALT).map(collapse)
            }
            ident::FIELDSET => self.first_child_text(n, ident::LEGEND),
            ident::TABLE => self.first_child_text(n, ident::CAPTION),
            ident::FIGURE => self.first_child_text(n, ident::FIGCAPTION),
            ident::DIALOG => el.attr(ident::TITLE).map(collapse),
            _ if *content == Content::Name => Some(self.text(n)),
            _ => None,
        }
        .filter(|t| !t.is_empty());
        if own.is_some() {
            return own;
        }
        if let Some(labels) = self.labels.get(&n) {
            let text: Vec<String> = labels
                .iter()
                .map(|&l| self.text(l))
                .filter(|t| !t.is_empty())
                .collect();
            if !text.is_empty() {
                return Some(text.join(" "));
            }
        }
        el.attr(ident::TITLE)
            .map(collapse)
            .filter(|t| !t.is_empty())
    }

    /// The text of `n`'s first `tag` child.
    fn first_child_text(&self, n: NodeId, tag_name: &str) -> Option<String> {
        let c = self
            .d
            .dom
            .children(n)
            .find(|&c| tag(self.d, c) == Some(tag_name))?;
        Some(self.text(c))
    }

    /// The text `n` shows, whitespace collapsed: its rendered descendants'
    /// text and images' `alt`, without the fields inside it (a label's
    /// checkbox).
    fn text(&self, n: NodeId) -> String {
        let mut out = String::new();
        self.collect_text(n, &mut out);
        collapse(&out)
    }

    fn collect_text(&self, n: NodeId, out: &mut String) {
        let d = self.d;
        for c in d.dom.children(n) {
            #[cfg(feature = "tree")]
            if d.dom.tree_root(n).is_some() && d.dom.tree_group(n) == Some(c) {
                continue;
            }
            let node = d.dom.node(c);
            if node.is_text() {
                if self.visible(n) {
                    out.push_str(node.text().unwrap_or(""));
                }
                continue;
            }
            let Some(el) = node.as_element() else {
                continue;
            };
            let shown = d.styles.get(&c).is_some_and(|s| s.display != Display::None);
            if !shown || el.attr(ident::ARIA_HIDDEN) == Some(ident::TRUE) {
                continue;
            }
            match &*el.name {
                ident::INPUT | ident::SELECT | ident::TEXTAREA => {}
                ident::IMG => {
                    out.push(' ');
                    out.push_str(el.attr(ident::ALT).unwrap_or(""));
                    out.push(' ');
                }
                _ => self.collect_text(c, out),
            }
        }
    }

    /// `n`'s states and actions, for `role`.
    fn states(&self, n: NodeId, role: Role, out: &mut Node) {
        let d = self.d;
        let el = d.dom.node(n).as_element().expect("an element");
        if is_focusable(&d.dom, n) {
            out.add_action(Action::Focus);
        }
        // an author's ARIA state says what the element's own can't (a
        // component's inner button reporting its host's `:checked`)
        let aria = |a: &str| el.attr(a).map(str::trim);
        if d.dom.button_kind(n) == Some(ButtonKind::Split) {
            out.set_class_name("SplitButton");
            out.set_expanded(d.dom.has_state(n, StateKind::OwnsPopup));
            let menu = d
                .popup_root_for(n)
                .is_some_and(|root| crate::popup::command_menu(&d.dom, root));
            out.set_has_popup(if menu {
                HasPopup::Menu
            } else {
                HasPopup::Dialog
            });
            if !d.dom.is_disabled(n) {
                out.add_action(Action::Expand);
                out.add_action(Action::Collapse);
            }
        }
        if d.dom.is_disabled(n) || aria(ident::ARIA_DISABLED) == Some(ident::TRUE) {
            out.set_disabled();
        } else if matches!(
            role,
            Role::Button
                | Role::CheckBox
                | Role::RadioButton
                | Role::Link
                | Role::DisclosureTriangle
                | Role::ComboBox
                | Role::Switch
                | Role::Tab
                | Role::MenuItem
                | Role::MenuItemCheckBox
                | Role::MenuItemRadio
                | Role::ListBoxOption
        ) {
            out.add_action(Action::Click);
        }
        match role {
            Role::CheckBox
            | Role::RadioButton
            | Role::Switch
            | Role::MenuItemCheckBox
            | Role::MenuItemRadio => {
                out.set_toggled(match aria(ident::ARIA_CHECKED) {
                    Some(ident::TRUE) => Toggled::True,
                    Some(ident::FALSE) => Toggled::False,
                    Some("mixed") => Toggled::Mixed,
                    _ if d.dom.has_state(n, StateKind::Indeterminate) => Toggled::Mixed,
                    _ => Toggled::from(d.dom.has_state(n, StateKind::Checked)),
                });
            }
            Role::Heading => {
                let level = el
                    .attr(ident::ARIA_LEVEL)
                    .or_else(|| el.name.strip_prefix('h'));
                if let Some(l) = level
                    .and_then(|l| l.trim().parse::<usize>().ok())
                    .and_then(|l| l.checked_sub(1))
                {
                    out.set_level(l);
                }
            }
            Role::Link => {
                if let Some(href) = el.attr(ident::HREF) {
                    out.set_url(href);
                }
            }
            Role::Dialog if d.dom.has_state(n, StateKind::Modal) => out.set_modal(),
            Role::DisclosureTriangle => {
                let open = d
                    .dom
                    .parent(n)
                    .is_some_and(|p| d.dom.get_attribute(p, ident::OPEN).is_some());
                out.set_expanded(open);
            }
            Role::ComboBox => {
                let expanded = d.picker.as_ref().is_some_and(|p| p.instance.owner == n);
                out.set_expanded(expanded);
                out.set_has_popup(HasPopup::Listbox);
                if let Some(c) = self.select_caption(n) {
                    out.set_value(c);
                }
                if !d.dom.is_disabled(n) {
                    out.add_action(if expanded {
                        Action::Collapse
                    } else {
                        Action::Expand
                    });
                }
            }
            Role::Slider | Role::SpinButton | Role::ScrollBar | Role::ProgressIndicator
                if el.attr(ident::ARIA_VALUENOW).is_some() =>
            {
                let num = |a| el.attr(a).and_then(|v| v.trim().parse::<f64>().ok());
                if let Some(v) = num(ident::ARIA_VALUENOW) {
                    out.set_numeric_value(v);
                }
                if let Some(v) = num("aria-valuemin") {
                    out.set_min_numeric_value(v);
                }
                if let Some(v) = num("aria-valuemax") {
                    out.set_max_numeric_value(v);
                }
                if let Some(t) = el.attr(ident::ARIA_VALUETEXT) {
                    out.set_value(t);
                }
                if matches!(role, Role::Slider | Role::SpinButton) && !d.dom.is_disabled(n) {
                    out.add_action(Action::Increment);
                    out.add_action(Action::Decrement);
                }
            }
            Role::ProgressIndicator | Role::Meter => {
                let num = |a| el.attr(a).and_then(|v| v.trim().parse::<f64>().ok());
                if let Some(v) = num(ident::VALUE) {
                    out.set_numeric_value(v);
                }
                out.set_min_numeric_value(num("min").unwrap_or(0.0));
                out.set_max_numeric_value(num("max").unwrap_or(1.0));
            }
            Role::Splitter => {
                // a divider between columns runs top to bottom
                let rows = d
                    .dom
                    .parent(n)
                    .is_some_and(|p| d.dom.get_attribute(p, ident::ROWS).is_some());
                out.set_orientation(if &*el.name == ident::SPLITTER && !rows {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                });
            }
            Role::PasswordInput => {}
            Role::MultilineTextInput => {
                if let Some(v) = self.values.get(&n) {
                    out.set_value(v.as_str());
                }
            }
            r if is_text_input(r) => {
                out.set_value(el.attr(ident::VALUE).unwrap_or(""));
            }
            _ => {}
        }
        // a field a screen reader can type into (ADR-0207)
        if (is_text_input(role) || role == Role::MultilineTextInput)
            && !d.dom.is_disabled(n)
            && el.attr(ident::READONLY).is_none()
        {
            out.add_action(Action::SetValue);
        }
        if is_text_input(role) || role == Role::MultilineTextInput {
            if let Some(p) = el
                .attr(ident::PLACEHOLDER)
                .map(collapse)
                .filter(|p| !p.is_empty())
            {
                out.set_placeholder(p);
            }
            if el.attr(ident::READONLY).is_some() {
                out.set_read_only();
            }
        }
        if el.attr(ident::REQUIRED).is_some() || aria(ident::ARIA_REQUIRED) == Some(ident::TRUE) {
            out.set_required();
        }
        if aria(ident::ARIA_READONLY) == Some(ident::TRUE) {
            out.set_read_only();
        }
        if let Some(e) = aria(ident::ARIA_EXPANDED) {
            out.set_expanded(e == ident::TRUE);
            #[cfg(feature = "tree")]
            if role == Role::TreeItem && d.dom.tree_root(n).is_some() && !d.dom.is_disabled(n) {
                out.add_action(if e == ident::TRUE {
                    Action::Collapse
                } else {
                    Action::Expand
                });
            }
            #[cfg(feature = "table")]
            if role == Role::Row
                && d.dom
                    .ancestors(n)
                    .any(|a| d.tables.get(&a).is_some_and(|s| s.tree))
            {
                out.add_action(if e == ident::TRUE {
                    Action::Collapse
                } else {
                    Action::Expand
                });
            }
        }
        #[cfg(feature = "table")]
        if (role == Role::Row && aria(ident::ARIA_SELECTED).is_some())
            || role == Role::ColumnHeader && crate::table::sortable_header(d, n)
        {
            out.add_action(Action::Click);
        }
        #[cfg(feature = "tree")]
        if role == Role::TreeItem && d.dom.tree_root(n).is_some() {
            out.add_action(Action::Click);
            out.add_action(Action::Focus);
            if out.label().is_none() {
                let caption = crate::tree::caption(d, n);
                if !caption.is_empty() {
                    out.set_label(caption);
                }
            }
        }
        if matches!(role, Role::Row | Role::TreeItem)
            && let Some(level) = aria(ident::ARIA_LEVEL)
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|l| l.checked_sub(1))
        {
            out.set_level(level);
        }
        // a tab, an option, a row: chosen or not (ADR-0208)
        if role == Role::ListBoxOption
            && d.picker
                .as_ref()
                .is_some_and(|p| crate::popup::contains(&d.dom, p.instance.root, n))
        {
            out.set_selected(d.dom.has_state(n, StateKind::Checked));
        }
        if let Some(s) = aria(ident::ARIA_SELECTED) {
            out.set_selected(s == ident::TRUE);
        }
        if aria(ident::ARIA_MULTISELECTABLE) == Some(ident::TRUE) {
            out.set_multiselectable();
        }
        if let Some(c) = aria(ident::ARIA_CURRENT).and_then(aria_current) {
            out.set_aria_current(c);
        }
        if let Some(p) = aria(ident::ARIA_HASPOPUP).and_then(has_popup) {
            out.set_has_popup(p);
        }
        let int = |a: &str| aria(a).and_then(|v| v.parse::<usize>().ok());
        if let Some(i) = int(ident::ARIA_POSINSET).and_then(|i| i.checked_sub(1)) {
            out.set_position_in_set(i);
        }
        if let Some(i) = int(ident::ARIA_SETSIZE) {
            out.set_size_of_set(i);
        }
        if let Some(i) = int(ident::ARIA_ROWCOUNT) {
            out.set_row_count(i);
        }
        if let Some(i) = int("aria-colcount") {
            out.set_column_count(i);
        }
        if let Some(i) = int("aria-rowindex").and_then(|i| i.checked_sub(1)) {
            out.set_row_index(i);
        }
        if let Some(i) = int("aria-colindex").and_then(|i| i.checked_sub(1)) {
            out.set_column_index(i);
        }
        if let Some(i) = int("aria-rowspan").filter(|&i| i > 0) {
            out.set_row_span(i);
        }
        if let Some(i) = int("aria-colspan").filter(|&i| i > 0) {
            out.set_column_span(i);
        }
        if let Some(direction) = aria(ident::ARIA_SORT).and_then(|s| match s {
            "ascending" => Some(accesskit::SortDirection::Ascending),
            ident::DESCENDING => Some(accesskit::SortDirection::Descending),
            "other" => Some(accesskit::SortDirection::Other),
            _ => None,
        }) {
            out.set_sort_direction(direction);
        }
        if let Some(active) = aria(ident::ARIA_ACTIVEDESCENDANT)
            .and_then(|id| d.dom.element_by_id(id))
            .filter(|&active| {
                self.visible(active)
                    && !d.is_inert(active)
                    && d.layout.get(active).is_some()
                    && d.view_of(active) == d.view_of(n)
            })
        {
            out.set_active_descendant(ak_id(active));
        }
    }

    /// A field's text as text runs, its children (ADR-0210): a line per
    /// `\n`, which ends its line's run, cut every [`RUN_CHARS`] characters
    /// into runs chained as one line. Each run has its characters' lengths,
    /// its word starts and, where the field laid them out, where its
    /// characters are; else the field's box. The selection goes on `out`.
    fn text_runs(
        &mut self,
        n: NodeId,
        ft: &crate::FieldText,
        field: Option<AkRect>,
        out: &mut Node,
    ) -> Vec<AkId> {
        let d = self.d;
        let runs = runs_of(ft);
        // the boxes are in document coordinates, the tree's in the
        // viewport's
        let shift = d
            .layout
            .get(n)
            .zip(d.viewport_rect_of(n))
            .map(|(b, v)| (v.x - b.border_box.x, v.y - b.border_box.y));
        let mut boxes: Vec<rwg_geom::Rect> = Vec::new();
        let mut ids = Vec::with_capacity(runs.len());
        for (i, r) in runs.iter().enumerate() {
            let id = run_id(n, i);
            let mut run = Node::new(Role::TextRun);
            run.set_value(&ft.text[r.start..r.end]);
            run.set_character_lengths(r.lens.clone());
            run.set_word_starts(r.words.clone());
            // each run reads its own way: a line mixing directions is
            // cut where they change (ADR-0228)
            let rtl = rtl_at(ft, r.start);
            run.set_text_direction(if rtl {
                TextDirection::RightToLeft
            } else {
                TextDirection::LeftToRight
            });
            if i > 0 && runs[i - 1].continues {
                run.set_previous_on_line(run_id(n, i - 1));
            }
            if r.continues {
                run.set_next_on_line(run_id(n, i + 1));
            }
            // the run's characters' boxes, when it has one for each
            boxes.clear();
            let mut b = r.start;
            for &l in &r.lens {
                match ft.boxes.binary_search_by_key(&b, |&(at, _)| at) {
                    Ok(k) => boxes.push(ft.boxes[k].1),
                    Err(_) => break,
                }
                b += usize::from(l);
            }
            let whole = !boxes.is_empty() && boxes.len() == r.lens.len();
            match shift.filter(|_| whole) {
                Some((dx, dy)) => {
                    let x0 = boxes.iter().map(|b| b.x).fold(f32::INFINITY, f32::min);
                    let x1 = boxes
                        .iter()
                        .map(|b| b.right())
                        .fold(f32::NEG_INFINITY, f32::max);
                    let y0 = boxes.iter().map(|b| b.y).fold(f32::INFINITY, f32::min);
                    let y1 = boxes
                        .iter()
                        .map(|b| b.bottom())
                        .fold(f32::NEG_INFINITY, f32::max);
                    run.set_bounds(AkRect::new(
                        f64::from(x0 + dx),
                        f64::from(y0 + dy),
                        f64::from(x1 + dx),
                        f64::from(y1 + dy),
                    ));
                    // from the edge the text starts at
                    let pos: Vec<f32> = boxes
                        .iter()
                        .map(|b| if rtl { x1 - b.right() } else { b.x - x0 })
                        .collect();
                    run.set_character_positions(pos);
                    run.set_character_widths(boxes.iter().map(|b| b.w).collect::<Vec<_>>());
                }
                _ => {
                    if let Some(b) = field {
                        run.set_bounds(b);
                    }
                }
            }
            self.nodes.push((id, run));
            ids.push(id);
        }
        let at = |b: usize| {
            let (i, character_index) = locate(&runs, b);
            TextPosition {
                node: run_id(n, i),
                character_index,
            }
        };
        out.set_text_selection(TextSelection {
            anchor: at(ft.anchor),
            focus: at(ft.caret),
        });
        ids
    }

    /// A `<select>`'s options as list items (ADR-0207): each named by its
    /// caption, the chosen one selected, a click picks it. They aren't
    /// drawn in the page, so each has the select's box.
    fn options(&mut self, n: NodeId, bounds: Option<AkRect>) -> Vec<AkId> {
        let d = self.d;
        let (options, selected) = crate::behavior::gather_options(&d.dom, n);
        let nodes: Vec<NodeId> = d.dom.select_options(n).collect();
        let disabled = d.dom.is_disabled(n);
        let mut out = Vec::with_capacity(nodes.len());
        let mut group: Option<(NodeId, Vec<AkId>)> = None;
        for (i, (&o, opt)) in nodes.iter().zip(&options).enumerate() {
            let parent = d.dom.parent(o).filter(|&p| p != n);
            if group.as_ref().map(|g| g.0) != parent {
                if let Some((id, children)) = group.take() {
                    self.select_group(id, children, bounds, disabled);
                    out.push(ak_id(id));
                }
                group = parent.map(|id| (id, Vec::new()));
            }
            let mut item = Node::new(Role::ListBoxOption);
            item.set_label(opt.label.as_str());
            item.set_selected(selected == Some(i));
            if let Some(r) = bounds {
                item.set_bounds(r);
            }
            if disabled || d.dom.is_disabled(o) {
                item.set_disabled();
            } else {
                item.add_action(Action::Click);
            }
            self.nodes.push((ak_id(o), item));
            if let Some((_, children)) = &mut group {
                children.push(ak_id(o));
            } else {
                out.push(ak_id(o));
            }
        }
        if let Some((id, children)) = group {
            self.select_group(id, children, bounds, disabled);
            out.push(ak_id(id));
        }
        out
    }

    fn select_group(
        &mut self,
        id: NodeId,
        children: Vec<AkId>,
        bounds: Option<AkRect>,
        disabled: bool,
    ) {
        let mut group = Node::new(Role::Group);
        group.set_label(self.name(id, &Content::Nothing).unwrap_or_else(|| {
            self.d
                .dom
                .get_attribute(id, ident::LABEL)
                .unwrap_or("")
                .to_owned()
        }));
        group.set_children(children);
        if let Some(bounds) = bounds {
            group.set_bounds(bounds);
        }
        if disabled || self.d.dom.is_disabled(id) {
            group.set_disabled();
        }
        self.nodes.push((ak_id(id), group));
    }

    /// The caption of a `<select>`'s chosen option: the one whose value is
    /// the select's `value`. An unmatched value has no caption.
    fn select_caption(&self, n: NodeId) -> Option<String> {
        let d = self.d;
        let value = d.dom.get_attribute(n, ident::VALUE)?;
        d.dom
            .select_options(n)
            .find(|&o| d.dom.option_value(o) == value)
            .map(|o| d.dom.option_label(o).into_owned())
    }
}

/// How a node's changes are announced (ADR-0209): its `aria-live`, else
/// what its role implies (WAI-ARIA: a status or log politely, an alert at
/// once; a timer or marquee not at all).
fn live_of(aria_live: Option<&str>, role: Role) -> Option<Live> {
    match aria_live.map(str::trim) {
        Some("polite") => Some(Live::Polite),
        Some("assertive") => Some(Live::Assertive),
        Some(ident::OFF) => None,
        _ => match role {
            Role::Status | Role::Log => Some(Live::Polite),
            Role::Alert => Some(Live::Assertive),
            _ => None,
        },
    }
}

/// The most characters in a text run: accesskit counts a run's word
/// starts in a byte.
const RUN_CHARS: usize = 255;

/// One text run of a field (ADR-0210).
struct RunSpan {
    /// its text: a byte range of the field's
    start: usize,
    end: usize,
    /// each character's length in bytes
    lens: Vec<u8>,
    /// where its words start, in characters: after white space, as the
    /// editor's Ctrl+arrows go (a word's trailing spaces are its own)
    words: Vec<u8>,
    /// the line goes on in the next run (it was cut at [`RUN_CHARS`])
    continues: bool,
}

/// Whether the field's text at byte `b` reads right to left: its laid-out
/// piece's way, else the field's (ADR-0228).
fn rtl_at(ft: &crate::FieldText, b: usize) -> bool {
    let i = ft.directions.partition_point(|&(_, end, _)| end <= b);
    match ft.directions.get(i) {
        Some(&(start, _, rtl)) if start <= b => rtl,
        _ => ft.rtl,
    }
}

/// A field's text as runs ([`split_runs`]), cut where it changes direction.
fn runs_of(ft: &crate::FieldText) -> Vec<RunSpan> {
    split_runs(&ft.text, &ft.rows, |b| rtl_at(ft, b))
}

/// `text` cut into runs: at each `\n` (the run ends with it), at each of
/// `rows` (a wrapped row starts a line of its own, ADR-0212), where the
/// direction `rtl` gives changes (the run goes on in the next on the same
/// line, ADR-0228), and every [`RUN_CHARS`] characters. Always one at
/// least: an empty field, or the line after a last `\n`, is an empty run,
/// where the caret can be.
fn split_runs(text: &str, rows: &[usize], rtl: impl Fn(usize) -> bool) -> Vec<RunSpan> {
    let at = |b: usize| RunSpan {
        start: b,
        end: b,
        lens: Vec::new(),
        words: Vec::new(),
        continues: false,
    };
    let mut out = Vec::new();
    let mut cur = at(0);
    let mut after_space = true;
    let mut rows = rows.iter().copied().peekable();
    for (b, g) in text.grapheme_indices(true) {
        while rows.next_if(|&r| r < b).is_some() {}
        if rows.next_if_eq(&b).is_some() && !cur.lens.is_empty() {
            out.push(std::mem::replace(&mut cur, at(b)));
        }
        // a cluster too long for a byte (a pile of marks) goes by chars
        let pieces: smallvec::SmallVec<[(usize, &str); 1]> = if g.len() <= 255 {
            smallvec::smallvec![(b, g)]
        } else {
            g.char_indices()
                .map(|(i, c)| (b + i, &g[i..i + c.len_utf8()]))
                .collect()
        };
        for (b, g) in pieces {
            // (a line's `\n` stays with it, whichever way it reads)
            if !cur.lens.is_empty() && g != "\n" && g != "\r\n" && rtl(b) != rtl(cur.start) {
                let mut part = std::mem::replace(&mut cur, at(b));
                part.continues = true;
                out.push(part);
            }
            if cur.lens.len() == RUN_CHARS {
                let mut full = std::mem::replace(&mut cur, at(b));
                full.continues = true;
                out.push(full);
            }
            let space = g.chars().next().is_some_and(char::is_whitespace);
            if !space && after_space {
                cur.words.push(cur.lens.len() as u8);
            }
            after_space = space;
            cur.lens.push(g.len() as u8);
            cur.end = b + g.len();
            if g == "\n" || g == "\r\n" {
                out.push(std::mem::replace(&mut cur, at(b + g.len())));
                after_space = true;
            }
        }
    }
    out.push(cur);
    out
}

/// The run and the character a byte offset is at: the first run it's
/// inside, else the end of the last. The caret at a line's end is on its
/// `\n`, as accesskit wants.
fn locate(runs: &[RunSpan], b: usize) -> (usize, usize) {
    for (i, r) in runs.iter().enumerate() {
        if b < r.end || i + 1 == runs.len() {
            let mut at = r.start;
            let mut ci = 0;
            for &l in &r.lens {
                if at >= b {
                    break;
                }
                at += usize::from(l);
                ci += 1;
            }
            return (i, ci);
        }
    }
    (0, 0)
}

/// The byte offset of a position in field `n`'s runs, if it names one.
fn byte_at(runs: &[RunSpan], n: NodeId, p: &TextPosition) -> Option<usize> {
    let i = (0..runs.len()).find(|&i| run_id(n, i) == p.node)?;
    let r = &runs[i];
    let lens = r.lens.get(..p.character_index)?;
    Some(r.start + lens.iter().map(|&l| usize::from(l)).sum::<usize>())
}

/// A text run's id (ADR-0210): the top bit, which no node's key has (a
/// slot's version would have to pass 2^3^1), the run's number, and its
/// field's slot.
fn run_id(field: NodeId, i: usize) -> AkId {
    let slot = field.data().as_ffi() & 0xffff_ffff;
    AkId(1 << 63 | (i as u64 & 0x7fff_ffff) << 32 | slot)
}

/// The id of a view's window node (ADR-0211): a run id no field reaches
/// (its run number is the largest).
fn view_window_id(root: NodeId) -> AkId {
    run_id(root, 0x7fff_ffff)
}

fn is_run(id: AkId) -> bool {
    id.0 >> 63 == 1
}

/// What `n`'s control says of its text (ADR-0210).
fn field_text_of(d: &DocInner, n: NodeId) -> Option<crate::FieldText> {
    d.behaviors
        .get(&n)?
        .iter()
        .find_map(|a| a.ctl.field_text(n, &d.dom))
}

/// `aria-current`'s token; `false` (or nothing known) = not current.
fn aria_current(v: &str) -> Option<AriaCurrent> {
    Some(match v {
        "page" => AriaCurrent::Page,
        "step" => AriaCurrent::Step,
        "location" => AriaCurrent::Location,
        ident::DATE => AriaCurrent::Date,
        ident::TIME => AriaCurrent::Time,
        ident::FALSE | "" => return None,
        _ => AriaCurrent::True,
    })
}

/// `aria-haspopup`'s token: `true` is a menu (WAI-ARIA).
fn has_popup(v: &str) -> Option<HasPopup> {
    Some(match v {
        ident::TRUE | ident::MENU => HasPopup::Menu,
        ident::LISTBOX => HasPopup::Listbox,
        ident::TREE => HasPopup::Tree,
        ident::GRID => HasPopup::Grid,
        ident::DIALOG => HasPopup::Dialog,
        _ => return None,
    })
}

/// A behavior's [`crate::Describe`] on top of what the element says.
fn apply_described(x: &crate::Describe, out: &mut Node) {
    if let Some(v) = &x.value {
        out.set_value(v.as_str());
    }
    if let Some(c) = x.checked {
        out.set_toggled(Toggled::from(c));
    }
    if let Some(e) = x.expanded {
        out.set_expanded(e);
    }
    if let Some((v, lo, hi)) = x.range {
        out.set_numeric_value(v);
        out.set_min_numeric_value(lo);
        out.set_max_numeric_value(hi);
    }
}

fn is_text_input(role: Role) -> bool {
    matches!(
        role,
        Role::TextInput
            | Role::SearchInput
            | Role::EmailInput
            | Role::PhoneNumberInput
            | Role::UrlInput
            | Role::PasswordInput
    )
}

/// The roles an author's `role` attribute can give (WAI-ARIA), and what
/// the element's content is then. `presentation` / `none` drop the
/// element's own role; a role this doesn't know leaves its tag's (rwg's own
/// `role="default"` / `"cancel"` on a dialog's buttons, ADR-0189).
fn aria_role(role: &str) -> Option<(Role, Content)> {
    use Content::*;
    let first = role.split_ascii_whitespace().next()?;
    Some(match first {
        ident::BUTTON => (Role::Button, Name),
        ident::CHECKBOX => (Role::CheckBox, Name),
        ident::RADIO => (Role::RadioButton, Name),
        ident::SWITCH => (Role::Switch, Name),
        ident::LINK => (Role::Link, Name),
        ident::HEADING => (Role::Heading, Name),
        ident::IMG => (Role::Image, Nothing),
        ident::TAB => (Role::Tab, Name),
        ident::MENUITEM => (Role::MenuItem, Name),
        ident::MENUITEMCHECKBOX => (Role::MenuItemCheckBox, Name),
        ident::MENUITEMRADIO => (Role::MenuItemRadio, Name),
        ident::OPTION => (Role::ListBoxOption, Name),
        ident::TREEITEM => (Role::TreeItem, Children),
        ident::TEXTBOX => (Role::TextInput, Nothing),
        ident::SEARCHBOX => (Role::SearchInput, Nothing),
        ident::SPINBUTTON => (Role::SpinButton, Nothing),
        ident::SCROLLBAR => (Role::ScrollBar, Nothing),
        ident::METER => (Role::Meter, Nothing),
        ident::COMBOBOX => (Role::ComboBox, Nothing),
        ident::SLIDER => (Role::Slider, Nothing),
        ident::PROGRESSBAR => (Role::ProgressIndicator, Nothing),
        ident::SEPARATOR => (Role::Splitter, Nothing),
        ident::LIST => (Role::List, Children),
        ident::LISTITEM => (Role::ListItem, Children),
        ident::LISTBOX => (Role::ListBox, Children),
        ident::DIALOG => (Role::Dialog, Children),
        ident::ALERTDIALOG => (Role::AlertDialog, Children),
        ident::ALERT => (Role::Alert, Children),
        ident::STATUS => (Role::Status, Children),
        ident::LOG => (Role::Log, Children),
        ident::TIMER => (Role::Timer, Children),
        ident::MARQUEE => (Role::Marquee, Children),
        ident::TOOLTIP => (Role::Tooltip, Children),
        ident::TABLIST => (Role::TabList, Children),
        ident::TABPANEL => (Role::TabPanel, Children),
        ident::MENU => (Role::Menu, Children),
        ident::MENUBAR => (Role::MenuBar, Children),
        ident::TOOLBAR => (Role::Toolbar, Children),
        ident::TREE => (Role::Tree, Children),
        ident::GRID => (Role::Grid, Children),
        ident::TREEGRID => (Role::TreeGrid, Children),
        ident::TABLE => (Role::Table, Children),
        ident::ROW => (Role::Row, Children),
        ident::CELL | ident::GRIDCELL => (Role::Cell, Children),
        ident::COLUMNHEADER => (Role::ColumnHeader, Children),
        ident::ROWHEADER => (Role::RowHeader, Children),
        ident::GROUP => (Role::Group, Children),
        ident::RADIOGROUP => (Role::RadioGroup, Children),
        ident::REGION => (Role::Region, Children),
        ident::NAVIGATION => (Role::Navigation, Children),
        ident::MAIN => (Role::Main, Children),
        ident::BANNER => (Role::Banner, Children),
        ident::CONTENTINFO => (Role::ContentInfo, Children),
        ident::COMPLEMENTARY => (Role::Complementary, Children),
        ident::SEARCH => (Role::Search, Children),
        ident::FORM => (Role::Form, Children),
        ident::ARTICLE => (Role::Article, Children),
        ident::NOTE => (Role::Note, Children),
        ident::DOCUMENT => (Role::Document, Children),
        ident::APPLICATION => (Role::Application, Children),
        ident::PRESENTATION | ident::NONE | ident::GENERIC => (Role::GenericContainer, Children),
        _ => return None,
    })
}

/// `s` with each run of whitespace one space, trimmed.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
