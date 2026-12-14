//! Real caption editors own drafts, undo, focus and native IME composition.

use super::*;
use rwg_value::names::ident;

#[derive(Clone, Debug)]
pub struct EditRequest {
    pub id: u64,
    pub item: ItemId,
    pub parent: Parent,
    pub generation: u64,
    pub field: Arc<str>,
    pub original: Value,
    pub value: Value,
}
#[derive(Clone, Debug)]
pub enum EditOutcome {
    Accepted(Value),
    Rejected(String),
}
#[derive(Clone, Debug)]
pub struct EditReply {
    pub id: u64,
    pub item: ItemId,
    pub generation: u64,
    pub outcome: EditOutcome,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditStatus {
    Draft,
    Composing,
    Pending,
    Rejected,
}

pub(super) struct Session {
    pub editor: NodeId,
    pub target: NodeId,
    parked: NodeId,
    field: Arc<str>,
    original: Value,
    parent: Parent,
    pub(super) generation: u64,
    pub request: Option<u64>,
    pub status: EditStatus,
}

fn field_value<'a>(fields: &'a Value, field: &str) -> &'a Value {
    if field == "." {
        fields
    } else {
        fields
            .get(field)
            .or_else(|| field.parse::<usize>().ok().and_then(|i| fields.at(i)))
            .unwrap_or(&Value::Null)
    }
}
fn set_field_value(fields: &mut Value, field: &str, value: Value) {
    if field == "." {
        *fields = value;
        return;
    }
    match fields {
        Value::Map(map) => {
            if let Some((_, old)) = map.iter_mut().find(|(k, _)| k.as_str() == Some(field)) {
                *old = value;
            } else {
                map.push((Value::string(field), value));
            }
        }
        Value::Array(array) => {
            if let Ok(index) = field.parse::<usize>()
                && let Some(old) = array.get_mut(index)
            {
                *old = value;
            }
        }
        _ => {}
    }
}

impl DataSink {
    pub fn edited(&self, reply: EditReply) -> Result<(), SendError> {
        let bytes = match &reply.outcome {
            EditOutcome::Accepted(v) => value_bytes(v),
            EditOutcome::Rejected(s) => 128 + s.len(),
        };
        self.push(Message::Edited(reply), bytes)
    }
}

impl State {
    pub(super) fn restore_editor(&mut self, d: &mut DocInner, id: ItemId) {
        let Some(session) = self.edits.remove(&id) else {
            return;
        };
        if d.dom.get(session.target).is_some() {
            let original: Vec<_> = d.dom.children(session.parked).collect();
            for child in original {
                d.el_insert_before(session.target, child, Some(session.parked));
            }
            d.el_set_state(session.target, rwg_dom::StateKind::TreeEditing, false);
        }
        d.el_remove_node(session.editor);
        d.el_remove_node(session.parked);
        if let Some(m) = self.mounted.get(&id) {
            window::bind(d, m.node, &m.item.fields);
        }
        self.dirty = true;
        self.refocus = true;
    }
    pub(super) fn edited(&mut self, d: &mut DocInner, reply: EditReply) -> Result<(), String> {
        if let Some(request) = self.text_writes.get(&reply.id) {
            if request.item != reply.item
                || request.generation != reply.generation
                || self.generation(request.parent) != reply.generation
            {
                return Ok(());
            }
            let request = self.text_writes.remove(&reply.id).unwrap();
            return match reply.outcome {
                EditOutcome::Rejected(message) => Err(message),
                EditOutcome::Accepted(value) => {
                    self.cancel_children(request.parent);
                    self.update_text(d, reply.item, &request.field, value)
                }
            };
        }
        let Some(session) = self
            .edits
            .get_mut(&reply.item)
            .filter(|s| s.request == Some(reply.id) && s.generation == reply.generation)
        else {
            return Ok(());
        };
        if let EditOutcome::Accepted(value) = &reply.outcome {
            let oversized = self.branches.values().any(|b| {
                b.pages.values().any(|p| {
                    let Some(item) = p.items.iter().find(|i| i.id == reply.item) else {
                        return false;
                    };
                    let old = items_bytes(std::slice::from_ref(item)) - 128;
                    let mut candidate = item.clone();
                    set_field_value(&mut candidate.fields, &session.field, value.clone());
                    p.bytes
                        .saturating_sub(old)
                        .saturating_add(items_bytes(std::slice::from_ref(&candidate)) - 128)
                        > MAX_BYTES
                })
            });
            if oversized {
                session.request = None;
                session.status = EditStatus::Rejected;
                d.el_remove_attr(session.editor, ident::READONLY);
                attr(d, session.editor, ident::ARIA_INVALID, ident::TRUE);
                error(d, "accepted edit exceeds the tree page payload budget");
                return Ok(());
            }
        }
        session.request = None;
        match reply.outcome {
            EditOutcome::Rejected(message) => {
                session.status = EditStatus::Rejected;
                d.el_remove_attr(session.editor, ident::READONLY);
                attr(d, session.editor, ident::ARIA_INVALID, ident::TRUE);
                error(d, message);
                Ok(())
            }
            EditOutcome::Accepted(value) => {
                let field = session.field.clone();
                let parent = session.parent;
                // Reads captured before the commit may carry the old field value.
                // Retire their tokens without changing the sibling ordering generation.
                self.cancel_children(parent);
                if let Some(m) = self.mounted.get_mut(&reply.item) {
                    set_field_value(&mut m.item.fields, &field, value.clone());
                }
                for branch in self.branches.values_mut() {
                    for page in branch.pages.values_mut() {
                        let mut changed = false;
                        for item in &mut page.items {
                            if item.id == reply.item {
                                set_field_value(&mut item.fields, &field, value.clone());
                                changed = true;
                            }
                        }
                        if changed {
                            page.bytes = items_bytes(&page.items);
                        }
                    }
                }
                self.restore_editor(d, reply.item);
                Ok(())
            }
        }
    }
}

impl State {
    fn update_text(
        &mut self,
        d: &mut DocInner,
        id: ItemId,
        field: &str,
        value: Value,
    ) -> Result<(), String> {
        for branch in self.branches.values() {
            for page in branch.pages.values() {
                if let Some(item) = page.items.iter().find(|i| i.id == id) {
                    let mut candidate = item.clone();
                    set_field_value(&mut candidate.fields, field, value.clone());
                    if page
                        .bytes
                        .saturating_sub(items_bytes(std::slice::from_ref(item)) - 128)
                        .saturating_add(items_bytes(std::slice::from_ref(&candidate)) - 128)
                        > MAX_BYTES
                    {
                        return Err("accepted text exceeds the tree page payload budget".into());
                    }
                }
            }
        }
        for branch in self.branches.values_mut() {
            for page in branch.pages.values_mut() {
                for item in &mut page.items {
                    if item.id == id {
                        set_field_value(&mut item.fields, field, value.clone());
                    }
                }
                page.bytes = items_bytes(&page.items);
            }
        }
        if let Some(m) = self.mounted.get_mut(&id) {
            set_field_value(&mut m.item.fields, field, value);
            window::bind(d, m.node, &m.item.fields);
        }
        self.dirty = true;
        Ok(())
    }
}

pub(in crate::tree) fn set_text(
    h: TreeHandle,
    doc: &mut Document,
    id: ItemId,
    field: Arc<str>,
    text: &str,
) -> Result<(), String> {
    if text.len() > MAX_BYTES {
        return Err("text exceeds the tree payload budget".into());
    }
    let mut d = doc.inner.borrow_mut();
    let source = d.trees[&h.node]
        .source
        .as_ref()
        .ok_or("tree has no data source")?;
    if source.edits.len() + source.text_writes.len() >= 16 {
        return Err("tree edit budget exceeded".into());
    }
    if source.text_writes.values().any(|r| r.item == id) {
        return Err("wait for the pending item text write before opening an editor".into());
    }
    if source.edits.contains_key(&id) || source.text_writes.values().any(|r| r.item == id) {
        return Err("item already has a pending edit".into());
    }
    if !source.source.editable(&field) {
        return Err("source does not allow editing this field".into());
    }
    let (parent, _, item) = source
        .find_item(id)
        .ok_or("reveal the item before setting its text")?;
    if field.as_ref() != "."
        && !matches!(&item.fields, Value::Map(_))
        && !matches!(&item.fields,Value::Array(a) if field.parse::<usize>().is_ok_and(|i|i<a.len()))
    {
        return Err("text field requires an object or an existing array entry".into());
    }
    let original = field_value(&item.fields, &field).clone();
    let generation = source.generation(parent);
    let mut source = d.trees.get_mut(&h.node).unwrap().source.take().unwrap();
    source.next_request = source.next_request.wrapping_add(1);
    let request = EditRequest {
        id: source.next_request,
        item: id,
        parent,
        generation,
        field,
        original,
        value: Value::string(text),
    };
    source.text_writes.insert(request.id, request.clone());
    drop(d);
    let result = source.source.edit(request.clone());
    if result.is_err() {
        source.text_writes.remove(&request.id);
    }
    doc.inner
        .borrow_mut()
        .trees
        .get_mut(&h.node)
        .unwrap()
        .source = Some(source);
    result
}

impl TreeHandle {
    /// Begin editing one loaded, editable caption field with a real input.
    pub fn begin_edit(
        self,
        doc: &mut Document,
        id: ItemId,
        field: impl Into<Arc<str>>,
    ) -> Result<NodeId, String> {
        let field = field.into();
        diagnosed(doc, self.validate(doc))?;
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            let source = d.trees[&self.node]
                .source
                .as_ref()
                .ok_or("tree has no data source")?;
            if source.edits.len() + source.text_writes.len() >= 16 {
                return Err("tree editor pin budget exceeded".into());
            }
            if source.edits.contains_key(&id) {
                return Err("item already has an editor".into());
            }
            if !source.source.editable(&field) {
                return Err("source does not allow editing this field".into());
            }
            let row = source
                .mounted
                .get(&id)
                .ok_or("reveal the item before editing")?;
            if field.as_ref() != "."
                && !matches!(&row.item.fields, Value::Map(_))
                && !matches!(&row.item.fields,Value::Array(a)if field.parse::<usize>().is_ok_and(|i|i<a.len()))
            {
                return Err("editable field requires an object or an existing array entry".into());
            }
            let node = row.node;
            let parent = row.parent;
            let generation = source.branches[&parent].generation;
            let original = field_value(&row.item.fields, &field).clone();
            let target = std::iter::once(node)
                .chain(d.dom.descendants_iter(node))
                .find(|&n| d.dom.get_attribute(n, ident::FIELD) == Some(field.as_ref()))
                .ok_or("caption template does not bind this field")?;
            let parked = d.dom.create_element(ident::TREE_ORIGINAL);
            #[cfg(feature = "a11y")]
            attr(&mut d, parked, ident::ARIA_HIDDEN, ident::TRUE);
            attr(&mut d, parked, ident::STYLE, "display:none");
            let children: Vec<_> = d.dom.children(target).collect();
            for child in children {
                d.el_append_child(parked, child);
            }
            d.el_append_child(target, parked);
            let editor = d.dom.create_element(ident::INPUT);
            attr(&mut d, editor, ident::TYPE, ident::TEXT);
            attr(&mut d, editor, ident::VALUE, &original.to_string());
            #[cfg(feature = "a11y")]
            attr(&mut d, editor, ident::ARIA_LABEL, "Edit tree item");
            d.el_append_child(target, editor);
            d.el_set_state(target, rwg_dom::StateKind::TreeEditing, true);
            let source = d
                .trees
                .get_mut(&self.node)
                .unwrap()
                .source
                .as_mut()
                .unwrap();
            source.edits.insert(
                id,
                Session {
                    editor,
                    target,
                    parked,
                    field,
                    original,
                    parent,
                    generation,
                    request: None,
                    status: EditStatus::Draft,
                },
            );
            Ok(editor)
        })();
        let editor = diagnosed(doc, result)?;
        doc.set_focus(Some(editor), true);
        Ok(editor)
    }
    pub fn edit_status(self, doc: &Document, id: ItemId) -> Option<EditStatus> {
        let d = doc.inner.borrow();
        d.trees
            .get(&self.node)
            .filter(|s| s.binding == self.binding)?
            .source
            .as_ref()?
            .edits
            .get(&id)
            .map(|s| {
                if d.composition_origin == Some(s.editor) {
                    EditStatus::Composing
                } else {
                    s.status
                }
            })
    }
    /// Submit the draft. Rejection preserves the editor and its native state.
    pub fn commit_edit(self, doc: &mut Document, id: ItemId) -> Result<(), String> {
        diagnosed(doc, self.validate(doc))?;
        let mut reported = false;
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            let source = d.trees[&self.node]
                .source
                .as_ref()
                .ok_or("tree has no data source")?;
            let session = source.edits.get(&id).ok_or("item has no editor")?;
            if session.request.is_some() {
                return Err("edit commit is already pending".into());
            }
            if d.composition_origin == Some(session.editor) {
                return Err("finish native composition before committing".into());
            }
            let editor = session.editor;
            let value = d.field_value(editor).ok_or("editor is unavailable")?;
            let tree = d.trees.get_mut(&self.node).unwrap();
            let mut source = tree.source.take().unwrap();
            source.next_request = source.next_request.wrapping_add(1);
            let request_id = source.next_request;
            let session = source.edits.get_mut(&id).unwrap();
            session.request = Some(request_id);
            session.status = EditStatus::Pending;
            let request = EditRequest {
                id: request_id,
                item: id,
                parent: session.parent,
                generation: session.generation,
                field: session.field.clone(),
                original: session.original.clone(),
                value,
            };
            attr(&mut d, editor, ident::READONLY, "");
            d.el_remove_attr(editor, ident::ARIA_INVALID);
            drop(d);
            let result = source.source.edit(request.clone());
            if let Err(message) = &result {
                let _ = source.edited(
                    &mut doc.inner.borrow_mut(),
                    EditReply {
                        id: request_id,
                        item: id,
                        generation: request.generation,
                        outcome: EditOutcome::Rejected(message.clone()),
                    },
                );
                reported = true;
            }
            doc.inner
                .borrow_mut()
                .trees
                .get_mut(&self.node)
                .unwrap()
                .source = Some(source);
            result
        })();
        // Synchronous rejection has already been diagnosed and kept the draft.
        if reported {
            result
        } else {
            diagnosed(doc, result)
        }
    }
    pub fn cancel_edit(self, doc: &mut Document, id: ItemId) -> Result<(), String> {
        let result = (|| {
            self.validate(doc)?;
            let mut d = doc.inner.borrow_mut();
            let source = d.trees[&self.node]
                .source
                .as_ref()
                .ok_or("tree has no data source")?;
            let session = source.edits.get(&id).ok_or("item has no editor")?;
            if session.request.is_some() {
                return Err("wait for the pending edit result before canceling".into());
            }
            if d.composition_origin == Some(session.editor) {
                return Err("finish native composition before canceling".into());
            }
            let mut source = d.trees.get_mut(&self.node).unwrap().source.take().unwrap();
            source.restore_editor(&mut d, id);
            d.trees.get_mut(&self.node).unwrap().source = Some(source);
            Ok(())
        })();
        diagnosed(doc, result)?;
        doc.set_focus(Some(self.node), true);
        doc.request_paint(self.node);
        Ok(())
    }
}

pub(in crate::tree) fn edit_key(
    root: NodeId,
    event: &mut Event,
    ctx: &mut BehaviorCtx<'_>,
) -> bool {
    let Some(tree) = ctx.d.trees.get(&root) else {
        return false;
    };
    let Some(source) = tree.source.as_ref() else {
        return false;
    };
    let Some(key) = event.key() else { return false };
    let handle = TreeHandle {
        node: root,
        binding: tree.binding,
    };
    if let Some((&id, _)) = source.edits.iter().find(|(_, s)| s.editor == event.target) {
        if ctx.d.composition_origin == Some(event.target) {
            return false;
        }
        let cancel = key.key.is(NamedKey::Escape);
        if cancel || key.key.is(NamedKey::Enter) {
            event.prevent_default();
            ctx.post(move |doc| {
                let _ = if cancel {
                    handle.cancel_edit(doc, id)
                } else {
                    handle.commit_edit(doc, id)
                };
            });
            return true;
        }
    }
    if event.target == root && key.key.is(NamedKey::F2) {
        let mods = key.mods;
        event.prevent_default();
        ctx.post(move |doc| doc.tree_key(root, Some(NamedKey::F2), None, mods));
        return true;
    }
    false
}
