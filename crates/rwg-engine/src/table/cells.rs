//! Cell selection uses stable record/field keys, including merged cells.

use super::*;
use crate::events::Modifiers;
use control::{header, plan, row_key};
use rwg_value::names::ident;

impl Document {
    pub(super) fn native_table_select_cell(
        &mut self,
        table: NodeId,
        row: NodeId,
        column: usize,
        mods: Modifiers,
    ) -> bool {
        let result = self.try_select_table_cell(table, row, column, mods);
        match diagnosed(self, result) {
            Ok(false) => false,
            Ok(true) => {
                self.set_focus(Some(table), true);
                self.request_paint(table);
                true
            }
            Err(_) => true,
        }
    }
    fn try_select_table_cell(
        &mut self,
        table: NodeId,
        row: NodeId,
        column: usize,
        mods: Modifiers,
    ) -> Result<bool, String> {
        let mut d = self.inner.borrow_mut();
        if d.dom.get_attribute(table, ident::SELECTION_UNIT) != Some(ident::CELL) {
            return Ok(false);
        }
        let topology = plan(&d, table);
        let index = topology
            .rows
            .iter()
            .position(|&n| n == row)
            .ok_or("active cell row is not materialized")?;
        let track = topology.row_tracks[index];
        let cell = topology
            .cells
            .iter()
            .find(|c| {
                c.row <= track
                    && track < c.row + c.rows
                    && c.column <= column
                    && column < c.column + c.columns
            })
            .ok_or("table position has no cell")?;
        let active = row_key(&d, table, row);
        let cell_key = (
            row_key(&d, table, d.dom.parent(cell.node).unwrap()),
            selection::column(&d, cell),
        );
        let multiple = d.dom.get_attribute(table, ident::SELECTION) == Some(ident::MULTIPLE);
        let selected = d
            .table_interactions
            .get(&table)
            .is_some_and(|i| selection::cell_selected(&d, table, cell, i));
        let source = d.tables.get(&table).and_then(|s| {
            s.blocks.iter().find_map(|(&p, b)| {
                b.nodes.iter().position(|&n| n == row).map(|offset| {
                    (
                        s.view,
                        s.info.revision,
                        p + offset as u64,
                        s.query.clone(),
                        s.selection_snapshots,
                    )
                })
            })
        });
        let old = d.table_interactions.get(&table);
        let anchor = old.and_then(|i| i.anchor);
        let anchor_column = old.map_or(column, |i| i.anchor_column);
        let range = if mods.shift && multiple {
            source.as_ref().and_then(|(v, r, p, q, supported)| {
                old.and_then(|i| i.anchor_position)
                    .filter(|(av, ar, _)| av == v && ar == r && *supported)
                    .map(|(_, _, a)| {
                        let mut columns: Vec<_> = topology
                            .cells
                            .iter()
                            .filter(|c| {
                                c.column <= column.max(anchor_column)
                                    && column.min(anchor_column) < c.column + c.columns
                            })
                            .map(|c| selection::column(&d, c))
                            .collect();
                        columns.sort();
                        columns.dedup();
                        SelectionRange {
                            view: *v,
                            revision: *r,
                            query: q.clone(),
                            rows: a.min(*p)..a.max(*p).saturating_add(1),
                            columns,
                        }
                    })
            })
        } else {
            None
        };
        let mut rectangle = Vec::new();
        if mods.shift && multiple && range.is_none() {
            let start = anchor
                .and_then(|a| {
                    topology
                        .rows
                        .iter()
                        .position(|&n| row_key(&d, table, n) == a)
                })
                .ok_or("selection across unloaded cells requires source selection snapshots")?;
            let a = topology.row_tracks[start.min(index)];
            let b = topology.row_tracks[start.max(index)];
            for c in &topology.cells {
                if !header(&d, table, c.node)
                    && c.row <= b
                    && a < c.row + c.rows
                    && c.column <= column.max(anchor_column)
                    && column.min(anchor_column) < c.column + c.columns
                {
                    rectangle.push((
                        row_key(&d, table, d.dom.parent(c.node).unwrap()),
                        selection::column(&d, c),
                    ));
                }
            }
        }
        let i = d.table_interactions.entry(table).or_default();
        if mods.shift && multiple {
            if range.is_some() && (mods.ctrl || mods.meta) && i.ranges.len() >= 64 {
                return Err("table selection exceeds 64 source ranges".into());
            }
            if !mods.ctrl && !mods.meta {
                i.cells.clear();
                i.ranges.clear();
                i.excluded_cells.clear();
            }
            if let Some(range) = range {
                i.ranges.push(range);
            } else {
                i.cells.extend(rectangle);
            }
        } else if multiple && (mods.ctrl || mods.meta) {
            if selected {
                i.cells.remove(&cell_key);
                i.excluded_cells.insert(cell_key);
            } else {
                i.excluded_cells.remove(&cell_key);
                i.cells.insert(cell_key);
            }
        } else {
            i.cells.clear();
            i.ranges.clear();
            i.excluded_cells.clear();
            i.selected.clear();
            i.excluded.clear();
            i.cells.insert(cell_key);
        }
        if !mods.shift || i.anchor.is_none() {
            i.anchor = Some(active);
            i.anchor_column = column;
            i.anchor_position = source.as_ref().map(|(v, r, p, _, _)| (*v, *r, *p));
        }
        i.active = Some((active, column));
        i.epoch = i.epoch.wrapping_add(1);
        d.dirty_flag.set(true);
        Ok(true)
    }
}
