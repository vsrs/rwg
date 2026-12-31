//! The shared element-mutation surface (ADR-0032 section A): one place for "do the
//! DOM op + the right invalidation", so `BehaviorCtx` (native behaviors),
//! `EngineHost` (JS bindings) and the public `Document::*` API can't drift.
//! `rwg_dom` stages per-node restyle / relayout flags on every mutation, so
//! these don't call `invalidate_all()` - the pump picks the flags up and
//! restyles only the touched subtree(s). Structural changes invalidate the
//! parent when its emptiness or the order of its children can affect style.
//!
//! A few are only reachable with the `script` feature (the `EngineHost`
//! bindings). A stale / freed `NodeId` (a JS wrapper outliving its node)
//! resolves to a vacant slot - every entry point bails on
//! `dom.get(id).is_none()` rather than panicking in `rwg_dom` (review2 P0).

use super::*;
use rwg_value::names::ident;

/// What a `MutationObserver` record says changed (ADR-0179).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg(feature = "script")]
pub(crate) enum MutationKind {
    Attributes,
    ChildList,
    CharacterData,
}

/// One change under a watched node (ADR-0179), delivered to the script
/// after the turn.
#[derive(Debug)]
#[cfg(feature = "script")]
pub(crate) struct MutationRec {
    pub kind: MutationKind,
    pub target: NodeId,
    /// The watched nodes it reached - the target itself, or an ancestor
    /// watched with its subtree - as of the change.
    pub hits: Vec<NodeId>,
    /// The attribute's name.
    pub name: Option<String>,
    /// The attribute's or text's value before the change.
    pub old: Option<String>,
    pub added: Vec<NodeId>,
    pub removed: Vec<NodeId>,
    pub prev: Option<NodeId>,
    pub next: Option<NodeId>,
}

#[cfg(feature = "script")]
impl MutationRec {
    fn new(kind: MutationKind, target: NodeId, hits: Vec<NodeId>) -> Self {
        MutationRec {
            kind,
            target,
            hits,
            name: None,
            old: None,
            added: Vec::new(),
            removed: Vec::new(),
            prev: None,
            next: None,
        }
    }
}

/// A box's sizes as a `ResizeObserver` reports them (ADR-0179): the
/// content box's offset in the border box and its size, then the border
/// box's size.
#[cfg(feature = "script")]
pub(crate) type BoxSizes = [f32; 6];

impl DocInner {
    /// After a pump: the watched boxes whose sizes changed since last
    /// reported, into `resize_log` (ADR-0179). A node with no box reports
    /// zeros, as a `display: none` element does in a browser.
    #[cfg(feature = "script")]
    pub(crate) fn collect_resizes(&mut self) {
        for i in 0..self.resize_watch.len() {
            let (n, last) = self.resize_watch[i];
            let now = self.layout.get(n).map_or([0.0; 6], |b| {
                let (c, bb) = (b.content_box, b.border_box);
                [b.padding.left, b.padding.top, c.w, c.h, bb.w, bb.h]
            });
            if last != Some(now) {
                self.resize_watch[i].1 = Some(now);
                self.resize_log.push((n, now));
            }
        }
    }

    /// Take the recorded changes as the script's raw records (ADR-0179):
    /// `[kind, target, watched nodes reached, name, old value, added,
    /// removed, previous sibling, next sibling]` each, node ids as numbers
    /// (`0`: none). `None` when there are none.
    #[cfg(feature = "script")]
    pub(crate) fn take_mutation_values(&mut self) -> Option<rwg_value::Value> {
        use rwg_value::Value;
        if self.mutation_log.is_empty() {
            return None;
        }
        let id = |n: NodeId| Value::Float(node_to_u64(n) as f64);
        let opt = |n: Option<NodeId>| n.map_or(Value::Float(0.0), id);
        let ids = |v: &[NodeId]| Value::Array(v.iter().map(|&n| id(n)).collect());
        let text = |s: &Option<String>| s.as_deref().map_or(Value::Null, Value::string);
        let raw = std::mem::take(&mut self.mutation_log)
            .iter()
            .map(|r| {
                Value::Array(vec![
                    Value::Float(r.kind as u8 as f64),
                    id(r.target),
                    ids(&r.hits),
                    text(&r.name),
                    text(&r.old),
                    ids(&r.added),
                    ids(&r.removed),
                    opt(r.prev),
                    opt(r.next),
                ])
            })
            .collect();
        Some(Value::Array(raw))
    }

    /// The watched nodes a change at `n` reaches; empty, with no walk, when
    /// nothing is watched (ADR-0179).
    #[cfg(feature = "script")]
    fn mutation_hits(&self, n: NodeId) -> Vec<NodeId> {
        if self.mutation_watch.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (depth, a) in std::iter::once(n).chain(self.dom.ancestors(n)).enumerate() {
            if self
                .mutation_watch
                .iter()
                .any(|&(w, subtree)| w == a && (depth == 0 || subtree))
                && !hits.contains(&a)
            {
                hits.push(a);
            }
        }
        hits
    }

    /// Record an attribute change at `id`, before it's made.
    #[cfg(feature = "script")]
    fn record_attr(&mut self, id: NodeId, name: &str) {
        let hits = self.mutation_hits(id);
        if hits.is_empty() {
            return;
        }
        let mut rec = MutationRec::new(MutationKind::Attributes, id, hits);
        rec.name = Some(name.to_owned());
        rec.old = self.dom.get_attribute(id, name).map(str::to_owned);
        self.mutation_log.push(rec);
    }

    /// Record children of `parent` added or removed between `prev` and
    /// `next` (a removal before it's made, so its ancestors still count).
    #[cfg(feature = "script")]
    fn record_children(
        &mut self,
        parent: NodeId,
        added: impl Into<Vec<NodeId>>,
        removed: impl Into<Vec<NodeId>>,
        prev: Option<NodeId>,
        next: Option<NodeId>,
    ) {
        let hits = self.mutation_hits(parent);
        if hits.is_empty() {
            return;
        }
        // A watch elsewhere in the document should not allocate a list
        // for every moved child. Convert the small arrays only on a hit.
        let (added, removed) = (added.into(), removed.into());
        if added.is_empty() && removed.is_empty() {
            return;
        }
        let mut rec = MutationRec::new(MutationKind::ChildList, parent, hits);
        (rec.added, rec.removed, rec.prev, rec.next) = (added, removed, prev, next);
        self.mutation_log.push(rec);
    }

    /// Record `id` leaving its parent (`removed`) or arriving where it is
    /// now (`!removed`), if it has a parent.
    #[cfg(feature = "script")]
    pub(crate) fn record_move(&mut self, id: NodeId, removed: bool) {
        if self.mutation_watch.is_empty() {
            return;
        }
        if let Some(node) = self.dom.get(id)
            && let Some(p) = node.parent
        {
            // Both links include text and comments. Scanning from the
            // first child would make a batch of appends quadratic.
            let (prev, next) = (node.prev_sibling, node.next_sibling);
            if removed {
                self.record_children(p, [], [id], prev, next);
            } else {
                self.record_children(p, [id], [], prev, next);
            }
        }
    }

    fn write_attribute(&mut self, id: NodeId, name: &str, value: Option<&str>) {
        // Behavior selectors live outside the CSS sheets. A control on the
        // parent also relies on the forced repaint of a restyled root.
        let siblings = (name.eq_ignore_ascii_case(ident::CLASS)
            || name.eq_ignore_ascii_case(ident::ID))
            && ((self.stylist.has_sibling_combinators()
                // CSS + and ~ only depend on preceding elements. Even a
                // chain such as ".hot + div span" needs a following element
                // to escape this subtree. Ignore trailing text (ADR-0349).
                && std::iter::successors(self.dom.next_sibling(id), |&n| self.dom.next_sibling(n))
                    .any(|n| self.dom.node(n).is_element()))
                || !self.behavior_rules.is_empty()
                || host::has_behavior_rules()
                || self
                    .dom
                    .parent(id)
                    .is_some_and(|p| self.behaviors.contains_key(&p)));
        let inputs = self.dom.layout_inputs_epoch();
        let changed_image = name.eq_ignore_ascii_case(ident::SRC)
            && self
                .dom
                .node(id)
                .as_element()
                .is_some_and(|el| el.name == ident::IMG)
            && self.dom.get_attribute(id, ident::SRC) != value;
        self.dom.update_attribute(id, name, value, siblings);
        if changed_image && self.styles.contains_key(&id) {
            self.pending_images.insert(id, self.source_url(id));
            self.layout_cache.get_mut().invalidate();
            self.needs_layout = true;
        }
        if self.dom.layout_inputs_epoch() != inputs {
            self.layout_cache.get_mut().invalidate();
        }
        self.dirty_flag.set(true);
    }

    pub(crate) fn el_set_attr(&mut self, id: NodeId, name: &str, value: &str) {
        if self.dom.get(id).is_none() {
            return;
        }
        if self.picker.is_some() && self.dom.get_attribute(id, name) != Some(value) {
            self.picker_attribute_changed(id, name);
        }
        self.popup_attribute_written(id, name);
        #[cfg(feature = "script")]
        self.record_attr(id, name);
        // Only snapshot the old value when someone's listening - a plain
        // element (the common case, e.g. a class toggle) pays nothing extra.
        // Record the write for observers, but repeated JSX props do not
        // need to dirty an unchanged subtree or notify a native behavior.
        let previous = self.dom.get_attribute(id, name);
        if previous == Some(value) {
            return;
        }
        let notify = self.behaviors.contains_key(&id);
        let old = notify.then(|| previous.map(str::to_owned));
        self.write_attribute(id, name, Some(value));
        if notify {
            self.fire_attribute_changed(id, name, old.flatten().as_deref(), Some(value));
        }
    }

    pub(crate) fn el_remove_attr(&mut self, id: NodeId, name: &str) {
        if self.dom.get(id).is_none() {
            return;
        }
        if self.picker.is_some() && self.dom.get_attribute(id, name).is_some() {
            self.picker_attribute_changed(id, name);
        }
        self.popup_attribute_written(id, name);
        #[cfg(feature = "script")]
        if self.dom.get_attribute(id, name).is_some() {
            self.record_attr(id, name);
        }
        let notify = self.behaviors.contains_key(&id);
        let old = notify.then(|| self.dom.get_attribute(id, name).map(str::to_owned));
        self.write_attribute(id, name, None);
        if let Some(Some(o)) = old {
            self.fire_attribute_changed(id, name, Some(&o), None);
        }
    }

    /// Run [`Behavior::attribute_changed`] for every behavior on `id` (a
    /// [`ScriptComponent`] defers `inst.attributeChanged(name, old, new)`).
    /// Skipped entirely when `id` has no behaviors - the common case.
    pub(crate) fn fire_attribute_changed(
        &mut self,
        id: NodeId,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) {
        let Some(mut list) = self.behaviors.remove(&id) else {
            return;
        };
        let dirty = self.dirty_flag.clone();
        for a in &mut list {
            let mut ctx = behavior::BehaviorCtx {
                d: &mut *self,
                dirty: &dirty,
            };
            a.ctl.attribute_changed(id, name, old, new, &mut ctx);
        }
        self.behaviors.insert(id, list);
    }

    pub(crate) fn el_set_state(&mut self, id: NodeId, state: impl Into<State>, on: bool) {
        if self.dom.get(id).is_none() {
            return;
        }
        self.dom.set_state(id, state, on);
        self.dirty_flag.set(true);
    }

    #[cfg(feature = "script")]
    pub(crate) fn el_set_class(&mut self, id: NodeId, class: &str, on: bool) {
        if self.dom.get(id).is_none() {
            return;
        }
        let mut set: Vec<String> = self
            .dom
            .get_attribute(id, ident::CLASS)
            .map(|c| c.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        set.retain(|c| c != class);
        if on {
            set.push(class.to_owned());
        }
        let value = set.join(" ");
        if self.picker.is_some() && self.dom.get_attribute(id, ident::CLASS) != Some(&value) {
            self.picker_attribute_changed(id, ident::CLASS);
        }
        #[cfg(feature = "script")]
        self.record_attr(id, ident::CLASS);
        self.write_attribute(id, ident::CLASS, Some(&value));
    }

    /// Overwrite a **text node**'s content in place.
    pub(crate) fn el_set_text_node<'a>(
        &mut self,
        id: NodeId,
        text: impl Into<std::borrow::Cow<'a, str>>,
    ) {
        let text = text.into();
        let Some(NodeKind::Text(old)) = self.dom.get(id).map(|n| &n.kind) else {
            return;
        };
        if old.as_str() == text {
            return;
        }
        let emptiness_changed = old.trim().is_empty() != text.trim().is_empty();
        self.picker_content_changed(id);
        // Closing a picker may have removed the text node.
        #[cfg(feature = "script")]
        if let Some(NodeKind::Text(old)) = self.dom.get(id).map(|n| &n.kind) {
            let hits = self.mutation_hits(id);
            if !hits.is_empty() {
                let mut rec = MutationRec::new(MutationKind::CharacterData, id, hits);
                rec.old = Some(old.clone());
                self.mutation_log.push(rec);
            }
        }
        let epoch = self.dom.layout_inputs_epoch();
        let Some(NodeKind::Text(t)) = self.dom.get_mut(id).map(|n| &mut n.kind) else {
            return;
        };
        *t = text.into_owned();
        // A text node has no style or box of its own - its containing element
        // must re-lay-out (the inline context re-measures) and repaint.
        // `mark_restyle_subtree(text)` alone did neither (restyle skips
        // non-elements), so a `patch()` text update never reached the screen.
        if let Some(p) = self.dom.parent(id) {
            if !emptiness_changed {
                self.layout_cache.get_mut().note_text(&self.dom, p, epoch);
            }
            self.dom.mark_relayout(p);
            // Match Dom's :empty test, including whitespace-only strings.
            if emptiness_changed {
                self.dom.mark_restyle_subtree(p);
                if let Some(grandparent) = self.dom.parent(p) {
                    self.changed_siblings.insert(grandparent);
                }
            }
        }
        self.dirty_flag.set(true);
    }

    /// Direct child of `parent` containing the current event target. Follow
    /// the live tree because an earlier listener may have moved the target.
    fn child_with_target(&self, parent: NodeId) -> Option<NodeId> {
        let mut child = self.dispatch_target?;
        while let Some(p) = self.dom.parent(child) {
            if p == parent {
                return Some(child);
            }
            child = p;
        }
        None
    }

    fn detach_for_dispatch(&mut self, root: NodeId) {
        self.dom.detach(root);
        self.detached_during_dispatch.push(root);
    }

    fn clear_dom_children(&mut self, parent: NodeId) {
        if self.dom.first_child(parent).is_some()
            && let Some(branch) = self.child_with_target(parent)
        {
            self.detach_for_dispatch(branch);
        }
        let doomed = self.dom.descendants(parent);
        self.reap_nodes(&doomed);
        self.dom.clear_children(parent);
    }

    /// Remove immediately from the tree. Defer destruction only if the
    /// current event still needs a node in this branch (ADR-0366).
    pub(crate) fn remove_dom_subtree(&mut self, root: NodeId) {
        if self.dispatch_target == Some(root) || self.child_with_target(root).is_some() {
            self.detach_for_dispatch(root);
            return;
        }
        let mut doomed = self.dom.descendants(root);
        doomed.push(root);
        self.reap_nodes(&doomed);
        self.dom.remove(root);
    }

    pub(crate) fn finish_event_walk(&mut self) {
        self.dispatch_target = None;
        while let Some(root) = self.detached_during_dispatch.pop() {
            // A later listener may have reinserted the branch or removed
            // it again. Only reap roots that are still ours.
            if self.dom.get(root).is_some() && self.dom.parent(root).is_none() {
                self.remove_dom_subtree(root);
            }
        }
    }

    pub(crate) fn only_text_child(&self, parent: NodeId) -> Option<NodeId> {
        let node = self.dom.get(parent)?;
        let child = node.first_child?;
        (node.last_child == Some(child) && matches!(self.dom.node(child).kind, NodeKind::Text(_)))
            .then_some(child)
    }

    /// Replace an **element**'s children with a single text node. An element
    /// whose only child already is a text node keeps it and has it
    /// overwritten in place (nothing to reap - the common
    /// "update a label" case).
    pub(crate) fn el_set_text_content(&mut self, id: NodeId, text: &str) {
        if self.dom.get(id).is_none() {
            return;
        }
        // an observer is told the children were replaced, as the DOM does
        // (ADR-0179): no in-place shortcut then
        #[cfg(feature = "script")]
        let watched = !self.mutation_hits(id).is_empty();
        #[cfg(not(feature = "script"))]
        let watched = false;
        if !watched && let Some(only) = self.only_text_child(id) {
            self.el_set_text_node(only, text);
            return;
        }
        self.picker_content_changed(id);
        #[cfg(feature = "script")]
        let gone: Vec<NodeId> = if watched {
            self.dom.children(id).collect()
        } else {
            Vec::new()
        };
        self.clear_dom_children(id);
        let t = self.dom.create_text(text);
        self.dom.append_child(id, t);
        #[cfg(feature = "script")]
        if watched {
            self.record_children(id, [t], gone, None, None);
        }
        self.dom.mark_restyle_subtree(id);
        self.dirty_flag.set(true);
    }

    pub(crate) fn el_append_child(&mut self, parent: NodeId, child: NodeId) {
        self.el_insert_before(parent, child, None);
    }

    /// Check once after child list edits. Every other edit keeps its normal dirty
    /// flags, including class changes made before or after a move.
    pub(crate) fn resolve_sibling_styles(&mut self) {
        if self.changed_siblings.is_empty() {
            return;
        }
        // Native selector rules are registered outside the CSS index.
        let rules = !self.behavior_rules.is_empty() || host::has_behavior_rules();
        for parent in self.changed_siblings.drain() {
            if self.needs_restyle
                || self
                    .dom
                    .get(parent)
                    .is_none_or(|p| p.flags.contains(NodeFlags::RESTYLE_SUBTREE))
            {
                continue;
            }
            // The first legend has special geometry and can change which
            // descendants inherit a disabled fieldset's state.
            if rules
                || self
                    .dom
                    .node(parent)
                    .as_element()
                    .is_some_and(|e| e.name == ident::FIELDSET)
                || self.dom.children(parent).any(|id| {
                    self.dom.node(id).is_element()
                        && self.stylist.may_depend_on_order(self.dom.cursor(id))
                })
            {
                self.dom.mark_restyle_subtree(parent);
            }
        }
    }

    fn ordinary_child(&self, parent: NodeId, child: NodeId) -> bool {
        self.dom
            .get(child)
            .is_some_and(|n| n.parent == Some(parent))
            && !self.dom.is_pseudo(child)
    }

    // An existing element proves :empty cannot change. Looking at the
    // two ends keeps this test constant time during long edit batches.
    fn populated_parent(&self, parent: NodeId) -> bool {
        let element = |id| self.dom.node(id).is_element();
        self.dom.get(parent).is_some_and(|node| {
            node.flags.contains(NodeFlags::IN_DOCUMENT)
                && (node.first_child.is_some_and(element) || node.last_child.is_some_and(element))
        })
    }

    pub(crate) fn el_insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) {
        self.picker_content_changed(parent);
        self.picker_content_changed(child);
        self.popup_structure_changed();
        if self.dom.get(parent).is_none() || self.dom.get(child).is_none() {
            return;
        }
        // `reference` not under `parent` (or freed) -> fall back to append, same
        // as DOM `insertBefore(c, null)`. A move, never a removal - behaviors /
        // listeners / `__els` identity ride along, so do **not** reap.
        let reference = reference.filter(|&r| self.dom.parent(r) == Some(parent));
        #[cfg(feature = "script")]
        self.record_move(child, true);
        let previous = self.dom.parent(child);
        // Dom marks the new branch itself. On a populated container a
        // sparse insertion need only check for order-sensitive siblings.
        // Keep a single restyle root for bulk construction and controls.
        let insert = previous.is_none()
            && self.dom.dirty_nodes().len() <= style::RESTYLE_ROOTS_WALK_MAX
            && !self
                .dom
                .node(parent)
                .flags
                .contains(NodeFlags::RESTYLE_SUBTREE)
            && self.dom.node(child).is_element()
            && self.populated_parent(parent)
            && !self.behaviors.contains_key(&parent);
        let reorder = previous == Some(parent)
            && !self.dom.is_pseudo(child)
            && self.dom.node(parent).flags.contains(NodeFlags::IN_DOCUMENT);
        let already_dirty = self
            .dom
            .node(child)
            .flags
            .contains(NodeFlags::RESTYLE_SUBTREE);
        self.dom.insert_before(parent, child, reference);
        if reorder {
            self.layout_cache.get_mut().note_reorder(parent);
            self.changed_siblings.insert(parent);
            // Dom conservatively marks a reparented child. Its ancestors
            // did not change here. Never clear a pre-existing invalidation.
            if !already_dirty {
                self.dom.clear_flags(child, NodeFlags::RESTYLE_SUBTREE);
            }
        } else if insert {
            self.changed_siblings.insert(parent);
        } else {
            // Moving to a different parent also changes the position
            // and :only-child state of siblings left behind.
            if let Some(old) = previous {
                self.dom.mark_restyle_subtree(old);
            }
            self.dom.mark_restyle_subtree(parent);
        }
        #[cfg(feature = "script")]
        self.record_move(child, false);
        #[cfg(feature = "script")]
        {
            self.needs_component_rescan |= !reorder;
        }
        self.dirty_flag.set(true);
    }

    pub(crate) fn el_remove_node(&mut self, id: NodeId) {
        if self.dom.get(id).is_none() {
            return;
        }
        let parent = self.dom.parent(id);
        #[cfg(feature = "script")]
        self.record_move(id, true);
        self.remove_dom_subtree(id);
        if let Some(p) = parent {
            if self.populated_parent(p) {
                self.changed_siblings.insert(p);
            } else {
                self.dom.mark_restyle_subtree(p);
            }
        }
        self.dirty_flag.set(true);
    }

    /// Replace an element's children by parsing `html`. Reaps the freed subtree
    /// (behaviors + native listeners + queues its keys for the script engine).
    pub(crate) fn el_replace_children_with_html(&mut self, id: NodeId, html: &str) {
        self.picker_content_changed(id);
        if self.dom.get(id).is_none() {
            return;
        }
        #[cfg(any(feature = "table", feature = "vtree"))]
        let context = self.dom.node(id).as_element().map(|e| e.name.to_string());
        #[cfg(any(feature = "table", feature = "vtree"))]
        let id = self.dom.ensure_template_content(id).unwrap_or(id);
        #[cfg(feature = "script")]
        let watched = !self.mutation_hits(id).is_empty();
        #[cfg(feature = "script")]
        let gone: Vec<NodeId> = if watched {
            self.dom.children(id).collect()
        } else {
            Vec::new()
        };
        self.clear_dom_children(id);
        #[cfg(any(feature = "table", feature = "vtree"))]
        let frag = html::parse_fragment(&mut self.dom, html, context.as_deref());
        #[cfg(not(any(feature = "table", feature = "vtree")))]
        let frag = html::parse_fragment(&mut self.dom, html, None);
        let kids: Vec<NodeId> = self.dom.children(frag).collect();
        for &k in &kids {
            self.dom.append_child(id, k);
        }
        #[cfg(feature = "script")]
        if watched {
            self.record_children(id, kids, gone, None, None);
        }
        self.dom.remove(frag);
        self.dom.mark_restyle_subtree(id);
        #[cfg(feature = "script")]
        {
            self.needs_component_rescan = true;
        }
        self.dirty_flag.set(true);
    }
}

impl Document {
    // --- mutation -------------------------------------------------

    pub fn set_state(&mut self, id: NodeId, state: impl Into<State>, on: bool) {
        self.inner.borrow_mut().el_set_state(id, state, on);
    }

    /// Whether the text field `id` types over its text (Insert toggles it;
    /// the `:overwrite` state, ADR-0143).
    pub fn overwrite(&self, id: NodeId) -> bool {
        crate::behavior::overwrites(&self.inner.borrow().dom, id)
    }

    /// Switch the text field `id` to overwriting or inserting, as Insert
    /// does (ADR-0143).
    pub fn set_overwrite(&mut self, id: NodeId, on: bool) {
        self.set_state(id, StateKind::Overwrite, on);
    }

    /// Set an attribute of the element `id`; a freed id or another node
    /// kind is ignored ([`Self::try_set_attribute`] reports it).
    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        self.inner.borrow_mut().el_set_attr(id, name, value);
    }

    /// [`Self::set_attribute`], with an error when `id` is gone or isn't an
    /// element (ADR-0164).
    pub fn try_set_attribute(
        &mut self,
        id: NodeId,
        name: &str,
        value: &str,
    ) -> Result<(), DocumentError> {
        self.element(id)?;
        self.set_attribute(id, name, value);
        Ok(())
    }

    /// Remove an attribute of the element `id`; see [`Self::set_attribute`].
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        self.inner.borrow_mut().el_remove_attr(id, name);
    }

    /// [`Self::remove_attribute`], with an error when `id` is gone or isn't
    /// an element.
    pub fn try_remove_attribute(&mut self, id: NodeId, name: &str) -> Result<(), DocumentError> {
        self.element(id)?;
        self.remove_attribute(id, name);
        Ok(())
    }

    /// `Ok` when `id` is a live element.
    pub(crate) fn element(&self, id: NodeId) -> Result<(), DocumentError> {
        match self.inner.borrow().dom.get(id).map(|n| &n.kind) {
            None => Err(DocumentError::NoSuchNode(id)),
            Some(NodeKind::Element(_)) => Ok(()),
            Some(_) => Err(DocumentError::NotAnElement(id)),
        }
    }

    /// Insert a new element before an ordinary child, or append for `None`.
    /// Returns `None` without creating a node for a stale or non-element
    /// parent, synthetic node, invalid reference or empty tag name.
    pub fn insert_element_before(
        &mut self,
        parent: NodeId,
        name: &str,
        before: Option<NodeId>,
    ) -> Option<NodeId> {
        let mut d = self.inner.borrow_mut();
        if name.is_empty()
            || !d.dom.get(parent)?.is_element()
            || d.dom.is_pseudo(parent)
            || before.is_some_and(|id| !d.ordinary_child(parent, id))
        {
            return None;
        }
        let child = d.dom.create_element(name);
        d.el_insert_before(parent, child, before);
        Some(child)
    }

    /// Move an existing child within its parent without detaching behaviors
    /// or listeners. A missing reference means the end. Returns false for
    /// stale nodes, pseudo-elements or nodes outside this sibling list.
    pub fn move_child_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        before: Option<NodeId>,
    ) -> bool {
        let mut d = self.inner.borrow_mut();
        if !d.dom.get(parent).is_some_and(|n| n.is_element())
            || d.dom.is_pseudo(parent)
            || !d.ordinary_child(parent, child)
            || before.is_some_and(|id| !d.ordinary_child(parent, id))
        {
            return false;
        }
        if before != Some(child) && d.dom.next_sibling(child) != before {
            d.el_insert_before(parent, child, before);
        }
        true
    }

    /// Set the text of `id`, like the DOM's `textContent` setter: a **text
    /// node** is overwritten in place; an **element**'s children are
    /// replaced by a single text node holding `text` (taken literally - no
    /// markup is parsed; [`Self::set_inner_html`] parses). Freed ids and
    /// other node kinds are ignored ([`Self::try_set_text`] reports them).
    pub fn set_text(&mut self, id: NodeId, text: &str) {
        let mut d = self.inner.borrow_mut();
        match d.dom.get(id).map(|n| &n.kind) {
            Some(NodeKind::Text(_)) => d.el_set_text_node(id, text),
            Some(NodeKind::Element(_)) => d.el_set_text_content(id, text),
            _ => {}
        }
    }

    /// [`Self::set_text`], with an error when `id` is gone or is neither an
    /// element nor a text node (ADR-0164).
    pub fn try_set_text(&mut self, id: NodeId, text: &str) -> Result<(), DocumentError> {
        match self.inner.borrow().dom.get(id).map(|n| &n.kind) {
            Some(NodeKind::Text(_) | NodeKind::Element(_)) => {}
            None => return Err(DocumentError::NoSuchNode(id)),
            Some(_) => return Err(DocumentError::NotAnElement(id)),
        }
        self.set_text(id, text);
        Ok(())
    }

    /// Replace the children of the element `id` with parsed `html_src`; a
    /// freed id or another node kind is ignored
    /// ([`Self::try_set_inner_html`] reports it).
    pub fn set_inner_html(&mut self, id: NodeId, html_src: &str) {
        // `el_replace_children_with_html` reaps the freed subtree (behaviors +
        // native listeners) and queues its keys; `reap_script_side` then drops
        // their QuickJS listeners. One protocol, shared with the JS path.
        self.inner
            .borrow_mut()
            .el_replace_children_with_html(id, html_src);
        self.reap_script_side();
    }

    /// [`Self::set_inner_html`], with an error when `id` is gone or isn't an
    /// element (ADR-0164).
    pub fn try_set_inner_html(&mut self, id: NodeId, html_src: &str) -> Result<(), DocumentError> {
        self.element(id)?;
        self.set_inner_html(id, html_src);
        Ok(())
    }

    /// Remove the node `id` and everything under it, as the DOM's
    /// `el.remove()`: its behaviors detach, its listeners go, its ids are
    /// freed. A freed id, or the document node itself, is ignored
    /// ([`Self::try_remove`] reports them).
    pub fn remove(&mut self, id: NodeId) {
        if id == self.document() {
            return;
        }
        self.inner.borrow_mut().el_remove_node(id);
        self.reap_script_side();
    }

    /// [`Self::remove`], with an error when `id` is gone or is the document
    /// node.
    pub fn try_remove(&mut self, id: NodeId) -> Result<(), DocumentError> {
        if self.inner.borrow().dom.get(id).is_none() {
            return Err(DocumentError::NoSuchNode(id));
        }
        if id == self.document() {
            return Err(DocumentError::NotAnElement(id));
        }
        self.remove(id);
        Ok(())
    }
}
