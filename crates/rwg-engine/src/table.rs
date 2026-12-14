//! Native tables over named, fixed-row HTML templates, without JavaScript.

use rwg_value::names::ident;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use rwg_dom::{Dom, NodeId};
use rwg_value::Value;

use crate::{DocInner, Document, DocumentRemote};

#[cfg(feature = "a11y")]
mod accessibility;
#[cfg(feature = "a11y")]
pub(crate) use accessibility::sortable_header;
mod cells;
mod control;
mod dom;
mod edit;
mod geometry;
mod heights;
#[cfg(feature = "script")]
pub(crate) mod script;
mod search;
mod selection;
mod tree;
mod window;
use crate::template::{Recipe, bind_field, lookup_value};
#[cfg(feature = "a11y")]
pub use accessibility::AccessibilityTableAction;
#[cfg(feature = "a11y")]
pub(crate) use accessibility::generation as accessibility_generation;
pub(crate) use control::{Interaction, NativeTable};
pub use edit::{EditOutcome, EditReply, EditRequest, EditStatus};
use heights::Heights;
pub use search::{
    FindOperation, FindReply, FindRequest, FindSpec, FindStatus, FoundRow, LocateRequest,
};
pub use selection::{SelectedCell, SelectionRange, SelectionSnapshot};
use tree::apply_tree;

/// A source record's persistent identity, independent of order and DOM handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowId(pub u64);

/// A column key shared by header metadata, templates and the source schema.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColumnId(pub Arc<str>);

impl From<&str> for ColumnId {
    fn from(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

/// A named HTML template. Its ID is validated when binding and receiving data.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TemplateId(pub Arc<str>);

impl From<&str> for TemplateId {
    fn from(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

/// One record. Field values use rwg's native Value, with no script dependency.
#[derive(Clone, Debug, PartialEq)]
pub struct RowData {
    pub id: RowId,
    pub fields: Value,
    pub tree: Option<TreeRow>,
    /// Membership of request.selection, when its ranges name older views.
    pub selected: Option<bool>,
    pub selected_columns: Vec<ColumnId>,
}

impl RowData {
    pub fn new(id: RowId, fields: Value) -> Self {
        Self {
            id,
            fields,
            tree: None,
            selected: None,
            selected_columns: Vec::new(),
        }
    }
}

/// Metadata of one visible row in the source-owned tree projection. Levels and
/// sibling positions are one-based; parent IDs do not depend on projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub parent: Option<RowId>,
    pub level: u32,
    pub expandable: bool,
    pub expanded: bool,
    pub position_in_set: Option<u32>,
    pub set_size: Option<u32>,
}

/// One complete template instance. The nth row consumes the nth record.
#[derive(Clone, Debug, PartialEq)]
pub struct RowsBlock {
    pub template: TemplateId,
    pub rows: Vec<RowData>,
}

/// A column's available operations; the source remains authoritative.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnCapabilities {
    pub sortable: bool,
    pub searchable: bool,
    pub filterable: bool,
    pub editable: bool,
}

/// Schema supplied by a Rust source. Display labels may also come from HTML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceColumn {
    pub id: ColumnId,
    pub label: String,
    pub capabilities: ColumnCapabilities,
}

/// Presentation metadata, merged from template cells then explicit headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnOptions {
    pub sortable: bool,
    pub searchable: bool,
    pub filterable: bool,
    pub resizable: bool,
    pub fixed: bool,
    pub editable: bool,
}

/// A sort key. Its order is the order in a query's sort vector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: ColumnId,
    pub descending: bool,
}

/// A native source-side substring filter. Typed operations can be added here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub column: ColumnId,
    pub text: String,
}

/// An immutable view request. A new query receives a fresh view identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub sort: Vec<Sort>,
    pub filters: Vec<Filter>,
    /// Explicit expansion overrides; other rows use source defaults.
    pub expanded: Vec<RowId>,
    /// Explicit collapse overrides, including initially expanded source rows.
    pub collapsed: Vec<RowId>,
}

/// One page request. Ranges count records, including rows within merged blocks.
#[derive(Clone, Debug)]
pub struct RowsRequest {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub range: std::ops::Range<u64>,
    pub query: Query,
    pub selection: SelectionSnapshot,
}

/// A complete page response. Include whole blocks intersecting the request.
#[derive(Clone, Debug)]
pub struct RowsReply {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub start: u64,
    pub blocks: Vec<RowsBlock>,
    pub reached_end: bool,
}

/// Current source extent. Unknown counts are not reported as zero.
#[derive(Clone, Copy, Debug, Default)]
pub struct SourceInfo {
    /// Zero is initial binding metadata; later query metadata names its view.
    pub view: u64,
    pub revision: u64,
    pub row_count: Option<u64>,
}

/// All methods run on the UI thread and must return without waiting for I/O.
/// Use the supplied Send sink for asynchronous replies. Cancel is best-effort.
pub trait DataSource: 'static {
    fn schema(&self) -> Vec<SourceColumn>;
    fn is_tree(&self) -> bool {
        false
    }
    fn supports_locate(&self) -> bool {
        false
    }
    fn locate(&mut self, _request: LocateRequest) -> Result<(), String> {
        Err("this source does not implement stable-ID lookup".into())
    }
    /// Opt in only if old-view range membership can be resolved by stable ID.
    fn supports_selection_snapshots(&self) -> bool {
        false
    }
    fn attach(&mut self, sink: DataSink);
    fn request(&mut self, request: RowsRequest);
    fn cancel(&mut self, _request: u64) {}
    /// Find a match in the complete current view, not only loaded records.
    fn find(&mut self, _request: FindRequest) -> Result<(), String> {
        Err("this source does not implement search".into())
    }
    /// Validate and persist an edit. Reply with the same request identity.
    fn edit(&mut self, _request: EditRequest) -> Result<(), String> {
        Err("this source does not implement editing".into())
    }
    fn detach(&mut self) {}
}

/// A rejected source message. Producers may retry Full after the UI drains it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    Closed,
    Full,
    TooLarge,
}

enum Message {
    Info(SourceInfo),
    Rows(RowsReply),
    Found(FindReply),
    Edited(EditReply),
    Error { request: u64, message: String },
}

#[derive(Default)]
struct Inbox {
    messages: VecDeque<Message>,
    notified: bool,
    bytes: usize,
}

const MAX_MESSAGES: usize = 64;
const MAX_QUEUED_BYTES: usize = 16 << 20;
const PAGE_ROWS: u64 = 256;
static NEXT_BINDING: AtomicU64 = AtomicU64::new(1);

/// Thread-safe, bounded source mailbox with coalesced UI wakes.
#[derive(Clone)]
pub struct DataSink {
    diagnostics: rwg_diagnostics::Diagnostics,
    inbox: Arc<Mutex<Inbox>>,
    alive: Arc<AtomicBool>,
    remote: DocumentRemote,
    node: NodeId,
    binding: u64,
}

impl DataSink {
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        let queued = {
            let mut inbox = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *inbox)
        };
        // Producer clones may outlive the binding. Do not retain their queued
        // payloads, and release them outside the mailbox lock.
        drop(queued);
    }
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.remote.is_alive()
    }
    pub fn info(&self, info: SourceInfo) -> Result<(), SendError> {
        self.push(Message::Info(info), 64)
    }
    pub fn rows(&self, reply: RowsReply) -> Result<(), SendError> {
        if !self.is_alive() {
            return Err(SendError::Closed);
        }
        let count = reply.blocks.iter().map(|b| b.rows.len()).sum::<usize>();
        if count > 4096 {
            return self.rejected(SendError::TooLarge);
        }
        let mut bytes = 128usize;
        for block in &reply.blocks {
            bytes = bytes.saturating_add(block.template.0.len() + 64);
            for row in &block.rows {
                bytes = bytes.saturating_add(value_bytes(&row.fields) + 64);
                for column in &row.selected_columns {
                    bytes = bytes.saturating_add(column.0.len() + 64);
                }
            }
        }
        self.push(Message::Rows(reply), bytes)
    }
    pub fn error(&self, request: u64, message: impl Into<String>) -> Result<(), SendError> {
        let message = message.into();
        let bytes = message.len().saturating_add(64);
        self.push(Message::Error { request, message }, bytes)
    }
    fn push(&self, message: Message, bytes: usize) -> Result<(), SendError> {
        let result = self.try_push(message, bytes);
        if let Err(error @ (SendError::Full | SendError::TooLarge)) = result {
            return self.rejected(error);
        }
        result
    }
    fn rejected(&self, error: SendError) -> Result<(), SendError> {
        self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
            rwg_diagnostics::DiagnosticLevel::Error,
            ident::ENGINE_TABLE_SOURCE,
            format!("source message rejected: {error:?}"),
        ));
        Err(error)
    }
    fn try_push(&self, message: Message, bytes: usize) -> Result<(), SendError> {
        if !self.is_alive() {
            return Err(SendError::Closed);
        }
        if bytes > MAX_QUEUED_BYTES {
            return Err(SendError::TooLarge);
        }
        let wake = {
            let mut queue = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
            if !self.is_alive() {
                return Err(SendError::Closed);
            }
            if queue.messages.len() >= MAX_MESSAGES
                || queue.bytes.saturating_add(bytes) > MAX_QUEUED_BYTES
            {
                return Err(SendError::Full);
            }
            queue.messages.push_back(message);
            queue.bytes += bytes;
            !std::mem::replace(&mut queue.notified, true)
        };
        if wake {
            let (node, binding) = (self.node, self.binding);
            self.remote.post(move |doc| {
                let current = doc
                    .inner
                    .borrow()
                    .tables
                    .get(&node)
                    .is_some_and(|s| s.binding == binding);
                if current {
                    doc.request_paint(node);
                }
            });
        }
        Ok(())
    }
}

fn value_bytes(v: &Value) -> usize {
    let mut bytes = 0usize;
    let mut pending = vec![v];
    while let Some(v) = pending.pop() {
        bytes = bytes.saturating_add(64);
        match v {
            Value::String(s) => bytes = bytes.saturating_add(s.len()),
            Value::Bytes(b) => bytes = bytes.saturating_add(b.len()),
            Value::Array(values) => {
                if bytes.saturating_add(values.len().saturating_mul(64)) > MAX_QUEUED_BYTES {
                    return MAX_QUEUED_BYTES + 1;
                }
                pending.extend(values);
            }
            Value::Map(values) => {
                if bytes.saturating_add(values.len().saturating_mul(128)) > MAX_QUEUED_BYTES {
                    return MAX_QUEUED_BYTES + 1;
                }
                pending.extend(values.iter().flat_map(|(k, v)| [k, v]));
            }
            _ => {}
        }
        if bytes > MAX_QUEUED_BYTES {
            break;
        }
    }
    bytes
}

struct Template {
    rows: Vec<Recipe>,
    id_owners: HashMap<String, usize>,
}

struct Instance {
    template: TemplateId,
    data: Vec<RowData>,
    nodes: Vec<NodeId>,
    selection_ranges: Arc<[SelectionRange]>,
}

pub(crate) struct State {
    binding: u64,
    body: NodeId,
    generated_header: Option<NodeId>,
    source: Box<dyn DataSource>,
    schema: Vec<SourceColumn>,
    templates: HashMap<TemplateId, Template>,
    columns: BTreeMap<ColumnId, ColumnOptions>,
    sink: DataSink,
    info: SourceInfo,
    deferred_info: Option<SourceInfo>,
    view: u64,
    query: Query,
    next_id: u64,
    pending: Option<RowsRequest>,
    blocks: BTreeMap<u64, Instance>,
    // Detached, mounted blocks waiting for the replacement view's keys.
    previous: HashMap<RowId, Instance>,
    data_epoch: u64,
    end: Option<u64>,
    next_start: u64,
    failed: bool,
    virtual_body: bool,
    materialized_limit: u64,
    pub(crate) tree: bool,
    selection_snapshots: bool,
    locatable: bool,
    heights: Heights,
    desired: std::ops::Range<u64>,
    find: Option<search::PendingFind>,
    navigation: Option<search::Navigation>,
    edits: HashMap<(RowId, ColumnId), edit::Session>,
    height_dirty: std::cell::Cell<bool>,
    height_widths: BTreeMap<(usize, usize), u32>,
    pending_anchor: Option<(u64, f64)>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.sink.close();
        if let Some(request) = self.pending.take() {
            self.source.cancel(request.id);
        }
        self.source.detach();
        if let Some(find) = self.find.take() {
            find.operation.set(FindStatus::Canceled);
        }
        if let Some(navigation) = self.navigation.take()
            && let Some(operation) = navigation.operation
        {
            operation.set(FindStatus::Canceled);
        }
    }
}

/// A stable UI-thread control handle. A handle from a previous bind is rejected.
#[derive(Clone, Copy, Debug)]
pub struct TableHandle {
    node: NodeId,
    binding: u64,
}

impl TableHandle {
    /// Retry after a diagnosed transport/protocol error, without losing drafts
    /// or replacing the current query and stable selection.
    pub fn retry(self, doc: &mut Document) -> Result<(), String> {
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            let s = d
                .tables
                .get_mut(&self.node)
                .filter(|s| s.binding == self.binding)
                .ok_or("stale table handle")?;
            if let Some(request) = s.pending.take() {
                s.source.cancel(request.id);
            }
            s.failed = false;
            d.dirty_flag.set(true);
            Ok(())
        })();
        diagnosed(doc, result)
    }
    pub fn query(self, doc: &Document) -> Result<Query, String> {
        let d = doc.inner.borrow();
        diagnosed(
            doc,
            d.tables
                .get(&self.node)
                .filter(|s| s.binding == self.binding)
                .map(|s| s.query.clone())
                .ok_or_else(|| "stale table handle".into()),
        )
    }
    pub fn node(self) -> NodeId {
        self.node
    }
    /// Replace sorting/filtering atomically. Operations require source support.
    pub fn set_query(self, doc: &mut Document, query: Query) -> Result<(), String> {
        let result = self.try_set_query(doc, query);
        diagnosed(doc, result)
    }
    fn try_set_query(self, doc: &mut Document, query: Query) -> Result<(), String> {
        let mut d = doc.inner.borrow_mut();
        let restore = d.tables.get(&self.node).and_then(|s| s.source_anchor(&d));
        let epoch = d
            .table_interactions
            .get(&self.node)
            .map_or(0, control::Interaction::epoch);
        let state = d
            .tables
            .get_mut(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?;
        for sort in &query.sort {
            if !state.columns.get(&sort.column).is_some_and(|c| c.sortable) {
                return Err("sorting is unavailable for this column".into());
            }
        }
        for filter in &query.filters {
            if !state
                .columns
                .get(&filter.column)
                .is_some_and(|c| c.filterable)
            {
                return Err("filtering is unavailable for this column".into());
            }
        }
        if (!query.expanded.is_empty() || !query.collapsed.is_empty()) && !state.tree {
            return Err("expansion requires a tree source".into());
        }
        let expanded: HashSet<_> = query.expanded.iter().collect();
        if expanded.len() != query.expanded.len() {
            return Err("duplicate expanded row ID".into());
        }
        let collapsed: HashSet<_> = query.collapsed.iter().collect();
        if collapsed.len() != query.collapsed.len() {
            return Err("duplicate collapsed row ID".into());
        }
        if !expanded.is_disjoint(&collapsed) {
            return Err("a row cannot be both expanded and collapsed".into());
        }
        if state.query == query {
            return Ok(());
        }
        if !state.edits.is_empty() {
            return Err("finish or cancel table edits before replacing its view".into());
        }
        state.cancel_find();
        if let Some(request) = state.pending.take() {
            state.source.cancel(request.id);
        }
        state.query = query;
        state.view = state
            .view
            .checked_add(1)
            .ok_or("table view identity exhausted")?;
        state.next_start = 0;
        state.info.row_count = None;
        state.end = None;
        state.heights = Heights::new(24.0);
        state.desired = 0..0;
        state.failed = false;
        let mut state = d.tables.remove(&self.node).unwrap();
        state.retire_rows(&mut d);
        d.tables.insert(self.node, state);
        if let Some((row, offset)) = restore
            && let Err(message) = d.tables.get_mut(&self.node).unwrap().locate(
                row,
                ColumnId::from(""),
                epoch,
                search::NavigationAction::Realize,
                offset,
                true,
            )
        {
            d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                ident::ENGINE_TABLE_SOURCE,
                message,
            ));
        }
        d.dirty_flag.set(true);
        Ok(())
    }
    /// Effective column operations after markup/source capability checks.
    pub fn columns(self, doc: &Document) -> Result<BTreeMap<ColumnId, ColumnOptions>, String> {
        let result = self.try_columns(doc);
        diagnosed(doc, result)
    }
    fn try_columns(self, doc: &Document) -> Result<BTreeMap<ColumnId, ColumnOptions>, String> {
        let d = doc.inner.borrow();
        Ok(d.tables
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?
            .columns
            .clone())
    }
    /// Schema as supplied by the Rust source for this binding.
    pub fn schema(self, doc: &Document) -> Result<Vec<SourceColumn>, String> {
        let result = self.try_schema(doc);
        diagnosed(doc, result)
    }
    fn try_schema(self, doc: &Document) -> Result<Vec<SourceColumn>, String> {
        let d = doc.inner.borrow();
        Ok(d.tables
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?
            .schema
            .clone())
    }
}

fn diagnosed<T>(doc: &Document, result: Result<T, String>) -> Result<T, String> {
    if let Err(message) = &result {
        doc.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
            rwg_diagnostics::DiagnosticLevel::Error,
            "engine.table",
            message.clone(),
        ));
    }
    result
}

fn flag(dom: &Dom, node: NodeId, name: &str) -> Option<bool> {
    dom.get_attribute(node, name)
        .map(|s| !matches!(s.trim(), ident::FALSE | "0" | ident::OFF))
}

fn options(dom: &Dom, node: NodeId, target: &mut ColumnOptions) {
    for (name, value) in [
        (ident::SORTABLE, &mut target.sortable),
        (ident::SEARCHABLE, &mut target.searchable),
        (ident::FILTERABLE, &mut target.filterable),
        (ident::RESIZABLE, &mut target.resizable),
        (ident::FIXED, &mut target.fixed),
        (ident::EDITABLE, &mut target.editable),
    ] {
        if let Some(v) = flag(dom, node, name) {
            *value = v;
        }
    }
}

impl Document {
    /// Get the current source binding, including a source installed by JS.
    /// The returned handle remains versioned and becomes stale on rebinding.
    pub fn table_handle(&self, node: NodeId) -> Option<TableHandle> {
        self.inner.borrow().tables.get(&node).map(|s| TableHandle {
            node,
            binding: s.binding,
        })
    }

    /// Bind an asynchronous Rust source to the named templates of a table.
    /// Templates are validated before changing existing table contents.
    pub fn bind_table(
        &mut self,
        node: NodeId,
        source: impl DataSource,
    ) -> Result<TableHandle, String> {
        let result = self.try_bind_table(node, source);
        diagnosed(self, result)
    }
    fn try_bind_table(
        &mut self,
        node: NodeId,
        source: impl DataSource,
    ) -> Result<TableHandle, String> {
        let mut source: Box<dyn DataSource> = Box::new(source);
        let schema = source.schema();
        let tree = source.is_tree();
        let selection_snapshots = source.supports_selection_snapshots();
        let locatable = source.supports_locate();
        let mut templates = HashMap::new();
        let mut columns = BTreeMap::<ColumnId, ColumnOptions>::new();
        let mut declarations = BTreeMap::new();
        let mut conflicts = std::collections::BTreeSet::new();
        let mut headers = Vec::new();
        {
            let d = self.inner.borrow();
            if !d
                .dom
                .get(node)
                .and_then(|n| n.as_element())
                .is_some_and(|e| e.name == ident::TABLE)
            {
                return Err("bind_table requires a table element".into());
            }
            if d.tables.get(&node).is_some_and(|s| !s.edits.is_empty())
                || d.composition_origin
                    .is_some_and(|n| d.dom.ancestors(n).any(|a| a == node))
            {
                return Err("finish or cancel table edits before rebinding its source".into());
            }
            let owned = |n| {
                d.dom.ancestors(n).find(|&a| {
                    d.dom
                        .node(a)
                        .as_element()
                        .is_some_and(|e| e.name == ident::TABLE)
                }) == Some(node)
            };
            let generated = d.tables.get(&node).and_then(|s| s.generated_header);
            for template in d.dom.descendants_iter(node).filter(|&n| {
                owned(n)
                    && d.dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| e.name == ident::TEMPLATE)
            }) {
                let id = d
                    .dom
                    .get_attribute(template, ident::ID)
                    .filter(|s| !s.is_empty())
                    .ok_or("table templates require IDs")?;
                let id = TemplateId::from(id);
                if templates.contains_key(&id) {
                    return Err("duplicate table template ID".into());
                }
                let content = d
                    .dom
                    .template_content(template)
                    .ok_or("template content is missing")?;
                let rows: Vec<_> = d.dom.child_elements(content).collect();
                if rows.is_empty()
                    || rows.len() > 256
                    || rows.iter().any(|&r| {
                        !d.dom
                            .node(r)
                            .as_element()
                            .is_some_and(|e| e.name == ident::TR)
                    })
                {
                    return Err("table templates must contain 1 to 256 fixed rows".into());
                }
                let mut recipes = Vec::new();
                let plan = rwg_layout::table::Topology::new(&d.dom, content, |n| {
                    match d.dom.node(n).as_element().map(|e| e.name.as_str()) {
                        Some(ident::TR) => rwg_css::properties::Display::TableRow,
                        Some(ident::TD | ident::TH) => rwg_css::properties::Display::TableCell,
                        _ => rwg_css::properties::Display::None,
                    }
                });
                if let Some(message) = plan.limit_error() {
                    return Err(message.into());
                }
                let placements: HashMap<_, _> = plan
                    .cells
                    .iter()
                    .map(|c| (c.node, (c.column, c.columns)))
                    .collect();
                let mut covered = HashSet::new();
                let mut id_owners = HashMap::new();
                for (y, &row) in rows.iter().enumerate() {
                    if d.dom.get_attribute(row, ident::FIELD).is_some() {
                        return Err(
                            "field bindings belong to template cells or their contents, not tr"
                                .into(),
                        );
                    }
                    for n in std::iter::once(row).chain(d.dom.descendants_iter(row)) {
                        if let Some(id) = d.dom.get_attribute(n, ident::ID)
                            && (id.is_empty()
                                || id.bytes().any(|b| b.is_ascii_whitespace())
                                || id_owners.insert(id.to_string(), y).is_some())
                        {
                            return Err("template IDs must be unique, nonempty local names".into());
                        }
                    }
                    recipes.push(Recipe::compile(&d.dom, row)?);
                    for cell in d.dom.child_elements(row) {
                        if !d
                            .dom
                            .node(cell)
                            .as_element()
                            .is_some_and(|e| matches!(&*e.name, ident::TD | ident::TH))
                        {
                            return Err("template rows may contain only th/td elements".into());
                        }
                        for (name, maximum) in
                            [(ident::ROWSPAN, rows.len() - y), (ident::COLSPAN, 1000)]
                        {
                            if let Some(value) = d.dom.get_attribute(cell, name) {
                                let span = value
                                    .parse::<usize>()
                                    .ok()
                                    .filter(|&n| n > 0 && n <= maximum);
                                if span.is_none() {
                                    return Err(format!(
                                        "template {name} must be positive and stay inside its fixed block"
                                    ));
                                }
                            }
                        }
                        if let Some(field) = d.dom.get_attribute(cell, ident::FIELD) {
                            let key = ColumnId::from(field);
                            for name in [
                                ident::SORTABLE,
                                ident::SEARCHABLE,
                                ident::FILTERABLE,
                                ident::RESIZABLE,
                                ident::FIXED,
                                ident::EDITABLE,
                            ] {
                                if let Some(value) = flag(&d.dom, cell, name) {
                                    let declaration = (key.clone(), name);
                                    if declarations
                                        .insert(declaration.clone(), value)
                                        .is_some_and(|old| old != value)
                                    {
                                        conflicts.insert(declaration);
                                    }
                                }
                            }
                            let column = columns.entry(key.clone()).or_default();
                            options(&d.dom, cell, column);
                        }
                        if templates.is_empty()
                            && let Some(&(x, span)) = placements.get(&cell)
                            && !(x..x + span).any(|c| covered.contains(&c))
                        {
                            covered.extend(x..x + span);
                            {
                                let field = d.dom.get_attribute(cell, ident::FIELD).unwrap_or("");
                                let key = ColumnId::from(field);
                                let label = d
                                    .dom
                                    .get_attribute(cell, ident::HEADER)
                                    .map(str::to_string)
                                    .or_else(|| {
                                        schema.iter().find(|c| c.id == key).map(|c| c.label.clone())
                                    })
                                    .unwrap_or_else(|| field.to_string());
                                let attrs = d
                                    .dom
                                    .node(cell)
                                    .as_element()
                                    .unwrap()
                                    .attributes
                                    .iter()
                                    .filter(|(k, _)| {
                                        !matches!(
                                            k.as_str(),
                                            ident::ID | ident::HEADER | ident::ROWSPAN
                                        )
                                    })
                                    .map(|(k, v)| (k.to_string(), v.to_string()))
                                    .collect::<Vec<_>>();
                                headers.push((label, attrs));
                            }
                        }
                    }
                }
                templates.insert(
                    id,
                    Template {
                        rows: recipes,
                        id_owners,
                    },
                );
            }
            if templates.is_empty() {
                return Err("table has no named templates".into());
            }
            for header in d.dom.descendants_iter(node).filter(|&n| {
                owned(n)
                    && !generated.is_some_and(|g| n == g || d.dom.ancestors(n).any(|a| a == g))
                    && d.dom.ancestors(n).take_while(|&a| a != node).any(|a| {
                        d.dom
                            .node(a)
                            .as_element()
                            .is_some_and(|e| e.name == ident::THEAD)
                    })
            }) {
                if let Some(field) = d.dom.get_attribute(header, ident::FIELD) {
                    for name in [
                        ident::SORTABLE,
                        ident::SEARCHABLE,
                        ident::FILTERABLE,
                        ident::RESIZABLE,
                        ident::FIXED,
                        ident::EDITABLE,
                    ] {
                        if flag(&d.dom, header, name).is_some() {
                            conflicts.remove(&(ColumnId::from(field), name));
                        }
                    }
                    options(
                        &d.dom,
                        header,
                        columns.entry(ColumnId::from(field)).or_default(),
                    );
                }
            }
        }
        if let Some((column, option)) = conflicts.first() {
            return Err(format!(
                "conflicting {option} metadata for column {}; set it explicitly in thead",
                column.0
            ));
        }
        let mut schema_keys = HashSet::new();
        for column in &schema {
            if !schema_keys.insert(column.id.clone()) {
                return Err("duplicate source column ID".into());
            }
        }
        for (key, column) in &mut columns {
            if column.fixed && column.resizable {
                return Err(format!("column {} is both fixed and resizable", key.0));
            }
            let capabilities = schema
                .iter()
                .find(|c| &c.id == key)
                .map(|c| &c.capabilities);
            column.sortable &= capabilities.is_some_and(|c| c.sortable);
            column.searchable &= capabilities.is_some_and(|c| c.searchable);
            column.filterable &= capabilities.is_some_and(|c| c.filterable);
            column.editable &= capabilities.is_some_and(|c| c.editable);
        }
        let binding = NEXT_BINDING.fetch_add(1, Ordering::Relaxed);
        let sink = DataSink {
            diagnostics: self.diagnostics(),
            inbox: Arc::new(Mutex::new(Inbox::default())),
            alive: Arc::new(AtomicBool::new(true)),
            remote: self.remote(),
            node,
            binding,
        };
        source.attach(sink.clone());
        let mut d = self.inner.borrow_mut();
        if let Some(old) = d.tables.remove(&node) {
            let mut nodes: Vec<_> = old
                .blocks
                .values()
                .chain(old.previous.values())
                .flat_map(|b| b.nodes.iter().copied())
                .collect();
            nodes.extend(old.generated_header);
            drop(old);
            for n in nodes {
                d.el_remove_node(n);
            }
        }
        d.table_interactions.remove(&node);
        let body = d.dom.child_elements(node).find(|&n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::TBODY)
        });
        let body = body.unwrap_or_else(|| {
            let body = d.dom.create_element(ident::TBODY);
            d.el_append_child(node, body);
            body
        });
        // A successful binding owns this body's rows. Clear authored content
        // only after every template/schema check has succeeded.
        let previous: Vec<_> = d.dom.children(body).collect();
        for child in previous {
            d.el_remove_node(child);
        }
        d.dom.set_table_gaps(body, Vec::new());
        let has_header = d.dom.child_elements(node).any(|n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::THEAD)
        });
        let mut generated_header = None;
        if !has_header
            && d.dom.get_attribute(node, ident::HEADER) != Some(ident::NONE)
            && !headers.is_empty()
        {
            let head = d.dom.create_element(ident::THEAD);
            let row = d.dom.create_element(ident::TR);
            d.dom.append_child(head, row);
            for (label, attrs) in headers {
                let cell = d.dom.create_element(ident::TH);
                for (k, v) in attrs {
                    d.dom.set_attribute(cell, &k, &v);
                }
                d.dom.set_attribute(cell, ident::SCOPE, ident::COL);
                let text = d.dom.create_text(label);
                d.dom.append_child(cell, text);
                d.dom.append_child(row, cell);
            }
            d.el_insert_before(node, head, Some(body));
            generated_header = Some(head);
        }
        let virtual_body = flag(&d.dom, body, ident::VIRTUAL).unwrap_or(false);
        let static_rows = d
            .dom
            .descendants_iter(node)
            .filter(|&n| {
                d.dom
                    .node(n)
                    .as_element()
                    .is_some_and(|e| e.name == ident::TR)
            })
            .count() as u64;
        if tree {
            d.el_set_attr(node, ident::ROLE, ident::TREEGRID);
        }
        d.tables.insert(
            node,
            State {
                binding,
                body,
                generated_header,
                source,
                schema,
                templates,
                columns,
                sink,
                info: SourceInfo::default(),
                deferred_info: None,
                view: 1,
                query: Query::default(),
                next_id: 1,
                pending: None,
                blocks: BTreeMap::new(),
                previous: HashMap::new(),
                data_epoch: 0,
                end: None,
                next_start: 0,
                failed: false,
                virtual_body,
                materialized_limit: 10_000u64.saturating_sub(static_rows),
                tree,
                selection_snapshots,
                locatable,
                heights: Heights::new(24.0),
                desired: 0..0,
                find: None,
                navigation: None,
                edits: HashMap::new(),
                height_dirty: std::cell::Cell::new(false),
                height_widths: BTreeMap::new(),
                pending_anchor: None,
            },
        );
        d.dirty_flag.set(true);
        Ok(TableHandle { node, binding })
    }

    pub(crate) fn poll_native_tables(&mut self, read_messages: bool) {
        let nodes: Vec<_> = self.inner.borrow().tables.keys().copied().collect();
        for node in nodes {
            let Some(mut state) = self.inner.borrow_mut().tables.remove(&node) else {
                continue;
            };
            if self.inner.borrow().dom.get(node).is_none() {
                continue;
            }
            let mut messages = if read_messages {
                let mut inbox = state.sink.inbox.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *inbox).messages
            } else {
                VecDeque::new()
            };
            if state.edits.is_empty()
                && let Some(info) = state.deferred_info.take()
            {
                messages.push_front(Message::Info(info));
            }
            for message in messages {
                let fatal = match &message {
                    Message::Rows(_) => true,
                    Message::Info(info) => state.invalid_extent(info),
                    Message::Error { request, .. } => {
                        state.pending.as_ref().is_some_and(|r| r.id == *request)
                    }
                    _ => false,
                };
                let result = match message {
                    Message::Info(info) if state.invalid_extent(&info) => Err(
                        "source extent precedes records already returned in this revision".into(),
                    ),
                    Message::Info(info)
                        if info.revision >= state.info.revision
                            && (info.view == state.view || info.view == 0 && state.view == 1) =>
                    {
                        if !state.edits.is_empty() && info.revision != state.info.revision {
                            state.deferred_info = Some(info);
                            continue;
                        }
                        let restore = if info.revision != state.info.revision {
                            state.source_anchor(&self.inner.borrow())
                        } else {
                            None
                        };
                        if info.revision != state.info.revision {
                            state.cancel_find();
                            if let Some(request) = state.pending.take() {
                                state.source.cancel(request.id);
                            }
                            state.retire_rows(&mut self.inner.borrow_mut());
                            state.next_start = 0;
                            state.heights = Heights::new(24.0);
                            state.end = None;
                            state.failed = false;
                        }
                        state.info = info;
                        if let Some((row, offset)) = restore {
                            let epoch = self
                                .inner
                                .borrow()
                                .table_interactions
                                .get(&node)
                                .map_or(0, control::Interaction::epoch);
                            if let Err(message) = state.locate(
                                row,
                                ColumnId::from(""),
                                epoch,
                                search::NavigationAction::Realize,
                                offset,
                                true,
                            ) {
                                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                                    rwg_diagnostics::DiagnosticLevel::Error,
                                    ident::ENGINE_TABLE_SOURCE,
                                    message,
                                ));
                            }
                        }
                        Ok(())
                    }
                    Message::Rows(reply) => state.apply(&mut self.inner.borrow_mut(), reply),
                    Message::Found(reply) => state.found(reply),
                    Message::Edited(reply) => state.edited(&mut self.inner.borrow_mut(), reply),
                    Message::Error { request, message }
                        if state.pending.as_ref().is_some_and(|r| r.id == request) =>
                    {
                        state.pending = None;
                        state.failed = true;
                        Err(message)
                    }
                    Message::Error { request, message }
                        if state.find.as_ref().is_some_and(|f| f.request.id == request) =>
                    {
                        if let Some(find) = state.find.take() {
                            find.operation.set(FindStatus::Failed);
                        }
                        Err(message)
                    }
                    Message::Error {
                        request: 0,
                        message,
                    } => Err(message),
                    Message::Error { request, message }
                        if state.edits.values().any(|e| e.request == Some(request)) =>
                    {
                        let mut d = self.inner.borrow_mut();
                        for edit in state
                            .edits
                            .values_mut()
                            .filter(|e| e.request == Some(request))
                        {
                            edit.status = EditStatus::Rejected;
                            edit.request = None;
                            edit::set_pending(&mut d, edit.editor, false);
                            d.el_set_attr(edit.editor, ident::ARIA_INVALID, ident::TRUE);
                        }
                        Err(message)
                    }
                    _ => Ok(()),
                };
                if let Err(message) = result {
                    if fatal {
                        state.failed = true;
                        if let Some(request) = state.pending.take() {
                            state.source.cancel(request.id);
                        }
                        if let Some(navigation) = state.navigation.take()
                            && let Some(operation) = navigation.operation
                        {
                            operation.set(FindStatus::Failed);
                        }
                    }
                    self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                        rwg_diagnostics::DiagnosticLevel::Error,
                        ident::ENGINE_TABLE_SOURCE,
                        message,
                    ));
                }
            }
            let end = state.end.or(state.info.row_count);
            if state.virtual_body {
                let count = end.unwrap_or(
                    state.next_start.saturating_add(PAGE_ROWS).max(
                        state
                            .navigation
                            .as_ref()
                            .map_or(0, |n| n.position.saturating_add(PAGE_ROWS)),
                    ),
                );
                if count != state.heights.count {
                    state.capture_anchor(&self.inner.borrow());
                    state.heights.resize(count);
                }
                state.reveal_search(self, node);
                let d = self.inner.borrow();
                state.desired = state.visible_range(&d);
                drop(d);
                if state.pending.as_ref().is_some_and(|r| {
                    r.range.end <= state.desired.start || r.range.start >= state.desired.end
                }) {
                    state.source.cancel(state.pending.take().unwrap().id);
                }
                let selection =
                    selection::snapshot(self.inner.borrow().table_interactions.get(&node));
                state.next_start = state.first_missing(&selection.ranges);
            } else {
                state.desired = 0..end.unwrap_or(state.next_start.saturating_add(PAGE_ROWS));
                let selection =
                    selection::snapshot(self.inner.borrow().table_interactions.get(&node));
                state.next_start = state.first_missing(&selection.ranges);
            }
            if !state.failed
                && state.pending.is_none()
                && end.is_none_or(|end| state.next_start < end)
                && (!state.virtual_body || state.next_start < state.desired.end)
            {
                let request = RowsRequest {
                    id: state.next_id,
                    view: state.view,
                    revision: state.info.revision,
                    range: state.next_start
                        ..state
                            .next_start
                            .saturating_add(PAGE_ROWS)
                            .min(end.unwrap_or(u64::MAX)),
                    query: state.query.clone(),
                    selection: selection::snapshot(
                        self.inner.borrow().table_interactions.get(&node),
                    ),
                };
                state.next_id += 1;
                state.pending = Some(request.clone());
                state.source.request(request);
            }
            {
                let mut d = self.inner.borrow_mut();
                state.sync_rows(&mut d);
                if state.virtual_body {
                    state.sync_gaps(&mut d);
                }
                if state.failed || state.pending.is_none() && state.find.is_none() {
                    state.discard_previous(&mut d);
                }
            }
            self.inner.borrow_mut().tables.insert(node, state);
        }
    }
}

impl State {
    fn invalid_extent(&self, info: &SourceInfo) -> bool {
        info.revision == self.info.revision
            && (info.view == self.view || info.view == 0 && self.view == 1)
            && info.row_count.is_some_and(|count| {
                self.blocks
                    .last_key_value()
                    .is_some_and(|(&start, b)| start + b.data.len() as u64 > count)
            })
    }
    fn first_missing(&self, ranges: &[SelectionRange]) -> u64 {
        let mut next = self.desired.start;
        for (&position, block) in self.blocks.range(..self.desired.end) {
            let end = position + block.data.len() as u64;
            if end <= next {
                continue;
            }
            if position > next {
                break;
            }
            if ranges
                .iter()
                .any(|r| r.view != self.view || r.revision != self.info.revision)
                && block.selection_ranges.as_ref() != ranges
            {
                break;
            }
            next = end;
        }
        next
    }
    fn sync_gaps(&self, d: &mut DocInner) {
        let mut gaps = Vec::new();
        let mut end = 0;
        for (&position, block) in self.mounted() {
            if position > end {
                gaps.push(rwg_dom::TableGap {
                    before: block.nodes.first().copied(),
                    height: self.gap_height(end, position),
                });
            }
            end = position + block.data.len() as u64;
        }
        if end < self.heights.count {
            gaps.push(rwg_dom::TableGap {
                before: None,
                height: self.gap_height(end, self.heights.count),
            });
        }
        d.dom.set_table_gaps(self.body, gaps);
    }
}

impl DocInner {
    pub(crate) fn invalidate_table_heights_for_style(&self, node: NodeId) {
        if self.tables.is_empty() {
            return;
        }
        for n in std::iter::once(node).chain(self.dom.ancestors(node)) {
            if let Some(state) = self.tables.get(&n) {
                state.height_dirty.set(true);
                break;
            }
        }
    }
}

impl Document {
    pub(crate) fn invalidate_table_navigation_on_input(&mut self, keep_keyboard: bool) {
        let focus = self.focused();
        let mut d = self.inner.borrow_mut();
        for (&node, state) in &mut d.tables {
            state.pending_anchor = None;
            let navigation = if keep_keyboard
                && focus == Some(node)
                && state.navigation.as_ref().is_some_and(|n| {
                    n.operation.is_none() && matches!(n.action, search::NavigationAction::Activate)
                }) {
                state.navigation.take()
            } else {
                None
            };
            state.cancel_find();
            state.navigation = navigation;
        }
    }
}

#[cfg(feature = "a11y")]
pub(crate) fn accessibility_rows(
    d: &DocInner,
    table: NodeId,
    plan: &rwg_layout::table::Topology,
) -> (Option<usize>, HashMap<NodeId, usize>) {
    let Some(state) = d.tables.get(&table) else {
        return (
            Some(plan.rows.len()),
            plan.rows
                .iter()
                .copied()
                .enumerate()
                .map(|(i, n)| (n, i))
                .collect(),
        );
    };
    let source_count = state
        .end
        .or(state.info.row_count)
        .and_then(|n| usize::try_from(n).ok());
    let body = plan.groups.iter().find(|g| g.node == state.body);
    let before = body.map_or(0, |g| {
        plan.row_tracks
            .iter()
            .filter(|&&r| r < g.rows.start)
            .count()
    });
    let after_start = body.map_or(usize::MAX, |g| g.rows.end);
    let mut result = HashMap::new();
    for (&position, block) in &state.blocks {
        for (i, &node) in block.nodes.iter().enumerate() {
            if let Some(index) = usize::try_from(position)
                .ok()
                .and_then(|n| n.checked_add(i))
                .and_then(|n| n.checked_add(before))
            {
                result.insert(node, index);
            }
        }
    }
    let mut above = 0;
    let mut below = 0;
    for (&node, &track) in plan.rows.iter().zip(&plan.row_tracks) {
        if result.contains_key(&node) {
            continue;
        }
        if track < after_start {
            result.insert(node, above);
            above += 1;
        } else {
            if let Some(index) = source_count.and_then(|n| n.checked_add(before + below)) {
                result.insert(node, index);
            }
            below += 1;
        }
    }
    (
        source_count.and_then(|n| n.checked_add(above + below)),
        result,
    )
}

impl Document {
    fn measure_native_table(&mut self, node: NodeId) {
        let Some(mut state) = self.inner.borrow_mut().tables.remove(&node) else {
            return;
        };
        let adjustment;
        {
            let mut d = self.inner.borrow_mut();
            let (scroll, port) = geometry::viewport(&d, state.body);
            let top = d
                .viewport_rect_of(state.body)
                .map_or(0.0, |b| (port.y - b.y).max(0.0)) as f64;
            let pending = state.pending_anchor.take();
            let anchor = pending.unwrap_or_else(|| {
                // A keyboard/AT intent may have just scrolled an actual row
                // into view. Its CSS box is authoritative before replacing
                // estimates, otherwise measurement could undo that intent.
                if let Some(anchor) = state.blocks.iter().find_map(|(&start, b)| {
                    b.nodes.iter().enumerate().find_map(|(offset, &row)| {
                        let rect = d.viewport_rect_of(row)?;
                        (rect.y <= port.y && rect.bottom() > port.y)
                            .then_some((start + offset as u64, (port.y - rect.y) as f64))
                    })
                }) {
                    return anchor;
                }
                let position = state.physical_seek(top);
                (position, top - state.physical_prefix(position))
            });
            let old_gaps = state.physical_gap_prefix(anchor.0);
            let restore = if pending.is_some() && anchor.0 == state.heights.count {
                d.viewport_rect_of(state.body)
                    .map_or(0.0, |b| (b.bottom() - port.y) as f64 + anchor.1)
            } else if pending.is_some() {
                let row = state
                    .blocks
                    .range(..=anchor.0)
                    .next_back()
                    .and_then(|(&start, b)| {
                        usize::try_from(anchor.0 - start)
                            .ok()
                            .and_then(|offset| b.nodes.get(offset).copied())
                    })
                    .and_then(|row| d.viewport_rect_of(row));
                row.map_or_else(
                    || state.physical_prefix(anchor.0) - top,
                    |rect| (rect.y - port.y) as f64,
                ) + anchor.1
            } else {
                0.0
            };
            let topology = rwg_layout::table::Topology::new(&d.dom, node, |n| {
                d.styles
                    .get(&n)
                    .map_or(rwg_css::properties::Display::None, |s| s.display)
            });
            let mut widths = BTreeMap::new();
            for cell in &topology.cells {
                if let Some(b) = d.layout.get(cell.node) {
                    widths
                        .entry((cell.column, cell.columns))
                        .or_insert(b.border_box.w.to_bits());
                }
            }
            let invalidate = state.height_dirty.replace(false)
                || widths.iter().any(|(key, value)| {
                    state.height_widths.get(key).is_some_and(|old| old != value)
                });
            state.height_widths = widths;
            if invalidate {
                state.heights.invalidate();
            }
            let mut changed = invalidate;
            for (&position, block) in &state.blocks {
                for (offset, row) in block.nodes.iter().enumerate() {
                    if let Some(layout) = d.layout.get(*row) {
                        changed |= state
                            .heights
                            .measure(position + offset as u64, layout.border_box.h as f64);
                    }
                }
            }
            state.heights.retain_near(anchor.0);
            adjustment = (
                scroll,
                restore + state.physical_gap_prefix(anchor.0) - old_gaps,
            );
            if changed {
                // Growing a gap can move the lower boundary beyond the
                // current clamp. Restore it again after the new layout.
                if anchor.0 == state.heights.count && adjustment.1 > restore {
                    state.pending_anchor = pending;
                }
                state.sync_gaps(&mut d);
            }
        }
        self.inner.borrow_mut().tables.insert(node, state);
        if adjustment.1.abs() >= 0.01 {
            self.adjust_virtual_scroll(adjustment.0, adjustment.1 as f32);
        }
    }
}

impl State {
    fn apply(&mut self, d: &mut DocInner, reply: RowsReply) -> Result<(), String> {
        let Some(request) = &self.pending else {
            return Ok(());
        };
        if reply.id != request.id {
            return Ok(());
        }
        if reply.view != self.view || reply.revision != self.info.revision {
            return Err("active source page has an incorrect view or revision".into());
        }
        if reply.start > request.range.start {
            return Err("source page leaves a gap before its first block".into());
        }
        let mut end = reply.start;
        let mut ids = HashSet::new();
        for block in &reply.blocks {
            let template = self
                .templates
                .get(&block.template)
                .ok_or("source selected an unknown template")?;
            if block.rows.len() != template.rows.len() {
                return Err("source block record count differs from template row count".into());
            }
            for row in &block.rows {
                if !ids.insert(row.id) {
                    return Err("duplicate source row ID in page".into());
                }
                if let Some(tree) = &row.tree {
                    if !self.tree
                        || tree.level == 0
                        || tree.parent == Some(row.id)
                        || tree.position_in_set == Some(0)
                        || tree.set_size == Some(0)
                        || tree
                            .position_in_set
                            .zip(tree.set_size)
                            .is_some_and(|(p, s)| p > s)
                        || tree.expanded && !tree.expandable
                        || tree.expanded && self.query.collapsed.contains(&row.id)
                        || tree.expandable
                            && !tree.expanded
                            && self.query.expanded.contains(&row.id)
                    {
                        return Err("invalid tree row metadata".into());
                    }
                } else if self.tree {
                    return Err("tree source omitted row metadata".into());
                }
            }
            end = end
                .checked_add(block.rows.len() as u64)
                .ok_or("source row extent overflow")?;
        }
        if end <= request.range.start && !reply.reached_end {
            return Err("source page made no progress".into());
        }
        if self.info.row_count.is_some_and(|count| end > count) {
            return Err("source page exceeds declared row count".into());
        }
        if reply.reached_end && self.info.row_count.is_some_and(|count| end != count) {
            return Err("source end contradicts its declared row count".into());
        }
        if reply.reached_end
            && self
                .blocks
                .iter()
                .any(|(&start, block)| start + block.data.len() as u64 > end)
        {
            return Err("source end precedes previously returned records".into());
        }
        if !self.virtual_body && end > self.materialized_limit {
            return Err("nonvirtual source exceeds the grid track budget; configure a virtual tbody for larger sources".into());
        }
        // Validate the entire page before touching DOM or cached records.
        let mut start = reply.start;
        if let Some((&p, old)) = self.blocks.range(..start).next_back()
            && p + old.data.len() as u64 > start
        {
            return Err("source page splits an existing merged block".into());
        }
        for block in &reply.blocks {
            let stop = start + block.rows.len() as u64;
            if let Some((&p, old)) = self.blocks.range(start..stop).next() {
                if p != start || p + old.data.len() as u64 != stop {
                    return Err("source page splits an existing merged block".into());
                }
                if !old.matches(&block.template, &block.rows)
                    && old
                        .data
                        .iter()
                        .any(|r| self.edits.keys().any(|(id, _)| *id == r.id))
                {
                    return Err("source attempted to replace a pinned edit block".into());
                }
            }
            start = stop;
        }
        if self.blocks.iter().any(|(&p, old)| {
            old.data.iter().any(|r| ids.contains(&r.id)) && !(reply.start..end).contains(&p)
        }) {
            return Err("source row ID occurs at two positions".into());
        }
        let selection_ranges: Arc<[SelectionRange]> = request.selection.ranges.clone().into();
        let mut position = reply.start;
        for block in &reply.blocks {
            if self
                .blocks
                .get(&position)
                .is_some_and(|old| !old.matches(&block.template, &block.rows))
            {
                let old = self.blocks.remove(&position).unwrap();
                self.park(d, old);
            }
            position += block.rows.len() as u64;
        }
        let mut position = reply.start;
        for block in reply.blocks {
            let next = position + block.rows.len() as u64;
            if let Some(instance) = self.blocks.get_mut(&position) {
                instance.update(d, block.rows);
                instance.selection_ranges = selection_ranges.clone();
            } else {
                self.blocks.insert(
                    position,
                    Instance {
                        template: block.template,
                        data: block.rows,
                        nodes: Vec::new(),
                        selection_ranges: selection_ranges.clone(),
                    },
                );
            }
            position = next;
        }
        self.pending = None;
        self.data_epoch = self.data_epoch.wrapping_add(1);
        self.next_start = self.next_start.max(end);
        if reply.reached_end {
            self.end = Some(end);
        }
        Ok(())
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct Source(Rc<RefCell<Option<DataSink>>>);
    impl DataSource for Source {
        fn schema(&self) -> Vec<SourceColumn> {
            Vec::new()
        }
        fn attach(&mut self, sink: DataSink) {
            *self.0.borrow_mut() = Some(sink);
        }
        fn request(&mut self, _request: RowsRequest) {}
    }

    #[test]
    fn replacing_page_releases_queued_payloads_while_a_producer_keeps_its_sink() {
        let mut doc = Document::new();
        doc.load_html("<table id=t><template id=n><td field=.></td></template></table>");
        let shared = Rc::new(RefCell::new(None));
        doc.bind_table(doc.query("#t").unwrap(), Source(shared.clone()))
            .unwrap();
        let sink = shared.borrow().as_ref().unwrap().clone();
        sink.error(0, "pending transport detail").unwrap();
        assert!(sink.inbox.lock().unwrap().bytes > 0);
        doc.load_html("<p>replacement</p>");
        assert!(!sink.is_alive());
        let inbox = sink.inbox.lock().unwrap();
        assert_eq!(inbox.bytes, 0);
        assert!(inbox.messages.is_empty());
    }
}
