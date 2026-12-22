//! Ordinary DOM interaction shared by source-backed and authored tables.

use super::*;
use crate::behavior::{BehaviorCtx, BehaviorFrameCtx};
use crate::{
    Behavior, EventKind, NamedKey,
    events::{Modifiers, MouseButton},
};
use rwg_geom::{Point, Rect};
use rwg_value::names::ident;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    Source(RowId),
    Dom(NodeId),
}

#[derive(Default)]
pub(crate) struct Interaction {
    pub(super) epoch: u64,
    pub(super) selected: HashSet<RowKey>,
    pub(super) cells: HashSet<(RowKey, ColumnId)>,
    pub(super) excluded_cells: HashSet<(RowKey, ColumnId)>,
    pub(super) ranges: Vec<SelectionRange>,
    pub(super) excluded: HashSet<RowId>,
    pub(super) active: Option<(RowKey, usize)>,
    pub(super) anchor: Option<RowKey>,
    pub(super) anchor_position: Option<(u64, u64, u64)>,
    pub(super) anchor_column: usize,
    sort: Option<(ColumnId, bool)>,
}

impl Interaction {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[derive(Clone, Copy)]
struct Edge {
    rect: Rect,
    column: usize,
    min: f32,
    max: f32,
}
struct Drag {
    edge: Edge,
    start: f32,
    width: f32,
}

#[derive(Default)]
pub(crate) struct NativeTable {
    edges: Vec<Edge>,
    drag: Option<Drag>,
    suppress_click: bool,
    key: Option<(u64, u64, u64, u64, [u32; 6])>,
    own_tabindex: bool,
    invalid_columns: HashSet<NodeId>,
}

pub(super) fn row_key(d: &DocInner, table: NodeId, row: NodeId) -> RowKey {
    if d.tables.contains_key(&table)
        && let Some(id) = d
            .dom
            .get_attribute(row, ident::ROW_KEY)
            .and_then(|s| s.parse().ok())
    {
        return RowKey::Source(RowId(id));
    }
    RowKey::Dom(row)
}

pub(super) fn header(d: &DocInner, table: NodeId, cell: NodeId) -> bool {
    d.dom.ancestors(cell).take_while(|&n| n != table).any(|n| {
        d.dom
            .node(n)
            .as_element()
            .is_some_and(|e| e.name == ident::THEAD)
    })
}

#[cfg(feature = "a11y")]
pub(super) fn accessibility_selection(
    d: &mut DocInner,
    table: NodeId,
    row: NodeId,
    column: usize,
    add: bool,
) {
    let key = row_key(d, table, row);
    let cell_mode = d.dom.get_attribute(table, ident::SELECTION_UNIT) == Some(ident::CELL);
    let field = cell_mode
        .then(|| {
            let p = plan(d, table);
            let track = p
                .rows
                .iter()
                .position(|&n| n == row)
                .map(|i| p.row_tracks[i]);
            track.and_then(|track| {
                p.cells
                    .iter()
                    .find(|c| {
                        c.row <= track
                            && track < c.row + c.rows
                            && c.column <= column
                            && column < c.column + c.columns
                    })
                    .map(|c| {
                        (
                            row_key(d, table, d.dom.parent(c.node).unwrap()),
                            selection::column(d, c),
                        )
                    })
            })
        })
        .flatten();
    let multiple = d.dom.get_attribute(table, ident::SELECTION) == Some(ident::MULTIPLE);
    let i = d.table_interactions.entry(table).or_default();
    if add && !multiple {
        i.selected.clear();
        i.cells.clear();
        i.ranges.clear();
        i.excluded.clear();
        i.excluded_cells.clear();
    }
    if let Some(cell) = field {
        if add {
            i.excluded_cells.remove(&cell);
            i.cells.insert(cell);
        } else {
            i.cells.remove(&cell);
            i.excluded_cells.insert(cell);
        }
    } else if !cell_mode {
        if add {
            i.selected.insert(key);
            if let RowKey::Source(id) = key {
                i.excluded.remove(&id);
            }
        } else {
            i.selected.remove(&key);
            if let RowKey::Source(id) = key {
                i.excluded.insert(id);
            }
        }
    }
    i.epoch = i.epoch.wrapping_add(1);
    d.dirty_flag.set(true);
}

pub(super) fn data_row(d: &DocInner, table: NodeId, row: NodeId) -> bool {
    if let Some(state) = d.tables.get(&table) {
        return d.dom.parent(row) == Some(state.body);
    }
    !d.dom.ancestors(row).take_while(|&n| n != table).any(|n| {
        d.dom
            .node(n)
            .as_element()
            .is_some_and(|e| matches!(&*e.name, ident::THEAD | ident::TFOOT))
    })
}

pub(super) fn plan(d: &DocInner, table: NodeId) -> rwg_layout::table::Topology {
    rwg_layout::table::Topology::new(&d.dom, table, |n| {
        d.styles
            .get(&n)
            .map_or(rwg_css::properties::Display::None, |s| s.display)
    })
}

pub(super) fn column_options(d: &DocInner, table: NodeId, cell: NodeId) -> ColumnOptions {
    if let Some(field) = d.dom.get_attribute(cell, ident::FIELD)
        && let Some(options) = d
            .tables
            .get(&table)
            .and_then(|s| s.columns.get(&ColumnId::from(field)))
    {
        return options.clone();
    }
    let mut result = ColumnOptions::default();
    options(&d.dom, cell, &mut result);
    result
}

fn owned_cell(d: &DocInner, table: NodeId, target: NodeId) -> Option<NodeId> {
    let mut result = None;
    for n in std::iter::once(target).chain(d.dom.ancestors(target)) {
        let Some(e) = d.dom.node(n).as_element() else {
            continue;
        };
        if e.name == ident::TABLE {
            return (n == table).then_some(result).flatten();
        }
        if matches!(
            &*e.name,
            ident::INPUT | ident::TEXTAREA | ident::BUTTON | ident::SELECT | ident::A
        ) {
            return None;
        }
        if matches!(&*e.name, ident::TD | ident::TH) {
            result = Some(n);
        }
    }
    None
}

impl Behavior for NativeTable {
    fn wants_event(&self, ty: &crate::EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::Click
                    | EventKind::KeyDown
                    | EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::LostPointerCapture
                    | EventKind::FocusIn
            )
        )
    }
    fn on_event(&mut self, node: NodeId, event: &mut crate::Event, ctx: &mut BehaviorCtx<'_>) {
        if matches!(event.kind(), Some(EventKind::FocusIn)) {
            let target = event.target;
            if ctx.d.tables.contains_key(&node)
                && ctx.dom().get_attribute(target, ident::FIELD).is_some()
            {
                ctx.post(move |doc| doc.native_table_editor_focus(node, target));
            }
        }
        match event.kind() {
            Some(EventKind::MouseDown) => {
                let Some(mouse) = event.mouse() else { return };
                if mouse.button != MouseButton::Left {
                    return;
                }
                let point = ctx.document_point(node, mouse.pos);
                if let Some(edge) = self
                    .edges
                    .iter()
                    .find(|e| {
                        (point.x - e.rect.right()).abs() <= 4.0
                            && point.y >= e.rect.y
                            && point.y <= e.rect.bottom()
                    })
                    .copied()
                {
                    self.drag = Some(Drag {
                        edge,
                        start: point.x,
                        width: edge.rect.w,
                    });
                    self.suppress_click = true;
                    event.prevent_default();
                    ctx.post(move |doc| {
                        doc.set_pointer_capture(node);
                    });
                }
            }
            Some(EventKind::MouseMove) => {
                let (Some(drag), Some(mouse)) = (&self.drag, event.mouse()) else {
                    return;
                };
                let point = ctx.document_point(node, mouse.pos);
                let width = (drag.width + point.x - drag.start).clamp(drag.edge.min, drag.edge.max);
                ctx.d
                    .dom
                    .set_table_column_width(node, drag.edge.column, width);
                ctx.request_relayout();
            }
            Some(EventKind::MouseUp | EventKind::LostPointerCapture) => {
                if self.drag.take().is_some() {
                    ctx.post(move |doc| {
                        doc.release_pointer_capture(node);
                    });
                }
            }
            Some(EventKind::Click) => {
                if std::mem::take(&mut self.suppress_click) {
                    return;
                }
                let Some(cell) = owned_cell(ctx.d, node, event.target) else {
                    return;
                };
                let mods = event.mouse().map_or_else(Modifiers::default, |m| m.mods);
                if event.mouse().is_some_and(|m| m.detail >= 2)
                    && !header(ctx.d, node, cell)
                    && column_options(ctx.d, node, cell).editable
                {
                    ctx.post_default_action(move |doc| doc.native_table_begin_cell(node, cell));
                    return;
                }
                ctx.post_default_action(move |doc| doc.native_table_click(node, cell, mods));
            }
            Some(EventKind::KeyDown) => {
                let Some(key) = event.key() else { return };
                let editor = event.target;
                if let Some(state) = ctx.d.tables.get(&node)
                    && state.edits.values().any(|s| s.editor == editor)
                    && ctx.d.composition_origin != Some(editor)
                    && (key.key.is(NamedKey::Enter) || key.key.is(NamedKey::Escape))
                {
                    let handle = TableHandle {
                        node,
                        binding: state.binding,
                    };
                    let cancel = key.key.is(NamedKey::Escape);
                    event.prevent_default();
                    ctx.post(move |doc| {
                        let _ = if cancel {
                            handle.cancel_edit(doc, editor)
                        } else {
                            handle.commit_edit(doc, editor)
                        };
                    });
                    return;
                }
                if event.target != node {
                    if let Some(cell) = owned_cell(ctx.d, node, event.target)
                        && header(ctx.d, node, cell)
                        && column_options(ctx.d, node, cell).sortable
                        && (key.key.is(NamedKey::Enter) || key.key.ch() == Some(' '))
                    {
                        let mods = key.mods;
                        event.prevent_default();
                        ctx.post(move |doc| doc.native_table_click(node, cell, mods));
                    }
                    return;
                }
                if key.key.is(NamedKey::F2) {
                    event.prevent_default();
                    ctx.post(move |doc| doc.native_table_edit_active(node));
                    return;
                }
                if ctx.dom().get_attribute(node, ident::SELECTION) == Some(ident::NONE) {
                    return;
                }
                if !ctx.d.tables.contains_key(&node)
                    && ctx.dom().get_attribute(node, ident::SELECTION).is_none()
                {
                    return;
                }
                let Some(named) = key.key.named() else { return };
                if matches!(
                    named,
                    NamedKey::ArrowUp
                        | NamedKey::ArrowDown
                        | NamedKey::ArrowLeft
                        | NamedKey::ArrowRight
                        | NamedKey::Home
                        | NamedKey::End
                        | NamedKey::PageUp
                        | NamedKey::PageDown
                ) {
                    let mods = key.mods;
                    event.prevent_default();
                    ctx.post(move |doc| doc.native_table_key(node, named, mods));
                }
            }
            _ => {}
        }
    }
    fn cursor_at(&self, _: NodeId, point: Point) -> Option<crate::CursorIcon> {
        self.edges
            .iter()
            .any(|e| {
                (point.x - e.rect.right()).abs() <= 4.0
                    && point.y >= e.rect.y
                    && point.y <= e.rect.bottom()
            })
            .then_some(crate::CursorIcon::EwResize)
    }
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let node = ctx.node;
        if ctx
            .d
            .tables
            .get(&node)
            .is_some_and(|s| s.navigation.is_some())
        {
            ctx.post(move |doc| doc.complete_table_search(node));
        }
        let content = ctx.content_box().unwrap_or_default();
        let scroll = ctx.d.viewport_offset_of(node);
        let epoch = ctx.d.table_interactions.get(&node).map_or(0, |i| i.epoch);
        let coordinates = [
            content.x.to_bits(),
            content.y.to_bits(),
            content.w.to_bits(),
            content.h.to_bits(),
            scroll.x.to_bits(),
            scroll.y.to_bits(),
        ];
        let key = (
            ctx.dom().layout_inputs_epoch(),
            ctx.d.table_layout_epoch,
            epoch,
            ctx.d.tables.get(&node).map_or(0, |s| s.data_epoch),
            coordinates,
        );
        if self.key == Some(key) {
            return;
        }
        let topology = plan(ctx.d, node);
        if let Some(message) = topology.limit_error() {
            ctx.d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                "engine.table",
                message,
            ));
        }
        self.edges.clear();
        let enabled = ctx.dom().get_attribute(node, ident::SELECTION) != Some(ident::NONE)
            && (ctx.d.tables.contains_key(&node)
                || ctx.dom().get_attribute(node, ident::SELECTION).is_some());
        if enabled && ctx.dom().get_attribute(node, ident::TABINDEX).is_none() {
            ctx.set_attribute(node, ident::TABINDEX, "0");
            self.own_tabindex = true;
        } else if !enabled && self.own_tabindex {
            if ctx.dom().get_attribute(node, ident::TABINDEX) == Some("0") {
                ctx.remove_attribute(node, ident::TABINDEX);
            }
            self.own_tabindex = false;
        }
        if enabled {
            let multiple =
                if ctx.dom().get_attribute(node, ident::SELECTION) == Some(ident::MULTIPLE) {
                    ident::TRUE
                } else {
                    ident::FALSE
                };
            if ctx.dom().get_attribute(node, ident::ARIA_MULTISELECTABLE) != Some(multiple) {
                ctx.set_attribute(node, ident::ARIA_MULTISELECTABLE, multiple);
            }
        } else if ctx
            .dom()
            .get_attribute(node, ident::ARIA_MULTISELECTABLE)
            .is_some()
        {
            ctx.remove_attribute(node, ident::ARIA_MULTISELECTABLE);
        }
        let cell_mode =
            enabled && ctx.dom().get_attribute(node, ident::SELECTION_UNIT) == Some(ident::CELL);
        let interaction = ctx.d.table_interactions.remove(&node).unwrap_or_default();
        self.invalid_columns.retain(|n| ctx.dom().get(*n).is_some());
        for cell in &topology.cells {
            let options = column_options(ctx.d, node, cell.node);
            if header(ctx.d, node, cell.node) && options.fixed && options.resizable {
                if self.invalid_columns.insert(cell.node) {
                    ctx.d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                        rwg_diagnostics::DiagnosticLevel::Error,
                        "engine.table",
                        "a column cannot be both fixed and resizable",
                    ));
                }
            } else {
                self.invalid_columns.remove(&cell.node);
            }
            if header(ctx.d, node, cell.node)
                && column_options(ctx.d, node, cell.node).sortable
                && ctx
                    .dom()
                    .get_attribute(cell.node, ident::TABINDEX)
                    .is_none()
            {
                ctx.set_attribute(cell.node, ident::TABINDEX, "0");
            }
            if header(ctx.d, node, cell.node)
                && column_options(ctx.d, node, cell.node).resizable
                && !column_options(ctx.d, node, cell.node).fixed
                && cell.columns == 1
                && let (Some(rect), Some(style)) = (
                    ctx.d.viewport_rect_of(cell.node),
                    ctx.d.styles.get(&cell.node),
                )
            {
                let cx = rwg_css::values::ResolveCtx {
                    font_size: style.font_size,
                    root_font_size: 16.0,
                    viewport_w: ctx.d.viewport.w,
                    viewport_h: ctx.d.viewport.h,
                    percent_basis: ctx.content_box().map_or(0.0, |b| b.w),
                    container_size: None,
                };
                let extra = if style.box_sizing == rwg_css::properties::BoxSizing::ContentBox {
                    ctx.d.layout.get(cell.node).map_or(0.0, |b| {
                        b.border.left + b.border.right + b.padding.left + b.padding.right
                    })
                } else {
                    0.0
                };
                let min = style.min_width.resolve(&cx).unwrap_or(1.0).max(1.0) + extra;
                let max = (style.max_width.resolve(&cx).unwrap_or(f32::MAX) + extra).max(min);
                self.edges.push(Edge {
                    rect: rect.translate(ctx.d.viewport_offset_of(node)),
                    column: cell.column,
                    min,
                    max,
                });
            }
        }
        for &row in &topology.rows {
            if !data_row(ctx.d, node, row) {
                continue;
            }
            {
                let selected =
                    enabled && !cell_mode && selection::selected(ctx.d, node, row, &interaction);
                let state = rwg_dom::StateKind::Selected;
                if ctx.dom().has_state(row, state) != selected {
                    ctx.set_state(row, state, selected);
                }
                let text = if selected { ident::TRUE } else { ident::FALSE };
                if (!enabled || cell_mode)
                    && ctx.dom().get_attribute(row, ident::ARIA_SELECTED).is_some()
                {
                    ctx.remove_attribute(row, ident::ARIA_SELECTED);
                } else if enabled
                    && !cell_mode
                    && ctx.dom().get_attribute(row, ident::ARIA_SELECTED) != Some(text)
                {
                    ctx.set_attribute(row, ident::ARIA_SELECTED, text);
                }
            }
        }
        {
            for cell in &topology.cells {
                if header(ctx.d, node, cell.node) {
                    continue;
                }
                let selected =
                    cell_mode && selection::cell_selected(ctx.d, node, cell, &interaction);
                let state = rwg_dom::StateKind::Selected;
                if ctx.dom().has_state(cell.node, state) != selected {
                    ctx.set_state(cell.node, state, selected);
                }
                let value = if selected { ident::TRUE } else { ident::FALSE };
                if !cell_mode
                    && ctx
                        .dom()
                        .get_attribute(cell.node, ident::ARIA_SELECTED)
                        .is_some()
                {
                    ctx.remove_attribute(cell.node, ident::ARIA_SELECTED);
                } else if cell_mode
                    && ctx.dom().get_attribute(cell.node, ident::ARIA_SELECTED) != Some(value)
                {
                    ctx.set_attribute(cell.node, ident::ARIA_SELECTED, value);
                }
            }
        }
        if let Some((key, column)) = interaction.active {
            if let Some(row) = topology
                .rows
                .iter()
                .copied()
                .find(|&r| row_key(ctx.d, node, r) == key)
            {
                let row =
                    if ctx.dom().get_attribute(node, ident::SELECTION_UNIT) == Some(ident::CELL) {
                        let track = topology
                            .rows
                            .iter()
                            .position(|&n| n == row)
                            .map(|i| topology.row_tracks[i])
                            .unwrap();
                        topology
                            .cells
                            .iter()
                            .find(|c| {
                                c.row <= track
                                    && track < c.row + c.rows
                                    && c.column <= column
                                    && column < c.column + c.columns
                            })
                            .map_or(row, |c| c.node)
                    } else {
                        row
                    };
                let id = ctx
                    .dom()
                    .get_attribute(row, ident::ID)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("rwg-table-row-{}", rwg_dom::node_key(row)));
                if ctx.dom().get_attribute(row, ident::ID).is_none() {
                    ctx.set_attribute(row, ident::ID, &id);
                }
                if ctx.dom().get_attribute(node, ident::ARIA_ACTIVEDESCENDANT) != Some(&id) {
                    ctx.set_attribute(node, ident::ARIA_ACTIVEDESCENDANT, &id);
                }
            } else if ctx
                .dom()
                .get_attribute(node, ident::ARIA_ACTIVEDESCENDANT)
                .is_some()
            {
                ctx.remove_attribute(node, ident::ARIA_ACTIVEDESCENDANT);
            }
        } else if ctx
            .dom()
            .get_attribute(node, ident::ARIA_ACTIVEDESCENDANT)
            .is_some()
        {
            ctx.remove_attribute(node, ident::ARIA_ACTIVEDESCENDANT);
        }
        ctx.d.table_interactions.insert(node, interaction);
        self.key = Some((
            ctx.dom().layout_inputs_epoch(),
            ctx.d.table_layout_epoch,
            epoch,
            ctx.d.tables.get(&node).map_or(0, |s| s.data_epoch),
            coordinates,
        ));
        if ctx.d.tables.get(&node).is_some_and(|s| s.virtual_body) {
            ctx.post(move |doc| doc.measure_native_table(node));
        }
    }
}

impl Document {
    #[cfg(feature = "a11y")]
    pub(crate) fn table_accessibility_action(
        &mut self,
        node: NodeId,
        action: accesskit::Action,
    ) -> bool {
        let d = self.inner.borrow();
        let Some(table) = d
            .dom
            .ancestors(node)
            .find(|&n| d.styles.get(&n).is_some_and(|s| s.display.is_table()))
        else {
            return false;
        };
        let is_row = d
            .dom
            .node(node)
            .as_element()
            .is_some_and(|e| e.name == ident::TR);
        if matches!(
            action,
            accesskit::Action::Expand | accesskit::Action::Collapse
        ) && is_row
        {
            let Some(state) = d.tables.get(&table).filter(|s| s.tree) else {
                return false;
            };
            let RowKey::Source(row) = row_key(&d, table, node) else {
                return false;
            };
            let handle = TableHandle {
                node: table,
                binding: state.binding,
            };
            drop(d);
            let _ = handle.set_expanded(self, row, action == accesskit::Action::Expand);
            return true;
        }
        if action != accesskit::Action::Click {
            return false;
        }
        if is_row {
            drop(d);
            self.native_table_select(table, node, 0, Modifiers::default());
        } else if header(&d, table, node) {
            drop(d);
            self.native_table_click(table, node, Modifiers::default());
        } else {
            return false;
        }
        true
    }
    fn native_table_editor_focus(&mut self, table: NodeId, editor: NodeId) {
        let d = self.inner.borrow();
        let Some(state) = d.tables.get(&table) else {
            return;
        };
        if state.edits.values().any(|s| s.editor == editor) {
            return;
        }
        let Some(column) = d
            .dom
            .get_attribute(editor, ident::FIELD)
            .map(ColumnId::from)
        else {
            return;
        };
        if !state.columns.get(&column).is_some_and(|c| c.editable) {
            return;
        }
        let row = d
            .dom
            .ancestors(editor)
            .find_map(|r| match row_key(&d, table, r) {
                RowKey::Source(id) => Some(id),
                _ => None,
            });
        let handle = TableHandle {
            node: table,
            binding: state.binding,
        };
        drop(d);
        if let Some(row) = row {
            let _ = handle.begin_edit(self, row, column);
        }
    }
    fn native_table_begin_cell(&mut self, table: NodeId, cell: NodeId) {
        let d = self.inner.borrow();
        let Some(state) = d.tables.get(&table) else {
            return;
        };
        let Some(column) = d.dom.get_attribute(cell, ident::FIELD).map(ColumnId::from) else {
            return;
        };
        let Some(row) = d
            .dom
            .parent(cell)
            .and_then(|r| match row_key(&d, table, r) {
                RowKey::Source(id) => Some(id),
                _ => None,
            })
        else {
            return;
        };
        let handle = TableHandle {
            node: table,
            binding: state.binding,
        };
        drop(d);
        let _ = handle.begin_edit(self, row, column);
    }
    fn native_table_edit_active(&mut self, table: NodeId) {
        let d = self.inner.borrow();
        let Some((key, column)) = d.table_interactions.get(&table).and_then(|i| i.active) else {
            return;
        };
        let topology = plan(&d, table);
        let cell = topology
            .rows
            .iter()
            .position(|&r| row_key(&d, table, r) == key)
            .and_then(|i| {
                topology.cells.iter().find(|c| {
                    c.row == topology.row_tracks[i]
                        && c.column <= column
                        && column < c.column + c.columns
                })
            })
            .map(|c| c.node);
        drop(d);
        if let Some(cell) = cell {
            self.native_table_begin_cell(table, cell);
        }
    }
    fn complete_table_search(&mut self, table: NodeId) {
        let mut d = self.inner.borrow_mut();
        let Some(navigation) = d.tables.get(&table).and_then(|s| s.navigation.clone()) else {
            return;
        };
        if d.table_interactions
            .get(&table)
            .map_or(0, Interaction::epoch)
            != navigation.epoch
        {
            d.tables.get_mut(&table).unwrap().navigation = None;
            if let Some(operation) = &navigation.operation {
                operation.set(FindStatus::Canceled);
            }
            return;
        }
        let found = d.tables[&table]
            .blocks
            .range(..=navigation.position)
            .next_back()
            .and_then(|(&start, b)| {
                let offset = usize::try_from(navigation.position - start).ok()?;
                b.data
                    .get(offset)
                    .zip(b.nodes.get(offset))
                    .map(|(r, &node)| (r.id, node))
            });
        let Some((id, row)) = found else { return };
        d.tables.get_mut(&table).unwrap().navigation = None;
        if navigation.expected.is_some_and(|expected| id != expected) {
            if let Some(operation) = &navigation.operation {
                operation.set(FindStatus::Failed);
            }
            drop(d);
            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                ident::ENGINE_TABLE_SOURCE,
                "search result disagrees with the materialized row ID",
            ));
            return;
        }
        let topology = plan(&d, table);
        let column = navigation.column_index.unwrap_or_else(|| {
            if navigation.column.0.is_empty() {
                return 0;
            }
            topology
                .cells
                .iter()
                .find(|c| {
                    d.dom.get_attribute(c.node, ident::FIELD) == Some(navigation.column.0.as_ref())
                })
                .map_or(0, |c| c.column)
        });
        drop(d);
        match navigation.action {
            search::NavigationAction::Activate => {
                self.native_table_select(table, row, column, navigation.mods)
            }
            search::NavigationAction::Focus => {
                let mut d = self.inner.borrow_mut();
                let key = row_key(&d, table, row);
                let i = d.table_interactions.entry(table).or_default();
                i.active = Some((key, column));
                i.epoch = i.epoch.wrapping_add(1);
                drop(d);
                // This runs after on_frame. An already focused table gets
                // no focus event to refresh aria-activedescendant.
                self.request_paint(table);
                self.set_focus(Some(table), true);
            }
            #[cfg(feature = "a11y")]
            search::NavigationAction::Add | search::NavigationAction::Remove => {
                let mut d = self.inner.borrow_mut();
                accessibility_selection(
                    &mut d,
                    table,
                    row,
                    column,
                    matches!(navigation.action, search::NavigationAction::Add),
                );
                drop(d);
                // Publish the new selected states in this pump, even when
                // the row is visible and no scroll will invalidate it.
                self.request_paint(table);
            }
            search::NavigationAction::Realize => {}
        }
        {
            let d = self.inner.borrow();
            let Some(state) = d.tables.get(&table).filter(|_| d.dom.get(row).is_some()) else {
                if let Some(operation) = &navigation.operation {
                    operation.set(FindStatus::Canceled);
                }
                return;
            };
            let body = state.body;
            let (scroll, port) = geometry::viewport(&d, body);
            let delta = d.viewport_rect_of(row).map_or(0.0, |rect| {
                geometry::reveal_delta(rect, port, navigation.restore, navigation.offset)
            });
            drop(d);
            if delta.abs() > 0.1 {
                self.scroll_by(scroll, 0.0, delta);
            }
        }
        if !navigation.restore
            && matches!(
                navigation.action,
                search::NavigationAction::Focus | search::NavigationAction::Activate
            )
        {
            self.scroll_into_view(row);
        }
        if let Some(operation) = &navigation.operation {
            operation.set(FindStatus::Found(Some(FoundRow {
                id,
                position: navigation.position,
            })));
        }
    }
    fn native_table_click(&mut self, table: NodeId, cell: NodeId, mods: Modifiers) {
        let mut d = self.inner.borrow_mut();
        if d.dom.get(cell).is_none() || d.dom.get(table).is_none() {
            return;
        }
        let topology = plan(&d, table);
        let Some(position) = topology.cells.iter().find(|c| c.node == cell) else {
            return;
        };
        if header(&d, table, cell) {
            let Some(field) = d.dom.get_attribute(cell, ident::FIELD).map(ColumnId::from) else {
                return;
            };
            if !column_options(&d, table, cell).sortable {
                return;
            }
            let interaction = d.table_interactions.entry(table).or_default();
            let descending = interaction
                .sort
                .as_ref()
                .is_some_and(|(key, old)| key == &field && !old);
            interaction.sort = Some((field.clone(), descending));
            interaction.epoch = interaction.epoch.wrapping_add(1);
            let query = d
                .tables
                .get(&table)
                .map(|s| s.query.clone())
                .unwrap_or_default();
            let source = d.tables.get(&table).map(|s| TableHandle {
                node: table,
                binding: s.binding,
            });
            drop(d);
            let result = if let Some(handle) = source {
                handle.try_set_query(
                    self,
                    Query {
                        sort: vec![Sort {
                            column: field,
                            descending,
                        }],
                        ..query
                    },
                )
            } else {
                self.sort_dom_table(table, cell, descending)
            };
            if diagnosed(self, result).is_ok() {
                self.set_attribute(
                    cell,
                    ident::ARIA_SORT,
                    if descending {
                        ident::DESCENDING
                    } else {
                        "ascending"
                    },
                );
            }
            return;
        }
        if d.dom.get_attribute(table, ident::SELECTION) == Some(ident::NONE)
            || !d.tables.contains_key(&table)
                && d.dom.get_attribute(table, ident::SELECTION).is_none()
        {
            return;
        }
        let row = topology
            .rows
            .iter()
            .copied()
            .find(|&r| d.dom.parent(cell) == Some(r));
        let Some(row) = row.filter(|&row| data_row(&d, table, row)) else {
            return;
        };
        let column = position.column;
        drop(d);
        self.native_table_select(table, row, column, mods);
    }

    pub(super) fn native_table_select(
        &mut self,
        table: NodeId,
        row: NodeId,
        column: usize,
        mods: Modifiers,
    ) {
        if self.inner.borrow().dom.get(table).is_none()
            || self.inner.borrow().dom.get(row).is_none()
        {
            return;
        }
        if self.native_table_select_cell(table, row, column, mods) {
            return;
        }
        let mut d = self.inner.borrow_mut();
        let topology = plan(&d, table);
        let key = row_key(&d, table, row);
        let rows: Vec<_> = topology
            .rows
            .iter()
            .copied()
            .filter(|&r| data_row(&d, table, r))
            .map(|r| row_key(&d, table, r))
            .collect();
        let multiple = d.dom.get_attribute(table, ident::SELECTION) == Some(ident::MULTIPLE);
        let is_selected = d
            .table_interactions
            .get(&table)
            .is_some_and(|i| selection::selected(&d, table, row, i));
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
        let range = if mods.shift && multiple {
            source
                .as_ref()
                .and_then(|(view, revision, position, query, supported)| {
                    d.table_interactions
                        .get(&table)
                        .and_then(|i| i.anchor_position)
                        .filter(|(v, r, _)| v == view && r == revision)
                        .map(|(_, _, anchor)| {
                            (
                                *supported,
                                SelectionRange {
                                    view: *view,
                                    revision: *revision,
                                    query: query.clone(),
                                    rows: anchor.min(*position)
                                        ..anchor.max(*position).saturating_add(1),
                                    columns: Vec::new(),
                                },
                            )
                        })
                })
        } else {
            None
        };
        if range.as_ref().is_some_and(|(supported, r)| {
            !supported && r.rows.end - r.rows.start > rows.len() as u64
        }) {
            drop(d);
            let _ = diagnosed::<()>(
                self,
                Err("selection across unloaded rows requires source selection snapshots".into()),
            );
            return;
        }
        let interaction = d.table_interactions.entry(table).or_default();
        if mods.shift && multiple {
            if let Some((true, range)) = range {
                if !mods.ctrl && !mods.meta {
                    interaction.selected.clear();
                    interaction.ranges.clear();
                    interaction.excluded.clear();
                }
                if interaction.ranges.len() >= 64 {
                    drop(d);
                    let _ = diagnosed::<()>(
                        self,
                        Err("table selection exceeds 64 source ranges".into()),
                    );
                    return;
                }
                interaction.ranges.push(range);
            } else {
                let anchor = interaction
                    .anchor
                    .and_then(|a| rows.iter().position(|&r| r == a));
                let target = rows.iter().position(|&r| r == key);
                if let (Some(a), Some(b)) = (anchor, target) {
                    if !mods.ctrl && !mods.meta {
                        interaction.selected.clear();
                        interaction.ranges.clear();
                        interaction.excluded.clear();
                    }
                    interaction
                        .selected
                        .extend(rows[a.min(b)..=a.max(b)].iter().copied());
                }
            }
        } else if multiple && (mods.ctrl || mods.meta) {
            if is_selected {
                interaction.selected.remove(&key);
                if let RowKey::Source(id) = key {
                    interaction.excluded.insert(id);
                }
            } else {
                if let RowKey::Source(id) = key {
                    interaction.excluded.remove(&id);
                }
                interaction.selected.insert(key);
            }
            interaction.anchor = Some(key);
            interaction.anchor_position = source.as_ref().map(|(v, r, p, _, _)| (*v, *r, *p));
        } else {
            interaction.selected.clear();
            interaction.ranges.clear();
            interaction.excluded.clear();
            interaction.selected.insert(key);
            interaction.anchor = Some(key);
            interaction.anchor_position = source.as_ref().map(|(v, r, p, _, _)| (*v, *r, *p));
        }
        interaction.active = Some((key, column));
        interaction.epoch = interaction.epoch.wrapping_add(1);
        d.dirty_flag.set(true);
        drop(d);
        self.set_focus(Some(table), true);
        self.request_paint(table);
    }

    fn native_table_key(&mut self, table: NodeId, key: NamedKey, mods: Modifiers) {
        if self.inner.borrow().dom.get(table).is_none() {
            return;
        }
        if self.native_table_tree_key(table, key) {
            return;
        }
        if self.native_table_virtual_key(table, key, mods) {
            return;
        }
        let d = self.inner.borrow();
        let topology = plan(&d, table);
        let rows: Vec<_> = topology
            .rows
            .iter()
            .copied()
            .filter(|&r| data_row(&d, table, r))
            .collect();
        if rows.is_empty() {
            return;
        }
        let active = d.table_interactions.get(&table).and_then(|i| i.active);
        let current = active
            .and_then(|(key, _)| rows.iter().position(|&r| row_key(&d, table, r) == key))
            .unwrap_or(0);
        let column = active.map_or(0, |(_, c)| c);
        let page_target = if matches!(key, NamedKey::PageUp | NamedKey::PageDown) {
            let (_, port) = geometry::viewport(&d, rows[current]);
            d.viewport_rect_of(rows[current]).map(|rect| {
                let target = rect.y
                    + if key == NamedKey::PageDown {
                        port.h
                    } else {
                        -port.h
                    };
                let nearest = rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &r)| {
                        d.viewport_rect_of(r)
                            .map(|rect| (i, (rect.y - target).abs()))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map_or(current, |r| r.0);
                if key == NamedKey::PageDown {
                    nearest.max((current + 1).min(rows.len() - 1))
                } else {
                    nearest.min(current.saturating_sub(1))
                }
            })
        } else {
            None
        };
        let next = match key {
            NamedKey::ArrowUp => current.saturating_sub(1),
            NamedKey::ArrowDown => (current + 1).min(rows.len() - 1),
            NamedKey::PageUp | NamedKey::PageDown => page_target.unwrap_or(current),
            NamedKey::Home => 0,
            NamedKey::End => rows.len() - 1,
            _ => current,
        };
        let col = match key {
            NamedKey::ArrowLeft => column.saturating_sub(1),
            NamedKey::ArrowRight => (column + 1).min(topology.columns.saturating_sub(1)),
            _ => column,
        };
        let row_index =
            topology.row_tracks[topology.rows.iter().position(|&r| r == rows[next]).unwrap()];
        let Some(cell) = topology
            .cells
            .iter()
            .find(|c| {
                c.row <= row_index
                    && row_index < c.row + c.rows
                    && c.column <= col
                    && col < c.column + c.columns
            })
            .map(|c| c.node)
        else {
            return;
        };
        let row = rows[next];
        drop(d);
        self.native_table_select(table, row, col, mods);
        self.scroll_into_view(cell);
    }

    fn native_table_tree_key(&mut self, table: NodeId, key: NamedKey) -> bool {
        if !matches!(key, NamedKey::ArrowLeft | NamedKey::ArrowRight) {
            return false;
        }
        let d = self.inner.borrow();
        let Some(state) = d.tables.get(&table).filter(|s| s.tree) else {
            return false;
        };
        let Some((RowKey::Source(id), 0)) = d.table_interactions.get(&table).and_then(|i| i.active)
        else {
            return false;
        };
        let Some(meta) = state
            .blocks
            .values()
            .flat_map(|b| &b.data)
            .find(|r| r.id == id)
            .and_then(|r| r.tree.as_ref())
        else {
            return false;
        };
        let handle = TableHandle {
            node: table,
            binding: state.binding,
        };
        let expand = key == NamedKey::ArrowRight;
        if meta.expandable && meta.expanded != expand {
            drop(d);
            let _ = handle.set_expanded(self, id, expand);
            return true;
        }
        if expand && meta.expanded {
            drop(d);
            self.native_table_key(table, NamedKey::ArrowDown, Modifiers::default());
            return true;
        }
        if !expand && let Some(parent) = meta.parent {
            let row = state.blocks.values().find_map(|b| {
                b.data
                    .iter()
                    .zip(&b.nodes)
                    .find(|(r, _)| r.id == parent)
                    .map(|(_, &n)| n)
            });
            drop(d);
            if let Some(row) = row {
                self.native_table_select(table, row, 0, Modifiers::default());
                self.scroll_into_view(row);
            } else {
                let _ = handle.reveal(self, parent, ColumnId::from(""));
            }
            return true;
        }
        false
    }

    fn native_table_virtual_key(&mut self, table: NodeId, key: NamedKey, mods: Modifiers) -> bool {
        let mut d = self.inner.borrow_mut();
        let Some(state) = d.tables.get(&table).filter(|s| s.virtual_body) else {
            return false;
        };
        if matches!(key, NamedKey::ArrowLeft | NamedKey::ArrowRight) {
            return false;
        }
        let active = d.table_interactions.get(&table).and_then(|i| i.active);
        let current = state
            .navigation
            .as_ref()
            .map(|n| n.position)
            .or_else(|| {
                active.and_then(|(key, _)| {
                    state.blocks.iter().find_map(|(&start, b)| {
                        b.data
                            .iter()
                            .position(|r| key == RowKey::Source(r.id))
                            .map(|i| start + i as u64)
                    })
                })
            })
            .unwrap_or(state.desired.start);
        let count = state.end.or(state.info.row_count);
        if count == Some(0) {
            return true;
        }
        let port = d
            .dom
            .ancestors(state.body)
            .find(|n| {
                d.styles
                    .get(n)
                    .is_some_and(|s| s.overflow_y.is_scroll_frame())
            })
            .and_then(|n| d.viewport_rect_of(n))
            .map_or(d.viewport.h, |r| r.h);
        let position = match key {
            NamedKey::ArrowUp => current.saturating_sub(1),
            NamedKey::ArrowDown => current.saturating_add(1),
            NamedKey::Home => 0,
            NamedKey::End => {
                let Some(count) = count else {
                    drop(d);
                    let _ =
                        diagnosed::<()>(self, Err("End requires the source's row count".into()));
                    return true;
                };
                count.saturating_sub(1)
            }
            NamedKey::PageUp => state
                .heights
                .seek((state.heights.prefix(current) - port as f64).max(0.0)),
            NamedKey::PageDown => state
                .heights
                .seek(state.heights.prefix(current) + port as f64),
            _ => return false,
        }
        .min(count.map_or(u64::MAX, |n| n.saturating_sub(1)));
        let topology = plan(&d, table);
        let col = active.map_or(0, |(_, c)| c);
        let column = topology
            .cells
            .iter()
            .find(|c| c.column <= col && col < c.column + c.columns)
            .and_then(|c| d.dom.get_attribute(c.node, ident::FIELD))
            .map(ColumnId::from)
            .unwrap_or_else(|| ColumnId::from(""));
        let interaction = d.table_interactions.entry(table).or_default();
        interaction.epoch = interaction.epoch.wrapping_add(1);
        let epoch = interaction.epoch;
        let state = d.tables.get_mut(&table).unwrap();
        state.cancel_find();
        state.navigation = Some(search::Navigation {
            position,
            expected: None,
            column,
            epoch,
            operation: None,
            mods,
            action: search::NavigationAction::Activate,
            column_index: Some(col),
            offset: 0.0,
            restore: false,
        });
        d.dirty_flag.set(true);
        true
    }

    pub(super) fn sort_dom_table(
        &mut self,
        table: NodeId,
        header_node: NodeId,
        descending: bool,
    ) -> Result<(), String> {
        let mut d = self.inner.borrow_mut();
        let topology = plan(&d, table);
        let header_cell = topology
            .cells
            .iter()
            .find(|c| c.node == header_node)
            .ok_or("sort header is not in the table grid")?;
        if header_cell.columns != 1 {
            return Err("sorting a spanning header requires an explicit source operation".into());
        }
        let column = header_cell.column;
        let tracks: HashMap<_, _> = topology
            .rows
            .iter()
            .copied()
            .zip(topology.row_tracks.iter().copied())
            .collect();
        let mut cells_by_row = HashMap::<usize, Vec<_>>::new();
        for cell in &topology.cells {
            cells_by_row.entry(cell.row).or_default().push(cell);
        }
        let numeric = d.dom.get_attribute(header_node, ident::SORT_TYPE) == Some(ident::NUMBER);
        let groups: Vec<_> = d
            .dom
            .child_elements(table)
            .filter(|&n| {
                d.dom
                    .node(n)
                    .as_element()
                    .is_some_and(|e| e.name == ident::TBODY)
            })
            .collect();
        let groups = if groups.is_empty() {
            vec![table]
        } else {
            groups
        };
        for group in groups {
            let rows: Vec<_> = d
                .dom
                .child_elements(group)
                .filter(|&n| {
                    d.dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| e.name == ident::TR)
                })
                .collect();
            let mut blocks: Vec<(String, Vec<NodeId>)> = Vec::new();
            let mut i = 0;
            while i < rows.len() {
                let mut end = i + 1;
                let start = i;
                let mut text = String::new();
                while i < end {
                    let global = tracks[&rows[i]];
                    for cell in cells_by_row.get(&global).into_iter().flatten() {
                        end = end.max((i + cell.rows).min(rows.len()));
                        if cell.column <= column
                            && column < cell.column + cell.columns
                            && text.is_empty()
                        {
                            text = d.dom.text_content(cell.node);
                        }
                    }
                    i += 1;
                }
                blocks.push((text, rows[start..end].to_vec()));
            }
            blocks.sort_by(|(a, _), (b, _)| {
                let order = if numeric {
                    a.trim()
                        .parse::<f64>()
                        .unwrap_or(f64::NEG_INFINITY)
                        .total_cmp(&b.trim().parse::<f64>().unwrap_or(f64::NEG_INFINITY))
                } else {
                    a.cmp(b)
                };
                if descending { order.reverse() } else { order }
            });
            for (_, rows) in blocks {
                for row in rows {
                    d.el_append_child(group, row);
                }
            }
        }
        Ok(())
    }
}

impl DocInner {
    pub(crate) fn reap_table_nodes(&mut self, doomed: &[NodeId]) {
        if self.tables.is_empty() && self.table_interactions.is_empty() {
            return;
        }
        let gone: HashSet<_> = doomed.iter().copied().collect();
        let bindings: Vec<_> = self
            .tables
            .iter()
            .filter(|(node, s)| {
                gone.contains(node)
                    || gone.contains(&s.body)
                    || s.blocks
                        .values()
                        .chain(s.previous.values())
                        .any(|b| b.nodes.iter().any(|n| gone.contains(n)))
            })
            .map(|(&n, _)| n)
            .collect();
        for node in bindings {
            if self
                .tables
                .get(&node)
                .is_some_and(|s| !gone.contains(&node) && !gone.contains(&s.body))
            {
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    ident::ENGINE_TABLE_SOURCE,
                    "a materialized row was removed outside its source; binding detached",
                ));
            }
            if let Some(mut state) = self.tables.remove(&node) {
                state.discard_previous(self);
            }
            self.table_interactions.remove(&node);
        }
        for i in self.table_interactions.values_mut() {
            let live = |key: &RowKey| !matches!(key,RowKey::Dom(n) if gone.contains(n));
            i.selected.retain(live);
            i.cells.retain(|(key, _)| live(key));
            i.excluded_cells.retain(|(key, _)| live(key));
            i.active = i.active.filter(|(key, _)| live(key));
            i.anchor = i.anchor.filter(live);
        }
    }
    pub(crate) fn collect_table_span_rows(&mut self) {
        self.table_span_rows.clear();
        for row in self.dom.descendants_iter(self.root) {
            if self
                .styles
                .get(&row)
                .is_some_and(|s| s.display == rwg_css::properties::Display::TableRow)
                && self.layout.get(row).is_some()
                && self
                    .dom
                    .child_elements(row)
                    .any(|c| rwg_paint::table_rowspan(&self.dom, c))
                && let Some(parent) = self.dom.parent(row)
            {
                self.table_span_rows.entry(parent).or_default().push(row);
            }
        }
    }
}
