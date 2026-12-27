//! Initial external styles and ordered classic scripts (ADR-0283).
//! All I/O uses the host cache/worker pool. No script runs under a DocInner
//! borrow. Inline-only pages keep their synchronous load path.

use super::*;
use rwg_css::parser::MediaQuery;
use rwg_value::names::ident;

#[cfg(feature = "script")]
#[path = "module_graph.rs"]
mod module_graph;

const MAX_IMPORT_DEPTH: usize = 32;
const MAX_STYLE_NODES: usize = 256;
const MAX_TEXT_BYTES: usize = 8 << 20;

pub(crate) fn resolve_url(raw: &str, base: Option<&Url>) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    Url::parse(raw).ok().or_else(|| base?.join(raw).ok())
}

fn error(diagnostics: &Diagnostics, message: impl Into<String>) {
    diagnostics.emit(Diagnostic::new(
        DiagnosticLevel::Error,
        "engine.assets",
        message,
    ));
}

fn text(response: &ResourceResponse) -> Result<&str, &'static str> {
    if response.bytes.len() > MAX_TEXT_BYTES {
        return Err("text resource exceeds 8 MiB");
    }
    std::str::from_utf8(&response.bytes)
        .map(|s| s.trim_start_matches('\u{feff}'))
        .map_err(|_| "text resource is not valid UTF-8")
}

pub(crate) fn stylesheet_link(dom: &Dom, n: NodeId) -> bool {
    dom.node(n)
        .as_element()
        .is_some_and(|e| e.name == ident::LINK)
        && dom.get_attribute(n, ident::DISABLED).is_none()
        && dom.get_attribute(n, ident::REL).is_some_and(|rel| {
            let mut words = rel.split_ascii_whitespace();
            words.clone().any(|s| s.eq_ignore_ascii_case("stylesheet"))
                && !words.any(|s| s.eq_ignore_ascii_case("alternate"))
        })
}

pub(crate) fn parse_sheet(src: &str, base: Option<&Url>, diagnostics: &Diagnostics) -> Stylesheet {
    match base {
        Some(base) => Stylesheet::parse_with_url_resolver(src, diagnostics, |url| {
            resolve_url(url, Some(base)).map(|u| u.to_string())
        }),
        None => Stylesheet::parse_with_diagnostics(src, diagnostics),
    }
}

struct StyleNode {
    url: Option<Url>,
    sheet: Option<Rc<Stylesheet>>,
    media: Option<MediaQuery>,
    children: Vec<StyleNode>,
    fetching: bool,
    settled: bool,
}

impl StyleNode {
    fn inline(sheet: Rc<Stylesheet>, media: Option<MediaQuery>) -> Self {
        Self {
            url: None,
            sheet: Some(sheet),
            media,
            children: Vec::new(),
            fetching: false,
            settled: false,
        }
    }

    fn external(url: Url, media: Option<MediaQuery>) -> Self {
        Self {
            url: Some(url),
            sheet: None,
            media,
            children: Vec::new(),
            fetching: true,
            settled: false,
        }
    }

    fn poll(
        &mut self,
        doc: host::DocId,
        base: Option<&Url>,
        ancestors: &mut Vec<Url>,
        count: &mut usize,
        diagnostics: &Diagnostics,
    ) -> bool {
        if self.settled {
            return false;
        }
        let mut changed = false;
        if self.fetching {
            let url = self.url.as_ref().expect("external sheet URL");
            match host::resource(doc, url) {
                ResourceState::Loading => return false,
                ResourceState::Ready(response) => match text(&response) {
                    Ok(src) => self.sheet = Some(Rc::new(parse_sheet(src, Some(url), diagnostics))),
                    Err(e) => error(diagnostics, format!("{url}: {e}")),
                },
                ResourceState::Failed(e) => error(diagnostics, format!("{url}: {e}")),
            }
            self.fetching = false;
            changed = true;
        }
        if let Some(url) = &self.url {
            ancestors.push(url.clone());
        }
        let base = self.url.as_ref().or(base);
        // Children are expanded once, even when all imports are invalid.
        if let Some(sheet) = &mut self.sheet
            && !sheet.imports.is_empty()
        {
            for import in std::mem::take(&mut Rc::make_mut(sheet).imports) {
                if *count >= MAX_STYLE_NODES || ancestors.len() >= MAX_IMPORT_DEPTH {
                    error(diagnostics, "CSS import expansion limit exceeded");
                    break;
                }
                let Some(url) = resolve_url(&import.url, base) else {
                    error(
                        diagnostics,
                        format!("unresolvable CSS import: {}", import.url),
                    );
                    continue;
                };
                if ancestors.contains(&url) {
                    error(diagnostics, format!("cyclic CSS import: {url}"));
                    continue;
                }
                *count += 1;
                self.children.push(Self::external(url, import.media));
            }
        }
        for child in &mut self.children {
            changed |= child.poll(doc, base, ancestors, count, diagnostics);
        }
        if self.url.is_some() {
            ancestors.pop();
        }
        self.settled = self.children.iter().all(|c| c.settled);
        changed || self.settled
    }

    fn media_changed(&self, stylist: &Stylist, before: &MediaContext) -> bool {
        self.settled
            && (self
                .media
                .as_ref()
                .is_some_and(|q| stylist.media_changed(q, before))
                || self
                    .children
                    .iter()
                    .any(|c| c.media_changed(stylist, before)))
    }

    fn flatten(&self, stylist: &Stylist, out: &mut Vec<Rc<Stylesheet>>) {
        // A sheet becomes applicable with its imports. Applying the parent
        // early would evaluate var() without variables from pending imports.
        if !self.settled || !stylist.media_matches(self.media.as_ref()) {
            return;
        }
        for child in &self.children {
            child.flatten(stylist, out);
        }
        if let Some(sheet) = &self.sheet {
            out.push(sheet.clone());
        }
    }
}

pub(crate) struct ExternalStyles {
    roots: Vec<StyleNode>,
    count: usize,
    pub(crate) pending: bool,
}

impl ExternalStyles {
    pub(crate) fn media_changed(&self, stylist: &Stylist, before: &MediaContext) -> bool {
        self.roots.iter().any(|n| n.media_changed(stylist, before))
    }

    fn from_sheets(sheets: &[Rc<Stylesheet>]) -> Self {
        Self {
            roots: sheets
                .iter()
                .map(|s| StyleNode::inline(s.clone(), None))
                .collect(),
            count: sheets.len(),
            pending: true,
        }
    }
}

impl DocInner {
    pub(crate) fn collect_document_styles(&mut self) {
        self.external_styles = None;
        self.author_sheets.clear();
        let nodes: Vec<_> = self
            .dom
            .descendants_iter(self.root)
            .filter(|&n| {
                self.dom
                    .node(n)
                    .as_element()
                    .is_some_and(|e| e.name == ident::STYLE || e.name == ident::IMG)
                    || self
                        .dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| e.name == ident::LINK)
                        && stylesheet_link(&self.dom, n)
            })
            .collect();
        for n in nodes {
            if self
                .dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::IMG)
            {
                if let Some(raw) = self.dom.get_attribute(n, ident::SRC)
                    && let Some(url) = resolve_url(raw, self.base_url.as_ref())
                {
                    host::prefetch_image(self.doc_id, &url);
                }
                continue;
            }
            let media = self
                .dom
                .get_attribute(n, ident::MEDIA)
                .filter(|s| !s.trim().is_empty())
                .map(|s| MediaQuery::new(s.to_string()));
            if self
                .dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::STYLE)
            {
                let sheet = Rc::new(parse_sheet(
                    &self.dom.text_content(n),
                    self.base_url.as_ref(),
                    &self.diagnostics,
                ));
                self.append_sheet(sheet, media);
            } else {
                self.ensure_external_styles();
                let raw = self.dom.get_attribute(n, ident::HREF).unwrap_or("");
                let node = match resolve_url(raw, self.base_url.as_ref()) {
                    Some(url) => StyleNode::external(url, media),
                    None => {
                        error(
                            &self.diagnostics,
                            format!("unresolvable stylesheet URL: {raw}"),
                        );
                        StyleNode::inline(Rc::new(Stylesheet::default()), media)
                    }
                };
                let styles = self.external_styles.as_mut().unwrap();
                styles.roots.push(node);
                styles.count += 1;
            }
        }
    }

    fn ensure_external_styles(&mut self) {
        if self.external_styles.is_none() {
            self.external_styles = Some(Box::new(ExternalStyles::from_sheets(&self.author_sheets)));
        }
    }

    pub(crate) fn append_sheet(&mut self, sheet: Rc<Stylesheet>, media: Option<MediaQuery>) {
        if !sheet.imports.is_empty() || media.is_some() {
            self.ensure_external_styles();
        }
        if let Some(styles) = &mut self.external_styles {
            styles.roots.push(StyleNode::inline(sheet, media));
            styles.count += 1;
            styles.pending = true;
        } else {
            self.author_sheets.push(sheet);
        }
    }

    pub(crate) fn poll_styles(&mut self) {
        let Some(styles) = &mut self.external_styles else {
            return;
        };
        if !styles.pending {
            return;
        }
        let mut changed = false;
        let mut ancestors = Vec::new();
        for root in &mut styles.roots {
            changed |= root.poll(
                self.doc_id,
                self.base_url.as_ref(),
                &mut ancestors,
                &mut styles.count,
                &self.diagnostics,
            );
        }
        styles.pending = !styles.roots.iter().all(|n| n.settled);
        if changed || !styles.pending {
            self.rebuild_stylist();
            self.invalidate_all();
        }
    }

    pub(crate) fn refresh_external_sheets(&mut self) {
        if let Some(styles) = &self.external_styles {
            self.author_sheets.clear();
            for root in &styles.roots {
                root.flatten(&self.stylist, &mut self.author_sheets);
            }
        }
    }
}

#[cfg(feature = "script")]
#[derive(Clone)]
enum ScriptSource {
    Inline(String),
    External(Url),
}

#[cfg(feature = "script")]
enum ScriptCode {
    Source(String),
    Bytecode(Vec<u8>),
}

#[cfg(feature = "script")]
impl ScriptCode {
    fn len(&self) -> usize {
        match self {
            Self::Source(s) => s.len(),
            Self::Bytecode(b) => b.len(),
        }
    }
}

#[cfg(feature = "script")]
fn script_code(
    response: &ResourceResponse,
    module: bool,
    limit: usize,
) -> Result<ScriptCode, String> {
    if response.bytes.len() > limit {
        return Err(format!("script resource exceeds {limit} bytes"));
    }
    let mime = response
        .content_type
        .as_deref()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap()
        .trim();
    let is_module = mime.eq_ignore_ascii_case(rwg_resources::MODULE_BYTECODE_MIME);
    let is_script = mime.eq_ignore_ascii_case(rwg_resources::SCRIPT_BYTECODE_MIME);
    if is_module || is_script {
        if is_module != module {
            return Err("bytecode kind does not match script context".into());
        }
        return Ok(ScriptCode::Bytecode(response.bytes.clone()));
    }
    std::str::from_utf8(&response.bytes)
        .map(|s| ScriptCode::Source(s.trim_start_matches('\u{feff}').to_owned()))
        .map_err(|e| format!("text resource is not valid UTF-8: {e}"))
}

#[cfg(feature = "script")]
struct ScriptTask {
    node: NodeId,
    source: ScriptSource,
    styles_before: usize,
}

#[cfg(feature = "script")]
pub(crate) struct ScriptQueue {
    tasks: std::collections::VecDeque<ScriptTask>,
    modules: Option<Box<module_graph::ModuleQueue>>,
}

impl Document {
    /// Configure budgets for module graphs in subsequent `load_html` calls.
    /// Existing loads retain the limits they started with. Rust-side settings
    /// survive page replacement; zero max_modules disables module entries.
    #[cfg(feature = "script")]
    pub fn set_module_limits(&mut self, limits: ModuleLimits) {
        self.module_limits = limits;
    }

    /// Configured budgets for the next page's JavaScript module graphs.
    #[cfg(feature = "script")]
    pub fn module_limits(&self) -> ModuleLimits {
        self.module_limits
    }
    /// URL used to resolve this page's relative resource references. Set it
    /// before loading HTML; it is retained across `load_html` calls.
    pub fn set_base_url(&mut self, url: Url) {
        self.inner.borrow_mut().base_url = Some(url);
    }

    /// The explicitly configured document base URL, if any.
    pub fn base_url(&self) -> Option<Url> {
        self.inner.borrow().base_url.clone()
    }

    /// Load HTML with a base URL for relative JS, CSS and image references.
    pub fn load_html_with_base(&mut self, src: &str, base: Url) {
        let generation = self.inner.borrow().lifecycle.generation;
        self.finish_unload(UnloadReason::Load);
        if self.inner.borrow().lifecycle.generation != generation {
            return;
        }
        self.set_base_url(base);
        self.load_html(src);
    }

    /// Initial styles and ordered scripts have settled, including failures.
    /// Images do not delay this state. `WindowBuilder::on_ready` is an earlier
    /// host setup callback; use `DOMContentLoaded` for resource readiness.
    pub fn is_ready(&self) -> bool {
        self.inner.borrow().initial_ready
    }

    #[cfg(feature = "script")]
    pub(crate) fn collect_document_scripts(&mut self) {
        let d = self.inner.borrow();
        let mut tasks = std::collections::VecDeque::new();
        let mut modules = module_graph::ModuleQueue::new(self.module_limits);
        let mut styles_before = 0;
        for n in d.dom.descendants_iter(d.root) {
            let Some(e) = d.dom.node(n).as_element() else {
                continue;
            };
            if e.name == ident::STYLE || e.name == ident::LINK && stylesheet_link(&d.dom, n) {
                styles_before += 1;
            }
            if e.name != ident::SCRIPT {
                continue;
            }
            let kind = d.dom.get_attribute(n, ident::TYPE).unwrap_or("").trim();
            let is_module = kind.eq_ignore_ascii_case("module");
            if !is_module && d.dom.get_attribute(n, ident::NOMODULE).is_some() {
                continue;
            }
            if !is_module
                && !kind.is_empty()
                && ![
                    "text/javascript",
                    "application/javascript",
                    "text/ecmascript",
                    "application/ecmascript",
                    "text/jsx",
                ]
                .iter()
                .any(|s| kind.eq_ignore_ascii_case(s))
            {
                continue;
            }
            if d.dom.get_attribute(n, ident::ASYNC).is_some()
                || !is_module && d.dom.get_attribute(n, ident::DEFER).is_some()
            {
                error(
                    &self.diagnostics,
                    "async/defer is not supported; script runs in document order",
                );
            }
            let source = if let Some(raw) = d.dom.get_attribute(n, ident::SRC) {
                let Some(url) = resolve_url(raw, d.base_url.as_ref()) else {
                    error(&self.diagnostics, format!("unresolvable script URL: {raw}"));
                    continue;
                };
                if !is_module {
                    host::prefetch_resource(d.doc_id, &url);
                }
                ScriptSource::External(url)
            } else {
                let src = d.dom.text_content(n);
                if src.trim().is_empty() {
                    continue;
                }
                ScriptSource::Inline(src)
            };
            if is_module {
                let component = d.dom.get_attribute(n, ident::COMPONENT).is_some();
                if let Err(e) = modules.push(n, source, d.base_url.as_ref(), component) {
                    error(&self.diagnostics, e);
                }
                continue;
            }
            tasks.push_back(ScriptTask {
                node: n,
                source,
                styles_before,
            });
        }
        let modules = (!modules.is_empty()).then(|| Box::new(modules));
        self.script_queue = (!tasks.is_empty() || modules.is_some())
            .then(|| Box::new(ScriptQueue { tasks, modules }));
    }

    pub(crate) fn advance_document_assets(&mut self) {
        if self.inner.borrow().lifecycle.unloaded {
            return;
        }
        self.inner.borrow_mut().poll_styles();
        #[cfg(feature = "script")]
        if let Some(mut queue) = self.script_queue.take() {
            if let Some(modules) = &mut queue.modules {
                modules.prepare(self);
            }
            while let Some(task) = queue.tasks.front() {
                {
                    let d = self.inner.borrow();
                    if d.external_styles.as_ref().is_some_and(|s| {
                        s.roots.iter().take(task.styles_before).any(|n| !n.settled)
                    }) {
                        break;
                    }
                }
                let source = match &task.source {
                    ScriptSource::Inline(src) => {
                        Some((ScriptCode::Source(src.clone()), "<script>".to_string()))
                    }
                    ScriptSource::External(url) => match self.resource(url) {
                        ResourceState::Loading => break,
                        ResourceState::Ready(response) => {
                            match script_code(&response, false, MAX_TEXT_BYTES) {
                                Ok(src) => Some((src, url.to_string())),
                                Err(e) => {
                                    error(&self.diagnostics, format!("{url}: {e}"));
                                    None
                                }
                            }
                        }
                        ResourceState::Failed(e) => {
                            error(&self.diagnostics, format!("{url}: {e}"));
                            None
                        }
                    },
                };
                let task = queue.tasks.pop_front().unwrap();
                // A preceding script may have removed a future script node.
                if !self
                    .inner
                    .borrow()
                    .dom
                    .ancestors(task.node)
                    .any(|n| n == self.inner.borrow().root)
                {
                    continue;
                }
                if let Some((src, filename)) = source {
                    if self.script.is_none() {
                        let _ = self.enable_script();
                    }
                    if let Some(script) = &self.script {
                        let result = match src {
                            ScriptCode::Source(src) => {
                                script.eval_named(&src, &filename).map(|_| ())
                            }
                            ScriptCode::Bytecode(bytes) => script.eval_bytecode(&bytes),
                        };
                        if let Err(e) = result {
                            error(&self.diagnostics, format!("{filename}: {e}"));
                        }
                    }
                    self.reap_script_side();
                }
            }
            if queue.tasks.is_empty()
                && self
                    .inner
                    .borrow()
                    .external_styles
                    .as_ref()
                    .is_none_or(|s| !s.pending)
                && let Some(modules) = &mut queue.modules
                && modules.execute(self)
            {
                queue.modules = None;
            }
            // Resolve after a batch, not after every tag: pages with many
            // scripts and component elements must not rescan per script.
            self.resolve_components();
            if !queue.tasks.is_empty() || queue.modules.is_some() {
                self.script_queue = Some(queue)
            }
        }
        let styles_done = self
            .inner
            .borrow()
            .external_styles
            .as_ref()
            .is_none_or(|s| !s.pending);
        #[cfg(feature = "script")]
        let scripts_done = self.script_queue.is_none();
        #[cfg(not(feature = "script"))]
        let scripts_done = true;
        if styles_done && scripts_done && !self.is_ready() {
            let mut d = self.inner.borrow_mut();
            d.initial_ready = true;
            d.lifecycle.phase = lifecycle::Phase::Interactive;
            d.lifecycle.ready_pending = true;
        }
    }
}
