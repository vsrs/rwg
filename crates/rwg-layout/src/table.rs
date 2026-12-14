//! Native table occupancy and shared-grid projection. DOM ancestry stays intact;
//! row/group envelope boxes and cells share the table's layout coordinate space.

use super::*;
use rwg_css::ident;
mod text;
pub(crate) use text::CellText;

/// One cell's zero-based position in the table's logical grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub node: DomId,
    pub row: usize,
    pub column: usize,
    pub rows: usize,
    pub columns: usize,
}

/// A row group's contiguous range in the table grid.
#[derive(Clone, Debug)]
pub struct Group {
    pub node: DomId,
    pub rows: std::ops::Range<usize>,
}

/// A table's visible topology, independent of measurements and pixel geometry.
#[derive(Clone, Debug, Default)]
pub struct Topology {
    pub rows: Vec<DomId>,
    pub row_tracks: Vec<usize>,
    pub gaps: Vec<(usize, f64)>,
    pub track_rows: usize,
    pub groups: Vec<Group>,
    pub cells: Vec<Cell>,
    pub columns: usize,
    pub captions: Vec<DomId>,
}

impl Topology {
    /// Bounds of the current grid solver. Virtual extents use anonymous gaps,
    /// so their logical row count does not consume these track coordinates.
    pub fn limit_error(&self) -> Option<&'static str> {
        if self.track_rows + self.captions.len() > 10_000 || self.columns > 10_000 {
            Some(
                "table exceeds the grid solver's 10000 materialized track limit; use a virtual tbody for larger sources",
            )
        } else {
            None
        }
    }
    /// Build occupancy with HTML spans. Hidden rows/cells contribute no slots.
    /// Vertical spans are bounded by their row group; zero spans reach its end.
    pub fn new(dom: &Dom, table: DomId, display: impl Fn(DomId) -> CssDisplay) -> Self {
        let mut result = Self::default();
        let mut children: Vec<_> = dom
            .box_children(table)
            .filter(|&n| dom.node(n).is_element() && display(n) != CssDisplay::None)
            .collect();
        children.sort_by_key(|&n| match display(n) {
            CssDisplay::TableHeaderGroup => 0,
            CssDisplay::TableFooterGroup => 2,
            _ => 1,
        });
        let mut loose = Vec::new();
        for node in children {
            match display(node) {
                CssDisplay::TableRow => loose.push(node),
                CssDisplay::TableRowGroup
                | CssDisplay::TableHeaderGroup
                | CssDisplay::TableFooterGroup => {
                    if !loose.is_empty() {
                        result.add_rows(dom, &loose, &display, &[]);
                        loose.clear();
                    }
                    let start = result.track_rows;
                    let rows: Vec<_> = dom
                        .box_children(node)
                        .filter(|&r| dom.node(r).is_element() && display(r) == CssDisplay::TableRow)
                        .collect();
                    result.add_rows(dom, &rows, &display, dom.table_gaps(node));
                    result.groups.push(Group {
                        node,
                        rows: start..result.track_rows,
                    });
                }
                CssDisplay::TableCaption => result.captions.push(node),
                _ => {}
            }
        }
        result.add_rows(dom, &loose, &display, &[]);
        result
    }

    fn add_rows(
        &mut self,
        dom: &Dom,
        rows: &[DomId],
        display: &impl Fn(DomId) -> CssDisplay,
        gaps: &[rwg_dom::TableGap],
    ) {
        let mut positions = Vec::with_capacity(rows.len());
        for &row in rows {
            for gap in gaps.iter().filter(|g| g.before == Some(row)) {
                self.gaps.push((self.track_rows, gap.height));
                self.track_rows += 1;
            }
            positions.push(self.track_rows);
            self.track_rows += 1;
        }
        for gap in gaps.iter().filter(|g| g.before.is_none()) {
            self.gaps.push((self.track_rows, gap.height));
            self.track_rows += 1;
        }
        // One end-row per column, not a row-by-column matrix.
        let mut occupied: Vec<usize> = Vec::new();
        for (y, &row) in rows.iter().enumerate() {
            let mut x = 0;
            for node in dom.box_children(row).filter(|&n| dom.node(n).is_element()) {
                if display(node) != CssDisplay::TableCell {
                    continue;
                }
                let columns = span(dom, node, ident::COLSPAN, 1000).max(1);
                let count = span(dom, node, ident::ROWSPAN, 65534);
                let height = if count == 0 {
                    rows.len() - y
                } else {
                    count.min(rows.len() - y)
                };
                // Find a free contiguous range, including earlier vertical spans.
                while let Some(blocked) =
                    (x..x + columns).find(|&c| occupied.get(c).is_some_and(|&end| end > y))
                {
                    x = blocked + 1;
                }
                occupied.resize(occupied.len().max(x + columns), 0);
                occupied[x..x + columns].fill(y + height);
                self.cells.push(Cell {
                    node,
                    row: positions[y],
                    column: x,
                    rows: positions[y + height - 1] + 1 - positions[y],
                    columns,
                });
                x += columns;
                self.columns = self.columns.max(x);
            }
        }
        self.rows.extend_from_slice(rows);
        self.row_tracks.extend(positions);
    }
}

fn span(dom: &Dom, n: DomId, name: &str, max: usize) -> usize {
    dom.get_attribute(n, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .min(max)
}

fn placement(start: usize, count: usize) -> taffy::Line<taffy::GridPlacement<String>> {
    taffy::Line {
        start: line((start + 1).min(i16::MAX as usize) as i16),
        end: span_track(count),
    }
}

fn span_track(count: usize) -> taffy::GridPlacement<String> {
    taffy::prelude::span(count.min(u16::MAX as usize) as u16)
}

fn width_edges(cs: &ComputedStyle, lc: taffy_adapter::LenCtx<'_>) -> f32 {
    if cs.box_sizing == rwg_css::properties::BoxSizing::BorderBox {
        return 0.0;
    }
    let e = taffy_adapter::inline_edges(cs, lc);
    e.left.0.px - e.left.1.px + e.right.0.px - e.right.1.px
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build<'s, S, C>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    vp: Size,
    container: Option<(f32, f32)>,
    container_box_of: C,
    measure: &mut dyn TextMeasure,
    arena: &mut LayoutArena<Leaf>,
    calcs: &CalcTable,
    rcs: &StyleRcs,
    map: &mut NodeMap<taffy::NodeId>,
    text_boxes: &mut Vec<(taffy::NodeId, DomId)>,
    natural: Option<NaturalSizeOf<'_>>,
    atoms: &mut NodeMap<LayoutTree>,
) -> Option<taffy::NodeId>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    let topology = Topology::new(dom, id, |n| style_of(n).display);
    if topology.limit_error().is_some() {
        return None;
    }
    let lc = taffy_adapter::LenCtx {
        vp,
        container,
        calcs,
    };
    let mut style = taffy_adapter::to_taffy_style(style_of(id), lc);
    let columns = topology.columns.max(1);
    let authored_columns = !style.grid_template_columns.is_empty();
    if style.grid_template_columns.is_empty() {
        style.grid_template_columns = vec![auto(); columns];
        let cols = dom
            .child_elements(id)
            .flat_map(|n| {
                if style_of(n).display == CssDisplay::TableColumnGroup {
                    dom.child_elements(n).collect::<Vec<_>>()
                } else {
                    vec![n]
                }
            })
            .filter(|&n| style_of(n).display == CssDisplay::TableColumn);
        let mut x = 0;
        for col in cols {
            let width: Option<taffy::GridTemplateComponent<String>> = match style_of(col).width {
                LengthValue::Percent(v) => Some(percent(v as f64 / 100.0)),
                value => {
                    taffy_adapter::resolve_px(value, style_of(col), lc).map(|w| length(w as f64))
                }
            };
            for _ in 0..span(dom, col, ident::SPAN, 1000).max(1) {
                if let (Some(track), Some(width)) = (style.grid_template_columns.get_mut(x), &width)
                {
                    *track = width.clone();
                }
                x += 1;
            }
        }
    }
    let offset = topology.captions.len();
    if let Some(widths) = dom.table_column_widths(id) {
        for (&column, &width) in widths {
            if let Some(track) = style.grid_template_columns.get_mut(column) {
                *track = length(width as f64);
            }
        }
    }
    let header_fixed: std::collections::HashMap<_, _> = topology
        .cells
        .iter()
        .filter_map(|cell| {
            let in_header = dom.ancestors(cell.node).take_while(|&n| n != id).any(|n| {
                dom.node(n)
                    .as_element()
                    .is_some_and(|e| e.name == ident::THEAD)
            });
            if !in_header {
                return None;
            }
            Some((
                dom.get_attribute(cell.node, ident::FIELD)?,
                !matches!(
                    dom.get_attribute(cell.node, ident::FIXED)?.trim(),
                    ident::FALSE | "0" | ident::OFF
                ),
            ))
        })
        .collect();
    let mut bounds = vec![(0.0f32, None::<f32>); columns];
    for cell in topology.cells.iter().filter(|c| c.columns == 1) {
        let cs = style_of(cell.node);
        let min = taffy_adapter::resolve_px(cs.min_width, cs, lc).unwrap_or(0.0);
        let max = taffy_adapter::resolve_px(cs.max_width, cs, lc);
        let width = taffy_adapter::resolve_px(cs.width, cs, lc).unwrap_or(0.0);
        let edges = width_edges(cs, lc);
        let b = &mut bounds[cell.column];
        b.0 = b.0.max(width.min(max.unwrap_or(f32::MAX)).max(min) + edges);
        if let Some(max) = max {
            let max = max + edges;
            b.1 = Some(b.1.map_or(max, |old| old.min(max)));
        }
    }
    if !authored_columns {
        for (column, &(min, max)) in bounds.iter().enumerate() {
            if !dom
                .table_column_widths(id)
                .is_some_and(|w| w.contains_key(&column))
                && let Some(max) = max
            {
                style.grid_template_columns[column] =
                    taffy::prelude::minmax(length(min as f64), length(max.max(min) as f64));
            }
        }
    }
    let mut children = Vec::with_capacity(
        topology.cells.len() + topology.rows.len() + topology.groups.len() + offset,
    );
    for cell in &topology.cells {
        if let Some(node) = build_node(
            dom,
            cell.node,
            style_of,
            vp,
            container,
            container_box_of,
            measure,
            arena,
            calcs,
            rcs,
            map,
            text_boxes,
            natural,
            atoms,
        ) {
            let mut s = arena.style(node).clone();
            if !dom
                .table_column_widths(id)
                .is_some_and(|w| w.contains_key(&cell.column))
                && let Some(width) =
                    taffy_adapter::resolve_px(style_of(cell.node).width, style_of(cell.node), lc)
            {
                let min = taffy_adapter::resolve_px(
                    style_of(cell.node).min_width,
                    style_of(cell.node),
                    lc,
                )
                .unwrap_or(0.0);
                let max = taffy_adapter::resolve_px(
                    style_of(cell.node).max_width,
                    style_of(cell.node),
                    lc,
                )
                .unwrap_or(f32::MAX);
                s.min_size.width = LengthPercentageAuto::length(width.min(max).max(min));
                if cell.columns == 1
                    && dom
                        .get_attribute(cell.node, ident::FIELD)
                        .and_then(|field| header_fixed.get(field))
                        .copied()
                        .unwrap_or_else(|| {
                            dom.get_attribute(cell.node, ident::FIXED).is_some_and(|v| {
                                !matches!(v.trim(), ident::FALSE | "0" | ident::OFF)
                            })
                        })
                    && !dom
                        .table_column_widths(id)
                        .is_some_and(|w| w.contains_key(&cell.column))
                    && let Some(track) = style.grid_template_columns.get_mut(cell.column)
                {
                    *track = length(
                        (width.min(max).max(min) + width_edges(style_of(cell.node), lc)) as f64,
                    );
                }
            }
            // A cell fills its shared column track. Its width declaration is
            // a sizing constraint, not an independent narrower painted box.
            s.size.width = Dimension::auto();
            match style_of(cell.node).rare().vertical_align {
                rwg_css::properties::VerticalAlign::Middle => {
                    s.align_content = Some(AlignContent::CENTER)
                }
                rwg_css::properties::VerticalAlign::Bottom => {
                    s.align_content = Some(AlignContent::FLEX_END)
                }
                _ => {}
            }
            s.max_size.width = LengthPercentageAuto::auto();
            if bounds[cell.column].1.is_some()
                || dom
                    .table_column_widths(id)
                    .is_some_and(|w| w.contains_key(&cell.column))
            {
                s.min_size.width = LengthPercentageAuto::length(0.0);
            }
            s.grid_row = placement(offset + cell.row, cell.rows);
            s.grid_column = placement(cell.column, cell.columns);
            arena.set_style(node, s);
            children.push(node);
            rcs.2.table_parents.borrow_mut().insert(cell.node, id);
        }
    }
    // Real row/group boxes occupy the same tracks without duplicating content.
    for (node, row, count) in topology
        .rows
        .iter()
        .zip(&topology.row_tracks)
        .map(|(&n, &track)| (n, track, 1))
        .chain(
            topology
                .groups
                .iter()
                .filter(|g| !g.rows.is_empty())
                .map(|g| (g.node, g.rows.start, g.rows.len())),
        )
    {
        let mut s = taffy_adapter::to_taffy_style(style_of(node), lc);
        s.grid_row = placement(offset + row, count);
        s.grid_column = placement(0, columns);
        let t = arena.new_with_children(s, &[]);
        map.insert(node, t);
        children.push(t);
        rcs.2.table_parents.borrow_mut().insert(node, id);
    }
    for &(row, height) in &topology.gaps {
        let s = Style {
            size: TafSize {
                width: Dimension::auto(),
                height: Dimension::length(height.max(0.0) as f32),
            },
            grid_row: placement(offset + row, 1),
            grid_column: placement(0, columns),
            ..Style::default()
        };
        children.push(arena.new_with_children(s, &[]));
    }
    for (y, &node) in topology.captions.iter().enumerate() {
        if let Some(t) = build_node(
            dom,
            node,
            style_of,
            vp,
            container,
            container_box_of,
            measure,
            arena,
            calcs,
            rcs,
            map,
            text_boxes,
            natural,
            atoms,
        ) {
            let mut s = arena.style(t).clone();
            s.grid_row = placement(y, 1);
            s.grid_column = placement(0, columns);
            arena.set_style(t, s);
            children.push(t);
            rcs.2.table_parents.borrow_mut().insert(node, id);
        }
    }
    let root = arena.new_with_children(style, &children);
    arena.prepare_table(root, &topology, map, measure);
    map.insert(id, root);
    Some(root)
}
