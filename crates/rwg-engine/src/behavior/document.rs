//! The `Document` side of behaviors (ADR-0031): registering and attaching
//! them, invoking their methods, reading what they report.

use super::*;
use crate::*;
#[cfg(feature = "script")]
use rwg_value::names::ident;

impl Document {
    // --- behaviors (ADR-0031) ---------------------------------------

    /// Register a native control under `name`; elements whose resolved
    /// `behavior:` list contains `name` get a fresh instance on the next
    /// reconcile. If the document is already styled this reconciles immediately
    /// (an "upgrade" pass over existing elements).
    pub fn register_behavior<B: Behavior + 'static>(
        &mut self,
        name: impl Into<byteyarn::Yarn>,
        factory: impl Fn(NodeId) -> B + 'static,
    ) {
        {
            let mut d = self.inner.borrow_mut();
            d.behavior_registry
                .set(name.into(), crate::behavior::boxed_factory(factory));
            if !d.styles.is_empty() && d.reconcile_behaviors(&[]) {
                d.needs_layout = true;
            }
        }
        self.drain_deferred(false);
        self.dirty_flag.set(true);
    }

    /// Call `method` on `node`'s native behaviors from Rust - what script's
    /// `el.invoke(method, ...)` reaches (ADR-0132): a `<textarea>`'s `"value"`,
    /// `"setValue"`, `"setSelectionRange"` (ADR-0141). `None` when no
    /// behavior handles it; what the behavior posts has run on return.
    pub fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[rwg_value::Value],
    ) -> Option<Result<rwg_value::Value, String>> {
        let r = self.inner.borrow_mut().behavior_invoke(node, method, args);
        self.drain_deferred(false);
        r
    }

    /// Read the script property `name` of `node`'s behaviors from Rust -
    /// what script's `el.name` reaches (ADR-0166). `None` when no behavior
    /// has it.
    pub fn get_property(&mut self, node: NodeId, name: &str) -> Option<rwg_value::Value> {
        let r = self.inner.borrow_mut().behavior_get_property(node, name);
        self.drain_deferred(false);
        r
    }

    /// Set the script property `name` of `node`'s behaviors from Rust -
    /// `el.name = value` (ADR-0166). `None` when no behavior has it.
    pub fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &rwg_value::Value,
    ) -> Option<Result<(), String>> {
        let r = self
            .inner
            .borrow_mut()
            .behavior_set_property(node, name, value);
        self.drain_deferred(false);
        r
    }

    /// Attach a native control to every element matching `selector` - the
    /// Rust-only counterpart to a `behavior:` CSS rule (ADR-0031), for
    /// decorating standard elements (`a[href]`, form controls, scroll panels)
    /// without touching a stylesheet. Re-evaluated on every restyle. Errors
    /// only on a selector syntax error.
    pub fn attach_behavior<B: Behavior + 'static>(
        &mut self,
        selector: &str,
        factory: impl Fn(NodeId) -> B + 'static,
    ) -> Result<(), rwg_css::selector::SelectorParseError> {
        let list = rwg_css::selector::parse_selector_list(selector)?;
        {
            let mut d = self.inner.borrow_mut();
            let id = d.next_behavior_rule_id;
            d.next_behavior_rule_id += 1;
            d.behavior_rules.push(crate::behavior::BehaviorRule {
                id,
                source: selector.to_string(),
                list,
                factory: crate::behavior::boxed_factory(factory),
            });
            if !d.styles.is_empty() && d.reconcile_behaviors(&[]) {
                d.needs_layout = true;
            }
        }
        self.drain_deferred(false);
        self.dirty_flag.set(true);
        Ok(())
    }

    /// Labels of the behaviors currently attached to `node` (test /
    /// diagnostics): a `behavior:` name, or `@<selector>` for an
    /// [`attach_behavior`](Self::attach_behavior) rule.
    pub fn behaviors_of(&self, node: NodeId) -> Vec<String> {
        let d = self.inner.borrow();
        d.behaviors
            .get(&node)
            .map(|v| {
                v.iter()
                    .map(|a| match &a.key {
                        crate::behavior::BehaviorKey::Named(y) => y.to_string(),
                        crate::behavior::BehaviorKey::Rule(id) => d
                            .behavior_rules
                            .iter()
                            .find(|r| r.id == *id)
                            .map(|r| r.source.clone())
                            .or_else(|| crate::host::behavior_rule_source(*id))
                            .map_or_else(|| format!("@rule#{id}"), |s| format!("@{s}")),
                        #[cfg(feature = "script")]
                        crate::behavior::BehaviorKey::Component(k) => match &k.ns {
                            Some(ns) => format!("<{} ns={ns}>", k.tag),
                            None => format!("<{}>", k.tag),
                        },
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Run every queued behavior action against `self`, repeating while new
    /// ones are queued. No `inner` borrow is held while an action runs, so it
    /// may freely mutate the document / dispatch events. `default_prevented`
    /// skips [`BehaviorCtx::post_default_action`] entries (a listener cancelled
    /// the DOM default); pass `false` outside an event. Replacing the page
    /// discards the remaining actions captured under the old generation.
    pub(crate) fn drain_deferred(&mut self, mut default_prevented: bool) {
        loop {
            let (batch, generation) = {
                let mut d = self.inner.borrow_mut();
                (std::mem::take(&mut d.deferred), d.lifecycle.generation)
            };
            if batch.is_empty() {
                break;
            }
            for a in batch {
                if a.is_default_action && default_prevented {
                    continue;
                }
                (a.run)(self);
                if self.inner.borrow().lifecycle.generation != generation {
                    // Remaining actions captured the previous page's nodes.
                    // Even the last action can supersede the old event veto.
                    default_prevented = false;
                    break;
                }
            }
        }
        self.reap_script_side();
    }

    /// Drop the QuickJS listeners of every DOM node freed by a structural
    /// mutation since the last call (queued in `DocInner::removed_node_keys` by
    /// `reap_nodes`). Runs out of the `DocInner` borrow - the universal
    /// post-turn hook for `Document::set_inner_html`, `drain_deferred` (so
    /// event / behavior / component callbacks are covered) and
    /// `run_document_scripts`. No-op without the `script` feature (review2 P0).
    ///
    /// Also hands JS the current native methods of every node whose
    /// behaviors changed (ADR-0132), so `el.echo()` appears once the
    /// declaring behavior attaches and goes away when it detaches.
    pub(crate) fn reap_script_side(&mut self) {
        #[cfg(feature = "script")]
        {
            let running = self.script.is_some();
            let (keys, methods) = {
                let mut d = self.inner.borrow_mut();
                let keys = std::mem::take(&mut d.removed_node_keys);
                let nodes = std::mem::take(&mut d.native_method_nodes);
                // no runtime yet: `enable_script` sends every node's list
                // when it starts
                let methods: Vec<(u64, Vec<String>)> = if running {
                    nodes
                        .into_iter()
                        .map(|n| (node_to_u64(n), d.native_methods(n)))
                        .collect()
                } else {
                    Vec::new()
                };
                (keys, methods)
            };
            if let Some(s) = &self.script {
                for k in keys {
                    s.drop_node_listeners(k);
                }
            }
            self.send_native_methods(methods);
            // last: an observer's callback sees the elements' native
            // methods and properties, a `<textarea>`'s `selectionStart`
            // included, from its first report (ADR-0179)
            self.deliver_observations();
        }
    }

    /// Hand the script's observers what they watch (ADR-0179): the DOM
    /// changes recorded under watched nodes, then the boxes that changed
    /// size. A callback that changes more is answered in the same call, a
    /// bounded number of rounds; what's left waits for the next turn.
    #[cfg(feature = "script")]
    pub(crate) fn deliver_observations(&mut self) {
        use rwg_value::Value;
        for _ in 0..16 {
            let Some(s) = &self.script else { return };
            let (muts, sizes) = {
                let mut d = self.inner.borrow_mut();
                (d.take_mutation_values(), std::mem::take(&mut d.resize_log))
            };
            if muts.is_none() && sizes.is_empty() {
                return;
            }
            if let Some(raw) = muts
                && let Err(e) = s.call("__rwgDeliverMutations", &[raw])
            {
                self.diagnostics.emit(Diagnostic::new(
                    DiagnosticLevel::Error,
                    "engine.script",
                    format!("MutationObserver delivery: {e}"),
                ));
            }
            if !sizes.is_empty() {
                let raw = sizes
                    .iter()
                    .map(|&(n, b)| {
                        let mut v = vec![Value::Float(node_to_u64(n) as f64)];
                        v.extend(b.iter().map(|&x| Value::Float(x as f64)));
                        Value::Array(v)
                    })
                    .collect();
                if let Err(e) = s.call("__rwgDeliverResizes", &[Value::Array(raw)]) {
                    self.diagnostics.emit(Diagnostic::new(
                        DiagnosticLevel::Error,
                        "engine.script",
                        format!("ResizeObserver delivery: {e}"),
                    ));
                }
            }
            s.run_jobs();
        }
    }

    /// Run one end of a script component's lifecycle on the live document - a
    /// [`behavior::ScriptComponent`] `post`s this because the script engine
    /// lives on `Document`, not `DocInner`. `Attached` does `new Class(node)` +
    /// identity + `attached()`; `Detached` does `detached()` + identity evict
    /// (ADR-0032).
    #[cfg(feature = "script")]
    pub(crate) fn component_lifecycle(
        &mut self,
        key: &crate::behavior::ComponentKey,
        node: NodeId,
        phase: crate::behavior::ComponentPhase,
    ) {
        let Some(s) = &self.script else { return };
        let nid = node_to_u64(node);
        match phase {
            crate::behavior::ComponentPhase::Attached => {
                // An earlier deferred callback can remove this host.
                if self.inner.borrow().lifecycle.unloaded
                    || self.inner.borrow().dom.get(node).is_none()
                {
                    return;
                }
                let key_str = rwg_script::component_key(
                    key.ns.as_ref().map(byteyarn::Yarn::as_str),
                    key.tag.as_str(),
                );
                let outcome = s.component_attach(&key_str, nid);
                let reason = match outcome {
                    Ok(rwg_script::ComponentAttach::Ok) => None,
                    Ok(rwg_script::ComponentAttach::NoClass) => Some("class not registered"),
                    Ok(rwg_script::ComponentAttach::CtorThrew) => Some("constructor threw"),
                    Ok(rwg_script::ComponentAttach::ThisThrew) => Some("this() threw"),
                    Ok(rwg_script::ComponentAttach::AttachedThrew) => Some("attached() threw"),
                    Ok(rwg_script::ComponentAttach::RenderThrew) => Some("render() threw"),
                    Err(e) => {
                        self.diagnostics.emit(Diagnostic::new(
                            DiagnosticLevel::Error,
                            "engine.component",
                            format!("component attach ({key_str}): {e}"),
                        ));
                        Some("attach eval error")
                    }
                };
                let mut d = self.inner.borrow_mut();
                d.component_failures.retain(|(n, _)| *n != node);
                if let Some(r) = reason {
                    self.diagnostics.emit(Diagnostic::new(
                        DiagnosticLevel::Warn,
                        "engine.component",
                        format!("<{key_str}> component: {r}"),
                    ));
                    d.component_failures.push((node, r));
                }
            }
            crate::behavior::ComponentPhase::Detached => {
                let _ = s.component_detach(nid);
                self.inner
                    .borrow_mut()
                    .component_failures
                    .retain(|(n, _)| *n != node);
            }
        }
    }

    /// Deferred from [`behavior::ScriptComponent::attribute_changed`]: call the
    /// component instance's `attributeChanged(name, old, new)`, if it has one.
    #[cfg(feature = "script")]
    pub(crate) fn component_attr_changed(
        &mut self,
        node: NodeId,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) {
        if let Some(s) = &self.script {
            let _ = s.component_attr_changed(node_to_u64(node), name, old, new);
        }
    }

    #[cfg(feature = "script")]
    pub(crate) fn run_document_scripts(&mut self) {
        self.collect_document_scripts();
        self.advance_document_assets();
        self.resolve_components();
    }

    /// Bind any unknown tags in the tree to script-component classes (ADR-0032).
    /// Called after the document's `<script>`s run. Each distinct `(tag, ns=)`
    /// among unresolved-tag elements is probed once; a hit is recorded in
    /// `DocInner::resolved_components` and (if styles already exist) reconciled
    /// immediately, otherwise the first `pump` picks it up.
    #[cfg(feature = "script")]
    pub(crate) fn resolve_components(&mut self) {
        if self.script.is_none() {
            return;
        }
        let pairs: Vec<(String, Option<String>)> = {
            let d = self.inner.borrow();
            if d.unresolved_tags.is_empty() {
                return;
            }
            let mut set: HashSet<(String, Option<String>)> = HashSet::new();
            for n in d.dom.descendants_iter(d.root) {
                if let Some(e) = d.dom.node(n).as_element()
                    && d.unresolved_tags.contains(e.name.as_str())
                    && !d.jsx_components.contains(&n)
                {
                    let ns = d.dom.get_attribute(n, ident::NS).map(str::to_string);
                    set.insert((e.name.to_string(), ns));
                }
            }
            set.into_iter().collect()
        };

        let mut newly: Vec<crate::behavior::ComponentKey> = Vec::new();
        for (tag, ns) in pairs {
            let key = crate::behavior::ComponentKey {
                tag: byteyarn::Yarn::copy(&tag),
                ns: ns.as_deref().map(byteyarn::Yarn::copy),
            };
            if self.inner.borrow().resolved_components.contains(&key) {
                continue;
            }
            let s = self.script.as_ref().unwrap();
            match s.resolve_component(ns.as_deref(), &tag) {
                Ok(rwg_script::ComponentResolution::Registered) => newly.push(key),
                Ok(rwg_script::ComponentResolution::NotAComponent) if ns.is_some() => {
                    self.diagnostics.emit(Diagnostic::new(
                        DiagnosticLevel::Warn,
                        "engine.component",
                        format!(
                            "<{tag} ns=\"{}\"> resolved to a value that is not an Element subclass",
                            ns.as_deref().unwrap()
                        ),
                    ));
                }
                Ok(
                    rwg_script::ComponentResolution::Missing
                    | rwg_script::ComponentResolution::Invalid,
                ) if ns.is_some() => {
                    self.diagnostics.emit(Diagnostic::new(
                        DiagnosticLevel::Warn,
                        "engine.component",
                        format!(
                            "<{tag} ns=\"{}\"> - no component class found",
                            ns.as_deref().unwrap()
                        ),
                    ));
                }
                _ => {}
            }
        }
        if newly.is_empty() {
            return;
        }
        {
            let mut d = self.inner.borrow_mut();
            for k in newly {
                d.resolved_components.insert(k);
            }
            // Immediate upgrade only once styles exist (post-`set_inner_html`);
            // during `load_html` the first pump's reconcile does it.
            if !d.styles.is_empty() && d.reconcile_behaviors(&[]) {
                d.needs_layout = true;
            }
        }
        self.drain_deferred(false);
        self.dirty_flag.set(true);
    }
}

/// `<textarea>` highlighting and marks (ADR-0141 section 5, section 7).
#[cfg(feature = "textarea")]
impl Document {
    /// Highlight the `<textarea>` `node` with `h` (ADR-0141 section 5): its runs'
    /// classes style the text through `textarea run.<class>`, its line
    /// classes through `textarea line.<class>`. Replaces a highlighter set
    /// before, from Rust or script.
    pub fn set_highlighter<H: crate::highlight::Highlighter>(&mut self, node: NodeId, h: H) {
        let mut d = self.inner.borrow_mut();
        d.hl_generation += 1;
        let g = d.hl_generation;
        d.highlighters.insert(node, (g, Rc::new(h)));
        if !d.paint_dirty.contains(&node) {
            d.paint_dirty.push(node);
        }
        drop(d);
        self.dirty_flag.set(true);
    }

    /// Set the mark layer `layer` of the `<textarea>` `node` (ADR-0141 section 7),
    /// replacing what it held: style marks add classes to the text, insert
    /// and replace marks show widgets. Ranges are bytes of the text as it
    /// was at `version` ([`textarea_version`](Self::textarea_version) then;
    /// `None` = now), moved through the edits since; a version too old to
    /// map is reported to the diagnostics and the layer is left as it was.
    pub fn set_marks(
        &mut self,
        node: NodeId,
        layer: &str,
        version: Option<u64>,
        marks: Vec<crate::highlight::Mark>,
    ) {
        self.queue_marks(node, layer, version, Some(marks));
    }

    /// Remove the mark layer `layer` of the `<textarea>` `node`.
    pub fn clear_marks(&mut self, node: NodeId, layer: &str) {
        self.queue_marks(node, layer, None, None);
    }

    /// The `<textarea>` `node`'s text version: bumped by every change, the
    /// version marks are computed against (ADR-0141 section 7).
    pub fn textarea_version(&mut self, node: NodeId) -> Option<u64> {
        match self.invoke(node, "version", &[]) {
            Some(Ok(v)) => v.as_f64().map(|f| f as u64),
            _ => None,
        }
    }

    pub(crate) fn queue_marks(
        &mut self,
        node: NodeId,
        layer: &str,
        version: Option<u64>,
        marks: Option<Vec<crate::highlight::Mark>>,
    ) {
        let mut d = self.inner.borrow_mut();
        d.mark_ops
            .entry(node)
            .or_default()
            .push((layer.to_string(), version, marks));
        if !d.paint_dirty.contains(&node) {
            d.paint_dirty.push(node);
        }
        drop(d);
        self.dirty_flag.set(true);
    }

    /// Stop highlighting the `<textarea>` `node` from Rust.
    pub fn clear_highlighter(&mut self, node: NodeId) {
        let mut d = self.inner.borrow_mut();
        if d.highlighters.remove(&node).is_some() {
            d.hl_generation += 1;
            if !d.paint_dirty.contains(&node) {
                d.paint_dirty.push(node);
            }
        }
        drop(d);
        self.dirty_flag.set(true);
    }

    /// Run the script highlighter batches the frame queued (ADR-0141 section 5),
    /// with no `inner` borrow held, and leave their answers for the
    /// textareas' next frame.
    #[cfg(feature = "script")]
    pub(crate) fn run_script_highlights(&mut self) {
        let batches = std::mem::take(&mut self.inner.borrow_mut().hl_batches);
        let Some(s) = &self.script else { return };
        for b in batches {
            let texts = b.texts.clone();
            let Ok(v) = s.highlight_lines(node_to_u64(b.node), &b.state, b.texts) else {
                continue;
            };
            let lines = crate::highlight::script_lines(&v, &texts);
            let mut d = self.inner.borrow_mut();
            d.hl_answers
                .entry(b.node)
                .or_default()
                .push(crate::highlight::ScriptAnswer {
                    generation: b.generation,
                    first_line: b.first_line,
                    lines,
                });
            if !d.paint_dirty.contains(&b.node) {
                d.paint_dirty.push(b.node);
            }
        }
    }
}
