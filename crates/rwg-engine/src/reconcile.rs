//! Native behaviors (ADR-0031): matching each element's resolved
//! `behavior:` list against what's attached, the per-frame `on_frame` hook,
//! detaching from removed nodes, and `invoke` routing (ADR-0132).

use super::*;
#[cfg(feature = "script")]
use rwg_value::names::ident;

impl DocInner {
    /// Run [`Behavior::on_frame`] for `node`'s behaviors - once per pump, for
    /// every element that has one (the one place a control may measure text).
    /// The list is lifted out so a [`behavior::BehaviorFrameCtx`] can borrow
    /// the rest of `self` (same trick as `fire_attribute_changed`).
    pub(crate) fn run_behavior_frame(&mut self, node: NodeId, measure: &mut dyn TextMeasure) {
        let Some(mut list) = self.behaviors.remove(&node) else {
            return;
        };
        for a in &mut list {
            a.ctl.on_frame(&mut behavior::BehaviorFrameCtx {
                d: &mut *self,
                measure: &mut *measure,
                node,
            });
        }
        self.behaviors.insert(node, list);
    }

    /// Attach / detach native controls so every element's set matches its
    /// resolved `behavior:` list (ADR-0031). `roots` empty => the whole document
    /// (a full restyle); otherwise each subtree that was restyled. Returns
    /// whether anything changed - the caller then forces a relayout.
    ///
    /// The behaviors an element should have right now: `behavior:` CSS names
    /// that resolve in the registry (in list order), then every
    /// [`attach_behavior`](Document::attach_behavior) rule whose selector
    /// matches (in registration order).
    pub(crate) fn wanted_behaviors(
        &self,
        n: NodeId,
        host_rules: &[Rc<behavior::BehaviorRule>],
    ) -> Vec<(behavior::BehaviorKey, behavior::BehaviorFactory)> {
        use behavior::BehaviorKey;
        let mut out: Vec<(BehaviorKey, behavior::BehaviorFactory)> = Vec::new();
        if let Some(s) = self.styles.get(&n) {
            for name in &s.rare().behavior {
                // the document's own, then the host's (ADR-0213)
                if let Some(f) = self
                    .behavior_registry
                    .get(name)
                    .or_else(|| crate::host::behavior(name))
                {
                    out.push((BehaviorKey::Named(name.clone()), f));
                }
            }
        }
        for rule in self
            .behavior_rules
            .iter()
            .chain(host_rules.iter().map(|r| &**r))
        {
            if self.dom.matches(n, &rule.list) {
                out.push((BehaviorKey::Rule(rule.id), rule.factory.clone()));
            }
        }
        // resolved script components (ADR-0032): the element's tag + `ns=` attr
        // key into `resolved_components`.
        #[cfg(feature = "script")]
        {
            let jsx = self.jsx_components.contains(&n);
            if (!self.resolved_components.is_empty() || jsx)
                && let Some(e) = self.dom.node(n).as_element()
            {
                let key = behavior::ComponentKey {
                    tag: e.name.clone(),
                    // Explicit JSX constructors do not depend on namespace inputs.
                    ns: if jsx {
                        None
                    } else {
                        self.dom
                            .get_attribute(n, ident::NS)
                            .map(byteyarn::Yarn::copy)
                    },
                };
                if jsx || self.resolved_components.contains(&key) {
                    let k = key.clone();
                    let f: behavior::BehaviorFactory = Rc::new(move |_n| {
                        Box::new(behavior::ScriptComponent::new(k.clone())) as Box<dyn Behavior>
                    });
                    out.push((BehaviorKey::Component(key), f));
                }
            }
        }
        out
    }

    /// Diffs the wanted behavior-name list against what's attached: order in
    /// the list is preserved, `detached` runs before `attached`, an
    /// unregistered name is silently skipped.
    pub(crate) fn reconcile_behaviors(&mut self, roots: &[NodeId]) -> bool {
        if self.lifecycle.unloaded {
            return false;
        }
        // the host's rules (ADR-0213); its named behaviors, the built-ins
        // among them, are looked up per element below
        let host_rules = crate::host::behavior_rules();
        let full = roots.is_empty();

        // Cheap alloc-free pre-scan: is there any element in scope that wants a
        // behavior or already has one? The common restyle (a `:hover` on a doc
        // with no `behavior:` rules) bails here without allocating. Any
        // `attach_behavior` rule forces the full pass (its match set is unknown
        // without checking every element).
        let wants_or_has = |d: &Self, n: NodeId| {
            d.styles
                .get(&n)
                .is_some_and(|s| !s.rare().behavior.is_empty())
                || d.behaviors.contains_key(&n)
        };
        let has_rules = !self.behavior_rules.is_empty() || !host_rules.is_empty();
        #[cfg(feature = "script")]
        let has_components =
            !self.jsx_components.is_empty() || !self.resolved_components.is_empty();
        #[cfg(not(feature = "script"))]
        let has_components = false;
        let has_work = has_rules
            || has_components
            || if full {
                self.styles.values().any(|s| !s.rare().behavior.is_empty())
                    || !self.behaviors.is_empty()
            } else {
                roots.iter().any(|&r| {
                    std::iter::once(r)
                        .chain(self.dom.descendants_iter(r))
                        .any(|n| wants_or_has(self, n))
                })
            };
        if !has_work {
            return false;
        }

        let scope: Vec<NodeId> = if full {
            let b = self.body();
            std::iter::once(b)
                .chain(self.dom.descendants_iter(b))
                .filter(|&n| self.dom.node(n).is_element())
                .collect()
        } else {
            roots
                .iter()
                .flat_map(|&r| std::iter::once(r).chain(self.dom.descendants_iter(r)))
                .filter(|&n| self.dom.node(n).is_element())
                .collect()
        };

        let dirty = self.dirty_flag.clone();
        let mut changed = false;

        for n in scope {
            // An immediate resolver upgrade can precede the new subtree's
            // first restyle. Wait for it rather than attach then classify the
            // unstyled host as dead in the full-pass cleanup below.
            if !self.styles.contains_key(&n) {
                continue;
            }
            let want = self.wanted_behaviors(n, &host_rules);
            let same = match self.behaviors.get(&n) {
                None => want.is_empty(),
                Some(have) => {
                    have.len() == want.len()
                        && have.iter().zip(&want).all(|(a, (k, _))| a.key == *k)
                }
            };
            if same {
                continue;
            }

            let mut list = self.behaviors.remove(&n).unwrap_or_default();
            #[cfg(feature = "script")]
            let had_methods = declares_methods(&list);
            // detach the ones no longer wanted
            let mut i = 0;
            while i < list.len() {
                if want.iter().any(|(k, _)| *k == list[i].key) {
                    i += 1;
                } else {
                    let mut a = list.remove(i);
                    let mut ctx = behavior::BehaviorCtx {
                        d: &mut *self,
                        dirty: &dirty,
                    };
                    a.ctl.detached(n, &mut ctx);
                    changed = true;
                }
            }
            // attach the newly wanted ones, in `want` order (named first, then
            // selector rules)
            for (key, factory) in &want {
                if list.iter().any(|a| a.key == *key) {
                    continue;
                }
                let mut ctl = factory(n);
                let states = |d: &Self| {
                    d.dom
                        .node(n)
                        .as_element()
                        .map(|e| (e.states, e.custom_states.clone()))
                };
                let before = states(self);
                {
                    let mut ctx = behavior::BehaviorCtx {
                        d: &mut *self,
                        dirty: &dirty,
                    };
                    ctl.attached(n, &mut ctx);
                }
                // a state set from markup on attach (`checked`) wants a
                // restyle the pass that attached can't give: it has restyled
                // already, and clears its marks after layout (ADR-0199)
                if states(self) != before {
                    self.restyle_next.push(n);
                }
                list.push(behavior::Attached {
                    key: key.clone(),
                    ctl,
                });
                changed = true;
            }
            // Retained instances keep their identity and lifecycle, but their
            // dispatch order still follows the current CSS/rule order.
            let out_of_order = list
                .iter()
                .zip(&want)
                .any(|(attached, (key, _))| attached.key != *key);
            if out_of_order {
                list.sort_by_key(|attached| {
                    want.iter()
                        .position(|(key, _)| *key == attached.key)
                        .unwrap_or(usize::MAX)
                });
                changed = true;
            }
            #[cfg(feature = "script")]
            if had_methods || declares_methods(&list) {
                self.queue_native_methods(n);
            }
            if !list.is_empty() {
                self.behaviors.insert(n, list);
            }
        }

        // detach behaviors on elements that left the tree (their style entry is
        // gone after a full restyle; a subtree restyle keeps every entry, so a
        // scoped removal is handled eagerly by `detach_behaviors_on` instead).
        if full {
            let dead: Vec<NodeId> = self
                .behaviors
                .keys()
                .copied()
                .filter(|n| !self.styles.contains_key(n))
                .collect();
            if !dead.is_empty() {
                self.detach_behaviors_on(&dead);
                changed = true;
            }
        }

        changed
    }

    /// Ownership cleanup for a set of nodes **about to be freed** (a structural
    /// JS / API mutation). Runs `Behavior::detached`, drops native event
    /// listeners, and - with the `script` feature - queues the node keys in
    /// [`removed_node_keys`](Self::removed_node_keys) so `Document` can drop
    /// their QuickJS listeners once the current call unwinds (the script engine
    /// lives on `Document`, not here). One protocol for every structural path
    /// (review2 P0). Call **before** the `dom` op frees the nodes.
    pub(crate) fn reap_nodes(&mut self, doomed: &[NodeId]) {
        if doomed.is_empty() {
            return;
        }
        // Template contents are owned by their elements, but are deliberately
        // absent from the ordinary DOM traversal. Reap listeners/wrappers too.
        #[cfg(any(feature = "table", feature = "vtree"))]
        let owned = {
            let mut owned = doomed.to_vec();
            let mut i = 0;
            while i < owned.len() {
                if let Some(content) = self.dom.template_content(owned[i]) {
                    owned.push(content);
                    owned.extend(self.dom.descendants_iter(content));
                }
                i += 1;
            }
            owned
        };
        #[cfg(any(feature = "table", feature = "vtree"))]
        let doomed = owned.as_slice();
        self.popup_nodes_removed(doomed);
        #[cfg(feature = "table")]
        self.reap_table_nodes(doomed);
        self.detach_behaviors_on(doomed);
        for &n in doomed {
            #[cfg(feature = "table")]
            self.tables.remove(&n);
            #[cfg(feature = "table")]
            self.table_interactions.remove(&n);
            #[cfg(feature = "script")]
            self.jsx_components.remove(&n);
            // Only permanent removal reaches this point. A scoped cascade
            // leaves unrelated entries intact, including dead generations.
            self.styles.remove(&n);
            self.listeners.remove_node(n);
            self.pending_images.remove(&n);
            #[cfg(feature = "script")]
            self.removed_node_keys.push(rwg_dom::node_key(n));
        }
    }

    /// Run [`Behavior::detached`] and drop every behavior attached to any of
    /// `nodes`. Used by the reconcile's full-pass tree-left cleanup and by
    /// [`reap_nodes`](Self::reap_nodes).
    pub(crate) fn detach_behaviors_on(&mut self, nodes: &[NodeId]) {
        let dirty = self.dirty_flag.clone();
        for &n in nodes {
            let Some(mut list) = self.behaviors.remove(&n) else {
                continue;
            };
            #[cfg(feature = "script")]
            if declares_methods(&list) {
                self.queue_native_methods(n);
            }
            for a in &mut list {
                let mut ctx = behavior::BehaviorCtx {
                    d: &mut *self,
                    dirty: &dirty,
                };
                a.ctl.detached(n, &mut ctx);
            }
        }
    }

    /// Finish every old-page behavior without per-node method notifications.
    /// All controllers leave the map before any hook runs, preventing nested
    /// removals from delivering detached() twice. Reuse its allocation.
    pub(crate) fn detach_page_behaviors(&mut self) {
        let dirty = self.dirty_flag.clone();
        let mut old = std::mem::take(&mut self.behaviors);
        for (node, mut list) in old.drain() {
            for behavior in &mut list {
                let mut ctx = behavior::BehaviorCtx {
                    d: self,
                    dirty: &dirty,
                };
                behavior.ctl.detached(node, &mut ctx);
            }
        }
        debug_assert!(self.behaviors.is_empty());
        self.behaviors = old;
        #[cfg(feature = "script")]
        self.jsx_components.clear();
        #[cfg(feature = "script")]
        self.component_failures.clear();
    }

    /// `node`'s set of script-visible native methods may have changed:
    /// `Document::reap_script_side` pushes the current one to JS (ADR-0132).
    #[cfg(feature = "script")]
    fn queue_native_methods(&mut self, node: NodeId) {
        if self.lifecycle.teardown_started {
            return;
        }
        if !self.native_method_nodes.contains(&node) {
            self.native_method_nodes.push(node);
        }
    }

    /// What `node`'s behaviors give its element in script, in attach order,
    /// without repeats: the names in [`Behavior::script_methods`], then the
    /// [`Behavior::script_properties`], `.name` read-only and `:name`
    /// writable (ADR-0166) - the form `__rwgNativeMethods` takes.
    #[cfg(feature = "script")]
    pub(crate) fn native_methods(&self, node: NodeId) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let list = self.behaviors.get(&node);
        for a in list.into_iter().flatten() {
            for &m in a.ctl.script_methods() {
                if !out.iter().any(|o| o == m) {
                    out.push(m.to_string());
                }
            }
        }
        for a in list.into_iter().flatten() {
            for p in a.ctl.script_properties() {
                if !out.iter().any(|o| o.get(1..) == Some(p.name)) {
                    out.push(format!("{}{}", if p.writable { ':' } else { '.' }, p.name));
                }
            }
        }
        out
    }

    /// `el.name` for a behavior's script property (ADR-0166): the first
    /// behavior of `node` that has it answers.
    pub(crate) fn behavior_get_property(
        &mut self,
        node: NodeId,
        name: &str,
    ) -> Option<rwg_value::Value> {
        self.dom.get(node)?;
        let mut list = self.behaviors.remove(&node)?;
        let dirty = self.dirty_flag.clone();
        let mut result = None;
        for a in &mut list {
            let mut ctx = behavior::BehaviorCtx {
                d: &mut *self,
                dirty: &dirty,
            };
            result = a.ctl.get_property(node, name, &mut ctx);
            if result.is_some() {
                break;
            }
        }
        self.behaviors.insert(node, list);
        result
    }

    /// `el.name = value` for a behavior's script property (ADR-0166).
    pub(crate) fn behavior_set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &rwg_value::Value,
    ) -> Option<Result<(), String>> {
        self.dom.get(node)?;
        let mut list = self.behaviors.remove(&node)?;
        let dirty = self.dirty_flag.clone();
        let mut result = None;
        for a in &mut list {
            let mut ctx = behavior::BehaviorCtx {
                d: &mut *self,
                dirty: &dirty,
            };
            result = a.ctl.set_property(node, name, value, &mut ctx);
            if result.is_some() {
                break;
            }
        }
        self.behaviors.insert(node, list);
        result
    }

    /// Route `element.invoke(method, ...args)` to `node`'s attached
    /// behaviors (ADR-0031, ADR-0132): the first one that answers wins.
    /// `None` when none does (or the node is gone).
    pub(crate) fn behavior_invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[rwg_value::Value],
    ) -> Option<Result<rwg_value::Value, String>> {
        self.dom.get(node)?;
        let mut list = self.behaviors.remove(&node)?;
        let dirty = self.dirty_flag.clone();
        let mut result = None;
        for a in &mut list {
            let mut ctx = behavior::BehaviorCtx {
                d: &mut *self,
                dirty: &dirty,
            };
            result = a.ctl.invoke(node, method, args, &mut ctx);
            if result.is_some() {
                break;
            }
        }
        self.behaviors.insert(node, list);
        result
    }
}

/// Whether any behavior in `list` declares script methods.
#[cfg(feature = "script")]
fn declares_methods(list: &[behavior::Attached]) -> bool {
    list.iter()
        .any(|a| !a.ctl.script_methods().is_empty() || !a.ctl.script_properties().is_empty())
}
