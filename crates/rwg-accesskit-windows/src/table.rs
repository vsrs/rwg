//! rwg's table patterns. Walk only realized semantic nodes; unloaded cells are
//! represented by caller-owned virtual providers, not a whole-source tree.

use super::{context::Context, node::PlatformNode_Impl, util::*};
use accesskit::Role;
use accesskit_consumer::NodeRef;
use windows::{
    Win32::{System::Com::SAFEARRAY, UI::Accessibility::*},
    core::*,
};

/// A versioned table intent; unlike a DOM click it can name an unloaded row.
#[derive(Clone, Debug)]
pub struct TableRequest {
    pub table: accesskit::NodeId,
    pub generation: String,
    pub row: u64,
    pub column: u64,
    pub action: TableAction,
}
#[derive(Clone, Copy, Debug)]
pub enum TableAction {
    Realize,
    Focus,
    Select,
    Add,
    Remove,
    Publish,
}

pub(crate) struct VirtualPeer {
    pub parent: accesskit_consumer::FullNodeId,
    pub row: usize,
    pub generation: String,
    pub provider: ComObject<crate::virtual_cell::VirtualCell>,
    pub materialized: bool,
}
pub trait TableActionHandler: accesskit::ActionHandler {
    fn table_action(&mut self, request: TableRequest);
    fn table_error(&mut self, message: String);
}

pub(crate) fn is_table(node: NodeRef<'_>) -> bool {
    matches!(node.role(), Role::Table | Role::Grid | Role::TreeGrid)
}
pub(crate) fn container(mut node: NodeRef<'_>) -> Option<NodeRef<'_>> {
    while !is_table(node) {
        node = node.parent()?;
    }
    Some(node)
}
pub(crate) fn descendants(table: NodeRef<'_>) -> Vec<NodeRef<'_>> {
    let mut result = Vec::new();
    let mut stack: Vec<_> = table.children().collect();
    while let Some(node) = stack.pop() {
        if is_table(node) {
            continue;
        }
        stack.extend(node.children());
        result.push(node);
    }
    result
}
pub(crate) fn item(table: NodeRef<'_>, row: usize, column: usize) -> Option<NodeRef<'_>> {
    descendants(table).into_iter().find(|n| {
        matches!(
            n.role(),
            Role::Cell | Role::GridCell | Role::ColumnHeader | Role::RowHeader
        ) && n
            .data()
            .row_index()
            .is_some_and(|r| r <= row && row - r < n.data().row_span().unwrap_or(1))
            && n.data()
                .column_index()
                .is_some_and(|c| c <= column && column - c < n.data().column_span().unwrap_or(1))
    })
}

pub(crate) fn row(table: NodeRef<'_>, index: usize) -> Option<NodeRef<'_>> {
    descendants(table)
        .into_iter()
        .find(|n| n.role() == Role::Row && n.data().row_index() == Some(index))
}

pub(crate) fn runtime_id(
    table: accesskit_consumer::FullNodeId,
    generation: &str,
    row: usize,
    column: i32,
) -> Vec<i32> {
    let raw: u128 = table.into();
    let mut id = vec![
        UiaAppendRuntimeId as i32,
        0x52574754,
        (raw >> 96) as i32,
        (raw >> 64) as i32,
        (raw >> 32) as i32,
        raw as i32,
    ];
    for value in generation
        .split(':')
        .skip(1)
        .take(3)
        .filter_map(|s| s.parse::<u64>().ok())
    {
        id.push((value >> 32) as i32);
        id.push(value as i32);
    }
    id.extend([row as i32, column]);
    id
}
pub(crate) fn realized_runtime_id(node: NodeRef<'_>) -> Option<Vec<i32>> {
    let table = container(node)?;
    let generation = table
        .class_name()
        .filter(|s| s.starts_with("rwg.virtual-table:"))?;
    let row = node.data().row_index()?;
    let column = if node.role() == Role::Row {
        -1
    } else {
        node.data().column_index()? as i32
    };
    Some(runtime_id(table.id(), generation, row, column))
}

impl Context {
    fn queue_virtual_event(&self, parent: accesskit_consumer::FullNodeId) {
        let mut events = self.virtual_events.lock().unwrap();
        if !events.contains(&parent) {
            events.push(parent);
        }
    }
    pub(crate) fn virtual_peer_for_parent(
        &self,
        parent: accesskit_consumer::FullNodeId,
    ) -> Option<IRawElementProviderFragment> {
        self.virtual_peers
            .lock()
            .unwrap()
            .values()
            .find(|p| p.parent == parent && !p.materialized)
            .map(|p| p.provider.clone().into_interface())
    }
    pub(crate) fn reconcile_virtual_peers(
        self: &std::sync::Arc<Self>,
        tree: &accesskit_consumer::Tree,
    ) -> Vec<super::util::QueuedEvent> {
        let mut parents = std::mem::take(&mut *self.virtual_events.lock().unwrap());
        self.virtual_peers.lock().unwrap().retain(|&table, peer| {
            let Some(table) = tree
                .state()
                .node_by_id(table)
                .filter(|n| n.class_name() == Some(peer.generation.as_str()))
            else {
                parents.push(peer.parent);
                return false;
            };
            let materialized = row(table, peer.row).is_some();
            if materialized != peer.materialized {
                parents.push(peer.parent);
                peer.materialized = materialized;
            }
            true
        });
        parents.sort_unstable_by_key(|id| u128::from(*id));
        parents.dedup();
        parents
            .into_iter()
            .filter(|&id| tree.state().node_by_id(id).is_some())
            .map(|id| super::util::QueuedEvent::StructureChanged {
                element: self.get_or_create_platform_node(id).into_interface(),
                handler: self.action_handler.clone(),
            })
            .collect()
    }
}

impl PlatformNode_Impl {
    pub(crate) fn find_table_item(
        &self,
        start: Ref<IRawElementProviderSimple>,
        property: UIA_PROPERTY_ID,
    ) -> Result<IRawElementProviderSimple> {
        if property.0 != 0 {
            return Err(invalid_arg());
        }
        let (provider, publication) =
            self.resolve_with_tree_state_and_context(|table, state, context| {
                let generation = table
                    .class_name()
                    .filter(|s| s.starts_with("rwg.virtual-table:"))
                    .ok_or_else(element_not_available)?;
                let first = generation
                    .split(':')
                    .nth(4)
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(element_not_available)?;
                let count = generation
                    .split(':')
                    .nth(5)
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(element_not_available)?;
                let last = first.saturating_add(count).min(i32::MAX as usize);
                let index = if let Some(start) = start.as_ref() {
                    let pattern: IGridItemProvider =
                        unsafe { start.GetPatternProvider(UIA_GridItemPatternId) }?.cast()?;
                    let actual = unsafe { pattern.ContainingGrid() }?.cast::<IUnknown>()?;
                    let expected = context
                        .get_or_create_platform_node(table.id())
                        .into_interface::<IRawElementProviderSimple>()
                        .cast::<IUnknown>()?;
                    if actual != expected {
                        return Err(invalid_arg());
                    }
                    usize::try_from(unsafe { pattern.Row() }?)
                        .map_err(|_| invalid_arg())?
                        .saturating_add(1)
                        .max(first)
                } else {
                    first
                };
                // Match the adapter's nullable COM return convention (also used
                // by Fragment.Navigate): S_OK with no provider means end of items.
                if index >= last {
                    return Err(Error::empty());
                }
                let old = context.virtual_peers.lock().unwrap().remove(&table.id());
                if let Some(old) = &old {
                    context.queue_virtual_event(old.parent);
                }
                let request = TableRequest {
                    table: table.locate().0,
                    generation: generation.to_string(),
                    row: index as u64,
                    column: 0,
                    action: TableAction::Publish,
                };
                if let Some(row) = row(table, index) {
                    return Ok((
                        context
                            .get_or_create_platform_node(row.id())
                            .into_interface(),
                        old.map(|_| (context.action_handler.clone(), request)),
                    ));
                }
                let parent = generation
                    .split(':')
                    .nth(6)
                    .and_then(|s| s.parse::<u64>().ok())
                    .and_then(|id| {
                        state.node_by_tree_local_id(accesskit::NodeId(id), table.locate().1)
                    })
                    .and_then(|body| {
                        if crate::filters::filter(&body)
                            == accesskit_consumer::FilterResult::Include
                        {
                            Some(body.id())
                        } else {
                            body.filtered_parent(&crate::filters::filter)
                                .map(|p| p.id())
                        }
                    })
                    .unwrap_or(table.id());
                let peer = super::virtual_cell::VirtualCell::row(
                    context,
                    table.id(),
                    generation.to_string(),
                    index,
                );
                context.virtual_peers.lock().unwrap().insert(
                    table.id(),
                    VirtualPeer {
                        parent,
                        row: index,
                        generation: generation.to_string(),
                        provider: peer.clone(),
                        materialized: false,
                    },
                );
                context.queue_virtual_event(parent);
                Ok((
                    peer.into_interface(),
                    Some((context.action_handler.clone(), request)),
                ))
            })?;
        if let Some((handler, request)) = publication {
            handler.table_action(request);
        }
        Ok(provider)
    }
    pub(crate) fn table_selection(&self, action: TableAction) -> Result<bool> {
        let request = self.resolve_with_context(|node, context| {
            let Some(table) = container(node) else {
                return Ok(None);
            };
            let Some(generation) = table
                .class_name()
                .filter(|s| s.starts_with("rwg.") && s.contains("table:"))
            else {
                return Ok(None);
            };
            let Some(row) = node.data().row_index() else {
                return Ok(None);
            };
            if !context.action_handler.supports_table_actions() {
                return Ok(None);
            }
            Ok(Some((
                context.action_handler.clone(),
                TableRequest {
                    table: table.locate().0,
                    generation: generation.to_string(),
                    row: row as u64,
                    column: node.data().column_index().unwrap_or(0) as u64,
                    action,
                },
            )))
        })?;
        if let Some((handler, request)) = request {
            handler.table_action(request);
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub(crate) fn table_item(&self, row: i32, column: i32) -> Result<IRawElementProviderSimple> {
        if row < 0 || column < 0 {
            return Err(invalid_arg());
        }
        self.resolve_with_context(|table, context| {
            let (row, column) = (row as usize, column as usize);
            if row >= table.data().row_count().unwrap_or(0)
                || column >= table.data().column_count().unwrap_or(0)
            {
                return Err(invalid_arg());
            }
            if let Some(found) = item(table, row, column) {
                return Ok(context
                    .get_or_create_platform_node(found.id())
                    .into_interface());
            }
            let generation = table
                .class_name()
                .filter(|s| s.starts_with("rwg.virtual-table:"))
                .ok_or_else(element_not_available)?;
            if !context.action_handler.supports_table_actions() {
                return Err(element_not_available());
            }
            Ok(super::virtual_cell::VirtualCell::new(
                context,
                table.id(),
                generation.to_string(),
                row,
                column,
            )
            .into_interface())
        })
    }
    pub(crate) fn table_container(&self) -> Result<IRawElementProviderSimple> {
        self.resolve_with_context(|node, context| {
            let table = container(node).ok_or_else(element_not_available)?;
            Ok(context
                .get_or_create_platform_node(table.id())
                .into_interface())
        })
    }
    pub(crate) fn table_headers(&self, column: bool, for_item: bool) -> Result<*mut SAFEARRAY> {
        self.resolve_with_context(|node, context| headers(node, context, column, for_item))
    }
}

fn headers(
    node: NodeRef<'_>,
    context: &std::sync::Arc<Context>,
    column: bool,
    for_item: bool,
) -> Result<*mut SAFEARRAY> {
    let table = container(node).ok_or_else(element_not_available)?;
    let role = if column {
        Role::ColumnHeader
    } else {
        Role::RowHeader
    };
    let range = |n: NodeRef<'_>| {
        if column {
            n.data()
                .column_index()
                .map(|i| (i, n.data().column_span().unwrap_or(1)))
        } else {
            n.data()
                .row_index()
                .map(|i| (i, n.data().row_span().unwrap_or(1)))
        }
    };
    let mut headers: Vec<_> = descendants(table)
        .into_iter()
        .filter(|n| n.role() == role)
        .filter(|&n| {
            !for_item
                || range(n)
                    .zip(range(node))
                    .is_some_and(|((a, alen), (b, blen))| {
                        a < b.saturating_add(blen) && b < a.saturating_add(alen)
                    })
        })
        .collect();
    headers.sort_by_key(|n| (n.data().row_index(), n.data().column_index()));
    let providers: Vec<IUnknown> = headers
        .into_iter()
        .map(|n| {
            context
                .get_or_create_platform_node(n.id())
                .into_interface::<IRawElementProviderSimple>()
                .cast()
        })
        .collect::<Result<_>>()?;
    Ok(safe_array_from_com_slice(&providers))
}
