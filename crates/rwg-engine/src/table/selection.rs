//! Stable selected IDs and source-owned ranges for unloaded records.

use super::*;
use rwg_value::names::ident;

/// A range is resolved against this immutable source projection, even after
/// sorting/filtering changes the current projection. Sources opting in must
/// retain enough revision/query information to evaluate membership by RowId.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionRange {
    pub view: u64,
    pub revision: u64,
    pub query: Query,
    pub rows: std::ops::Range<u64>,
    /// Empty selects records; otherwise selects these fields in each record.
    pub columns: Vec<ColumnId>,
}

impl SelectionRange {
    // View numbers restart on each binding. A restored snapshot can have
    // the same view and revision but a different sort or filter.
    pub(super) fn matches_view(&self, state: &State) -> bool {
        self.view == state.view && self.revision == state.info.revision && self.query == state.query
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SelectedCell {
    pub row: RowId,
    pub column: ColumnId,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub epoch: u64,
    pub rows: Vec<RowId>,
    pub cells: Vec<SelectedCell>,
    pub ranges: Vec<SelectionRange>,
    pub excluded: Vec<RowId>,
    pub excluded_cells: Vec<SelectedCell>,
}

impl TableHandle {
    pub fn selection(self, doc: &Document) -> Result<SelectionSnapshot, String> {
        let d = doc.inner.borrow();
        let result = if d
            .tables
            .get(&self.node)
            .is_some_and(|s| s.binding == self.binding)
        {
            Ok(snapshot(d.table_interactions.get(&self.node)))
        } else {
            Err("stale table handle".into())
        };
        diagnosed(doc, result)
    }
    pub fn set_selection(
        self,
        doc: &mut Document,
        mut selection: SelectionSnapshot,
    ) -> Result<(), String> {
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            let state = d
                .tables
                .get(&self.node)
                .filter(|s| s.binding == self.binding)
                .ok_or("stale table handle")?;
            if selection.ranges.len() > 64 {
                return Err("table selection exceeds 64 source ranges".into());
            }
            if !selection.ranges.is_empty() && !state.selection_snapshots {
                return Err("this source does not support selection snapshots".into());
            }
            if selection.ranges.iter().any(|r| r.rows.start > r.rows.end) {
                return Err("selection range is reversed".into());
            }
            let interaction = d.table_interactions.entry(self.node).or_default();
            interaction.selected = selection
                .rows
                .drain(..)
                .map(control::RowKey::Source)
                .collect();
            interaction.cells = selection
                .cells
                .drain(..)
                .map(|c| (control::RowKey::Source(c.row), c.column))
                .collect();
            interaction.ranges = selection.ranges;
            interaction.excluded = selection.excluded.into_iter().collect();
            interaction.excluded_cells = selection
                .excluded_cells
                .into_iter()
                .map(|c| (control::RowKey::Source(c.row), c.column))
                .collect();
            interaction.epoch = interaction.epoch.wrapping_add(1);
            d.dirty_flag.set(true);
            Ok(())
        })();
        diagnosed(doc, result)
    }
}

pub(super) fn snapshot(interaction: Option<&control::Interaction>) -> SelectionSnapshot {
    let Some(i) = interaction else {
        return SelectionSnapshot::default();
    };
    let mut rows: Vec<_> = i
        .selected
        .iter()
        .filter_map(|k| match k {
            control::RowKey::Source(id) => Some(*id),
            _ => None,
        })
        .collect();
    rows.sort_unstable();
    let mut excluded: Vec<_> = i.excluded.iter().copied().collect();
    excluded.sort_unstable();
    let mut cells: Vec<_> = i
        .cells
        .iter()
        .filter_map(|(key, column)| match key {
            control::RowKey::Source(row) => Some(SelectedCell {
                row: *row,
                column: column.clone(),
            }),
            _ => None,
        })
        .collect();
    cells.sort_by(|a, b| (&a.row, &a.column).cmp(&(&b.row, &b.column)));
    let excluded_cells = i
        .excluded_cells
        .iter()
        .filter_map(|(key, column)| match key {
            control::RowKey::Source(row) => Some(SelectedCell {
                row: *row,
                column: column.clone(),
            }),
            _ => None,
        })
        .collect();
    SelectionSnapshot {
        epoch: i.epoch,
        rows,
        cells,
        ranges: i.ranges.clone(),
        excluded,
        excluded_cells,
    }
}

pub(super) fn selected(d: &DocInner, table: NodeId, row: NodeId, i: &control::Interaction) -> bool {
    let key = control::row_key(d, table, row);
    if let control::RowKey::Source(id) = key {
        if i.excluded.contains(&id) {
            return false;
        }
        if i.selected.contains(&key) {
            return true;
        }
        if let Some(state) = d.tables.get(&table)
            && let Some((position, record, ranges)) = state.blocks.iter().find_map(|(&p, b)| {
                b.nodes.iter().position(|&n| n == row).map(|offset| {
                    (
                        p + offset as u64,
                        &b.data[offset],
                        b.selection_ranges.as_ref(),
                    )
                })
            })
        {
            if i.ranges.iter().any(|r| {
                r.columns.is_empty() && r.rows.contains(&position) && r.matches_view(state)
            }) {
                return true;
            }
            return ranges == i.ranges.as_slice() && record.selected == Some(true);
        }
        false
    } else {
        i.selected.contains(&key)
    }
}

pub(super) fn column(d: &DocInner, cell: &rwg_layout::table::Cell) -> ColumnId {
    d.dom
        .get_attribute(cell.node, ident::FIELD)
        .map(ColumnId::from)
        .unwrap_or_else(|| ColumnId::from(cell.column.to_string().as_str()))
}
pub(super) fn cell_selected(
    d: &DocInner,
    table: NodeId,
    cell: &rwg_layout::table::Cell,
    i: &control::Interaction,
) -> bool {
    let Some(row) = d.dom.parent(cell.node) else {
        return false;
    };
    let key = control::row_key(d, table, row);
    let column = column(d, cell);
    if i.excluded_cells.contains(&(key, column.clone())) {
        return false;
    }
    if i.cells.contains(&(key, column.clone())) {
        return true;
    }
    let control::RowKey::Source(id) = key else {
        return false;
    };
    if i.excluded.contains(&id) {
        return false;
    }
    if let Some(state) = d.tables.get(&table)
        && let Some((position, record, ranges)) = state.blocks.iter().find_map(|(&p, b)| {
            b.data.iter().position(|r| r.id == id).map(|offset| {
                (
                    p + offset as u64,
                    &b.data[offset],
                    b.selection_ranges.as_ref(),
                )
            })
        })
    {
        return i.ranges.iter().any(|r| {
            !r.columns.is_empty()
                && r.columns.contains(&column)
                && r.rows.contains(&position)
                && r.matches_view(state)
        }) || ranges == i.ranges.as_slice() && record.selected_columns.contains(&column);
    }
    false
}
