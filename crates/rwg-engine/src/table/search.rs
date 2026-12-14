//! Revision-safe source search with normal Diagnostics error reporting.

use super::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug)]
pub struct FindSpec {
    pub column: ColumnId,
    pub text: String,
    pub from: Option<RowId>,
    pub backwards: bool,
}

#[derive(Clone, Debug)]
pub struct FindRequest {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub spec: FindSpec,
    pub query: Query,
}

/// Locate a stable ID after sorting/filtering or a source revision change.
#[derive(Clone, Debug)]
pub struct LocateRequest {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub row: RowId,
    pub query: Query,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoundRow {
    pub id: RowId,
    pub position: u64,
}

#[derive(Clone, Debug)]
pub struct FindReply {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub found: Option<FoundRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindStatus {
    Pending,
    Revealing(FoundRow),
    Found(Option<FoundRow>),
    Failed,
    Canceled,
}

/// A UI-thread search result. Failure details go through shared Diagnostics.
#[derive(Clone)]
pub struct FindOperation(Rc<RefCell<FindStatus>>);

impl FindOperation {
    pub fn status(&self) -> FindStatus {
        self.0.borrow().clone()
    }
    pub(super) fn set(&self, status: FindStatus) {
        *self.0.borrow_mut() = status;
    }
}

pub(super) struct PendingFind {
    pub request: FindRequest,
    pub operation: FindOperation,
    epoch: u64,
    expected: Option<RowId>,
    action: NavigationAction,
    offset: f64,
    restore: bool,
}

#[derive(Clone)]
pub(super) struct Navigation {
    pub position: u64,
    pub expected: Option<RowId>,
    pub column: ColumnId,
    pub epoch: u64,
    pub operation: Option<FindOperation>,
    pub mods: crate::events::Modifiers,
    pub action: NavigationAction,
    pub column_index: Option<usize>,
    pub offset: f64,
    pub restore: bool,
}

#[derive(Clone, Copy)]
pub(super) enum NavigationAction {
    Activate,
    Focus,
    Realize,
    #[cfg(feature = "a11y")]
    Add,
    #[cfg(feature = "a11y")]
    Remove,
}

impl DataSink {
    pub fn found(&self, reply: FindReply) -> Result<(), SendError> {
        self.push(Message::Found(reply), 128)
    }
}

impl TableHandle {
    /// Reveal/focus a stable record, including one outside the current cache.
    /// Sources with supports_locate can restore it in a different projection.
    pub fn reveal(
        self,
        doc: &mut Document,
        row: RowId,
        column: ColumnId,
    ) -> Result<FindOperation, String> {
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            let epoch = d
                .table_interactions
                .get(&self.node)
                .map_or(0, control::Interaction::epoch);
            let state = d
                .tables
                .get_mut(&self.node)
                .filter(|s| s.binding == self.binding)
                .ok_or("stale table handle")?;
            if let Some(position) = state.blocks.iter().find_map(|(&p, b)| {
                b.data
                    .iter()
                    .position(|r| r.id == row)
                    .map(|i| p + i as u64)
            }) {
                state.cancel_find();
                let found = FoundRow { id: row, position };
                let operation = FindOperation(Rc::new(RefCell::new(FindStatus::Revealing(found))));
                state.navigation = Some(Navigation {
                    position,
                    expected: Some(row),
                    column,
                    epoch,
                    operation: Some(operation.clone()),
                    mods: Default::default(),
                    action: NavigationAction::Focus,
                    column_index: None,
                    offset: 0.0,
                    restore: false,
                });
                d.dirty_flag.set(true);
                return Ok(operation);
            }
            if !state.locatable {
                return Err(
                    "revealing an unloaded stable ID requires source lookup support".into(),
                );
            }
            let operation =
                state.locate(row, column, epoch, NavigationAction::Focus, 0.0, false)?;
            d.dirty_flag.set(true);
            Ok(operation)
        })();
        diagnosed(doc, result)
    }
    /// Search the complete source view. A later search/query cancels this one.
    pub fn find(self, doc: &mut Document, spec: FindSpec) -> Result<FindOperation, String> {
        let result = self.try_find(doc, spec);
        diagnosed(doc, result)
    }
    fn try_find(self, doc: &mut Document, spec: FindSpec) -> Result<FindOperation, String> {
        let mut d = doc.inner.borrow_mut();
        let epoch = d
            .table_interactions
            .get(&self.node)
            .map_or(0, control::Interaction::epoch);
        let state = d
            .tables
            .get_mut(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?;
        if state.failed {
            return Err("retry table loading before starting a search".into());
        }
        if !state
            .columns
            .get(&spec.column)
            .is_some_and(|c| c.searchable)
        {
            return Err("search is unavailable for this column".into());
        }
        state.cancel_find();
        let request = FindRequest {
            id: state.next_id,
            view: state.view,
            revision: state.info.revision,
            spec,
            query: state.query.clone(),
        };
        state.next_id += 1;
        let operation = FindOperation(Rc::new(RefCell::new(FindStatus::Pending)));
        state.find = Some(PendingFind {
            request: request.clone(),
            operation: operation.clone(),
            epoch,
            expected: None,
            action: NavigationAction::Activate,
            offset: 0.0,
            restore: false,
        });
        if let Err(message) = state.source.find(request) {
            state.find = None;
            operation.set(FindStatus::Failed);
            return Err(message);
        }
        Ok(operation)
    }
}

impl State {
    pub(super) fn locate(
        &mut self,
        row: RowId,
        column: ColumnId,
        epoch: u64,
        action: NavigationAction,
        offset: f64,
        restore: bool,
    ) -> Result<FindOperation, String> {
        self.cancel_find();
        let request = LocateRequest {
            id: self.next_id,
            view: self.view,
            revision: self.info.revision,
            row,
            query: self.query.clone(),
        };
        self.next_id += 1;
        let operation = FindOperation(Rc::new(RefCell::new(FindStatus::Pending)));
        self.find = Some(PendingFind {
            request: FindRequest {
                id: request.id,
                view: request.view,
                revision: request.revision,
                spec: FindSpec {
                    column,
                    text: String::new(),
                    from: None,
                    backwards: false,
                },
                query: request.query.clone(),
            },
            operation: operation.clone(),
            epoch,
            expected: Some(row),
            action,
            offset,
            restore,
        });
        if let Err(message) = self.source.locate(request) {
            self.find = None;
            operation.set(FindStatus::Failed);
            return Err(message);
        }
        Ok(operation)
    }
    pub(super) fn cancel_find(&mut self) {
        if let Some(navigation) = self.navigation.take()
            && let Some(operation) = navigation.operation
        {
            operation.set(FindStatus::Canceled);
        }
        if let Some(find) = self.find.take() {
            self.source.cancel(find.request.id);
            find.operation.set(FindStatus::Canceled);
        }
    }
    pub(super) fn found(&mut self, reply: FindReply) -> Result<(), String> {
        let Some(find) = &self.find else {
            return Ok(());
        };
        if reply.id != find.request.id {
            return Ok(());
        }
        let find = self.find.take().unwrap();
        if reply.view != self.view || reply.revision != self.info.revision {
            find.operation.set(FindStatus::Failed);
            return Err("active search reply has an incorrect view or revision".into());
        }
        if reply
            .found
            .is_some_and(|r| find.expected.is_some_and(|id| id != r.id))
        {
            find.operation.set(FindStatus::Failed);
            return Err("locate returned a different stable row ID".into());
        }
        if reply
            .found
            .is_some_and(|r| self.info.row_count.is_some_and(|count| r.position >= count))
        {
            find.operation.set(FindStatus::Failed);
            return Err("search result exceeds the source extent".into());
        }
        if let Some(found) = reply.found {
            find.operation.set(FindStatus::Revealing(found));
            self.navigation = Some(Navigation {
                position: found.position,
                expected: Some(found.id),
                column: find.request.spec.column,
                epoch: find.epoch,
                operation: Some(find.operation),
                mods: Default::default(),
                action: find.action,
                column_index: None,
                offset: find.offset,
                restore: find.restore,
            });
        } else {
            find.operation.set(FindStatus::Found(None));
            if find.restore {
                self.navigation = Some(Navigation {
                    position: 0,
                    expected: None,
                    column: find.request.spec.column,
                    epoch: find.epoch,
                    operation: None,
                    mods: Default::default(),
                    action: NavigationAction::Realize,
                    column_index: None,
                    offset: 0.0,
                    restore: true,
                });
            }
        }
        Ok(())
    }
    pub(super) fn reveal_search(&mut self, doc: &mut Document, table: NodeId) {
        let Some(navigation) = &self.navigation else {
            return;
        };
        let d = doc.inner.borrow();
        let epoch = d
            .table_interactions
            .get(&table)
            .map_or(0, control::Interaction::epoch);
        if epoch != navigation.epoch {
            if let Some(operation) = &navigation.operation {
                operation.set(FindStatus::Canceled);
            }
            drop(d);
            self.navigation = None;
            return;
        }
        let (scroll, port) = geometry::viewport(&d, self.body);
        let Some(body) = d.viewport_rect_of(self.body) else {
            return;
        };
        let row = self
            .blocks
            .range(..=navigation.position)
            .next_back()
            .and_then(|(&start, b)| {
                usize::try_from(navigation.position - start)
                    .ok()
                    .and_then(|i| b.nodes.get(i))
            })
            .and_then(|&n| d.viewport_rect_of(n));
        let delta = row.map_or_else(
            || {
                body.y - port.y
                    + (self.physical_prefix(navigation.position) + navigation.offset) as f32
            },
            |rect| geometry::reveal_delta(rect, port, navigation.restore, navigation.offset),
        );
        drop(d);
        if delta.abs() > 0.1 {
            doc.scroll_by(scroll, 0.0, delta);
        }
    }
}
