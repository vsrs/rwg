//! Static graph loading through the host's workers, before QuickJS linking.
//! Module state belongs to one page realm (ADR-0319).
use super::*;
use std::collections::{HashMap, HashSet, VecDeque};

struct Entry {
    source: Option<ScriptSource>,
    base: String,
    dependencies: Vec<String>,
    failed: bool,
}

// A URL can be imported privately and later requested by a component script.
struct Root {
    node: NodeId,
    name: String,
    component: bool,
}

pub(super) struct ModuleQueue {
    roots: VecDeque<Root>,
    entries: HashMap<String, Entry>,
    bytes: usize,
    limits: ModuleLimits,
}

enum Status {
    Loading,
    Ready,
    Failed,
}

impl ModuleQueue {
    pub(super) fn new(limits: ModuleLimits) -> Self {
        Self {
            roots: VecDeque::new(),
            entries: HashMap::new(),
            bytes: 0,
            limits,
        }
    }
    pub(super) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub(super) fn push(
        &mut self,
        node: NodeId,
        source: ScriptSource,
        base: Option<&Url>,
        component: bool,
    ) -> Result<(), String> {
        let (name, base) = match &source {
            ScriptSource::External(url) => (url.to_string(), url.to_string()),
            ScriptSource::Inline(_) => (
                format!("rwg-inline:{}", self.roots.len()),
                base.map(Url::to_string)
                    .unwrap_or_else(|| "about:blank".into()),
            ),
        };
        if !self.entries.contains_key(&name) && self.entries.len() >= self.limits.max_modules {
            return Err(format!(
                "module graph exceeds {} modules",
                self.limits.max_modules
            ));
        }
        self.entries.entry(name.clone()).or_insert(Entry {
            source: Some(source),
            base,
            dependencies: Vec::new(),
            failed: false,
        });
        self.roots.push_back(Root {
            node,
            name,
            component,
        });
        Ok(())
    }

    fn fail(&mut self, doc: &Document, name: &str, message: impl std::fmt::Display) {
        let entry = self.entries.get_mut(name).unwrap();
        entry.source = None;
        entry.failed = true;
        error(&doc.diagnostics, format!("{name}: {message}"));
    }

    pub(super) fn prepare(&mut self, doc: &mut Document) {
        if doc.script.is_none()
            && let Err(e) = doc.enable_script()
        {
            for name in self.entries.keys().cloned().collect::<Vec<_>>() {
                self.fail(doc, &name, &e);
            }
            return;
        }
        let doc_id = doc.inner.borrow().doc_id;
        loop {
            let pending = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.source.is_some())
                .map(|(name, _)| name.clone())
                .collect::<Vec<_>>();
            let mut progressed = false;
            for name in pending {
                let entry = &self.entries[&name];
                let source = match entry.source.as_ref().unwrap() {
                    ScriptSource::Inline(source) => {
                        if source.len() > self.limits.max_source_bytes {
                            self.fail(doc, &name, "module exceeds configured source-byte limit");
                            progressed = true;
                            continue;
                        }
                        ScriptCode::Source(source.clone())
                    }
                    ScriptSource::External(url) => match doc.resource(url) {
                        ResourceState::Loading => continue,
                        ResourceState::Failed(e) => {
                            self.fail(doc, &name, e);
                            progressed = true;
                            continue;
                        }
                        ResourceState::Ready(response) => {
                            if response.bytes.len() > self.limits.max_source_bytes {
                                self.fail(
                                    doc,
                                    &name,
                                    "module exceeds configured source-byte limit",
                                );
                                progressed = true;
                                continue;
                            }
                            match script_code(&response, true, self.limits.max_source_bytes) {
                                Ok(source) => source,
                                Err(e) => {
                                    self.fail(doc, &name, e);
                                    progressed = true;
                                    continue;
                                }
                            }
                        }
                    },
                };
                progressed = true;
                if self.bytes.saturating_add(source.len()) > self.limits.max_total_source_bytes {
                    self.fail(
                        doc,
                        &name,
                        format!(
                            "module graph exceeds {} total source bytes",
                            self.limits.max_total_source_bytes
                        ),
                    );
                    continue;
                }
                self.bytes += source.len();
                let script = doc.script.as_ref().unwrap();
                let compiled = match source {
                    ScriptCode::Source(source) => {
                        script.compile_module(&name, &source, &entry.base)
                    }
                    ScriptCode::Bytecode(bytes) => {
                        script.compile_module_bytecode(&name, &bytes, &entry.base)
                    }
                };
                match compiled {
                    Err(e) => self.fail(doc, &name, e),
                    Ok(dependencies) => {
                        self.entries.get_mut(&name).unwrap().source = None;
                        for dependency in &dependencies {
                            if self.entries.contains_key(dependency) {
                                continue;
                            }
                            if self.entries.len() >= self.limits.max_modules {
                                self.fail(
                                    doc,
                                    &name,
                                    format!(
                                        "module graph exceeds {} modules",
                                        self.limits.max_modules
                                    ),
                                );
                                break;
                            }
                            let url = Url::parse(dependency).expect("module resolver returns URLs");
                            host::prefetch_resource(doc_id, &url);
                            self.entries.insert(
                                dependency.clone(),
                                Entry {
                                    source: Some(ScriptSource::External(url)),
                                    base: dependency.clone(),
                                    dependencies: Vec::new(),
                                    failed: false,
                                },
                            );
                        }
                        self.entries.get_mut(&name).unwrap().dependencies = dependencies;
                    }
                }
            }
            if !progressed {
                break;
            }
        }
    }

    fn status(&self, root: &str) -> Status {
        let mut visited = HashSet::new();
        let mut pending = vec![root];
        let mut loading = false;
        while let Some(name) = pending.pop() {
            if !visited.insert(name) {
                continue;
            }
            let Some(entry) = self.entries.get(name) else {
                return Status::Failed;
            };
            if entry.failed {
                return Status::Failed;
            }
            loading |= entry.source.is_some();
            pending.extend(entry.dependencies.iter().map(String::as_str));
        }
        if loading {
            Status::Loading
        } else {
            Status::Ready
        }
    }

    pub(super) fn execute(&mut self, doc: &mut Document) -> bool {
        while let Some(root) = self.roots.front() {
            let name = &root.name;
            let connected = {
                let d = doc.inner.borrow();
                d.dom.ancestors(root.node).any(|n| n == d.root)
            };
            if connected {
                match self.status(name) {
                    Status::Loading => return false,
                    Status::Failed => {}
                    Status::Ready => {
                        let engine = doc.script.as_ref().unwrap();
                        let result = if root.component {
                            engine.evaluate_component_module(name)
                        } else {
                            engine.evaluate_module(name)
                        };
                        if let Err(e) = result {
                            error(&doc.diagnostics, format!("{name}: {e}"));
                        }
                        doc.reap_script_side();
                    }
                }
            }
            self.roots.pop_front();
        }
        true
    }
}
