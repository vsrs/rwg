//! Real DOM editors and revision-checked source commits.

use super::*;
use rwg_value::names::ident;

#[derive(Clone, Debug)]
pub struct EditRequest {
    pub id: u64,
    pub view: u64,
    pub revision: u64,
    pub row: RowId,
    pub column: ColumnId,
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
    pub view: u64,
    pub revision: u64,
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
    cell: NodeId,
    original: Value,
    pub request: Option<u64>,
    pub status: EditStatus,
    owned: bool,
    original_content: Option<NodeId>,
    column: ColumnId,
}

pub(super) fn set_pending(d: &mut DocInner, editor: NodeId, pending: bool) {
    let attr = if matches!(
        d.dom.input_kind(editor),
        Some(rwg_dom::InputKind::Checkbox | rwg_dom::InputKind::Radio)
    ) {
        ident::DISABLED
    } else {
        ident::READONLY
    };
    if pending {
        d.el_set_attr(editor, attr, attr);
    } else {
        d.el_remove_attr(editor, attr);
    }
}

impl DataSink {
    pub fn edited(&self, reply: EditReply) -> Result<(), SendError> {
        if !self.is_alive() {
            return Err(SendError::Closed);
        }
        let bytes = 128
            + match &reply.outcome {
                EditOutcome::Accepted(v) => value_bytes(v),
                EditOutcome::Rejected(s) => s.len(),
            };
        self.push(Message::Edited(reply), bytes)
    }
}

impl TableHandle {
    /// Begin editing a loaded record. Its entire block remains pinned.
    pub fn begin_edit(
        self,
        doc: &mut Document,
        row: RowId,
        column: ColumnId,
    ) -> Result<NodeId, String> {
        let result = self.try_begin_edit(doc, row, column);
        diagnosed(doc, result)
    }
    fn try_begin_edit(
        self,
        doc: &mut Document,
        row: RowId,
        column: ColumnId,
    ) -> Result<NodeId, String> {
        let mut d = doc.inner.borrow_mut();
        let state = d
            .tables
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?;
        if !state.columns.get(&column).is_some_and(|c| c.editable) {
            return Err("editing is unavailable for this column".into());
        }
        if let Some(session) = state.edits.get(&(row, column.clone())) {
            return Ok(session.editor);
        }
        if state.edits.len() >= 16 {
            return Err("finish existing table edits before opening more editors".into());
        }
        let (record, node) = state
            .blocks
            .values()
            .find_map(|b| b.data.iter().zip(&b.nodes).find(|(r, _)| r.id == row))
            .ok_or("edit row is not materialized")?;
        let original = lookup_value(&record.fields, &column.0).clone();
        let cell = d
            .dom
            .descendants_iter(*node)
            .find(|&n| {
                d.dom.get_attribute(n, ident::FIELD) == Some(column.0.as_ref())
                    && d.dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| matches!(&*e.name, ident::TD | ident::TH))
            })
            .ok_or("record has no cell for this column")?;
        let existing = d.dom.descendants_iter(cell).find(|&n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| matches!(&*e.name, ident::INPUT | ident::TEXTAREA))
        });
        if !cfg!(feature = "textarea")
            && existing.is_some_and(|n| {
                d.dom
                    .node(n)
                    .as_element()
                    .is_some_and(|e| e.name == ident::TEXTAREA)
            })
        {
            return Err("textarea editors require the textarea feature".into());
        }
        if existing.is_some_and(|n| {
            d.dom.get_attribute(n, ident::READONLY).is_some()
                || d.dom.get_attribute(n, ident::DISABLED).is_some()
        }) {
            return Err("the authored table editor is readonly or disabled".into());
        }
        let label = state
            .schema
            .iter()
            .find(|c| c.id == column)
            .map(|c| c.label.clone())
            .unwrap_or_else(|| column.0.to_string());
        let owned = existing.is_none();
        let mut original_content = None;
        let editor = existing.unwrap_or_else(|| {
            // Park authored widgets in the real DOM so listeners, state and
            // template structure survive cancel/commit. The wrapper is inert
            // and hidden; removing the row still owns every parked node.
            let children: Vec<_> = d.dom.children(cell).collect();
            let wrapper = d.dom.create_element(ident::SPAN);
            d.dom
                .set_attribute(wrapper, ident::CLASS, ident::RWG_TABLE_EDIT_ORIGINAL);
            d.dom.set_attribute(wrapper, ident::HIDDEN, "");
            d.dom.set_attribute(wrapper, ident::INERT, "");
            d.dom
                .set_attribute(wrapper, ident::ARIA_HIDDEN, ident::TRUE);
            d.el_append_child(cell, wrapper);
            for child in children {
                d.el_append_child(wrapper, child);
            }
            original_content = Some(wrapper);
            let editor = d.dom.create_element(ident::INPUT);
            d.dom.set_attribute(editor, ident::FIELD, &column.0);
            d.dom
                .set_attribute(editor, ident::VALUE, &original.to_string());
            d.el_append_child(cell, editor);
            editor
        });
        d.el_set_state(editor, rwg_dom::StateKind::TableEditing, true);
        if d.dom.get_attribute(editor, ident::ARIA_LABEL).is_none()
            && d.dom
                .get_attribute(editor, ident::ARIA_LABELLEDBY)
                .is_none()
        {
            d.el_set_attr(editor, ident::ARIA_LABEL, &label);
        }
        d.tables.get_mut(&self.node).unwrap().edits.insert(
            (row, column.clone()),
            Session {
                editor,
                cell,
                original,
                request: None,
                status: EditStatus::Draft,
                owned,
                original_content,
                column: column.clone(),
            },
        );
        drop(d);
        doc.set_focus(Some(editor), true);
        Ok(editor)
    }
    /// A composition is never committed from a synthesized Enter key.
    pub fn commit_edit(self, doc: &mut Document, editor: NodeId) -> Result<(), String> {
        let result = self.try_commit_edit(doc, editor);
        diagnosed(doc, result)
    }
    fn try_commit_edit(self, doc: &mut Document, editor: NodeId) -> Result<(), String> {
        let value = doc
            .inner
            .borrow_mut()
            .field_value(editor)
            .unwrap_or(Value::Null);
        let mut d = doc.inner.borrow_mut();
        if d.composition_origin == Some(editor) {
            return Err("finish the native composition before committing the edit".into());
        }
        let state = d
            .tables
            .get_mut(&self.node)
            .filter(|s| s.binding == self.binding)
            .ok_or("stale table handle")?;
        let (key, session) = state
            .edits
            .iter_mut()
            .find(|(_, s)| s.editor == editor)
            .ok_or("editor has no table edit session")?;
        if session.status == EditStatus::Pending {
            return Ok(());
        }
        let request = EditRequest {
            id: state.next_id,
            view: state.view,
            revision: state.info.revision,
            row: key.0,
            column: key.1.clone(),
            original: session.original.clone(),
            value,
        };
        state.next_id += 1;
        session.request = Some(request.id);
        session.status = EditStatus::Pending;
        let result = state.source.edit(request);
        if result.is_err() {
            session.request = None;
            session.status = EditStatus::Rejected;
        }
        set_pending(&mut d, editor, true);
        if result.is_err() {
            set_pending(&mut d, editor, false);
            d.el_set_attr(editor, ident::ARIA_INVALID, ident::TRUE);
        }
        result
    }
    pub fn cancel_edit(self, doc: &mut Document, editor: NodeId) -> Result<(), String> {
        let result = (|| {
            let mut d = doc.inner.borrow_mut();
            if d.composition_origin == Some(editor) {
                return Err("finish the native composition before removing its editor".into());
            }
            let state = d
                .tables
                .get_mut(&self.node)
                .filter(|s| s.binding == self.binding)
                .ok_or("stale table handle")?;
            let key = state
                .edits
                .iter()
                .find(|(_, s)| s.editor == editor)
                .map(|(k, _)| k.clone())
                .ok_or("editor has no table edit session")?;
            let session = state.edits.remove(&key).unwrap();
            if let Some(request) = session.request {
                state.source.cancel(request);
            }
            finish(&mut d, session, None);
            Ok(())
        })();
        diagnosed(doc, result)
    }
    pub fn edit_status(self, doc: &Document, editor: NodeId) -> Result<EditStatus, String> {
        let d = doc.inner.borrow();
        let result = d
            .tables
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .and_then(|s| s.edits.values().find(|s| s.editor == editor))
            .map(|s| {
                if d.composition_origin == Some(editor) {
                    EditStatus::Composing
                } else {
                    s.status
                }
            })
            .ok_or_else(|| "editor has no table edit session".into());
        diagnosed(doc, result)
    }
}

fn finish(d: &mut DocInner, session: Session, value: Option<Value>) {
    let value = value.unwrap_or(session.original);
    if session.owned {
        d.el_remove_node(session.editor);
        if let Some(wrapper) = session.original_content {
            let children: Vec<_> = d.dom.children(wrapper).collect();
            for child in children {
                d.el_append_child(session.cell, child);
            }
            d.el_remove_node(wrapper);
        }
        let slots: Vec<_> = std::iter::once(session.cell)
            .chain(d.dom.descendants_iter(session.cell))
            .filter(|&n| {
                d.dom.get_attribute(n, ident::FIELD) == Some(session.column.0.as_ref())
                    && !d
                        .dom
                        .ancestors(n)
                        .take_while(|&a| a != session.cell)
                        .any(|a| d.tables.contains_key(&a))
            })
            .collect();
        for node in slots {
            bind_field(d, node, &value);
        }
    } else {
        d.el_set_state(session.editor, rwg_dom::StateKind::TableEditing, false);
        set_pending(d, session.editor, false);
        d.el_remove_attr(session.editor, ident::ARIA_INVALID);
        bind_field(d, session.editor, &value);
    }
}

impl State {
    pub(super) fn edited(&mut self, d: &mut DocInner, reply: EditReply) -> Result<(), String> {
        let Some(key) = self
            .edits
            .iter()
            .find(|(_, s)| s.request == Some(reply.id))
            .map(|(k, _)| k.clone())
        else {
            return Ok(());
        };
        if reply.view != self.view || reply.revision != self.info.revision {
            let session = self.edits.get_mut(&key).unwrap();
            session.request = None;
            session.status = EditStatus::Rejected;
            set_pending(d, session.editor, false);
            d.el_set_attr(session.editor, ident::ARIA_INVALID, ident::TRUE);
            return Err("active edit reply has an incorrect view or revision".into());
        }
        match reply.outcome {
            EditOutcome::Rejected(message) => {
                let session = self.edits.get_mut(&key).unwrap();
                session.request = None;
                session.status = EditStatus::Rejected;
                set_pending(d, session.editor, false);
                d.el_set_attr(session.editor, ident::ARIA_INVALID, ident::TRUE);
                Err(message)
            }
            EditOutcome::Accepted(value) => {
                let session = self.edits.remove(&key).unwrap();
                // Cache accepted values, so cancel/re-edit starts at the latest
                // committed value even before the next page refresh.
                for block in self.blocks.values_mut() {
                    if let Some(row) = block.data.iter_mut().find(|r| r.id == key.0) {
                        if key.1.0.as_ref() == "." {
                            row.fields = value.clone();
                        } else if let Value::Array(fields) = &mut row.fields {
                            if let Some(slot) = key
                                .1
                                .0
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| fields.get_mut(i))
                            {
                                *slot = value.clone();
                            }
                        } else if let Value::Map(fields) = &mut row.fields {
                            let field = Value::string(&key.1.0);
                            if let Some((_, v)) = fields.iter_mut().find(|(k, _)| *k == field) {
                                *v = value.clone();
                            } else {
                                fields.push((field, value.clone()));
                            }
                        }
                    }
                }
                finish(d, session, Some(value));
                Ok(())
            }
        }
    }
}
