//! Logical tree semantics and versioned offscreen discovery/realization.

use super::*;
use accesskit::{Action, ActionRequest, NodeId as AkId};
use rwg_value::names::ident;

static NEXT_SEMANTIC: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
pub enum AccessibilityTreeAction {
    Publish,
    Realize,
    Focus,
    Select,
    Add,
    Remove,
    Expand,
    Collapse,
}
#[derive(Default)]
pub(crate) struct State {
    ids: HashMap<ItemId, AkId>,
    requested: Option<(Parent, u64, u64)>,
    pub(super) peer: Option<(Parent, u64, ItemId, u64)>,
    action: Option<(Parent, u64, u64, Option<ItemId>, AccessibilityTreeAction)>,
}
pub(crate) struct SemanticItem {
    pub id: AkId,
    pub dom: Option<NodeId>,
    pub children: Vec<AkId>,
    pub class: String,
    pub label: String,
    pub expanded: Option<bool>,
    pub selected: bool,
    pub level: u32,
    pub index: u64,
    pub count: Option<u64>,
}
pub(crate) struct Snapshot {
    pub items: Vec<SemanticItem>,
    pub roots: Vec<AkId>,
    pub class: String,
    pub active: Option<AkId>,
}

impl super::State {
    pub(super) fn prepare_accessibility(&mut self, doc: &mut Document, root: NodeId) {
        let requested = self.accessibility.borrow().requested;
        if let Some((parent, index, generation)) = requested
            && self.generation(parent) == generation
        {
            self.request(parent, index);
            if let Some(item) = self.item(parent, index) {
                let peer = (parent, index, item.id, generation);
                if self.accessibility.borrow().peer != Some(peer) {
                    self.accessibility.borrow_mut().peer = Some(peer);
                    let mut d = doc.inner.borrow_mut();
                    d.needs_paint = true;
                    d.dirty_flag.set(true);
                }
            }
        }
        let action = self.accessibility.borrow().action;
        if let Some((parent, index, generation, expected, action)) = action {
            if self.generation(parent) != generation {
                self.accessibility.borrow_mut().action = None;
                return;
            }
            self.request(parent, index);
            if self.branches.get(&parent).is_some_and(|b| b.stale) {
                return;
            }
            let Some(item) = self.item(parent, index) else {
                return;
            };
            let id = item.id;
            if expected.is_some_and(|expected| expected != id) {
                self.accessibility.borrow_mut().action = None;
                return;
            }
            let Some(path) = self.cached_path(id) else {
                return;
            };
            self.accessibility.borrow_mut().action = None;
            match action {
                AccessibilityTreeAction::Expand => {
                    if let Err(message) = self.expand(id) {
                        error(&doc.inner.borrow(), message);
                    }
                }
                AccessibilityTreeAction::Collapse => {
                    if !self.edits.is_empty() || doc.inner.borrow().composition_origin.is_some() {
                        error(
                            &doc.inner.borrow(),
                            "finish edits and native composition before collapsing",
                        );
                        return;
                    }
                    self.expanded.remove(&id);
                    let mut d = doc.inner.borrow_mut();
                    if let Some(tree) = d.trees.get_mut(&root)
                        && let Some(Key::Source(active)) = tree.active.as_ref()
                        && self
                            .cached_path(*active)
                            .is_some_and(|p| p.iter().any(|l| l.id == id))
                    {
                        tree.active = Some(Key::Source(id));
                    }
                    self.dirty = true;
                }
                AccessibilityTreeAction::Add | AccessibilityTreeAction::Remove => {
                    let mut d = doc.inner.borrow_mut();
                    if let Some(tree) = d.trees.get_mut(&root) {
                        if matches!(action, AccessibilityTreeAction::Add) {
                            self.excluded.remove(&id);
                            tree.selected.insert(Key::Source(id));
                        } else {
                            tree.selected.remove(&Key::Source(id));
                            self.excluded.insert(id);
                        }
                        tree.epoch = tree.epoch.wrapping_add(1);
                        d.dirty_flag.set(true);
                    }
                }
                AccessibilityTreeAction::Publish => {}
                _ => {
                    self.cancel_navigation();
                    self.anchor = None;
                    self.navigation = Some(navigation::Navigation {
                        key_after_reveal: None,
                        keyboard: false,
                        path: Vec::new(),
                        position: None,
                        expected: Some(id),
                        operation: NavigationOperation::new(),
                        focus: matches!(
                            action,
                            AccessibilityTreeAction::Focus | AccessibilityTreeAction::Select
                        ),
                        modifiers: matches!(action, AccessibilityTreeAction::Select)
                            .then(Modifiers::default),
                    });
                    if let Err(message) = self.follow_path(path) {
                        error(&doc.inner.borrow(), message);
                    }
                }
            }
        }
    }
}

pub(crate) fn snapshot(d: &DocInner, root: NodeId) -> Option<Snapshot> {
    let tree = d.trees.get(&root)?;
    let source = tree.source.as_ref()?;
    let mut ids: HashSet<_> = source.mounted.keys().copied().collect();
    let mut a11y = source.accessibility.borrow_mut();
    if let Some((parent, index, id, generation)) = a11y.peer {
        if source.generation(parent) == generation
            && source.item(parent, index).is_some_and(|i| i.id == id)
        {
            ids.insert(id);
        } else {
            a11y.peer = None;
        }
    }
    if let Some(Key::Source(id)) = tree.active
        && source.metadata(id).is_some()
    {
        ids.insert(id);
    }
    let mut work: Vec<_> = ids.iter().copied().collect();
    while let Some(id) = work.pop() {
        if let Some((Parent::Item(parent), _, _)) = source.metadata(id)
            && ids.insert(parent)
        {
            work.push(parent);
        }
        if ids.len() > 8192 {
            error(d, "virtual accessibility ancestor budget exceeded");
            return None;
        }
    }
    a11y.ids.retain(|id, _| ids.contains(id));
    for &id in &ids {
        if NEXT_SEMANTIC.load(Ordering::Relaxed) >= 0x7fff_ffff {
            error(d, "semantic identity space exhausted");
            return None;
        }
        a11y.ids.entry(id).or_insert_with(|| {
            // Low slot zero belongs to no DOM node, text run or view window.
            let serial = NEXT_SEMANTIC.fetch_add(1, Ordering::Relaxed);
            AkId((1 << 63) | (serial << 32))
        });
    }
    let mut items = Vec::new();
    let mut ordered = Vec::new();
    for &id in &ids {
        let Some((parent, index, hint)) = source.metadata(id) else {
            continue;
        };
        let count = source.branches.get(&parent).and_then(|b| b.count);
        let generation = source.generation(parent);
        let child = source.branches.get(&Parent::Item(id));
        let child_count = if hint == ChildHint::None {
            Some(0)
        } else {
            child.and_then(|b| b.count)
        };
        let child_generation = source.generation(Parent::Item(id));
        let dom = source.mounted.get(&id).map(|m| m.node);
        let mut level = 1u32;
        let mut ancestor = parent;
        let mut seen = HashSet::new();
        while let Parent::Item(parent) = ancestor {
            if !seen.insert(parent) {
                break;
            }
            level = level.saturating_add(1);
            let Some((p, _, _)) = source.metadata(parent) else {
                break;
            };
            ancestor = p;
        }
        let parent_text = match parent {
            Parent::Root => ident::ROOT.into(),
            Parent::Item(id) => id.0.to_string(),
        };
        let class = format!(
            "rwg.tree-item:{}:{}:{}:{}:{}:{}:{}:{}",
            tree.binding,
            id.0,
            parent_text,
            generation,
            index,
            child_generation,
            child_count.map_or_else(|| "unknown".into(), |n| n.to_string()),
            u8::from(dom.is_some())
        );
        let label = dom.map(|n| caption(d, n)).unwrap_or_else(|| {
            source
                .find_item(id)
                .map(|(_, _, item)| {
                    source.templates[&item.template]
                        .recipe
                        .caption(&item.fields)
                })
                .or_else(|| {
                    source
                        .branches
                        .get(&parent)?
                        .skeletons
                        .get(&index)
                        .map(|s| s.caption.clone())
                })
                .unwrap_or_default()
        });
        let semantic = SemanticItem {
            id: a11y.ids[&id],
            dom,
            children: Vec::new(),
            class,
            label,
            expanded: (hint != ChildHint::None).then(|| source.expanded.contains(&id)),
            selected: tree.is_selected(&Key::Source(id)),
            level,
            index,
            count,
        };
        ordered.push((id, parent, index));
        items.push(semantic);
    }
    let mut by_parent: HashMap<Parent, Vec<(u64, AkId)>> = HashMap::new();
    for (id, parent, index) in ordered {
        by_parent
            .entry(parent)
            .or_default()
            .push((index, a11y.ids[&id]));
    }
    for children in by_parent.values_mut() {
        children.sort_by_key(|&(index, _)| index);
    }
    for (&id, &semantic) in &a11y.ids {
        if let Some(item) = items.iter_mut().find(|i| i.id == semantic) {
            item.children = by_parent
                .get(&Parent::Item(id))
                .map(|v| v.iter().map(|&(_, id)| id).collect())
                .unwrap_or_default();
        }
    }
    let class = format!(
        "rwg.virtual-tree:{}:{}:{}",
        tree.binding,
        source
            .branches
            .get(&Parent::Root)
            .map_or(0, |b| b.generation),
        source
            .branches
            .get(&Parent::Root)
            .and_then(|b| b.count)
            .map_or_else(|| "unknown".into(), |n| n.to_string())
    );
    Some(Snapshot {
        items,
        roots: by_parent
            .get(&Parent::Root)
            .map(|v| v.iter().map(|&(_, id)| id).collect())
            .unwrap_or_default(),
        class,
        active: tree.active.as_ref().and_then(|k| match k {
            Key::Source(id) => a11y.ids.get(id).copied(),
            _ => None,
        }),
    })
}

impl Document {
    pub(crate) fn virtual_tree_accessibility_selection(
        &mut self,
        target: AkId,
        additive: Option<bool>,
    ) -> Option<bool> {
        let d = self.inner.borrow();
        let found = d.trees.iter().find_map(|(&root, tree)| {
            let source = tree.source.as_ref()?;
            let id = source
                .accessibility
                .borrow()
                .ids
                .iter()
                .find(|(_, id)| **id == target)
                .map(|(&id, _)| id)?;
            let (parent, index, _) = source.metadata(id)?;
            Some((
                root,
                tree.binding,
                parent,
                index,
                id,
                source.generation(parent),
            ))
        });
        let (root, binding, parent, index, id, generation) = found?;
        drop(d);
        Some(self.accessibility_tree_request(
            root,
            binding,
            parent,
            generation,
            index,
            Some(id),
            match additive {
                None => AccessibilityTreeAction::Select,
                Some(true) => AccessibilityTreeAction::Add,
                Some(false) => AccessibilityTreeAction::Remove,
            },
        ))
    }
    /// Versioned native discovery/realization. Never enumerate the full source.
    #[allow(clippy::too_many_arguments)]
    pub fn accessibility_tree_request(
        &mut self,
        root: NodeId,
        binding: u64,
        parent: Parent,
        generation: u64,
        index: u64,
        expected: Option<ItemId>,
        action: AccessibilityTreeAction,
    ) -> bool {
        let mut d = self.inner.borrow_mut();
        if d.dom.is_disabled(root) {
            return false;
        }
        let multiple = d.dom.get_attribute(root, ident::SELECTION) == Some(ident::MULTIPLE);
        let selectable = d.dom.get_attribute(root, ident::SELECTION) != Some(ident::NONE);
        if matches!(
            action,
            AccessibilityTreeAction::Select
                | AccessibilityTreeAction::Add
                | AccessibilityTreeAction::Remove
        ) && !selectable
        {
            return false;
        }
        let action = if matches!(action, AccessibilityTreeAction::Add) && !multiple {
            AccessibilityTreeAction::Select
        } else {
            action
        };
        let Some(tree) = d.trees.get_mut(&root).filter(|t| t.binding == binding) else {
            return false;
        };
        let Some(source) = tree.source.as_mut() else {
            return false;
        };
        if source.generation(parent) != generation
            || source
                .branches
                .get(&parent)
                .and_then(|b| b.count)
                .is_some_and(|n| index >= n)
        {
            return false;
        }
        let a11y = source.accessibility.get_mut();
        a11y.requested = Some((parent, index, generation));
        if !matches!(action, AccessibilityTreeAction::Publish) {
            a11y.action = Some((parent, index, generation, expected, action));
        }
        d.dirty_flag.set(true);
        d.needs_paint = true;
        true
    }
    pub(crate) fn virtual_tree_accessibility_action(
        &mut self,
        request: &ActionRequest,
    ) -> Option<bool> {
        let d = self.inner.borrow();
        let found = d.trees.iter().find_map(|(&root, tree)| {
            let source = tree.source.as_ref()?;
            let id = source
                .accessibility
                .borrow()
                .ids
                .iter()
                .find(|(_, id)| **id == request.target_node)
                .map(|(&id, _)| id)?;
            let (parent, index, _) = source.metadata(id)?;
            Some((
                root,
                tree.binding,
                id,
                parent,
                index,
                source.generation(parent),
            ))
        });
        let (root, binding, id, parent, index, generation) = found?;
        let action = match request.action {
            Action::Focus => AccessibilityTreeAction::Focus,
            Action::Click => AccessibilityTreeAction::Select,
            Action::Expand => AccessibilityTreeAction::Expand,
            Action::Collapse => AccessibilityTreeAction::Collapse,
            Action::ScrollIntoView => AccessibilityTreeAction::Realize,
            _ => return Some(false),
        };
        drop(d);
        Some(self.accessibility_tree_request(
            root,
            binding,
            parent,
            generation,
            index,
            Some(id),
            action,
        ))
    }
}
