//! A page is a unit of I/O. Only complete blocks near the viewport own DOM.
use super::*;

impl Instance {
    pub(super) fn matches(&self, template: &TemplateId, rows: &[RowData]) -> bool {
        &self.template == template && self.data.iter().map(|r| r.id).eq(rows.iter().map(|r| r.id))
    }

    pub(super) fn update(&mut self, d: &mut DocInner, data: Vec<RowData>) {
        for ((&node, old), row) in self.nodes.iter().zip(&self.data).zip(&data) {
            if old.tree != row.tree {
                apply_tree(d, node, row.tree.as_ref());
            }
            if old.fields == row.fields {
                continue;
            }
            let changed: Vec<_> = std::iter::once(node)
                .chain(d.dom.descendants_iter(node))
                .filter_map(|n| {
                    let field = d.dom.get_attribute(n, ident::FIELD)?;
                    let value = lookup_value(&row.fields, field);
                    (value != lookup_value(&old.fields, field)).then_some((n, value))
                })
                .collect();
            for (n, value) in changed {
                bind_field(d, n, value);
            }
        }
        self.data = data;
    }

    fn mount(
        &mut self,
        d: &mut DocInner,
        template: &Template,
        binding: u64,
        previous: Option<Instance>,
    ) {
        if let Some(mut old) = previous {
            if old.matches(&self.template, &self.data) {
                old.update(d, std::mem::take(&mut self.data));
                self.data = old.data;
                self.nodes = old.nodes;
                return;
            }
            for n in old.nodes {
                d.el_remove_node(n);
            }
        }
        let ids: HashMap<_, _> = template
            .id_owners
            .iter()
            .map(|(id, &owner)| {
                (
                    id.clone(),
                    format!("rwg-table-{binding}-{}-{id}", self.data[owner].id.0),
                )
            })
            .collect();
        for (recipe, row) in template.rows.iter().zip(&self.data) {
            let n = recipe.instantiate(d, &row.fields, &ids);
            if d.dom.get_attribute(n, ident::ID).is_none() {
                d.dom
                    .set_attribute(n, ident::ID, &format!("rwg-table-{binding}-{}", row.id.0));
            }
            d.dom
                .set_attribute(n, ident::ROW_KEY, &row.id.0.to_string());
            apply_tree(d, n, row.tree.as_ref());
            self.nodes.push(n);
        }
    }
}

impl State {
    pub(super) fn mounted(&self) -> impl Iterator<Item = (&u64, &Instance)> {
        self.blocks.iter().filter(|(_, b)| !b.nodes.is_empty())
    }

    pub(super) fn visible_range(&self, d: &DocInner) -> std::ops::Range<u64> {
        let count = self.heights.count;
        let Some(body) = d.viewport_rect_of(self.body) else {
            return 0..32.min(count);
        };
        let (_, port) = geometry::viewport(d, self.body);
        let top = (port.y - body.y).max(0.0) as f64;
        // The second poll in a frame can see the new window with the
        // previous layout. The saved anchor spans that interval.
        let first = if let Some(n) = &self.navigation {
            n.position
        } else if let Some((position, _)) = self.pending_anchor
            && position < count
        {
            position
        } else if self.at_body_end(body, port) {
            self.heights
                .seek(self.heights.prefix(count) - port.h as f64)
        } else {
            self.physical_seek(top)
        };
        // Gaps can be compressed by orders of magnitude. Once realized, rows
        // consume their logical height, so size the window in that space.
        let last = self
            .heights
            .seek(self.heights.prefix(first) + port.h as f64)
            .saturating_add(2)
            .min(count);
        let near = first.saturating_sub(2)..last.saturating_add(2).min(count);
        if self.desired.start <= near.start
            && self.desired.end >= near.end
            && self.desired.end <= count
            && self.desired.end.saturating_sub(self.desired.start)
                <= last.saturating_sub(first) + 20
        {
            return self.desired.clone();
        }
        first.saturating_sub(8)..last.saturating_add(8).min(count)
    }

    // A replacement may arrive on another pump. Keep the old DOM out of
    // queries, hit testing and layout until a compatible key claims it.
    pub(super) fn park(&mut self, d: &mut DocInner, block: Instance) {
        if block.nodes.is_empty() {
            return;
        }
        for &node in &block.nodes {
            #[cfg(feature = "script")]
            d.record_move(node, true);
            d.dom.detach(node);
        }
        d.dom.mark_restyle_subtree(self.body);
        d.dirty_flag.set(true);
        if let Some(old) = self.previous.insert(block.data[0].id, block) {
            for n in old.nodes {
                d.el_remove_node(n);
            }
        }
    }

    pub(super) fn retire_rows(&mut self, d: &mut DocInner) {
        self.desired = 0..0;
        self.pending_anchor = None;
        if self.mounted().next().is_some() {
            self.discard_previous(d);
        }
        for (_, block) in std::mem::take(&mut self.blocks) {
            self.park(d, block);
        }
    }

    pub(super) fn discard_previous(&mut self, d: &mut DocInner) {
        for (_, block) in self.previous.drain() {
            for n in block.nodes {
                d.el_remove_node(n);
            }
        }
    }

    pub(super) fn sync_rows(&mut self, d: &mut DocInner) {
        let mut changes = Vec::new();
        for (&position, block) in &self.blocks {
            let end = position + block.data.len() as u64;
            if !self.virtual_body || position < self.desired.end && end > self.desired.start {
                if block.nodes.is_empty() {
                    changes.push((position, true, false));
                }
                continue;
            }
            let far = end.saturating_add(PAGE_ROWS) < self.desired.start
                || position > self.desired.end.saturating_add(PAGE_ROWS);
            if block.nodes.is_empty() && !far {
                continue;
            }
            let pinned = [d.focused, d.composition_origin]
                .into_iter()
                .flatten()
                .filter(|&f| d.dom.get(f).is_some())
                .any(|f| {
                    block
                        .nodes
                        .iter()
                        .any(|&n| n == f || d.dom.ancestors(f).any(|a| a == n))
                })
                || block
                    .data
                    .iter()
                    .any(|r| self.edits.keys().any(|(id, _)| *id == r.id));
            if !pinned {
                changes.push((position, false, far));
            }
        }
        if changes.is_empty() {
            return;
        }
        if changes
            .iter()
            .any(|&(p, mount, _)| mount || !self.blocks[&p].nodes.is_empty())
        {
            self.capture_anchor(d);
        }
        for (position, mount, far) in changes {
            let block = self.blocks.get_mut(&position).unwrap();
            if !mount {
                for n in block.nodes.drain(..) {
                    d.el_remove_node(n);
                }
                if far {
                    self.blocks.remove(&position);
                }
                continue;
            }
            let old = self.previous.remove(&block.data[0].id);
            block.mount(d, &self.templates[&block.template], self.binding, old);
            for (offset, &n) in block.nodes.iter().enumerate() {
                let index = position + offset as u64 + 1;
                d.dom.set_attribute(n, ident::ROW_INDEX, &index.to_string());
                let even = index.is_multiple_of(2);
                d.dom.set_state(n, rwg_dom::StateKind::Odd, !even);
                d.dom.set_state(n, rwg_dom::StateKind::Even, even);
            }
        }
        // Only insert newly mounted rows. Overlapping rows stay attached.
        let mut before = None;
        for n in self
            .blocks
            .values()
            .rev()
            .flat_map(|b| b.nodes.iter().rev().copied())
        {
            if d.dom.parent(n) != Some(self.body) {
                d.el_insert_before(self.body, n, before);
            }
            before = Some(n);
        }
    }
}
