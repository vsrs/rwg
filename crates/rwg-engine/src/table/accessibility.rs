//! Typed, versioned realization intents from native accessibility adapters.

use super::*;
use rwg_value::names::ident;

pub(crate) fn sortable_header(d: &DocInner, node: NodeId) -> bool {
    d.dom
        .ancestors(node)
        .find(|&n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::TABLE)
        })
        .is_some_and(|table| {
            control::header(d, table, node) && control::column_options(d, table, node).sortable
        })
}

#[derive(Clone, Copy, Debug)]
pub enum AccessibilityTableAction {
    Realize,
    Focus,
    Select,
    Add,
    Remove,
    Publish,
}

pub(crate) fn generation(
    d: &DocInner,
    table: NodeId,
    plan: &rwg_layout::table::Topology,
) -> Option<String> {
    let Some(s) = d.tables.get(&table) else {
        return Some(format!("rwg.dom-table:{}", d.dom.layout_inputs_epoch()));
    };
    let first = plan
        .groups
        .iter()
        .find(|g| g.node == s.body)
        .map_or(0, |g| {
            plan.row_tracks
                .iter()
                .filter(|&&r| r < g.rows.start)
                .count()
        });
    Some(format!(
        "rwg.{}table:{}:{}:{}:{}:{}:{}",
        if s.virtual_body { "virtual-" } else { "" },
        s.binding,
        s.view,
        s.info.revision,
        first,
        s.end
            .or(s.info.row_count)
            .map_or_else(|| "unknown".into(), |n| n.to_string()),
        rwg_dom::node_key(s.body)
    ))
}

impl Document {
    /// Realize a logical accessibility item without constructing offscreen DOM
    /// siblings. Native adapters return immediately and observe a later tree
    /// update. The generation rejects requests queued before sort/rebind.
    pub fn accessibility_table_request(
        &mut self,
        table: NodeId,
        generation: &str,
        row: u64,
        column: u64,
        action: AccessibilityTableAction,
    ) -> bool {
        let mut d = self.inner.borrow_mut();
        if !d.dom.get(table).is_some_and(|n| n.is_element())
            || !d.styles.get(&table).is_some_and(|s| s.display.is_table())
        {
            return false;
        }
        let plan = rwg_layout::table::Topology::new(&d.dom, table, |n| {
            d.styles
                .get(&n)
                .map_or(rwg_css::properties::Display::None, |s| s.display)
        });
        if self::generation(&d, table, &plan).as_deref() != Some(generation) {
            return false;
        }
        if matches!(action, AccessibilityTableAction::Publish) {
            d.needs_paint = true;
            d.dirty_flag.set(true);
            return true;
        }
        if column >= plan.columns as u64 {
            return false;
        }
        if !d.tables.contains_key(&table) {
            let Some(&node) = usize::try_from(row).ok().and_then(|i| plan.rows.get(i)) else {
                return false;
            };
            let key = control::RowKey::Dom(node);
            match action {
                AccessibilityTableAction::Realize => {}
                AccessibilityTableAction::Publish => unreachable!(),
                AccessibilityTableAction::Select => {
                    drop(d);
                    self.native_table_select(table, node, column as usize, Default::default());
                    return true;
                }
                AccessibilityTableAction::Focus
                | AccessibilityTableAction::Add
                | AccessibilityTableAction::Remove => {
                    match action {
                        AccessibilityTableAction::Focus => {
                            let i = d.table_interactions.entry(table).or_default();
                            i.active = Some((key, column as usize));
                            i.epoch = i.epoch.wrapping_add(1);
                        }
                        AccessibilityTableAction::Add => {
                            control::accessibility_selection(
                                &mut d,
                                table,
                                node,
                                column as usize,
                                true,
                            );
                        }
                        AccessibilityTableAction::Remove => {
                            control::accessibility_selection(
                                &mut d,
                                table,
                                node,
                                column as usize,
                                false,
                            );
                        }
                        _ => {}
                    }
                    d.dirty_flag.set(true);
                }
            }
            drop(d);
            self.scroll_into_view(node);
            return true;
        }
        let Some((_, suffix)) = generation.split_once("table:") else {
            return false;
        };
        let Some(first) = suffix.split(':').nth(3).and_then(|s| s.parse::<u64>().ok()) else {
            return false;
        };
        let Some(position) = row.checked_sub(first) else {
            return false;
        };
        let state = d.tables.get(&table).unwrap();
        if state
            .end
            .or(state.info.row_count)
            .is_some_and(|count| position >= count)
        {
            return false;
        }
        let epoch = d
            .table_interactions
            .get(&table)
            .map_or(0, control::Interaction::epoch);
        let state = d.tables.get_mut(&table).unwrap();
        state.cancel_find();
        let action = match action {
            AccessibilityTableAction::Realize => search::NavigationAction::Realize,
            AccessibilityTableAction::Focus => search::NavigationAction::Focus,
            AccessibilityTableAction::Select => search::NavigationAction::Activate,
            AccessibilityTableAction::Add => search::NavigationAction::Add,
            AccessibilityTableAction::Remove => search::NavigationAction::Remove,
            AccessibilityTableAction::Publish => unreachable!(),
        };
        state.navigation = Some(search::Navigation {
            position,
            expected: None,
            column: ColumnId::from(""),
            epoch,
            operation: None,
            mods: Default::default(),
            action,
            column_index: Some(column as usize),
            offset: 0.0,
            restore: false,
        });
        d.dirty_flag.set(true);
        true
    }
}
