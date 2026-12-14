//! JS providers adapt to the same bounded DataSource/DataSink protocol.
//! See docs/native-table.md. No user JS executes while DocInner is borrowed.

use super::*;
use rwg_value::names::ident;
use std::{cell::RefCell, rc::Rc};

mod codec;
use codec::*;

#[cfg(test)]
mod tests;

static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(crate) struct Bridge {
    pub(crate) queue: VecDeque<Command>,
    sinks: HashMap<String, DataSink>,
    active: HashMap<NodeId, (String, u64)>,
}

pub(crate) enum Command {
    Bind(NodeId, String, Option<Descriptor>),
    Call(String, &'static str, Value),
}

pub(crate) struct Descriptor {
    schema: Vec<SourceColumn>,
    tree: bool,
    locate: bool,
    selection: bool,
}

impl Command {
    fn bytes(&self) -> usize {
        match self {
            Self::Bind(_, token, descriptor) => {
                token.len()
                    + 64
                    + descriptor.as_ref().map_or(0, |d| {
                        d.schema
                            .iter()
                            .map(|c| c.id.0.len() + c.label.len() + 64)
                            .sum::<usize>()
                    })
            }
            Self::Call(token, _, data) => token.len() + 64 + value_bytes(data),
        }
    }
}
impl Bridge {
    fn push(&mut self, command: Command) -> Result<(), String> {
        if self.queue.len() >= MAX_MESSAGES {
            return Err("table provider command queue is full".into());
        }
        if self
            .queue
            .iter()
            .map(Command::bytes)
            .sum::<usize>()
            .saturating_add(command.bytes())
            > MAX_QUEUED_BYTES
        {
            return Err("table provider command queue exceeds 16 MiB".into());
        }
        self.queue.push_back(command);
        Ok(())
    }
}

pub(crate) fn command(
    d: &mut DocInner,
    node: NodeId,
    token: &str,
    op: &str,
    data: Value,
) -> Result<Value, String> {
    if op == ident::REPORT {
        return Err(text(&data)?.into());
    }
    if op == ident::BIND {
        if d.lifecycle.unloaded {
            return Err("cannot bind a table during page unload".into());
        }
        if !d
            .dom
            .get(node)
            .and_then(|n| n.as_element())
            .is_some_and(|e| e.name == ident::TABLE)
        {
            return Err("dataSource requires a live table element".into());
        }
        let descriptor = if matches!(data, Value::Null) {
            None
        } else {
            Some(Descriptor {
                schema: array(required(&data, ident::SCHEMA)?)?
                    .iter()
                    .map(source_column)
                    .collect::<Result<_, _>>()?,
                tree: boolean(&data, ident::IS_TREE)?,
                locate: boolean(&data, ident::SUPPORTS_LOCATE)?,
                selection: boolean(&data, ident::SUPPORTS_SELECTION_SNAPSHOTS)?,
            })
        };
        let bridge = d.script_tables.get_or_insert_with(Default::default);
        let mut b = bridge.borrow_mut();
        let token = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed).to_string();
        b.push(Command::Bind(node, token.clone(), descriptor))?;
        d.dirty_flag.set(true);
        return Ok(token.into());
    }
    let sink = d
        .script_tables
        .as_ref()
        .and_then(|b| b.borrow().sinks.get(token).cloned());
    let Some(sink) = sink.filter(DataSink::is_alive) else {
        return Ok(Value::Bool(false));
    };
    if op == ident::ALIVE {
        return Ok(Value::Bool(true));
    }
    let result: Result<(), String> = (|| {
        let sent = match op {
            ident::INFO => sink.info(info(&data)?),
            ident::ROWS => sink.rows(rows(&data)?),
            ident::FOUND => sink.found(found(&data)?),
            ident::EDITED => sink.edited(edited(&data)?),
            ident::ERROR | ident::FAILURE => sink.error(
                integer(required(&data, ident::REQUEST)?)?,
                text(required(&data, ident::MESSAGE)?)?,
            ),
            _ => return Err(format!("unknown table sink operation {op}")),
        };
        match sent {
            Ok(()) | Err(SendError::Closed) => Ok(()),
            Err(error) => Err(format!("table sink rejected {op}: {error:?}")),
        }
    })();
    if let Err(message) = &result
        && let Some(id) = data.get(ident::ID).and_then(|v| integer(v).ok())
    {
        let _ = sink.error(id, message);
    }
    result.map(|()| Value::Bool(true))
}

struct Source {
    descriptor: Descriptor,
    token: String,
    bridge: Rc<RefCell<Bridge>>,
}

impl Source {
    fn send(&self, method: &'static str, data: Value) -> Result<(), String> {
        let mut bridge = self.bridge.borrow_mut();
        bridge.push(Command::Call(self.token.clone(), method, data))
    }
    fn fail(&self, id: u64, message: String) {
        if let Some(sink) = self.bridge.borrow().sinks.get(&self.token) {
            let _ = sink.error(id, message);
        }
    }
}

impl DataSource for Source {
    fn schema(&self) -> Vec<SourceColumn> {
        self.descriptor.schema.clone()
    }
    fn is_tree(&self) -> bool {
        self.descriptor.tree
    }
    fn supports_locate(&self) -> bool {
        self.descriptor.locate
    }
    fn supports_selection_snapshots(&self) -> bool {
        self.descriptor.selection
    }
    fn attach(&mut self, sink: DataSink) {
        self.bridge
            .borrow_mut()
            .sinks
            .insert(self.token.clone(), sink);
        if let Err(e) = self.send(ident::ATTACH, Value::Null) {
            self.fail(0, e);
        }
    }
    fn request(&mut self, r: RowsRequest) {
        let payload = object([
            (ident::ID, number(r.id)),
            (ident::VIEW, number(r.view)),
            (ident::REVISION, number(r.revision)),
            (ident::RANGE, range(&r.range)),
            (ident::QUERY, query(&r.query)),
            (ident::SELECTION, selection(&r.selection)),
        ]);
        if let Err(e) = self.send(ident::REQUEST, payload) {
            self.fail(r.id, e);
        }
    }
    fn cancel(&mut self, id: u64) {
        self.bridge.borrow_mut().queue.retain(|c| !matches!(c,
                Command::Call(t, m, p) if t == &self.token && matches!(*m, ident::REQUEST | ident::FIND | ident::LOCATE | ident::EDIT)
                && p.get(ident::ID).and_then(|v| integer(v).ok()) == Some(id)));
        if let Err(e) = self.send(ident::CANCEL, number(id)) {
            self.fail(0, e);
        }
    }
    fn detach(&mut self) {
        let mut b = self.bridge.borrow_mut();
        // A retiring provider no longer needs pending calls. This reserved
        // cleanup replaces its queued work and must survive queue saturation.
        b.queue
            .retain(|c| !matches!(c, Command::Call(t, _, _) if t == &self.token));
        b.queue.push_front(Command::Call(
            self.token.clone(),
            ident::DETACH,
            Value::Null,
        ));
    }
    fn find(&mut self, r: FindRequest) -> Result<(), String> {
        self.send(
            ident::FIND,
            object([
                (ident::ID, number(r.id)),
                (ident::VIEW, number(r.view)),
                (ident::REVISION, number(r.revision)),
                (ident::QUERY, query(&r.query)),
                (
                    ident::SPEC,
                    object([
                        (ident::COLUMN, r.spec.column.0.as_ref().into()),
                        (ident::TEXT, r.spec.text.into()),
                        (
                            ident::FROM,
                            r.spec.from.map_or(Value::Null, |v| number(v.0)),
                        ),
                        (ident::BACKWARDS, Value::Bool(r.spec.backwards)),
                    ]),
                ),
            ]),
        )
    }
    fn locate(&mut self, r: LocateRequest) -> Result<(), String> {
        self.send(
            ident::LOCATE,
            object([
                (ident::ID, number(r.id)),
                (ident::VIEW, number(r.view)),
                (ident::REVISION, number(r.revision)),
                (ident::QUERY, query(&r.query)),
                (ident::ROW, number(r.row.0)),
            ]),
        )
    }
    fn edit(&mut self, r: EditRequest) -> Result<(), String> {
        self.send(
            ident::EDIT,
            object([
                (ident::ID, number(r.id)),
                (ident::VIEW, number(r.view)),
                (ident::REVISION, number(r.revision)),
                (ident::ROW, number(r.row.0)),
                (ident::COLUMN, r.column.0.as_ref().into()),
                (ident::ORIGINAL, r.original),
                (ident::VALUE, r.value),
            ]),
        )
    }
}

impl Document {
    pub(crate) fn run_script_tables(&mut self) {
        let Some(bridge) = self.inner.borrow().script_tables.clone() else {
            return;
        };
        // Bound each turn; provider-created bindings wait for another pump
        // after this budget, rather than starving frame processing.
        for _ in 0..128 {
            let Some(command) = bridge.borrow_mut().queue.pop_front() else {
                break;
            };
            match command {
                Command::Bind(node, token, descriptor) => {
                    if self.inner.borrow().lifecycle.unloaded
                        || self.inner.borrow().dom.get(node).is_none()
                    {
                        self.script_table_callback(&token, ident::FAILED, &Value::Null);
                        continue;
                    }
                    let result = if let Some(descriptor) = descriptor {
                        self.try_bind_table(
                            node,
                            Source {
                                descriptor,
                                token: token.clone(),
                                bridge: bridge.clone(),
                            },
                        )
                        .map(|handle| {
                            bridge
                                .borrow_mut()
                                .active
                                .insert(node, (token.clone(), handle.binding));
                        })
                    } else {
                        self.unbind_script_table(node)
                    };
                    let method = if result.is_ok() {
                        ident::BOUND
                    } else {
                        ident::FAILED
                    };
                    // Report each deferred bind/null-detach failure once.
                    if let Err(message) = result {
                        self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                            rwg_diagnostics::DiagnosticLevel::Error,
                            ident::ENGINE_TABLE_SOURCE,
                            message,
                        ));
                    }
                    self.script_table_callback(&token, method, &Value::Null);
                }
                Command::Call(token, method, payload) => {
                    if method == ident::DETACH {
                        let mut b = bridge.borrow_mut();
                        b.sinks.remove(&token);
                        b.active.retain(|_, (t, _)| t != &token);
                    } else if !bridge
                        .borrow()
                        .sinks
                        .get(&token)
                        .is_some_and(DataSink::is_alive)
                    {
                        continue;
                    }
                    self.script_table_callback(&token, method, &payload);
                }
            }
        }
        if let Some(script) = &self.script {
            script.run_jobs();
        }
        let empty = {
            let b = bridge.borrow();
            b.queue.is_empty() && b.sinks.is_empty() && b.active.is_empty()
        };
        if empty {
            self.inner.borrow_mut().script_tables = None;
        }
    }

    fn script_table_callback(&self, token: &str, method: &str, payload: &Value) {
        if let Some(script) = &self.script
            && let Err(error) = script.table_callback(token, method, payload)
        {
            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                ident::ENGINE_TABLE_SOURCE,
                error.to_string(),
            ));
        }
    }

    fn unbind_script_table(&mut self, node: NodeId) -> Result<(), String> {
        let mut d = self.inner.borrow_mut();
        if d.tables.get(&node).is_some_and(|s| !s.edits.is_empty())
            || d.composition_origin
                .is_some_and(|n| d.dom.ancestors(n).any(|a| a == node))
        {
            return Err("finish or cancel table edits before detaching its source".into());
        }
        if let Some(old) = d.tables.remove(&node) {
            let nodes: Vec<_> = old
                .blocks
                .values()
                .chain(old.previous.values())
                .flat_map(|b| b.nodes.iter().copied())
                .chain(old.generated_header)
                .collect();
            let body = old.body;
            drop(old);
            for n in nodes {
                d.el_remove_node(n);
            }
            d.dom.set_table_gaps(body, Vec::new());
            d.table_interactions.remove(&node);
            d.el_remove_attr(node, ident::ARIA_ROWCOUNT);
            d.invalidate_all();
        }
        Ok(())
    }

    pub(crate) fn detach_script_tables(&mut self) {
        let Some(bridge) = self.inner.borrow().script_tables.clone() else {
            return;
        };
        let active: Vec<_> = bridge
            .borrow()
            .active
            .iter()
            .map(|(&n, (_, b))| (n, *b))
            .collect();
        for (node, binding) in active {
            let mut d = self.inner.borrow_mut();
            if d.tables.get(&node).is_some_and(|s| s.binding == binding) {
                d.tables.remove(&node);
            }
        }
        // Unload rejects new binds, so only finite queued cleanup remains.
        while !bridge.borrow().queue.is_empty() {
            self.run_script_tables();
        }
    }
}
