//! Complete-DOM operations for ordinary, non-source tables.

use super::*;
use rwg_value::names::ident;

fn validate(doc: &Document, table: NodeId) -> Result<(), String> {
    let d = doc.inner.borrow();
    if !d
        .dom
        .get(table)
        .and_then(|n| n.as_element())
        .is_some_and(|e| e.name == ident::TABLE)
    {
        return Err("operation requires a table element".into());
    }
    if d.tables.contains_key(&table) {
        return Err("use the source handle for a source-backed table".into());
    }
    Ok(())
}

fn topology(d: &DocInner, table: NodeId) -> rwg_layout::table::Topology {
    rwg_layout::table::Topology::new(&d.dom, table, |n| {
        if d.dom.has_state(n, rwg_dom::StateKind::TableFiltered) {
            rwg_css::properties::Display::TableRow
        } else {
            d.styles
                .get(&n)
                .map_or(rwg_css::properties::Display::None, |s| s.display)
        }
    })
}

fn header(
    d: &DocInner,
    table: NodeId,
    column: &ColumnId,
    capability: &str,
) -> Result<usize, String> {
    let plan = topology(d, table);
    let cell = plan
        .cells
        .iter()
        .find(|c| {
            d.dom.get_attribute(c.node, ident::FIELD) == Some(column.0.as_ref())
                && control::header(d, table, c.node)
        })
        .ok_or("column has no explicit header")?;
    if flag(&d.dom, cell.node, capability) != Some(true) {
        return Err(format!("{capability} is unavailable for this column"));
    }
    if cell.columns != 1 {
        return Err("operation on a spanning header requires an explicit leaf column".into());
    }
    Ok(cell.column)
}

fn body_row(d: &DocInner, row: NodeId) -> bool {
    !d.dom
        .ancestors(row)
        .take_while(|&n| {
            !d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::TABLE)
        })
        .any(|n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| matches!(&*e.name, ident::THEAD | ident::TFOOT))
        })
}

impl Document {
    pub fn sort_table(
        &mut self,
        table: NodeId,
        column: ColumnId,
        descending: bool,
    ) -> Result<(), String> {
        let result = (|| {
            validate(self, table)?;
            let d = self.inner.borrow();
            header(&d, table, &column, ident::SORTABLE)?;
            let cell = topology(&d, table)
                .cells
                .iter()
                .find(|c| {
                    d.dom.get_attribute(c.node, ident::FIELD) == Some(column.0.as_ref())
                        && control::header(&d, table, c.node)
                })
                .map(|c| c.node)
                .ok_or("sort column is missing")?;
            drop(d);
            self.sort_dom_table(table, cell, descending)
        })();
        diagnosed(self, result)
    }
    /// Filter complete merged blocks in an ordinary DOM table. Author nodes,
    /// styles and listeners survive; clearing filters restores the same rows.
    pub fn filter_table(&mut self, table: NodeId, filters: &[Filter]) -> Result<(), String> {
        let result = (|| {
            validate(self, table)?;
            let mut d = self.inner.borrow_mut();
            let columns: Vec<_> = filters
                .iter()
                .map(|f| {
                    header(&d, table, &f.column, ident::FILTERABLE)
                        .map(|c| (c, f.text.to_lowercase()))
                })
                .collect::<Result<_, _>>()?;
            let plan = topology(&d, table);
            let mut cells = HashMap::<usize, Vec<_>>::new();
            for cell in &plan.cells {
                cells.entry(cell.row).or_default().push(cell);
            }
            let mut i = 0;
            while i < plan.rows.len() {
                if !body_row(&d, plan.rows[i]) {
                    i += 1;
                    continue;
                }
                let start = i;
                let mut end = i + 1;
                let mut matching = vec![false; columns.len()];
                while i < end {
                    for cell in cells.get(&plan.row_tracks[i]).into_iter().flatten() {
                        end = end.max((i + cell.rows).min(plan.rows.len()));
                        let text = d.dom.text_content(cell.node).to_lowercase();
                        for (matched, (column, needle)) in matching.iter_mut().zip(&columns) {
                            if cell.column <= *column
                                && *column < cell.column + cell.columns
                                && text.contains(needle)
                            {
                                *matched = true;
                            }
                        }
                    }
                    i += 1;
                }
                let filtered = matching.iter().any(|&v| !v);
                for &row in &plan.rows[start..end] {
                    d.el_set_state(row, rwg_dom::StateKind::TableFiltered, filtered);
                }
            }
            Ok(())
        })();
        diagnosed(self, result)
    }

    /// Find a cell in an ordinary table's complete rendered DOM. Source-backed
    /// tables use TableHandle::find so unloaded rows are included.
    pub fn find_in_table(
        &mut self,
        table: NodeId,
        column: ColumnId,
        text: &str,
        after: Option<NodeId>,
        backwards: bool,
    ) -> Result<Option<NodeId>, String> {
        let result = (|| {
            validate(self, table)?;
            let d = self.inner.borrow();
            let column = header(&d, table, &column, ident::SEARCHABLE)?;
            let plan = topology(&d, table);
            let mut cells: Vec<_> = plan
                .cells
                .iter()
                .filter(|c| {
                    c.column <= column
                        && column < c.column + c.columns
                        && body_row(&d, d.dom.parent(c.node).unwrap())
                        && !d.dom.has_state(
                            d.dom.parent(c.node).unwrap(),
                            rwg_dom::StateKind::TableFiltered,
                        )
                })
                .map(|c| c.node)
                .collect();
            if backwards {
                cells.reverse();
            }
            let start = after
                .and_then(|n| cells.iter().position(|&c| c == n))
                .map_or(0, |i| i + 1);
            let text = text.to_lowercase();
            let found = cells
                .iter()
                .skip(start)
                .chain(cells.iter().take(start))
                .copied()
                .find(|&n| d.dom.text_content(n).to_lowercase().contains(&text));
            drop(d);
            if let Some(node) = found {
                self.scroll_into_view(node);
            }
            Ok(found)
        })();
        diagnosed(self, result)
    }
}
