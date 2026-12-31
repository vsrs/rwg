//! Sparse hierarchy projection and bounded DOM windows.

use super::*;
use rwg_value::names::ident;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Item {
        parent: Parent,
        index: u64,
        id: ItemId,
        depth: u32,
    },
    Gap {
        parent: Parent,
        start: u64,
        count: u64,
        depth: u32,
    },
}
#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub kind: Kind,
    pub height: f64,
    pub position: u64,
}

pub(super) fn viewport(d: &DocInner, root: NodeId) -> (NodeId, Rect, f64) {
    let scroll = std::iter::once(root)
        .chain(d.dom.ancestors(root))
        .find(|n| {
            d.styles
                .get(n)
                .is_some_and(|s| s.overflow_y.is_scroll_frame())
        })
        .unwrap_or(d.root);
    let port = if scroll == d.root {
        d.page_port()
    } else {
        d.viewport_rect_of(scroll).unwrap_or_default()
    };
    let offset = if scroll == root {
        d.scroll_at(root).y as f64
    } else {
        d.viewport_rect_of(root)
            .map_or(0.0, |r| (port.y - r.y).max(0.0) as f64)
    };
    (scroll, port, offset)
}

impl DocInner {
    pub(crate) fn defer_tree_thumb(&self, port: NodeId) -> bool {
        self.trees.iter().any(|(&root, tree)| {
            tree.source.as_ref().is_some_and(|s| s.logical_count > 256)
                && viewport(self, root).0 == port
        })
    }
}

impl Branch {
    fn item(&self, index: u64) -> Option<&Item> {
        let (&start, page) = self.pages.range(..=index).next_back()?;
        page.items.get(usize::try_from(index - start).ok()?)
    }
}

// Keep checking live attributes on every poll. Avoid allocating replacement
// strings for unchanged values, but still repair noncanonical author edits.
fn decimal_matches(s: &str, value: u64) -> bool {
    !s.starts_with('+') && (s.len() == 1 || !s.starts_with('0')) && s.parse() == Ok(value)
}

fn number_attr(d: &mut DocInner, node: NodeId, key: &str, value: u64) {
    if !d
        .dom
        .get_attribute(node, key)
        .is_some_and(|s| decimal_matches(s, value))
    {
        d.el_set_attr(node, key, &value.to_string());
    }
}

impl State {
    pub(super) fn item(&self, parent: Parent, index: u64) -> Option<&Item> {
        self.branches.get(&parent)?.item(index)
    }
    pub(super) fn find_item(&self, id: ItemId) -> Option<(Parent, u64, &Item)> {
        self.branches.iter().find_map(|(&parent, branch)| {
            branch.pages.iter().find_map(|(&start, page)| {
                page.items
                    .iter()
                    .enumerate()
                    .find(|(_, i)| i.id == id)
                    .map(|(i, item)| (parent, start + i as u64, item))
            })
        })
    }
    pub(in crate::tree) fn metadata(&self, id: ItemId) -> Option<(Parent, u64, ChildHint)> {
        self.find_item(id)
            .map(|(p, i, item)| (p, i, item.children))
            .or_else(|| {
                self.branches.iter().find_map(|(&parent, branch)| {
                    branch
                        .skeletons
                        .iter()
                        .find(|(_, s)| s.id == id)
                        .map(|(&index, s)| (parent, index, s.children))
                })
            })
    }
    pub(super) fn project(&mut self) {
        let mut work = vec![Kind::Gap {
            parent: Parent::Root,
            start: 0,
            count: 0,
            depth: 1,
        }];
        let mut result = Vec::new();
        let mut position = 0u64;
        let mut height = 0.0;
        // A zero-count work entry expands a branch. Positive entries are sparse gaps.
        while let Some(kind) = work.pop() {
            match kind {
                Kind::Gap {
                    parent,
                    depth,
                    count: 0,
                    ..
                } => {
                    if depth > 128 {
                        continue;
                    }
                    let Some(branch) = self.branches.get(&parent) else {
                        work.push(Kind::Gap {
                            parent,
                            start: 0,
                            count: 1,
                            depth,
                        });
                        continue;
                    };
                    let end = branch
                        .count
                        .unwrap_or_else(|| branch.loaded_end.saturating_add(1));
                    let mut entries: BTreeMap<u64, ItemId> = branch
                        .skeletons
                        .iter()
                        .filter(|(_, s)| {
                            self.expanded.contains(&s.id) || self.tracked.contains(&s.id)
                        })
                        .map(|(&index, s)| (index, s.id))
                        .collect();
                    for (&start, page) in &branch.pages {
                        if start >= end {
                            break;
                        }
                        for (offset, item) in page.items.iter().enumerate() {
                            let index = start + offset as u64;
                            if index >= end {
                                break;
                            }
                            entries.insert(index, item.id);
                        }
                    }
                    let mut at = 0;
                    let mut children = Vec::new();
                    for (index, id) in entries {
                        if index >= end {
                            break;
                        }
                        if index > at {
                            children.push(Kind::Gap {
                                parent,
                                start: at,
                                count: index - at,
                                depth,
                            });
                        }
                        children.push(Kind::Item {
                            parent,
                            index,
                            id,
                            depth,
                        });
                        at = index + 1;
                    }
                    if at < end {
                        children.push(Kind::Gap {
                            parent,
                            start: at,
                            count: end - at,
                            depth,
                        });
                    }
                    work.extend(children.into_iter().rev());
                }
                Kind::Gap { count, .. } => {
                    let h = count as f64 * self.options.estimated_height;
                    result.push(Segment {
                        kind,
                        height: h,
                        position,
                    });
                    position = position.saturating_add(count);
                    height += h;
                }
                Kind::Item { id, depth, .. } => {
                    let h = self
                        .measurements
                        .get(&id)
                        .copied()
                        .unwrap_or(self.options.estimated_height);
                    result.push(Segment {
                        kind,
                        height: h,
                        position,
                    });
                    position = position.saturating_add(1);
                    height += h;
                    if self.expanded.contains(&id)
                        && self
                            .metadata(id)
                            .is_some_and(|(_, _, hint)| hint != ChildHint::None)
                    {
                        work.push(Kind::Gap {
                            parent: Parent::Item(id),
                            start: 0,
                            count: 0,
                            depth: depth + 1,
                        });
                    }
                }
            }
        }
        self.projection = result;
        self.logical_count = position;
        self.logical_height = height;
        self.dirty = false;
    }
    fn gap_scale(&self) -> f64 {
        (4_000_000.0 / self.logical_height.max(4_000_000.0)).min(1.0)
    }
    pub(super) fn segment_height(&self, segment: &Segment) -> f64 {
        segment.height
            * if matches!(segment.kind, Kind::Gap { .. }) {
                self.gap_scale()
            } else {
                1.0
            }
    }
    pub(super) fn capture_anchor(&mut self, d: &DocInner, root: NodeId) {
        if self.anchor.is_some() {
            return;
        }
        let (_, port, scroll) = viewport(d, root);
        self.anchor = self
            .mounted
            .iter()
            .filter_map(|(&id, m)| {
                let r = d.viewport_rect_of(m.node)?;
                (r.y <= port.y && r.bottom() > port.y).then_some(ScrollAnchor {
                    item: id,
                    relative: r.y - port.y,
                    scroll,
                })
            })
            .next();
    }
    pub(super) fn update_window(&mut self, doc: &mut Document, root: NodeId) {
        if self.navigation.is_none() {
            self.capture_anchor(&doc.inner.borrow(), root);
        }
        #[cfg(feature = "a11y")]
        self.prepare_accessibility(doc, root);
        let path = self
            .navigation
            .as_ref()
            .map(|n| n.path.clone())
            .unwrap_or_default();
        let mut path_parent = Parent::Root;
        for location in path {
            if !self.branches.get(&path_parent).is_some_and(|b| b.stale)
                && self
                    .item(path_parent, location.index)
                    .is_some_and(|i| i.id != location.id)
            {
                error(
                    &doc.inner.borrow(),
                    "located path disagrees with the current child snapshot",
                );
                if let Some(n) = self.navigation.take() {
                    n.operation.set(NavigationStatus::Failed);
                }
                break;
            }
            self.request(path_parent, location.index);
            path_parent = Parent::Item(location.id);
        }
        let (_, port, mut offset) = viewport(&doc.inner.borrow(), root);
        let width = doc
            .inner
            .borrow()
            .layout
            .get(root)
            .map(|b| b.content_box.w.to_bits());
        if width != self.width {
            self.width = width;
            self.measurements.clear();
            self.dirty = true;
        }
        if self.dirty {
            self.project();
        }
        if let Some(anchor) = self.anchor {
            let mut y = 0.0;
            for segment in &self.projection {
                if matches!(segment.kind,Kind::Item{id:item,..} if item==anchor.item) {
                    offset = (y - anchor.relative as f64 + (offset - anchor.scroll)).max(0.0);
                    break;
                }
                y += self.segment_height(segment);
            }
        }
        if let Some(navigation) = self.navigation.as_mut()
            && let Some(id) = navigation.expected
        {
            navigation.position = self
                .projection
                .iter()
                .find(|s| matches!(s.kind,Kind::Item{id:item,..}if item==id))
                .map(|s| s.position);
        }
        if let Some(position) = self.navigation.as_ref().and_then(|n| n.position) {
            let top = self.position_y(position);
            if top < offset {
                offset = top;
            } else if top + self.options.estimated_height > offset + port.h as f64 {
                offset = (top + self.options.estimated_height - port.h as f64).max(0.0);
            }
            for segment in &self.projection {
                match segment.kind {
                    Kind::Gap {
                        parent,
                        start,
                        count,
                        ..
                    } if segment.position <= position
                        && position < segment.position.saturating_add(count) =>
                    {
                        self.request(parent, start + (position - segment.position));
                        break;
                    }
                    Kind::Item { id, .. } if segment.position == position => {
                        if let Some(navigation) = self.navigation.as_mut() {
                            navigation.expected = Some(id);
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        let begin = (offset - self.options.overscan).max(0.0);
        let end = offset + port.h.max(1.0) as f64 + self.options.overscan;
        // A refresh may remove a row containing an ordinary authored control.
        // Editors/composition defer topology; other removed controls return
        // focus to the tree instead of pinning a phantom row indefinitely.
        let removed_focus = {
            let d = doc.inner.borrow();
            d.focused
                .filter(|&n| n != root && d.dom.get(n).is_some())
                .is_some_and(|n| {
                    self.mounted.iter().any(|(&id, row)| {
                        (n == row.node || d.dom.ancestors(n).any(|p| p == row.node))
                            && !self.projection.iter().any(
                                |s| matches!(s.kind, Kind::Item { id: item, .. } if item == id),
                            )
                    })
                })
        };
        if removed_focus {
            doc.set_focus(Some(root), true);
        }
        let mut y = 0.0;
        let mut wanted = Vec::new();
        let mut requests = HashSet::new();
        let mut pinned: HashSet<_> = {
            let d = doc.inner.borrow();
            self.mounted
                .iter()
                .filter(|(_, m)| {
                    d.composition_origin
                        .into_iter()
                        .chain(d.focused)
                        .filter(|&n| d.dom.get(n).is_some())
                        .any(|n| {
                            std::iter::once(n)
                                .chain(d.dom.ancestors(n))
                                .any(|p| p == m.node)
                        })
                })
                .map(|(&id, _)| id)
                .collect()
        };
        pinned.extend(self.edits.keys().copied());
        for segment in &self.projection {
            let h = self.segment_height(segment);
            if (y + h >= begin && y <= end)
                || matches!(segment.kind,Kind::Item{id,..}if pinned.contains(&id))
            {
                match segment.kind {
                    Kind::Gap {
                        parent,
                        start,
                        count,
                        ..
                    } => {
                        let fraction = if h > 0.0 {
                            ((offset - y).max(0.0) / h).min(1.0)
                        } else {
                            0.0
                        };
                        let index = start + (fraction * count.saturating_sub(1) as f64) as u64;
                        requests.insert((parent, index));
                    }
                    Kind::Item {
                        parent,
                        index,
                        id,
                        depth,
                    } => {
                        if self.expanded.contains(&id)
                            && self
                                .branches
                                .get(&Parent::Item(id))
                                .is_some_and(|b| b.stale)
                        {
                            requests.insert((Parent::Item(id), 0));
                        }
                        if wanted.len() >= 4096 && !pinned.contains(&id) {
                            if !self.window_limited {
                                error(
                                    &doc.inner.borrow(),
                                    "tree window exceeds the 4096-row materialization budget",
                                );
                                self.window_limited = true;
                            }
                            y += h;
                            continue;
                        }
                        wanted.push((id, parent, index, depth, segment.position, y));
                        if self.item(parent, index).is_none() {
                            requests.insert((parent, index));
                        }
                        if let Some(branch) = self.branches.get_mut(&parent) {
                            if branch.stale {
                                requests.insert((parent, index));
                            }
                            if let Some((_, page)) = branch.pages.range_mut(..=index).next_back() {
                                if page.selection != self.ranges {
                                    requests.insert((parent, index));
                                }
                                page.touched = self.tick;
                            }
                        }
                    }
                }
            }
            y += h;
        }
        if self.projection.is_empty() && self.branches.get(&Parent::Root).is_some_and(|b| b.stale) {
            requests.insert((Parent::Root, 0));
        }
        for (parent, index) in requests {
            self.request(parent, index);
        }
        let wanted_ids: HashSet<_> = wanted
            .iter()
            .map(|r| r.0)
            .chain(pinned.iter().copied())
            .collect();
        let mut d = doc.inner.borrow_mut();
        let removed: Vec<_> = self
            .mounted
            .keys()
            .filter(|id| !wanted_ids.contains(id))
            .copied()
            .collect();
        for id in removed {
            if let Some(row) = self.mounted.remove(&id) {
                d.el_remove_node(row.node);
            }
        }
        let binding = d.trees[&root].binding;
        let mut desired = Vec::new();
        let mut last = 0.0;
        let mut gap_index = 0;
        for &(id, parent, index, depth, position, top) in &wanted {
            if top > last + 0.01 {
                desired.push(self.gap(&mut d, top - last, &mut gap_index));
            }
            let Some(item) = self.branches.get(&parent).and_then(|b| b.item(index)) else {
                continue;
            };
            if self
                .mounted
                .get(&id)
                .is_some_and(|m| m.item.template != item.template)
                && !pinned.contains(&id)
            {
                let old = self.mounted.remove(&id).unwrap();
                d.el_remove_node(old.node);
            }
            if let Some(row) = self.mounted.get_mut(&id) {
                if row.item != *item && !pinned.contains(&id) {
                    bind(&mut d, row.node, &item.fields);
                    row.item = item.clone();
                }
                row.parent = parent;
                row.index = index;
                row.depth = depth;
            } else {
                let template = &self.templates[&item.template];
                let ids = template
                    .ids
                    .iter()
                    .map(|name| (name.clone(), format!("rwg-tree-{binding}-{}-{name}", id.0)))
                    .collect();
                let node = template.recipe.instantiate(&mut d, &item.fields, &ids);
                self.mounted.insert(
                    id,
                    Mounted {
                        node,
                        item: item.clone(),
                        parent,
                        index,
                        depth,
                    },
                );
            }
            let node = self.mounted[&id].node;
            number_attr(&mut d, node, ident::TREE_SOURCE_ID, id.0);
            number_attr(&mut d, node, ident::TREE_POSITION, position);
            number_attr(&mut d, node, ident::TREE_DEPTH, depth.into());
            attr(&mut d, node, ident::TREE_ITEM, "");
            let loading = self.pending.values().any(|r| r.parent == Parent::Item(id));
            let failed = self
                .branches
                .get(&Parent::Item(id))
                .is_some_and(|b| b.failed);
            d.el_set_state(node, rwg_dom::StateKind::TreeLoading, loading);
            d.el_set_state(node, rwg_dom::StateKind::TreeError, failed);
            #[cfg(feature = "a11y")]
            {
                attr(&mut d, node, ident::ROLE, ident::TREEITEM);
                number_attr(&mut d, node, ident::ARIA_LEVEL, depth.into());
                number_attr(&mut d, node, ident::ARIA_POSINSET, index.saturating_add(1));
                if let Some(count) = self.branches.get(&parent).and_then(|b| b.count) {
                    number_attr(&mut d, node, ident::ARIA_SETSIZE, count);
                } else if d.dom.get_attribute(node, ident::ARIA_SETSIZE).is_some() {
                    d.el_remove_attr(node, ident::ARIA_SETSIZE);
                }
            }
            if item.children != ChildHint::None {
                let expanded = self.expanded.contains(&id);
                attr(
                    &mut d,
                    node,
                    ident::ARIA_EXPANDED,
                    if expanded { ident::TRUE } else { ident::FALSE },
                );
                if expanded {
                    attr(&mut d, node, ident::EXPANDED, "");
                } else if d.dom.get_attribute(node, ident::EXPANDED).is_some() {
                    d.el_remove_attr(node, ident::EXPANDED);
                }
            } else if d.dom.get_attribute(node, ident::ARIA_EXPANDED).is_some() {
                d.el_remove_attr(node, ident::ARIA_EXPANDED);
            }
            let style = d.dom.get_attribute(node, ident::STYLE).unwrap_or("");
            let level = depth.saturating_sub(1);
            let split = style.rsplit_once(";--tree-depth:");
            if !split.is_some_and(|(_, tail)| decimal_matches(tail, level.into())) {
                let base = split
                    .filter(|(_, tail)| tail.parse::<u32>().is_ok())
                    .map_or(style, |(head, _)| head);
                let updated = format!("{base};--tree-depth:{level}");
                d.el_set_attr(node, ident::STYLE, &updated);
            }
            desired.push(node);
            last = top
                + self
                    .measurements
                    .get(&id)
                    .copied()
                    .unwrap_or(self.options.estimated_height);
        }
        if y > last + 0.01 {
            desired.push(self.gap(&mut d, y - last, &mut gap_index));
        }
        while self.gaps.len() > gap_index {
            let n = self.gaps.pop().unwrap();
            d.el_remove_node(n);
        }
        let current: Vec<_> = d
            .dom
            .children(root)
            .filter(|n| !is(&d.dom, *n, ident::TEMPLATE))
            .collect();
        if current != desired {
            let mut reference = None;
            for &node in desired.iter().rev() {
                d.el_insert_before(root, node, reference);
                reference = Some(node);
            }
        }
        #[cfg(feature = "a11y")]
        attr(&mut d, root, ident::ROLE, ident::TREE);
        if d.dom.get_attribute(root, ident::TABINDEX).is_none() {
            attr(&mut d, root, ident::TABINDEX, "0");
        }
        attr(&mut d, root, ident::TREE_SOURCE, "");
        if let Some(tree) = d.trees.get_mut(&root) {
            tree.epoch = tree.epoch.wrapping_add(u64::from(current != desired));
        }
        drop(d);
        #[cfg(feature = "a11y")]
        let wanted_ids = {
            let mut ids = wanted_ids;
            if let Some((_, _, id, _)) = self.accessibility.borrow().peer {
                ids.insert(id);
            }
            ids
        };
        self.evict(&wanted_ids);
    }
    fn gap(&mut self, d: &mut DocInner, height: f64, index: &mut usize) -> NodeId {
        let node = if let Some(&node) = self.gaps.get(*index) {
            node
        } else {
            let node = d.dom.create_element(ident::TREE_GAP);
            #[cfg(feature = "a11y")]
            attr(d, node, ident::ARIA_HIDDEN, ident::TRUE);
            self.gaps.push(node);
            node
        };
        *index += 1;
        attr(
            d,
            node,
            ident::STYLE,
            &format!(
                "display:block;height:{}px;min-height:0;flex-shrink:0",
                height.max(0.0)
            ),
        );
        node
    }
    pub(super) fn evict(&mut self, pinned: &HashSet<ItemId>) {
        loop {
            let mut count = 0usize;
            let mut bytes = 0usize;
            let mut candidate = None;
            for (&parent, branch) in &self.branches {
                for (&start, page) in &branch.pages {
                    count += 1;
                    bytes = bytes.saturating_add(page.bytes);
                    if page.items.iter().any(|i| pinned.contains(&i.id)) {
                        continue;
                    }
                    if candidate.is_none_or(|(_, _, tick)| page.touched < tick) {
                        candidate = Some((parent, start, page.touched));
                    }
                }
            }
            if count <= self.options.cache_pages && bytes <= self.options.cache_bytes {
                break;
            }
            let Some((parent, start, _)) = candidate else {
                break;
            };
            if let Some(page) = self
                .branches
                .get_mut(&parent)
                .and_then(|b| b.pages.remove(&start))
            {
                for (offset, item) in page.items.into_iter().enumerate() {
                    if self.expanded.contains(&item.id) || self.tracked.contains(&item.id) {
                        self.branches.get_mut(&parent).unwrap().skeletons.insert(
                            start + offset as u64,
                            Skeleton {
                                id: item.id,
                                children: item.children,
                                #[cfg(feature = "a11y")]
                                caption: self.templates[&item.template]
                                    .recipe
                                    .caption(&item.fields)
                                    .chars()
                                    .take(256)
                                    .collect(),
                            },
                        );
                    }
                    if !self.expanded.contains(&item.id) && !self.tracked.contains(&item.id) {
                        self.measurements.remove(&item.id);
                    }
                }
            }
            self.dirty = true;
        }
        let before = self.branches.len();
        self.branches.retain(|p, b| {
            *p == Parent::Root
                || !b.pages.is_empty()
                || !b.skeletons.is_empty()
                || matches!(p,Parent::Item(id)if self.expanded.contains(id))
                || self.pending.values().any(|r| &r.parent == p)
        });
        if self.branches.len() != before {
            self.generation_clock = self.generation_clock.saturating_add(1);
        }
        for branch in self.branches.values_mut() {
            let before = branch.skeletons.len();
            branch.skeletons.retain(|_, s| {
                let keep = self.expanded.contains(&s.id) || self.tracked.contains(&s.id);
                if !keep {
                    self.measurements.remove(&s.id);
                }
                keep
            });
            self.dirty |= branch.skeletons.len() != before;
        }
    }
}

pub(super) fn bind(d: &mut DocInner, root: NodeId, fields: &Value) {
    let nodes: Vec<_> = std::iter::once(root)
        .chain(d.dom.descendants_iter(root))
        .filter(|&n| d.dom.get_attribute(n, ident::FIELD).is_some())
        .collect();
    for node in nodes {
        if d.dom.get(node).is_none() {
            continue;
        }
        if std::iter::once(node)
            .chain(d.dom.ancestors(node))
            .any(|n| d.dom.has_state(n, rwg_dom::StateKind::TreeEditing))
        {
            continue;
        }
        let Some(field) = d.dom.get_attribute(node, ident::FIELD).map(str::to_string) else {
            continue;
        };
        crate::template::bind_field(d, node, crate::template::lookup_value(fields, &field));
    }
}

impl TreeHandle {
    /// Currently materialized DOM item. Its handle is not a persistent identity.
    pub fn item_node(self, doc: &Document, id: ItemId) -> Option<NodeId> {
        let d = doc.inner.borrow();
        let tree = d
            .trees
            .get(&self.node)
            .filter(|s| s.binding == self.binding)?;
        tree.source.as_ref()?.mounted.get(&id).map(|m| m.node)
    }
    /// Expand a loaded source item, requesting its children only when needed.
    pub fn set_item_expanded(
        self,
        doc: &mut Document,
        id: ItemId,
        expanded: bool,
    ) -> Result<(), String> {
        let result = (|| {
            self.validate(doc)?;
            let mut d = doc.inner.borrow_mut();
            let source = d.trees[&self.node]
                .source
                .as_ref()
                .ok_or("tree has no data source")?;
            let (_, _, hint) = source
                .metadata(id)
                .ok_or("tree item is not cached; reveal it first")?;
            if hint == ChildHint::None {
                return Err("tree item has no children".into());
            }
            if !expanded && !source.edits.is_empty() {
                return Err("finish or cancel tree edits before collapsing".into());
            }
            if !expanded
                && d.composition_origin.is_some_and(|n| {
                    source.mounted.values().any(|m| {
                        std::iter::once(n)
                            .chain(d.dom.ancestors(n))
                            .any(|p| p == m.node)
                    })
                })
            {
                return Err("finish native composition before changing tree projection".into());
            }
            let tree = d.trees.get_mut(&self.node).unwrap();
            let source = tree.source.as_mut().unwrap();
            source.cancel_navigation();
            if expanded {
                source.expand(id)?;
            } else {
                source.expanded.remove(&id);
                if let Some(Key::Source(active)) = tree.active.as_ref()
                    && source
                        .cached_path(*active)
                        .is_some_and(|path| path.iter().any(|p| p.id == id))
                {
                    tree.active = Some(Key::Source(id));
                }
            }
            source.dirty = true;
            tree.epoch = tree.epoch.wrapping_add(1);
            d.dirty_flag.set(true);
            Ok(())
        })();
        diagnosed(doc, result)?;
        doc.poll_native_trees(false);
        Ok(())
    }
}

impl Document {
    pub(crate) fn measure_native_tree(&mut self, root: NodeId) {
        let mut d = self.inner.borrow_mut();
        let Some(mut source) = d.trees.get_mut(&root).and_then(|t| t.source.take()) else {
            return;
        };
        let (_, port, offset) = viewport(&d, root);
        let mut changed = false;
        for (&id, mounted) in &source.mounted {
            if let Some(rect) = d.layout.get(mounted.node).map(|b| b.border_box)
                && rect.h > 0.0
                && rect.h.is_finite()
            {
                let old = source
                    .measurements
                    .get(&id)
                    .copied()
                    .unwrap_or(source.options.estimated_height);
                if (old - rect.h as f64).abs() > 0.05 {
                    source.measurements.insert(id, rect.h as f64);
                    changed = true;
                }
            }
        }
        if changed {
            source.capture_anchor(&d, root);
            source.dirty = true;
            d.dirty_flag.set(true);
        }
        let restore = source.anchor.and_then(|anchor| {
            source
                .mounted
                .get(&anchor.item)
                .and_then(|m| d.viewport_rect_of(m.node))
                .map(|r| (r.y - port.y - anchor.relative) as f64 + (offset - anchor.scroll))
        });
        let completed = source
            .navigation
            .as_ref()
            .and_then(|n| n.expected)
            .and_then(|id| source.mounted.get(&id).map(|m| (id, m.node)))
            .and_then(|(id, node)| d.layout.get(node).map(|_| (id, node)));
        let completed =
            completed.and_then(|(id, node)| source.navigation.take().map(|n| (id, node, n)));
        source.anchor = None;
        let (scroll, _, _) = viewport(&d, root);
        d.trees.get_mut(&root).unwrap().source = Some(source);
        drop(d);
        if let Some(delta) = restore.filter(|delta| delta.abs() > 0.05) {
            self.adjust_virtual_scroll(scroll, delta as f32);
        }
        if let Some((id, node, navigation)) = completed {
            if navigation.keyboard && self.focused() != Some(root) {
                navigation.operation.set(NavigationStatus::Canceled);
                if let Some(source) = self
                    .inner
                    .borrow_mut()
                    .trees
                    .get_mut(&root)
                    .and_then(|t| t.source.as_mut())
                {
                    source.keys.clear();
                }
                return;
            }
            if navigation.focus {
                let focus_only = navigation
                    .modifiers
                    .is_none_or(|m| (m.ctrl || m.meta) && !m.shift);
                if self
                    .tree_select(
                        root,
                        node,
                        navigation.modifiers.unwrap_or_default(),
                        focus_only,
                    )
                    .is_err()
                {
                    navigation.operation.set(NavigationStatus::Failed);
                    return;
                }
                self.set_focus(Some(root), true);
            } else {
                self.scroll_into_view(node);
            }
            navigation.operation.set(NavigationStatus::Found(id));
            if let Some((named, text, mods)) = navigation.key_after_reveal {
                self.tree_key(root, named, text, mods);
            }
            self.drain_tree_keys(root);
        }
    }
}
