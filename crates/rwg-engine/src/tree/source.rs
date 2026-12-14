//! Bounded asynchronous child sources for native virtual trees.
//!
//! Source methods run on the UI thread and must not wait for I/O or reenter
//! Document. A Send sink accepts replies from workers. See ADR-0327.

use super::*;
use crate::DocumentRemote;
use rwg_value::Value;
use rwg_value::names::ident;
#[cfg(feature = "a11y")]
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::{Mutex, atomic::AtomicBool};

pub(in crate::tree) mod edit;
mod navigation;
mod selection;
pub(super) use edit::edit_key;
pub use edit::{EditOutcome, EditReply, EditRequest, EditStatus};
pub use selection::{SelectionRange, SelectionSnapshot};
#[cfg(feature = "a11y")]
pub(crate) mod accessibility;
#[cfg(feature = "script")]
pub(crate) mod script;
#[cfg(test)]
mod tests;
mod window;
#[cfg(feature = "a11y")]
pub use accessibility::AccessibilityTreeAction;
pub(super) use navigation::virtual_key;
pub use navigation::{
    LocateRequest, LocatedReply, Location, NavigationOperation, NavigationStatus, SearchRequest,
};

const MAX_MESSAGES: usize = 64;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 4096;

/// Persistent source identity, independent of path, position and DOM handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// The root list is distinct from every possible source identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Parent {
    Root,
    Item(ItemId),
}

/// A leaf, a known branch, or an item whose children have not been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildHint {
    None,
    Present,
    Unknown,
}

/// One child. A named template describes its caption, not its descendants.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: ItemId,
    pub template: Arc<str>,
    pub fields: Value,
    pub children: ChildHint,
    /// Membership in the immutable ranges echoed in the child request.
    pub selected: Option<bool>,
}

impl Item {
    pub fn new(id: ItemId, template: impl Into<Arc<str>>, fields: Value) -> Self {
        Self {
            id,
            template: template.into(),
            fields,
            children: ChildHint::None,
            selected: None,
        }
    }
}

/// Echo this request in the reply. Ranges count immediate children only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildrenRequest {
    pub id: u64,
    pub parent: Parent,
    pub generation: u64,
    pub range: Range<u64>,
    pub selection: Arc<[SelectionRange]>,
}

/// One authoritative page of a parent's current ordered child snapshot.
#[derive(Clone, Debug)]
pub struct ChildrenReply {
    pub request: ChildrenRequest,
    pub items: Vec<Item>,
    pub total: Option<u64>,
    pub reached_end: bool,
}

/// No source method may block or synchronously reenter Document APIs.
pub trait DataSource: 'static {
    /// Opt in only if old generations remain resolvable by stable item ID.
    fn supports_selection_snapshots(&self) -> bool {
        false
    }
    fn attach(&mut self, sink: DataSink);
    fn request_children(&mut self, request: ChildrenRequest);
    fn cancel(&mut self, _request: u64) {}
    fn detach(&mut self) {}
    /// Resolve a stable ID to its root-to-item path without scanning on the UI thread.
    fn locate(&mut self, _request: LocateRequest) -> Result<(), String> {
        Err("source does not implement stable-ID lookup".into())
    }
    /// Search source data, including children which have not been loaded.
    fn find(&mut self, _request: SearchRequest) -> Result<(), String> {
        Err("source does not implement search".into())
    }
    fn editable(&self, _field: &str) -> bool {
        false
    }
    fn edit(&mut self, _request: EditRequest) -> Result<(), String> {
        Err("source does not implement editing".into())
    }
}

/// Explicit geometry and retention budgets, independent of the source size.
#[derive(Clone, Debug)]
pub struct Options {
    pub page_size: u16,
    pub cache_pages: usize,
    pub cache_bytes: usize,
    pub estimated_height: f64,
    pub overscan: f64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            page_size: 128,
            cache_pages: 64,
            cache_bytes: MAX_BYTES,
            estimated_height: 24.0,
            overscan: 240.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    Closed,
    Full,
    TooLarge,
}

enum Message {
    Children(ChildrenReply),
    Invalidate(Parent),
    Replace(Parent, Vec<Item>),
    Error(u64, String),
    Located(LocatedReply),
    Edited(EditReply),
}
impl Message {
    fn control(&self) -> bool {
        matches!(self, Self::Edited(_) | Self::Error(..))
    }
}
struct Envelope {
    message: Message,
    bytes: usize,
}
#[derive(Default)]
struct Inbox {
    messages: VecDeque<Envelope>,
    // Completion/error traffic must progress even while editors defer topology.
    bytes: [usize; 2],
    counts: [usize; 2],
    notified: bool,
}

/// A binding-owned bounded mailbox. Clones are safe on worker threads.
#[derive(Clone)]
pub struct DataSink {
    inbox: Arc<Mutex<Inbox>>,
    alive: Arc<AtomicBool>,
    remote: DocumentRemote,
    diagnostics: rwg_diagnostics::Diagnostics,
    root: NodeId,
    binding: u64,
}

impl DataSink {
    fn wake(&self) {
        let (root, binding) = (self.root, self.binding);
        self.remote.post(move |doc| {
            if doc
                .inner
                .borrow()
                .trees
                .get(&root)
                .is_some_and(|s| s.binding == binding)
            {
                doc.request_paint(root);
            }
        });
    }
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.remote.is_alive()
    }
    pub fn children(&self, reply: ChildrenReply) -> Result<(), SendError> {
        if !self.is_alive() {
            return Err(SendError::Closed);
        }
        let bytes = if reply.request.selection.len() > 64 {
            MAX_BYTES + 1
        } else {
            items_bytes(&reply.items).saturating_add(reply.request.selection.len() * 64)
        };
        self.push(Message::Children(reply), bytes)
    }
    /// Mark one list stale. The UI refreshes visible expanded lists lazily.
    pub fn invalidate_children(&self, parent: Parent) -> Result<(), SendError> {
        self.push(Message::Invalidate(parent), 64)
    }
    /// Replace a small complete list without a preceding UI request.
    pub fn replace_children(&self, parent: Parent, items: Vec<Item>) -> Result<(), SendError> {
        if !self.is_alive() {
            return Err(SendError::Closed);
        }
        let bytes = items_bytes(&items);
        self.push(Message::Replace(parent, items), bytes)
    }
    pub fn error(&self, request: u64, message: impl Into<String>) -> Result<(), SendError> {
        let text = message.into();
        let bytes = text.len().saturating_add(64);
        self.push(Message::Error(request, text), bytes)
    }
    fn push(&self, message: Message, bytes: usize) -> Result<(), SendError> {
        let result = (|| {
            if !self.is_alive() {
                return Err(SendError::Closed);
            }
            if bytes > MAX_BYTES {
                return Err(SendError::TooLarge);
            }
            let wake = {
                let mut inbox = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
                if !self.is_alive() {
                    return Err(SendError::Closed);
                }
                if let Message::Invalidate(parent) = &message
                    && inbox
                        .messages
                        .iter()
                        .any(|m| matches!(&m.message,Message::Invalidate(p) if p==parent))
                {
                    return Ok(());
                }
                let class = usize::from(message.control());
                let limit = if class == 0 { MAX_MESSAGES } else { 16 };
                if inbox.counts[class] >= limit
                    || inbox.bytes[class].saturating_add(bytes) > MAX_BYTES
                {
                    return Err(SendError::Full);
                }
                inbox.bytes[class] += bytes;
                inbox.counts[class] += 1;
                inbox.messages.push_back(Envelope { message, bytes });
                !std::mem::replace(&mut inbox.notified, true)
            };
            if wake {
                self.wake();
            }
            Ok(())
        })();
        if let Err(e @ (SendError::Full | SendError::TooLarge)) = result {
            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                ident::ENGINE_TREE_SOURCE,
                format!("source message rejected: {e:?}"),
            ));
        }
        result
    }
    fn close(&self) {
        self.alive.store(false, Ordering::Release);
        let pending = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        drop(pending);
    }
}

fn value_bytes(value: &Value) -> usize {
    let mut bytes = 0usize;
    let mut nodes = 0usize;
    let mut pending = vec![(value, 0usize)];
    while let Some((value, depth)) = pending.pop() {
        nodes += 1;
        if depth > 32 || nodes > 262_144 {
            return MAX_BYTES + 1;
        }
        bytes = bytes.saturating_add(64);
        match value {
            Value::String(s) => bytes = bytes.saturating_add(s.len()),
            Value::Bytes(s) => bytes = bytes.saturating_add(s.len()),
            Value::Array(a) => {
                if bytes.saturating_add(a.len().saturating_mul(64)) > MAX_BYTES {
                    return MAX_BYTES + 1;
                }
                pending.extend(a.iter().map(|v| (v, depth + 1)));
            }
            Value::Map(m) => {
                if bytes.saturating_add(m.len().saturating_mul(128)) > MAX_BYTES {
                    return MAX_BYTES + 1;
                }
                pending.extend(m.iter().flat_map(|(k, v)| [(k, depth + 1), (v, depth + 1)]));
            }
            _ => {}
        }
        if bytes > MAX_BYTES {
            return bytes;
        }
    }
    bytes
}
fn items_bytes(items: &[Item]) -> usize {
    if items.len() > MAX_ITEMS {
        return MAX_BYTES + 1;
    }
    items.iter().fold(128usize, |bytes, item| {
        bytes
            .saturating_add(128 + item.template.len())
            .saturating_add(value_bytes(&item.fields))
    })
}

struct Page {
    items: Vec<Item>,
    touched: u64,
    bytes: usize,
    selection: Arc<[SelectionRange]>,
}
struct Skeleton {
    id: ItemId,
    children: ChildHint,
    #[cfg(feature = "a11y")]
    caption: String,
}
#[derive(Default)]
struct Branch {
    generation: u64,
    count: Option<u64>,
    pages: BTreeMap<u64, Page>,
    skeletons: BTreeMap<u64, Skeleton>,
    stale: bool,
    failed: bool,
    loaded_end: u64,
}

struct Mounted {
    node: NodeId,
    item: Item,
    parent: Parent,
    index: u64,
    depth: u32,
}
struct Template {
    recipe: crate::template::Recipe,
    ids: Vec<String>,
}

pub(crate) struct State {
    source: Box<dyn DataSource>,
    sink: DataSink,
    options: Options,
    templates: HashMap<Arc<str>, Template>,
    branches: HashMap<Parent, Branch>,
    generation_clock: u64,
    selection_snapshots: bool,
    pub(in crate::tree) ranges: Arc<[SelectionRange]>,
    pub(in crate::tree) excluded: HashSet<ItemId>,
    pending: HashMap<u64, ChildrenRequest>,
    expanded: HashSet<ItemId>,
    tracked: HashSet<ItemId>,
    mounted: HashMap<ItemId, Mounted>,
    gaps: Vec<NodeId>,
    next_request: u64,
    tick: u64,
    dirty: bool,
    projection: Vec<window::Segment>,
    measurements: HashMap<ItemId, f64>,
    logical_count: u64,
    logical_height: f64,
    anchor: Option<ScrollAnchor>,
    width: Option<u32>,
    navigation: Option<navigation::Navigation>,
    keys: VecDeque<navigation::KeyStroke>,
    draining_keys: bool,
    lookup: Option<(u64, Option<ItemId>)>,
    edits: HashMap<ItemId, edit::Session>,
    text_writes: HashMap<u64, EditRequest>,
    refocus: bool,
    window_limited: bool,
    #[cfg(feature = "a11y")]
    pub(crate) accessibility: RefCell<accessibility::State>,
}

#[derive(Clone, Copy)]
struct ScrollAnchor {
    item: ItemId,
    relative: f32,
    scroll: f64,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel_navigation();
        self.sink.close();
        for id in self.pending.keys() {
            self.source.cancel(*id);
        }
        for id in self.text_writes.keys() {
            self.source.cancel(*id);
        }
        self.source.detach();
    }
}

impl State {
    pub(super) fn last_sibling(&self, id: ItemId) -> Option<bool> {
        let (p, index, _) = self.metadata(id)?;
        let branch = self.branches.get(&p)?;
        if branch.stale {
            return None;
        }
        branch.count.map(|n| index + 1 >= n)
    }

    fn fail_request(&mut self, id: u64) {
        if let Some(request) = self.pending.remove(&id) {
            self.branch(request.parent).failed = true;
            self.source.cancel(id);
            if let Some(n) = self.navigation.take() {
                n.operation.set(NavigationStatus::Failed);
            }
        }
    }
    fn generation(&self, parent: Parent) -> u64 {
        self.branches
            .get(&parent)
            .map_or(self.generation_clock, |b| b.generation)
    }
    fn branch(&mut self, parent: Parent) -> &mut Branch {
        self.branches.entry(parent).or_insert_with(|| Branch {
            generation: self.generation_clock,
            ..Default::default()
        })
    }
    fn expand(&mut self, id: ItemId) -> Result<(), String> {
        if self.expanded.len() >= 4096 && !self.expanded.contains(&id) {
            return Err("expanded tree topology exceeds the 4096-item budget".into());
        }
        self.expanded.insert(id);
        self.dirty = true;
        Ok(())
    }
    fn invalidate(&mut self, parent: Parent) {
        self.cancel_navigation();
        self.text_writes.retain(|id, request| {
            if request.parent == parent {
                self.source.cancel(*id);
                false
            } else {
                true
            }
        });
        self.generation_clock = self.generation_clock.saturating_add(1);
        let generation = self.generation_clock;
        let branch = self.branch(parent);
        branch.generation = generation;
        branch.stale = true;
        branch.failed = false;
        self.cancel_children(parent);
        self.dirty = true;
    }
    fn cancel_children(&mut self, parent: Parent) {
        let ids: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, r)| r.parent == parent)
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.pending.remove(&id);
            self.source.cancel(id);
        }
    }
    fn request(&mut self, parent: Parent, start: u64) {
        if self.pending.len() >= 8 {
            return;
        }
        let size = self.options.page_size as u64;
        let selection = self.ranges.clone();
        let branch = self.branch(parent);
        if branch.failed {
            return;
        }
        let start = start / size * size;
        if branch.count.is_some_and(|n| start >= n) && !branch.stale {
            return;
        }
        if !branch.stale
            && branch
                .pages
                .get(&start)
                .is_some_and(|p| p.selection == selection)
        {
            return;
        }
        let generation = branch.generation;
        if self
            .pending
            .values()
            .any(|r| r.parent == parent && r.range.start == start)
        {
            return;
        }
        self.next_request = self.next_request.wrapping_add(1);
        let request = ChildrenRequest {
            id: self.next_request,
            parent,
            generation,
            range: start..start.saturating_add(size),
            selection: self.ranges.clone(),
        };
        self.pending.insert(request.id, request.clone());
        self.source.request_children(request);
    }
    fn receive_children(&mut self, reply: ChildrenReply) -> Result<(), String> {
        let id = reply.request.id;
        let result = self.apply(reply);
        if result.is_err() {
            self.fail_request(id);
        }
        result
    }
    fn apply(&mut self, reply: ChildrenReply) -> Result<(), String> {
        let Some(expected) = self.pending.get(&reply.request.id) else {
            return Ok(());
        };
        if expected != &reply.request {
            return Err("child reply does not match its request token".into());
        }
        let Some(branch) = self.branches.get(&expected.parent) else {
            return Ok(());
        };
        if branch.generation != reply.request.generation {
            return Ok(());
        }
        if reply.items.len() as u64 > reply.request.range.end - reply.request.range.start {
            return Err("child page exceeds requested range".into());
        }
        let end = reply
            .request
            .range
            .start
            .checked_add(reply.items.len() as u64)
            .ok_or("child page range overflow")?;
        if reply.total.is_some_and(|n| end > n)
            || reply.reached_end && reply.total.is_some_and(|n| n != end)
        {
            return Err("inconsistent child count/end metadata".into());
        }
        if reply.items.is_empty() && !reply.reached_end {
            return Err("empty nonterminal child page".into());
        }
        if !reply.reached_end
            && end
                < reply
                    .total
                    .unwrap_or(reply.request.range.end)
                    .min(reply.request.range.end)
        {
            return Err("nonterminal child page does not fill the requested range".into());
        }
        let mut seen = HashSet::new();
        let mut ancestors = HashSet::new();
        let mut parent = reply.request.parent;
        while let Parent::Item(id) = parent {
            if !ancestors.insert(id) || ancestors.len() >= 128 {
                return Err("child source contains a cycle or exceeds depth 128".into());
            }
            let Some((p, _, _)) = self.metadata(id) else {
                break;
            };
            parent = p;
        }
        for item in &reply.items {
            if !seen.insert(item.id) {
                return Err("duplicate stable ID in child page".into());
            }
            if !self.templates.contains_key(&item.template) {
                return Err(format!("unknown tree template {}", item.template));
            }
            if ancestors.contains(&item.id) {
                return Err("child page introduces a hierarchy cycle".into());
            }
        }
        if !branch.stale && branch.count.zip(reply.total).is_some_and(|(a, b)| a != b) {
            return Err("child count changed without invalidating the snapshot".into());
        }
        let mut retired = HashSet::new();
        // Validate against all retained pages before changing the current snapshot.
        for (&parent, b) in &self.branches {
            for (&index, item) in &b.skeletons {
                if parent == reply.request.parent
                    && (branch.stale || reply.request.range.contains(&index))
                {
                    continue;
                }
                if seen.contains(&item.id) {
                    if b.stale && parent != reply.request.parent {
                        retired.insert(parent);
                        continue;
                    }
                    return Err("stable ID appears at more than one child position".into());
                }
            }
            for (&start, page) in &b.pages {
                if parent == reply.request.parent
                    && (branch.stale || start == reply.request.range.start)
                {
                    continue;
                }
                if page.items.iter().any(|i| seen.contains(&i.id)) {
                    if b.stale && parent != reply.request.parent {
                        retired.insert(parent);
                        continue;
                    }
                    return Err("stable ID appears at more than one child position".into());
                }
            }
        }
        // A move may arrive at its new parent before the old parent's refresh.
        // Retire that stale payload rather than publishing duplicate positions.
        for parent in retired {
            if let Some(b) = self.branches.get_mut(&parent) {
                for id in b
                    .pages
                    .values()
                    .flat_map(|p| p.items.iter().map(|i| i.id))
                    .chain(b.skeletons.values().map(|s| s.id))
                {
                    if !seen.contains(&id) {
                        self.measurements.remove(&id);
                    }
                }
                b.pages.clear();
                b.skeletons.clear();
            }
        }
        let branch = self.branches.get_mut(&reply.request.parent).unwrap();
        if branch.stale {
            for id in branch
                .pages
                .values()
                .flat_map(|p| p.items.iter().map(|i| i.id))
                .chain(branch.skeletons.values().map(|s| s.id))
            {
                if !seen.contains(&id) {
                    self.measurements.remove(&id);
                }
            }
            branch.pages.clear();
            branch.skeletons.clear();
            branch.count = None;
            branch.stale = false;
            branch.loaded_end = 0;
        }
        if reply.reached_end {
            branch.count = Some(end);
        } else if reply.total.is_some() {
            branch.count = reply.total;
        }
        let bytes = items_bytes(&reply.items);
        branch.loaded_end = branch.loaded_end.max(end);
        for item in &reply.items {
            if item.children == ChildHint::None {
                self.expanded.remove(&item.id);
            }
        }
        branch
            .skeletons
            .retain(|&index, _| index < reply.request.range.start || index >= end);
        branch.pages.insert(
            reply.request.range.start,
            Page {
                items: reply.items,
                touched: self.tick,
                bytes,
                selection: reply.request.selection,
            },
        );
        self.pending.remove(&reply.request.id);
        self.dirty = true;
        Ok(())
    }
}

impl Document {
    /// Bind an async source to a template-only ul[type=tree].
    pub fn bind_tree(
        &mut self,
        node: NodeId,
        source: impl DataSource,
    ) -> Result<TreeHandle, String> {
        self.bind_tree_with_options(node, source, Options::default())
    }
    pub fn bind_tree_with_options(
        &mut self,
        node: NodeId,
        source: impl DataSource,
        options: Options,
    ) -> Result<TreeHandle, String> {
        let result = (|| {
            let d = self.inner.borrow();
            if !d.dom.is_tree_root(node) {
                return Err("source requires ul[type=tree]".into());
            }
            if options.page_size == 0
                || options.page_size as usize > MAX_ITEMS
                || options.cache_pages == 0
                || options.cache_pages > 1024
                || options.cache_bytes == 0
                || options.cache_bytes > MAX_BYTES * 16
                || !options.estimated_height.is_finite()
                || options.estimated_height <= 0.0
                || !options.overscan.is_finite()
                || options.overscan < 0.0
            {
                return Err("invalid virtual tree geometry/cache options".into());
            }
            if d.composition_origin.is_some_and(|n| {
                std::iter::once(n)
                    .chain(d.dom.ancestors(n))
                    .any(|p| p == node)
            }) {
                return Err("finish native composition before rebinding a tree".into());
            }
            if d.trees
                .get(&node)
                .and_then(|t| t.source.as_ref())
                .is_some_and(|s| !s.edits.is_empty())
            {
                return Err("finish or cancel tree edits before rebinding".into());
            }
            let mut templates = HashMap::new();
            for template in d
                .dom
                .child_elements(node)
                .filter(|&n| is(&d.dom, n, ident::TEMPLATE))
            {
                let id = d
                    .dom
                    .get_attribute(template, ident::ID)
                    .filter(|s| !s.is_empty())
                    .ok_or("tree templates require a nonempty id")?;
                let fragment = d
                    .dom
                    .template_content(template)
                    .ok_or("tree template has no inert content")?;
                let children: Vec<_> = d.dom.child_elements(fragment).collect();
                if children.len() != 1 || !is(&d.dom, children[0], ident::LI) {
                    return Err("a tree template must contain exactly one li".into());
                }
                for n in std::iter::once(children[0]).chain(d.dom.descendants_iter(children[0])) {
                    if d.dom.node(n).as_element().is_some_and(|e| {
                        matches!(
                            &*e.name,
                            ident::UL | ident::LI | ident::SCRIPT | ident::STYLE | ident::TEMPLATE
                        ) && n != children[0]
                    }) {
                        return Err("tree caption templates cannot contain child lists or executable/inert templates".into());
                    }
                }
                let mut ids = HashSet::new();
                for n in std::iter::once(children[0]).chain(d.dom.descendants_iter(children[0])) {
                    if let Some(id) = d.dom.get_attribute(n, ident::ID)
                        && (id.is_empty()
                            || id.bytes().any(|b| b.is_ascii_whitespace())
                            || !ids.insert(id.to_string()))
                    {
                        return Err("template IDs must be unique nonempty local names".into());
                    }
                }
                let template = Template {
                    recipe: crate::template::Recipe::compile(&d.dom, children[0])?,
                    ids: ids.into_iter().collect(),
                };
                if templates.insert(Arc::from(id), template).is_some() {
                    return Err("duplicate tree template id".into());
                }
            }
            if templates.is_empty() {
                return Err("virtual tree requires at least one named li template".into());
            }
            if d.dom.child_elements(node).any(|n| {
                is(&d.dom, n, ident::LI) && d.dom.get_attribute(n, ident::TREE_SOURCE_ID).is_none()
            }) {
                return Err(
                    "a source cannot replace authored tree items; use a template-only root".into(),
                );
            }
            Ok(templates)
        })();
        let templates = diagnosed(self, result)?;
        self.detach_tree_source(node)?;
        let mut tree = super::State::default();
        let sink = DataSink {
            inbox: Arc::new(Mutex::new(Inbox::default())),
            alive: Arc::new(AtomicBool::new(true)),
            remote: self.remote(),
            diagnostics: self.inner.borrow().diagnostics.clone(),
            root: node,
            binding: tree.binding,
        };
        let selection_snapshots = source.supports_selection_snapshots();
        let mut state = State {
            source: Box::new(source),
            sink: sink.clone(),
            options,
            templates,
            selection_snapshots,
            ranges: Arc::from([]),
            excluded: HashSet::new(),
            branches: HashMap::new(),
            generation_clock: 0,
            pending: HashMap::new(),
            expanded: HashSet::new(),
            tracked: HashSet::new(),
            mounted: HashMap::new(),
            gaps: Vec::new(),
            next_request: 0,
            tick: 0,
            dirty: true,
            projection: Vec::new(),
            measurements: HashMap::new(),
            logical_count: 0,
            logical_height: 0.0,
            anchor: None,
            width: None,
            navigation: None,
            keys: VecDeque::new(),
            draining_keys: false,
            lookup: None,
            edits: HashMap::new(),
            text_writes: HashMap::new(),
            refocus: false,
            window_limited: false,
            #[cfg(feature = "a11y")]
            accessibility: Default::default(),
        };
        state.branches.insert(Parent::Root, Branch::default());
        let handle = TreeHandle {
            node,
            binding: tree.binding,
        };
        tree.source = Some(Box::new(state));
        self.inner.borrow_mut().trees.insert(node, tree);
        // No document borrow is held while a source callback runs.
        let mut state = self
            .inner
            .borrow_mut()
            .trees
            .get_mut(&node)
            .unwrap()
            .source
            .take()
            .unwrap();
        state.source.attach(sink);
        state.request(Parent::Root, 0);
        self.inner.borrow_mut().trees.get_mut(&node).unwrap().source = Some(state);
        self.request_paint(node);
        Ok(handle)
    }

    /// Detach only the source. Templates and the authored root remain.
    pub fn detach_tree_source(&mut self, node: NodeId) -> Result<(), String> {
        let mut d = self.inner.borrow_mut();
        if d.trees
            .get(&node)
            .and_then(|t| t.source.as_ref())
            .is_some_and(|s| !s.edits.is_empty())
        {
            drop(d);
            return diagnosed(
                self,
                Err("finish or cancel tree edits before detaching".into()),
            );
        }
        if d.composition_origin.is_some_and(|n| {
            std::iter::once(n)
                .chain(d.dom.ancestors(n))
                .any(|p| p == node)
        }) {
            drop(d);
            return diagnosed(
                self,
                Err("finish native composition before detaching a tree".into()),
            );
        }
        let state = d.trees.get_mut(&node).and_then(|t| t.source.take());
        if let Some(state) = &state {
            for row in state.mounted.values() {
                d.el_remove_node(row.node);
            }
            for &gap in &state.gaps {
                d.el_remove_node(gap);
            }
            if let Some(tree) = d.trees.get_mut(&node) {
                tree.rows.clear();
                tree.selected.clear();
                tree.active = None;
                tree.binding = NEXT_BINDING.fetch_add(1, Ordering::Relaxed);
            }
        }
        drop(d);
        drop(state);
        Ok(())
    }

    pub(crate) fn poll_native_trees(&mut self, drain: bool) {
        let roots: Vec<_> = self
            .inner
            .borrow()
            .trees
            .iter()
            .filter(|(_, t)| t.source.is_some())
            .map(|(&n, _)| n)
            .collect();
        for root in roots {
            let Some(mut state) = self
                .inner
                .borrow_mut()
                .trees
                .get_mut(&root)
                .and_then(|t| t.source.take())
            else {
                continue;
            };
            state.tick = state.tick.wrapping_add(1);
            if drain {
                let blocked = !state.edits.is_empty()
                    || self
                        .inner
                        .borrow()
                        .composition_origin
                        .is_some_and(|n| self.inner.borrow().dom.tree_root(n) == Some(root));
                let messages = {
                    let mut inbox = state.sink.inbox.lock().unwrap_or_else(|e| e.into_inner());
                    let mut messages = VecDeque::new();
                    let mut deferred = VecDeque::new();
                    while let Some(envelope) = inbox.messages.pop_front() {
                        if blocked && !envelope.message.control() {
                            deferred.push_back(envelope);
                        } else {
                            messages.push_back(envelope.message);
                        }
                    }
                    inbox.messages = deferred;
                    inbox.bytes = [inbox.messages.iter().map(|m| m.bytes).sum(), 0];
                    inbox.counts = [inbox.messages.len(), 0];
                    inbox.notified = false;
                    messages
                };
                if !messages.is_empty() {
                    state.capture_anchor(&self.inner.borrow(), root);
                }
                for message in messages {
                    let result = match message {
                        Message::Children(reply) => state.receive_children(reply),
                        Message::Invalidate(parent) => {
                            state.invalidate(parent);
                            Ok(())
                        }
                        Message::Replace(parent, items) => {
                            state.invalidate(parent);
                            state.next_request = state.next_request.wrapping_add(1);
                            let request = ChildrenRequest {
                                id: state.next_request,
                                parent,
                                generation: state.branches[&parent].generation,
                                range: 0..items.len() as u64,
                                selection: Arc::from([]),
                            };
                            state.pending.insert(request.id, request.clone());
                            state.receive_children(ChildrenReply {
                                request,
                                items,
                                total: None,
                                reached_end: true,
                            })
                        }
                        Message::Error(id, message) => {
                            let edit = state
                                .edits
                                .iter()
                                .find(|(_, s)| s.request == Some(id))
                                .map(|(&item, s)| (item, s.generation))
                                .or_else(|| {
                                    state.text_writes.get(&id).map(|r| (r.item, r.generation))
                                });
                            if let Some((item, generation)) = edit {
                                state.edited(
                                    &mut self.inner.borrow_mut(),
                                    EditReply {
                                        id,
                                        item,
                                        generation,
                                        outcome: EditOutcome::Rejected(message),
                                    },
                                )
                            } else if state.lookup.is_some_and(|(request, _)| request == id) {
                                state.lookup = None;
                                if let Some(n) = state.navigation.take() {
                                    n.operation.set(NavigationStatus::Failed);
                                }
                                Err(message)
                            } else if let Some(request) = state.pending.remove(&id) {
                                state.branch(request.parent).failed = true;
                                if let Some(n) = state.navigation.take() {
                                    n.operation.set(NavigationStatus::Failed);
                                }
                                Err(message)
                            } else if id == 0 {
                                Err(message)
                            } else {
                                Ok(())
                            }
                        }
                        Message::Located(reply) => {
                            let result = state.located(reply);
                            if result.is_err()
                                && let Some(n) = state.navigation.take()
                            {
                                n.operation.set(NavigationStatus::Failed);
                            }
                            result
                        }
                        Message::Edited(reply) => state.edited(&mut self.inner.borrow_mut(), reply),
                    };
                    if let Err(message) = result {
                        error(&self.inner.borrow(), message);
                    }
                }
            }
            if state.dirty
                && let Some(tree) = self.inner.borrow_mut().trees.get_mut(&root)
            {
                tree.epoch = tree.epoch.wrapping_add(1);
            }
            state.tracked.clear();
            if let Some(tree) = self.inner.borrow().trees.get(&root) {
                state
                    .tracked
                    .extend(
                        tree.active
                            .iter()
                            .chain(tree.anchor.iter())
                            .filter_map(|k| match k {
                                Key::Source(id) => Some(*id),
                                _ => None,
                            }),
                    );
            }
            state.update_window(self, root);
            let unblocked = state.edits.is_empty()
                && self
                    .inner
                    .borrow()
                    .composition_origin
                    .is_none_or(|n| self.inner.borrow().dom.tree_root(n) != Some(root));
            if unblocked {
                let wake = {
                    let mut inbox = state.sink.inbox.lock().unwrap_or_else(|e| e.into_inner());
                    !inbox.messages.is_empty() && !std::mem::replace(&mut inbox.notified, true)
                };
                if wake {
                    state.sink.wake();
                }
            }
            let refocus = std::mem::take(&mut state.refocus);
            let queued =
                !state.keys.is_empty() && state.navigation.is_none() && !state.draining_keys;
            if let Some(tree) = self.inner.borrow_mut().trees.get_mut(&root) {
                tree.source = Some(state);
            }
            if refocus {
                self.set_focus(Some(root), true);
                self.dispatch_event(Event::new(EventKind::Change, root).not_cancelable());
            }
            if queued {
                self.drain_tree_keys(root);
            }
        }
    }
}

impl TreeHandle {
    /// Refresh one cached list, preserving unrelated branches and selection.
    pub fn invalidate_children(self, doc: &mut Document, parent: Parent) -> Result<(), String> {
        let result = (|| {
            self.validate(doc)?;
            let d = doc.inner.borrow();
            let source = d.trees[&self.node]
                .source
                .as_ref()
                .ok_or("tree has no data source")?;
            source
                .sink
                .invalidate_children(parent)
                .map_err(|e| format!("cannot queue tree invalidation: {e:?}"))
        })();
        diagnosed(doc, result)
    }
}

pub(super) fn refresh_rows(d: &mut DocInner, root: NodeId) -> bool {
    let Some(tree) = d.trees.get(&root) else {
        return false;
    };
    let Some(source) = tree.source.as_ref() else {
        return false;
    };
    let rows: Vec<_> = source
        .mounted
        .values()
        .map(|m| {
            let parent = match m.parent {
                Parent::Root => None,
                Parent::Item(id) => source.mounted.get(&id).map(|m| m.node),
            };
            Row {
                node: m.node,
                key: Key::Source(m.item.id),
                parent,
                shown: true,
                expanded: source.expanded.contains(&m.item.id),
                caption: caption(d, m.node),
            }
        })
        .collect();
    let mut rows = rows;
    rows.sort_by_key(|r| {
        d.dom
            .get_attribute(r.node, ident::TREE_POSITION)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    });
    #[cfg(feature = "a11y")]
    attr(
        d,
        root,
        ident::ARIA_MULTISELECTABLE,
        if d.dom.get_attribute(root, ident::SELECTION) == Some(ident::MULTIPLE) {
            ident::TRUE
        } else {
            ident::FALSE
        },
    );
    let tree = d.trees.get_mut(&root).unwrap();
    tree.rows = rows;
    if tree.active.is_none() {
        tree.active = tree.rows.first().map(|r| r.key.clone());
    }
    for row in tree.rows.clone() {
        attr(
            d,
            row.node,
            ident::ARIA_SELECTED,
            if d.trees[&root].is_selected(&row.key) {
                ident::TRUE
            } else {
                ident::FALSE
            },
        );
        let current = d.trees[&root].active.as_ref() == Some(&row.key);
        d.el_set_state(row.node, rwg_dom::StateKind::Current, current);
        #[cfg(feature = "a11y")]
        if current {
            let id = d
                .dom
                .get_attribute(row.node, ident::ID)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "rwg-tree-{}-item-{}",
                        d.trees[&root].binding,
                        rwg_dom::node_key(row.node)
                    )
                });
            attr(d, row.node, ident::ID, &id);
            attr(d, root, ident::ARIA_ACTIVEDESCENDANT, &id);
        }
    }
    true
}
