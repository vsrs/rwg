//! Deferred JS providers adapt to the native child-source protocol.

use super::*;
use rwg_value::names::ident;
use std::{cell::RefCell, rc::Rc};
#[cfg(test)]
mod tests;

static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Metadata {
    options: Options,
    editable: HashSet<Arc<str>>,
    selection_snapshots: bool,
}
pub(crate) enum Command {
    Bind(NodeId, String, Option<Metadata>),
    Call(String, &'static str, Value),
}
#[derive(Default)]
pub(crate) struct Bridge {
    pub queue: VecDeque<Command>,
    pub retired: VecDeque<String>,
    sinks: HashMap<String, DataSink>,
    active: HashMap<NodeId, (String, u64)>,
}
impl Bridge {
    fn push(&mut self, command: Command) -> Result<(), String> {
        if self.queue.len() >= 64 {
            return Err("tree provider command queue is full".into());
        }
        let bytes = |c: &Command| match c {
            Command::Bind(_, token, metadata) => {
                token.len()
                    + 256
                    + metadata.as_ref().map_or(0, |m| {
                        m.editable.iter().map(|s| s.len() + 64).sum::<usize>()
                    })
            }
            Command::Call(token, _, v) => token.len() + value_bytes(v),
        };
        if self
            .queue
            .iter()
            .map(bytes)
            .sum::<usize>()
            .saturating_add(bytes(&command))
            > MAX_BYTES
        {
            return Err("tree provider command queue exceeds 16 MiB".into());
        }
        self.queue.push_back(command);
        Ok(())
    }
}

fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Map(
        pairs
            .into_iter()
            .map(|(k, v)| (Value::string(k), v))
            .collect(),
    )
}
fn number(n: u64) -> Value {
    Value::string(n.to_string())
}
fn required<'a>(v: &'a Value, key: &str) -> Result<&'a Value, String> {
    v.get(key)
        .ok_or_else(|| format!("missing tree property {key}"))
}
fn text(v: &Value) -> Result<&str, String> {
    v.as_str().ok_or_else(|| "expected a tree string".into())
}
fn integer(v: &Value) -> Result<u64, String> {
    match v {
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse().map_err(|_| "tree integer exceeds u64".into())
        }
        Value::Int(n) if *n >= 0 => Ok(*n as u64),
        Value::Int64(n) if (0..=9_007_199_254_740_991).contains(n) => Ok(*n as u64),
        Value::Float(n)
            if n.is_finite() && *n >= 0.0 && *n <= 9_007_199_254_740_991.0 && n.fract() == 0.0 =>
        {
            Ok(*n as u64)
        }
        _ => {
            Err("tree integers require decimal u64 strings or safe nonnegative JS integers".into())
        }
    }
}
fn boolean(v: &Value, key: &str) -> Result<bool, String> {
    match v.get(key) {
        None | Some(Value::Null | Value::Undefined) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(format!("tree {key} must be boolean")),
    }
}
fn array(v: &Value) -> Result<&[Value], String> {
    v.as_array().ok_or_else(|| "expected a tree array".into())
}
fn parent(v: &Value) -> Result<Parent, String> {
    if matches!(v, Value::Null | Value::Undefined) {
        Ok(Parent::Root)
    } else {
        integer(v).map(|id| Parent::Item(ItemId(id)))
    }
}
fn parent_value(p: Parent) -> Value {
    match p {
        Parent::Root => Value::Null,
        Parent::Item(id) => number(id.0),
    }
}
fn selection_value(ranges: &[SelectionRange]) -> Value {
    Value::Array(
        ranges
            .iter()
            .map(|r| {
                object([
                    (ident::PARENT, parent_value(r.parent)),
                    (ident::GENERATION, number(r.generation)),
                    (ident::START, number(r.children.start)),
                    (ident::END, number(r.children.end)),
                ])
            })
            .collect::<Vec<_>>(),
    )
}
fn selection(v: &Value) -> Result<Vec<SelectionRange>, String> {
    if matches!(v, Value::Null | Value::Undefined) {
        return Ok(Vec::new());
    }
    let values = array(v)?;
    if values.len() > 64 {
        return Err("selection exceeds 64 source ranges".into());
    }
    values
        .iter()
        .map(|v| {
            let start = integer(required(v, ident::START)?)?;
            let end = integer(required(v, ident::END)?)?;
            if start > end {
                return Err("selection range is reversed".into());
            }
            Ok(SelectionRange {
                parent: parent(required(v, ident::PARENT)?)?,
                generation: integer(required(v, ident::GENERATION)?)?,
                children: start..end,
            })
        })
        .collect()
}
fn request_value(r: ChildrenRequest) -> Value {
    object([
        (ident::ID, number(r.id)),
        (ident::PARENT, parent_value(r.parent)),
        (ident::GENERATION, number(r.generation)),
        (ident::SELECTION, selection_value(&r.selection)),
        (
            ident::RANGE,
            object([
                (ident::START, number(r.range.start)),
                (ident::END, number(r.range.end)),
            ]),
        ),
    ])
}
fn request(v: &Value) -> Result<ChildrenRequest, String> {
    let range = required(v, ident::RANGE)?;
    let start = integer(required(range, ident::START)?)?;
    let end = integer(required(range, ident::END)?)?;
    if start > end {
        return Err("tree request range is reversed".into());
    }
    Ok(ChildrenRequest {
        id: integer(required(v, ident::ID)?)?,
        parent: parent(required(v, ident::PARENT)?)?,
        generation: integer(required(v, ident::GENERATION)?)?,
        range: start..end,
        selection: selection(v.get(ident::SELECTION).unwrap_or(&Value::Null))?.into(),
    })
}
fn items(v: &Value) -> Result<Vec<Item>, String> {
    array(v)?
        .iter()
        .map(|v| {
            let children = match v.get(ident::CHILDREN) {
                None | Some(Value::Null | Value::Undefined | Value::Bool(false)) => ChildHint::None,
                Some(Value::Bool(true)) => ChildHint::Present,
                Some(Value::String(s)) => match s.as_ref() {
                    ident::NONE => ChildHint::None,
                    ident::PRESENT => ChildHint::Present,
                    ident::UNKNOWN => ChildHint::Unknown,
                    _ => return Err("invalid tree child hint".into()),
                },
                _ => return Err("invalid tree child hint".into()),
            };
            Ok(Item {
                id: ItemId(integer(required(v, ident::ID)?)?),
                template: Arc::from(text(required(v, ident::TEMPLATE)?)?),
                fields: v.get(ident::FIELDS).cloned().unwrap_or(Value::Null),
                children,
                selected: match v.get(ident::SELECTED) {
                    None | Some(Value::Null | Value::Undefined) => None,
                    Some(Value::Bool(b)) => Some(*b),
                    _ => return Err("selected must be boolean".into()),
                },
            })
        })
        .collect()
}
fn metadata(v: &Value) -> Result<Metadata, String> {
    let mut options = Options::default();
    if let Some(settings) = v
        .get(ident::OPTIONS)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined))
    {
        if let Some(v) = settings.get(ident::PAGE_SIZE) {
            options.page_size = u16::try_from(integer(v)?).map_err(|_| "pageSize exceeds u16")?;
        }
        if let Some(v) = settings.get(ident::CACHE_PAGES) {
            options.cache_pages =
                usize::try_from(integer(v)?).map_err(|_| "cachePages exceeds usize")?;
        }
        if let Some(v) = settings.get(ident::CACHE_BYTES) {
            options.cache_bytes =
                usize::try_from(integer(v)?).map_err(|_| "cacheBytes exceeds usize")?;
        }
        if let Some(v) = settings.get(ident::ESTIMATED_HEIGHT) {
            options.estimated_height = v.as_f64().ok_or("estimatedHeight must be numeric")?;
        }
        if let Some(v) = settings.get(ident::OVERSCAN) {
            options.overscan = v.as_f64().ok_or("overscan must be numeric")?;
        }
    }
    let editable = v
        .get(ident::EDITABLE_FIELDS)
        .map(|v| {
            array(v)?
                .iter()
                .map(|v| Ok(Arc::from(text(v)?)))
                .collect::<Result<_, String>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(Metadata {
        options,
        editable,
        selection_snapshots: matches!(v.get("selectionSnapshots"), Some(Value::Bool(true))),
    })
}

pub(crate) fn command(
    d: &mut DocInner,
    node: NodeId,
    token: &str,
    op: &str,
    data: Value,
) -> Result<Value, String> {
    if op == ident::MANAGED {
        return Ok(Value::Bool(
            d.trees.get(&node).is_some_and(|t| t.source.is_some()),
        ));
    }
    if op == ident::REPORT {
        return Err(text(&data)?.into());
    }
    if op == ident::BIND {
        if d.lifecycle.unloaded || !d.dom.is_tree_root(node) {
            return Err("dataSource requires a live ul[type=tree]".into());
        }
        let metadata = if matches!(data, Value::Null) {
            None
        } else {
            Some(metadata(&data)?)
        };
        let token = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed).to_string();
        d.script_trees
            .get_or_insert_with(Default::default)
            .borrow_mut()
            .push(Command::Bind(node, token.clone(), metadata))?;
        d.dirty_flag.set(true);
        return Ok(Value::string(token));
    }
    let sink = d
        .script_trees
        .as_ref()
        .and_then(|b| b.borrow().sinks.get(token).cloned())
        .filter(DataSink::is_alive);
    let Some(sink) = sink else {
        return Ok(Value::Bool(false));
    };
    if op == ident::ALIVE {
        return Ok(Value::Bool(true));
    }
    let result = match op {
        ident::INVALIDATE => sink.invalidate_children(parent(&data)?),
        ident::REPLACE => sink.replace_children(
            parent(required(&data, ident::PARENT)?)?,
            items(required(&data, ident::ITEMS)?)?,
        ),
        ident::CHILDREN => sink.children(ChildrenReply {
            request: request(required(&data, ident::REQUEST)?)?,
            items: items(required(&data, ident::ITEMS)?)?,
            total: data
                .get(ident::TOTAL)
                .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                .map(integer)
                .transpose()?,
            reached_end: boolean(&data, ident::REACHED_END)?,
        }),
        ident::LOCATED => sink.located(LocatedReply {
            id: integer(required(&data, ident::ID)?)?,
            path: data
                .get(ident::PATH)
                .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                .map(|v| {
                    array(v)?
                        .iter()
                        .map(|v| {
                            Ok(Location {
                                id: ItemId(integer(required(v, ident::ID)?)?),
                                index: integer(required(v, ident::INDEX)?)?,
                            })
                        })
                        .collect::<Result<_, String>>()
                })
                .transpose()?,
        }),
        ident::EDITED => {
            let outcome = required(&data, ident::OUTCOME)?;
            let outcome = match (outcome.get(ident::ACCEPTED), outcome.get(ident::REJECTED)) {
                (Some(v), None) => EditOutcome::Accepted(v.clone()),
                (None, Some(v)) => EditOutcome::Rejected(text(v)?.into()),
                _ => return Err("edit outcome requires exactly one of accepted/rejected".into()),
            };
            sink.edited(EditReply {
                id: integer(required(&data, ident::ID)?)?,
                item: ItemId(integer(required(&data, ident::ITEM)?)?),
                generation: integer(required(&data, ident::GENERATION)?)?,
                outcome,
            })
        }
        ident::ERROR => sink.error(
            integer(required(&data, ident::ID)?)?,
            text(required(&data, ident::MESSAGE)?)?,
        ),
        _ => return Err(format!("unknown tree sink operation {op}")),
    };
    match result {
        Ok(()) | Err(SendError::Closed) => Ok(Value::Bool(true)),
        Err(e) => Err(format!("tree sink rejected message: {e:?}")),
    }
}

struct ScriptSource {
    token: String,
    bridge: Rc<RefCell<Bridge>>,
    editable: HashSet<Arc<str>>,
    selection_snapshots: bool,
}
impl ScriptSource {
    fn send(&self, method: &'static str, payload: Value) -> Result<(), String> {
        self.bridge
            .borrow_mut()
            .push(Command::Call(self.token.clone(), method, payload))
    }
    fn failed(&self, id: u64, message: String) {
        if let Some(sink) = self.bridge.borrow().sinks.get(&self.token) {
            let _ = sink.error(id, message);
        }
    }
}
impl DataSource for ScriptSource {
    fn supports_selection_snapshots(&self) -> bool {
        self.selection_snapshots
    }
    fn attach(&mut self, sink: DataSink) {
        self.bridge
            .borrow_mut()
            .sinks
            .insert(self.token.clone(), sink);
        if let Err(e) = self.send(ident::ATTACH, Value::Null) {
            self.failed(0, e);
        }
    }
    fn request_children(&mut self, r: ChildrenRequest) {
        let id = r.id;
        if let Err(e) = self.send(ident::REQUEST_CHILDREN, request_value(r)) {
            self.failed(id, e);
        }
    }
    fn cancel(&mut self, id: u64) {
        let mut b = self.bridge.borrow_mut();
        let before = b.queue.len();
        b.queue.retain(|c|!matches!(c,Command::Call(token,method,payload)if token==&self.token&&matches!(*method,ident::REQUEST_CHILDREN|ident::LOCATE|ident::FIND|ident::EDIT)&&payload.get(ident::ID)==Some(&number(id))));
        if before == b.queue.len() {
            drop(b);
            if let Err(e) = self.send(ident::CANCEL, number(id)) {
                self.failed(id, e);
            }
        }
    }
    fn detach(&mut self) {
        let mut b = self.bridge.borrow_mut();
        b.queue
            .retain(|c| !matches!(c,Command::Call(token,..)if token==&self.token));
        b.retired.push_back(self.token.clone());
    }
    fn locate(&mut self, r: LocateRequest) -> Result<(), String> {
        self.send(
            ident::LOCATE,
            object([(ident::ID, number(r.id)), (ident::ITEM, number(r.item.0))]),
        )
    }
    fn find(&mut self, r: SearchRequest) -> Result<(), String> {
        self.send(
            ident::FIND,
            object([
                (ident::ID, number(r.id)),
                (ident::TEXT, Value::string(r.text)),
                (ident::FROM, r.from.map_or(Value::Null, |id| number(id.0))),
                (ident::BACKWARDS, Value::Bool(r.backwards)),
            ]),
        )
    }
    fn editable(&self, field: &str) -> bool {
        self.editable.contains(field)
    }
    fn edit(&mut self, r: EditRequest) -> Result<(), String> {
        self.send(
            ident::EDIT,
            object([
                (ident::ID, number(r.id)),
                (ident::ITEM, number(r.item.0)),
                (ident::PARENT, parent_value(r.parent)),
                (ident::GENERATION, number(r.generation)),
                (ident::FIELD, Value::string(r.field.as_ref())),
                (ident::ORIGINAL, r.original),
                (ident::VALUE, r.value),
            ]),
        )
    }
}

impl Document {
    fn script_tree_callback(&self, token: &str, method: &str, value: &Value) {
        if let Some(script) = &self.script
            && let Err(e) = script.tree_callback(token, method, value)
        {
            error(&self.inner.borrow(), e.to_string());
        }
    }
    pub(crate) fn run_script_trees(&mut self) {
        let Some(bridge) = self.inner.borrow().script_trees.clone() else {
            return;
        };
        for _ in 0..128 {
            let retired = bridge.borrow_mut().retired.pop_front();
            if let Some(token) = retired {
                {
                    let mut b = bridge.borrow_mut();
                    b.sinks.remove(&token);
                    b.active.retain(|_, (t, _)| t != &token);
                }
                self.script_tree_callback(&token, ident::DETACH, &Value::Null);
                continue;
            }
            let Some(command) = bridge.borrow_mut().queue.pop_front() else {
                break;
            };
            match command {
                Command::Bind(node, token, metadata) => {
                    if self.inner.borrow().lifecycle.unloaded
                        || self.inner.borrow().dom.get(node).is_none()
                    {
                        self.script_tree_callback(&token, ident::FAILED, &Value::Null);
                        continue;
                    }
                    let result = if let Some(metadata) = metadata {
                        self.bind_tree_with_options(
                            node,
                            ScriptSource {
                                token: token.clone(),
                                bridge: bridge.clone(),
                                editable: metadata.editable,
                                selection_snapshots: metadata.selection_snapshots,
                            },
                            metadata.options,
                        )
                        .map(|h| {
                            bridge
                                .borrow_mut()
                                .active
                                .insert(node, (token.clone(), h.binding));
                        })
                    } else {
                        self.detach_tree_source(node)
                    };
                    self.script_tree_callback(
                        &token,
                        if result.is_ok() {
                            ident::BOUND
                        } else {
                            ident::FAILED
                        },
                        &Value::Null,
                    );
                }
                Command::Call(token, method, value) => {
                    if bridge
                        .borrow()
                        .sinks
                        .get(&token)
                        .is_some_and(DataSink::is_alive)
                    {
                        self.script_tree_callback(&token, method, &value);
                    }
                }
            }
        }
        if let Some(script) = &self.script {
            script.run_jobs();
        }
        let empty = {
            let b = bridge.borrow();
            b.queue.is_empty() && b.retired.is_empty() && b.sinks.is_empty() && b.active.is_empty()
        };
        if empty {
            self.inner.borrow_mut().script_trees = None;
        }
    }
    pub(crate) fn detach_script_trees(&mut self) {
        let Some(bridge) = self.inner.borrow().script_trees.clone() else {
            return;
        };
        let active: Vec<_> = bridge
            .borrow()
            .active
            .iter()
            .map(|(&n, (_, binding))| (n, *binding))
            .collect();
        for (node, binding) in active {
            let mut d = self.inner.borrow_mut();
            if d.trees.get(&node).is_some_and(|t| t.binding == binding) {
                d.trees.remove(&node);
            }
        }
        while !bridge.borrow().queue.is_empty() || !bridge.borrow().retired.is_empty() {
            self.run_script_trees();
        }
    }
}
