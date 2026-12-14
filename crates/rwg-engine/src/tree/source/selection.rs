//! Stable selected IDs and immutable source ranges, including unloaded rows.

use super::*;

/// A source opting in retains the child ordering for each requested generation.
/// Reordering/invalidation must not reinterpret a captured range by new indexes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionRange {
    pub parent: Parent,
    pub generation: u64,
    pub children: Range<u64>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub binding: u64,
    pub ids: Vec<ItemId>,
    pub ranges: Vec<SelectionRange>,
    pub excluded: Vec<ItemId>,
}

impl State {
    pub(in crate::tree) fn selected(&self, id: ItemId, explicit: &HashSet<Key>) -> bool {
        if self.excluded.contains(&id) {
            return false;
        }
        if explicit.contains(&Key::Source(id)) {
            return true;
        }
        let Some((parent, index, item)) = self.find_item(id) else {
            return false;
        };
        if self.ranges.iter().any(|r| {
            r.parent == parent
                && r.generation == self.generation(parent)
                && r.children.contains(&index)
        }) {
            return true;
        }
        let page = self.branches[&parent]
            .pages
            .range(..=index)
            .next_back()
            .map(|(_, p)| p);
        page.is_some_and(|p| {
            p.selection.as_ref() == self.ranges.as_ref() && item.selected == Some(true)
        })
    }
    pub(in crate::tree) fn range_keys(
        &self,
        anchor: Option<&Key>,
        end: &Key,
    ) -> Result<(Vec<Key>, Vec<SelectionRange>), String> {
        let position = |key: &Key| {
            self.projection
                .iter()
                .find(
                    |s| matches!((&s.kind,key),(window::Kind::Item{id,..},Key::Source(k))if id==k),
                )
                .map(|s| s.position)
        };
        let b = position(end).ok_or("range target is outside the tree projection")?;
        let a = anchor
            .and_then(position)
            .ok_or("selection anchor is outside the tree projection; select a new anchor first")?;
        let low = a.min(b);
        let high = a.max(b);
        let mut ids = Vec::new();
        let mut ranges: Vec<SelectionRange> = Vec::new();
        for segment in &self.projection {
            let (parent, start, count, id) = match segment.kind {
                window::Kind::Item {
                    parent, index, id, ..
                } => (parent, index, 1, Some(id)),
                window::Kind::Gap {
                    parent,
                    start,
                    count,
                    ..
                } => (parent, start, count, None),
            };
            let first = segment.position.max(low);
            let last = segment
                .position
                .saturating_add(count)
                .min(high.saturating_add(1));
            if first >= last {
                continue;
            }
            if self.branches.get(&parent).is_some_and(|b| b.stale) {
                return Err("finish refreshing the child snapshot before selecting a range".into());
            }
            if !self.selection_snapshots {
                if let Some(id) = id {
                    ids.push(Key::Source(id));
                } else {
                    return Err(
                        "range includes unloaded items; source must support selection snapshots"
                            .into(),
                    );
                }
            } else {
                let children =
                    start + (first - segment.position)..start + (last - segment.position);
                let generation = self.generation(parent);
                if let Some(previous) = ranges.last_mut().filter(|r| {
                    r.parent == parent
                        && r.generation == generation
                        && r.children.end == children.start
                }) {
                    previous.children.end = children.end;
                } else {
                    ranges.push(SelectionRange {
                        parent,
                        generation,
                        children,
                    });
                }
            }
        }
        if ranges.len() > 64 {
            return Err("selection exceeds 64 source ranges".into());
        }
        Ok((ids, ranges))
    }
}

impl TreeHandle {
    pub fn selection(self, doc: &Document) -> Result<SelectionSnapshot, String> {
        diagnosed(doc, self.validate(doc))?;
        let d = doc.inner.borrow();
        let tree = &d.trees[&self.node];
        let source = diagnosed(
            doc,
            tree.source
                .as_ref()
                .ok_or_else(|| "tree has no data source".into()),
        )?;
        let mut ids: Vec<_> = tree
            .selected
            .iter()
            .filter_map(|k| match k {
                Key::Source(id) => Some(*id),
                _ => None,
            })
            .collect();
        ids.sort();
        let mut excluded: Vec<_> = source.excluded.iter().copied().collect();
        excluded.sort();
        Ok(SelectionSnapshot {
            binding: tree.binding,
            ids,
            ranges: source.ranges.to_vec(),
            excluded,
        })
    }
    pub fn set_selection(
        self,
        doc: &mut Document,
        selection: SelectionSnapshot,
    ) -> Result<(), String> {
        let result = (|| {
            self.validate(doc)?;
            let mut d = doc.inner.borrow_mut();
            let tree = d.trees.get_mut(&self.node).unwrap();
            let source = tree.source.as_mut().ok_or("tree has no data source")?;
            if !selection.ranges.is_empty() && selection.binding != tree.binding {
                return Err("selection ranges belong to a different source binding".into());
            }
            if selection.ranges.len() > 64
                || selection
                    .ranges
                    .iter()
                    .any(|r| r.children.start > r.children.end)
            {
                return Err("invalid tree selection ranges".into());
            }
            if !selection.ranges.is_empty() && !source.selection_snapshots {
                return Err("source does not support selection snapshots".into());
            }
            tree.selected = selection.ids.into_iter().map(Key::Source).collect();
            source.ranges = selection.ranges.into();
            source.excluded = selection.excluded.into_iter().collect();
            tree.epoch = tree.epoch.wrapping_add(1);
            d.dirty_flag.set(true);
            Ok(())
        })();
        diagnosed(doc, result)
    }
}
