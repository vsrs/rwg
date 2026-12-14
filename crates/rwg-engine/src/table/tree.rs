//! Tree projection belongs to the source; presentation uses ordinary DOM rows.

use super::*;
use rwg_value::names::ident;

pub(super) fn apply_tree(d: &mut DocInner, node: NodeId, tree: Option<&TreeRow>) {
    if let Some(tree) = tree {
        d.el_set_attr(node, ident::ARIA_LEVEL, &tree.level.to_string());
        if tree.expandable {
            d.el_set_attr(
                node,
                ident::ARIA_EXPANDED,
                if tree.expanded {
                    ident::TRUE
                } else {
                    ident::FALSE
                },
            );
        } else {
            d.el_remove_attr(node, ident::ARIA_EXPANDED);
        }
        for (attr, value) in [
            (ident::ARIA_POSINSET, tree.position_in_set),
            (ident::ARIA_SETSIZE, tree.set_size),
        ] {
            if let Some(value) = value {
                d.el_set_attr(node, attr, &value.to_string());
            } else {
                d.el_remove_attr(node, attr);
            }
        }
        d.el_set_attr(node, ident::TREE_LEVEL, &tree.level.to_string());
    }
}

impl TableHandle {
    /// Change expansion without enumerating descendants on the UI thread.
    /// Collapsing moves the active row to the parent and preserves selected IDs.
    pub fn set_expanded(
        self,
        doc: &mut Document,
        row: RowId,
        expanded: bool,
    ) -> Result<(), String> {
        let result = self.try_set_expanded(doc, row, expanded);
        diagnosed(doc, result)
    }
    fn try_set_expanded(
        self,
        doc: &mut Document,
        row: RowId,
        expanded: bool,
    ) -> Result<(), String> {
        let d = doc.inner.borrow();
        let state = d
            .tables
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?;
        if !state.tree {
            return Err("expansion requires a tree source".into());
        }
        let record = state.blocks.iter().find_map(|(&start, b)| {
            b.data
                .iter()
                .enumerate()
                .find(|(_, r)| r.id == row)
                .map(|(i, r)| (start + i as u64, r))
        });
        if record.is_some_and(|(_, r)| r.tree.as_ref().is_none_or(|t| !t.expandable)) {
            return Err("row has no children to expand".into());
        }
        let position = record.map(|(p, _)| p);
        let mut query = state.query.clone();
        if expanded {
            if !query.expanded.contains(&row) {
                query.expanded.push(row);
            }
            query.collapsed.retain(|&id| id != row);
        } else {
            if !query.collapsed.contains(&row) {
                query.collapsed.push(row);
            }
            query.expanded.retain(|&id| id != row);
        }
        if query == state.query {
            return Ok(());
        }
        drop(d);
        self.try_set_query(doc, query)?;
        let Some(position) = position else {
            return Ok(());
        };
        let mut d = doc.inner.borrow_mut();
        let interaction = d.table_interactions.entry(self.node).or_default();
        if !expanded {
            interaction.active = Some((control::RowKey::Source(row), 0));
        }
        interaction.epoch = interaction.epoch.wrapping_add(1);
        let epoch = interaction.epoch;
        let state = d.tables.get_mut(&self.node).unwrap();
        // The explicit tree intent supersedes the query's automatic anchor
        // lookup; its late reply must not replace this focus navigation.
        state.cancel_find();
        let column = ColumnId::from("");
        if state.locatable {
            state.locate(
                row,
                column,
                epoch,
                search::NavigationAction::Focus,
                0.0,
                false,
            )?;
        } else {
            state.navigation = Some(search::Navigation {
                position,
                expected: Some(row),
                column,
                epoch,
                operation: None,
                mods: Default::default(),
                action: search::NavigationAction::Focus,
                column_index: Some(0),
                offset: 0.0,
                restore: false,
            });
        }
        Ok(())
    }
}
