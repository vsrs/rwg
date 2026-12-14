//! Stable-ID paths and navigation through unloaded sibling ranges.

use super::*;
use rwg_value::names::ident;
use std::cell::RefCell;
use std::rc::Rc;

/// A path element: its parent is the preceding element, or Root for the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub id: ItemId,
    pub index: u64,
}
#[derive(Clone, Debug)]
pub struct LocateRequest {
    pub id: u64,
    pub item: ItemId,
}
#[derive(Clone, Debug)]
pub struct SearchRequest {
    pub id: u64,
    pub text: String,
    pub from: Option<ItemId>,
    pub backwards: bool,
}
#[derive(Clone, Debug)]
pub struct LocatedReply {
    pub id: u64,
    pub path: Option<Vec<Location>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationStatus {
    Pending,
    Found(ItemId),
    NotFound,
    Canceled,
    Failed,
}
/// Completion can be observed without pumping or borrowing a source.
#[derive(Clone, Debug)]
pub struct NavigationOperation(Rc<RefCell<NavigationStatus>>);
impl NavigationOperation {
    pub fn status(&self) -> NavigationStatus {
        *self.0.borrow()
    }
    pub(super) fn new() -> Self {
        Self(Rc::new(RefCell::new(NavigationStatus::Pending)))
    }
    pub(super) fn set(&self, value: NavigationStatus) {
        *self.0.borrow_mut() = value;
    }
}
pub(super) struct Navigation {
    pub path: Vec<Location>,
    pub position: Option<u64>,
    pub expected: Option<ItemId>,
    pub operation: NavigationOperation,
    pub focus: bool,
    pub modifiers: Option<Modifiers>,
    pub key_after_reveal: Option<(Option<NamedKey>, Option<char>, Modifiers)>,
    pub keyboard: bool,
}
#[derive(Clone, Copy)]
pub(super) struct KeyStroke {
    pub named: Option<NamedKey>,
    pub text: Option<char>,
    pub mods: Modifiers,
}

impl DataSink {
    pub fn located(&self, reply: LocatedReply) -> Result<(), SendError> {
        let bytes = reply.path.as_ref().map_or(64, |p| {
            if p.len() > 128 {
                MAX_BYTES + 1
            } else {
                64 + p.len() * 32
            }
        });
        self.push(Message::Located(reply), bytes)
    }
}

impl State {
    pub(in crate::tree) fn cancel_navigation(&mut self) {
        if self.navigation.is_some() || self.lookup.is_some() {
            self.keys.clear();
        }
        if let Some((id, _)) = self.lookup.take() {
            self.source.cancel(id);
        }
        if let Some(navigation) = self.navigation.take() {
            navigation.operation.set(NavigationStatus::Canceled);
        }
    }
    pub(super) fn cached_path(&self, id: ItemId) -> Option<Vec<Location>> {
        let mut path = Vec::new();
        let mut at = id;
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(at) || path.len() >= 128 {
                return None;
            }
            let (parent, index, _) = self.metadata(at)?;
            if self.branches.get(&parent).is_some_and(|b| b.stale) {
                return None;
            }
            path.push(Location { id: at, index });
            match parent {
                Parent::Root => break,
                Parent::Item(id) => at = id,
            }
        }
        path.reverse();
        Some(path)
    }
    pub(super) fn follow_path(&mut self, path: Vec<Location>) -> Result<(), String> {
        if path.is_empty() {
            return Err("a located path cannot be empty".into());
        }
        if path.len() > 128 {
            return Err("located path exceeds the supported depth".into());
        }
        let mut ids = HashSet::new();
        for location in &path {
            if !ids.insert(location.id) {
                return Err("located path contains a cycle".into());
            }
        }
        if let Some(navigation) = self.navigation.as_mut() {
            navigation.expected = Some(path.last().unwrap().id);
        }
        if let Some(navigation) = self.navigation.as_mut() {
            navigation.path = path.clone();
        }
        let mut parent = Parent::Root;
        for (location, index) in path.iter().zip(0..) {
            self.request(parent, location.index);
            if index + 1 < path.len() {
                self.expand(location.id)?;
            }
            parent = Parent::Item(location.id);
        }
        self.dirty = true;
        Ok(())
    }
    pub(super) fn located(&mut self, reply: LocatedReply) -> Result<(), String> {
        let Some((id, expected)) = self.lookup else {
            return Ok(());
        };
        if id != reply.id {
            return Ok(());
        }
        self.lookup = None;
        let Some(path) = reply.path else {
            if let Some(n) = self.navigation.take() {
                n.operation.set(NavigationStatus::NotFound);
            }
            return Ok(());
        };
        if expected.is_some_and(|id| path.last().is_none_or(|p| p.id != id)) {
            return Err("located path returned a different stable ID".into());
        }
        self.follow_path(path)
    }
    fn navigate_position(
        &mut self,
        position: u64,
        focus: bool,
        modifiers: Option<Modifiers>,
    ) -> NavigationOperation {
        self.cancel_navigation();
        self.anchor = None;
        let operation = NavigationOperation::new();
        self.navigation = Some(Navigation {
            path: Vec::new(),
            position: Some(position.min(self.logical_count.saturating_sub(1))),
            expected: None,
            operation: operation.clone(),
            focus,
            modifiers,
            key_after_reveal: None,
            keyboard: true,
        });
        operation
    }
    pub(super) fn position_y(&self, position: u64) -> f64 {
        let mut y = 0.0;
        for segment in &self.projection {
            let count = match segment.kind {
                window::Kind::Item { .. } => 1,
                window::Kind::Gap { count, .. } => count,
            };
            if position < segment.position.saturating_add(count) {
                return y + self.segment_height(segment) * (position - segment.position) as f64
                    / count as f64;
            }
            y += self.segment_height(segment);
        }
        y
    }
}

impl TreeHandle {
    /// Logical active identity, independent of DOM realization and scrolling.
    pub fn active_id(self, doc: &Document) -> Result<Option<ItemId>, String> {
        diagnosed(doc, self.validate(doc))?;
        let d = doc.inner.borrow();
        let tree = &d.trees[&self.node];
        diagnosed(
            doc,
            tree.source
                .as_ref()
                .ok_or_else(|| "tree has no data source".into()),
        )?;
        Ok(tree.active.as_ref().and_then(|k| match k {
            Key::Source(id) => Some(*id),
            _ => None,
        }))
    }
    /// Reveal a stable ID. A source may provide its path when it is not cached.
    pub fn reveal(self, doc: &mut Document, id: ItemId) -> Result<NavigationOperation, String> {
        self.start_lookup(doc, Some(id), None)
    }
    /// Search the complete source, returning an asynchronous navigation operation.
    pub fn find(
        self,
        doc: &mut Document,
        text: impl Into<String>,
        backwards: bool,
    ) -> Result<NavigationOperation, String> {
        self.start_lookup(doc, None, Some((text.into(), backwards)))
    }
    fn start_lookup(
        self,
        doc: &mut Document,
        id: Option<ItemId>,
        search: Option<(String, bool)>,
    ) -> Result<NavigationOperation, String> {
        diagnosed(doc, self.validate(doc))?;
        let source = doc
            .inner
            .borrow_mut()
            .trees
            .get_mut(&self.node)
            .unwrap()
            .source
            .take();
        let mut source = diagnosed(doc, source.ok_or_else(|| "tree has no data source".into()))?;
        source.cancel_navigation();
        source.anchor = None;
        let operation = NavigationOperation::new();
        source.navigation = Some(Navigation {
            path: Vec::new(),
            position: None,
            expected: id,
            operation: operation.clone(),
            focus: false,
            modifiers: None,
            key_after_reveal: None,
            keyboard: false,
        });
        let result = if let Some(path) = id.and_then(|id| source.cached_path(id)) {
            source.follow_path(path)
        } else {
            source.next_request = source.next_request.wrapping_add(1);
            let request_id = source.next_request;
            source.lookup = Some((request_id, id));
            if let Some(id) = id {
                source.source.locate(LocateRequest {
                    id: request_id,
                    item: id,
                })
            } else {
                let (text, backwards) = search.unwrap();
                let from = doc.inner.borrow().trees[&self.node]
                    .active
                    .as_ref()
                    .and_then(|k| match k {
                        Key::Source(id) => Some(*id),
                        _ => None,
                    });
                source.source.find(SearchRequest {
                    id: request_id,
                    text,
                    from,
                    backwards,
                })
            }
        };
        if result.is_err() {
            source.lookup = None;
            if let Some(n) = source.navigation.take() {
                n.operation.set(NavigationStatus::Failed);
            }
        }
        doc.inner
            .borrow_mut()
            .trees
            .get_mut(&self.node)
            .unwrap()
            .source = Some(source);
        diagnosed(doc, result)?;
        doc.request_paint(self.node);
        Ok(operation)
    }
}

impl Document {
    pub(crate) fn drain_tree_keys(&mut self, root: NodeId) {
        let binding = {
            let mut d = self.inner.borrow_mut();
            let Some(tree) = d.trees.get_mut(&root) else {
                return;
            };
            let Some(source) = tree.source.as_mut() else {
                return;
            };
            if source.draining_keys {
                return;
            }
            source.draining_keys = true;
            tree.binding
        };
        for _ in 0..64 {
            let focused = self.focused() == Some(root);
            let key = {
                let mut d = self.inner.borrow_mut();
                let Some(tree) = d.trees.get_mut(&root).filter(|t| t.binding == binding) else {
                    break;
                };
                let Some(source) = tree.source.as_mut() else {
                    break;
                };
                if !focused {
                    source.keys.clear();
                    break;
                }
                if source.navigation.is_some() {
                    break;
                }
                source.keys.pop_front()
            };
            let Some(key) = key else {
                break;
            };
            self.tree_key(root, key.named, key.text, key.mods);
        }
        if let Some(tree) = self
            .inner
            .borrow_mut()
            .trees
            .get_mut(&root)
            .filter(|t| t.binding == binding)
            && let Some(source) = tree.source.as_mut()
        {
            source.draining_keys = false;
        }
    }
}

pub(in crate::tree) fn virtual_key(
    doc: &mut Document,
    root: NodeId,
    named: Option<NamedKey>,
    text: Option<char>,
    mods: Modifiers,
) -> bool {
    let d = doc.inner.borrow();
    let Some(tree) = d.trees.get(&root).filter(|t| t.source.is_some()) else {
        return false;
    };
    let source = tree.source.as_ref().unwrap();
    let active = tree.active.as_ref().and_then(|k| match k {
        Key::Source(id) => Some(*id),
        _ => None,
    });
    let position = active.and_then(|id| {
        source
            .projection
            .iter()
            .find(|s| matches!(s.kind,window::Kind::Item{id:item,..}if item==id))
            .map(|s| s.position)
    });
    let handle = TreeHandle {
        node: root,
        binding: tree.binding,
    };
    if source.navigation.is_some() {
        drop(d);
        let mut d = doc.inner.borrow_mut();
        if let Some(source) = d.trees.get_mut(&root).and_then(|t| t.source.as_mut()) {
            if source.keys.len() < 64 {
                source.keys.push_back(KeyStroke { named, text, mods });
            } else {
                error(&d, "pending tree keyboard queue exceeds 64 events");
            }
        }
        return true;
    }
    let active_key = matches!(
        named,
        Some(
            NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::PageUp
                | NamedKey::PageDown
                | NamedKey::Enter
                | NamedKey::F2
        )
    ) || text == Some(' ');
    if let Some(id) = active
        && active_key
        && (position.is_none()
            || (matches!(named, Some(NamedKey::Enter | NamedKey::F2)) || text == Some(' '))
                && !source.mounted.contains_key(&id))
    {
        drop(d);
        if handle.reveal(doc, id).is_ok()
            && let Some(n) = doc
                .inner
                .borrow_mut()
                .trees
                .get_mut(&root)
                .and_then(|t| t.source.as_mut())
                .and_then(|s| s.navigation.as_mut())
        {
            n.key_after_reveal = Some((named, text, mods));
            n.keyboard = true;
        }
        return true;
    }
    if named == Some(NamedKey::F2) {
        let field = active
            .and_then(|id| source.mounted.get(&id).map(|row| (id, row.node)))
            .and_then(|(id, node)| {
                std::iter::once(node)
                    .chain(d.dom.descendants_iter(node))
                    .find(|&n| d.dom.get_attribute(n, ident::EDITABLE).is_some())
                    .and_then(|n| d.dom.get_attribute(n, ident::FIELD))
                    .map(|field| (id, Arc::<str>::from(field)))
            });
        drop(d);
        if let Some((id, field)) = field {
            let _ = handle.begin_edit(doc, id, field);
        }
        return true;
    }
    if let Some(ch) = text.filter(|c| !c.is_control() && *c != ' ' && !mods.ctrl && !mods.meta) {
        let now = d.animations.now;
        let mut typed = if now - tree.typed_at > 1000.0 {
            String::new()
        } else {
            tree.typed.clone()
        };
        typed.extend(ch.to_lowercase());
        drop(d);
        if let Some(tree) = doc.inner.borrow_mut().trees.get_mut(&root) {
            tree.typed = typed.clone();
            tree.typed_at = now;
        }
        if handle.find(doc, typed, false).is_ok()
            && let Some(n) = doc
                .inner
                .borrow_mut()
                .trees
                .get_mut(&root)
                .and_then(|t| t.source.as_mut())
                .and_then(|s| s.navigation.as_mut())
        {
            n.focus = true;
            n.keyboard = true;
            n.modifiers = Some(Modifiers::default());
        }
        return true;
    }
    let rtl = d
        .styles
        .get(&root)
        .is_some_and(|s| s.direction == rwg_css::properties::Direction::Rtl);
    let page =
        (window::viewport(&d, root).1.h as f64 / source.options.estimated_height).max(1.0) as u64;
    let count = source.logical_count;
    let mut target = match named {
        Some(NamedKey::Home) => Some(0),
        Some(NamedKey::End) => Some(count.saturating_sub(1)),
        Some(NamedKey::ArrowUp) => Some(position.unwrap_or(0).saturating_sub(1)),
        Some(NamedKey::ArrowDown) => Some(position.unwrap_or(0).saturating_add(1)),
        Some(NamedKey::PageUp) => Some(position.unwrap_or(0).saturating_sub(page)),
        Some(NamedKey::PageDown) => Some(position.unwrap_or(0).saturating_add(page)),
        _ => None,
    };
    if let Some(n) = named {
        let expand = if rtl {
            NamedKey::ArrowLeft
        } else {
            NamedKey::ArrowRight
        };
        let collapse = if rtl {
            NamedKey::ArrowRight
        } else {
            NamedKey::ArrowLeft
        };
        if let Some(id) = active
            && let Some((parent, _, hint)) = source.metadata(id)
        {
            if n == expand {
                if hint != ChildHint::None && !source.expanded.contains(&id) {
                    drop(d);
                    let _ = handle.set_item_expanded(doc, id, true);
                    return true;
                }
                if source.expanded.contains(&id) {
                    if source
                        .branches
                        .get(&Parent::Item(id))
                        .is_some_and(|b| b.count == Some(0))
                    {
                        return true;
                    }
                    target = position.map(|p| p.saturating_add(1));
                } else {
                    return true;
                }
            } else if n == collapse {
                if source.expanded.contains(&id) {
                    drop(d);
                    let _ = handle.set_item_expanded(doc, id, false);
                    return true;
                }
                if let Parent::Item(parent) = parent {
                    drop(d);
                    if let Ok(_operation) = handle.reveal(doc, parent)
                        && let Some(n) = doc
                            .inner
                            .borrow_mut()
                            .trees
                            .get_mut(&root)
                            .and_then(|t| t.source.as_mut())
                            .and_then(|s| s.navigation.as_mut())
                    {
                        n.focus = true;
                        n.keyboard = true;
                        n.modifiers = Some(mods);
                    }
                    return true;
                } else {
                    return true;
                }
            }
        }
    }
    let Some(position) = target else { return false };
    drop(d);
    if let Some(source) = doc
        .inner
        .borrow_mut()
        .trees
        .get_mut(&root)
        .and_then(|t| t.source.as_mut())
    {
        source.navigate_position(position, true, Some(mods));
    }
    let _ = text;
    doc.request_paint(root);
    true
}
