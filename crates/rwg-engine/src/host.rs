//! The host (ADR-0213): one per UI thread, the services every document of
//! the thread shares - the resource loader, its worker pool and cache
//! (ADR-0215), the diagnostics sink, the waker a platform sets, and what an
//! application registers for all its documents: CSS functions, behaviors
//! (the built-in ones too), style sheets.
//!
//! It's a `thread_local!`, not a process-wide `static`: the engine is
//! `!Send` (ADR-0008), so an application's one UI thread has one host, and
//! each `cargo test` thread gets a fresh one with nothing to reset.
//!
//! An application configures it with the free functions here
//! ([`register_scheme`], [`set_diagnostics`], ...), re-exported at `rwg::`.
//! A document finds it itself: [`crate::Document::new`] registers with it,
//! and its drop leaves.
//!
//! A registration made after documents exist reaches them through a
//! **generation**: it bumps a counter and marks every document dirty;
//! a document whose next pump sees a newer generation rebuilds its style
//! sheets and restyles everything (which reconciles its behaviors too). The
//! host never borrows a document's state, so registering from one of its
//! callbacks is fine.
//!
//! Rule: nothing here holds a borrow of the host's state across a call into
//! a document or a closure an application gave.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rwg_css::functions::{CssFunction, CssFunctionError, CssFunctionRegistry, SharedCssFunctions};
use rwg_css::parser::Stylesheet;
use rwg_diagnostics::{DiagnosticSink, Diagnostics};
use rwg_dom::NodeId;
use rwg_resources::{SchemeHandler, Url};

use crate::behavior::{Behavior, BehaviorFactory, BehaviorRegistry, BehaviorRule};
use crate::resources::{ResourceCache, ResourceState, Waker};

/// The host's [`attach_behavior`] rules have this bit in their id, so they
/// never meet a document's own (`BehaviorKey::Rule`).
pub(crate) const HOST_RULE: u32 = 1 << 31;

/// A document's id in its host: never reused on the thread.
pub(crate) type DocId = u32;

/// What the host shares with other threads: the workers and the
/// [`crate::DocumentRemote`]s.
pub(crate) struct HostShared {
    /// a load finished and isn't drained yet, so `needs_pump` stays one
    /// atomic load
    resource_done: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl HostShared {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(HostShared {
            resource_done: AtomicBool::new(false),
            waker: Mutex::new(None),
        })
    }

    pub(crate) fn set_waker(&self, waker: Option<Waker>) {
        *self.waker.lock().unwrap_or_else(|e| e.into_inner()) = waker;
    }

    /// Wake the platform's loop, if it set a waker; from any thread.
    pub(crate) fn wake(&self) {
        // called outside the lock: a waker may take its time
        let waker = self.waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(w) = waker {
            w();
        }
    }

    /// A worker queued a result.
    pub(crate) fn resource_done(&self) {
        // poll_resources clears the bit before touching the receiver.
        if !self.resource_done.swap(true, Ordering::AcqRel) {
            self.wake();
        }
    }

    pub(crate) fn has_resource_done(&self) -> bool {
        self.resource_done.load(Ordering::Acquire)
    }

    pub(crate) fn take_resource_done(&self) -> bool {
        self.resource_done.swap(false, Ordering::AcqRel)
    }
}

/// Document registrations survive replacement of the page's JS runtime.
struct DocHooks {
    /// the document's "a pump is needed"
    dirty: Rc<Cell<bool>>,
    /// a load it waited for landed: relayout and repaint
    loaded: Rc<Cell<Option<bool>>>,
    #[cfg(feature = "native-modules")]
    states: Vec<Rc<dyn std::any::Any>>,
}

/// The host of the current thread. Reached through the functions of this
/// module.
pub(crate) struct Host {
    shared: Arc<HostShared>,
    /// one handle for the thread: [`set_diagnostics`] swaps its sink, so
    /// every clone (documents, stylists, script runtimes) follows
    diagnostics: Diagnostics,
    resources: RefCell<ResourceCache>,
    docs: RefCell<HashMap<DocId, DocHooks>>,
    next_doc: Cell<DocId>,
    /// bumped by every registration documents must take in
    generation: Cell<u64>,
    /// behind every document's own (ADR-0075's registry, shared)
    css_functions: SharedCssFunctions,
    /// the built-in behaviors and the application's
    behaviors: RefCell<BehaviorRegistry>,
    behavior_rules: RefCell<Vec<Rc<BehaviorRule>>>,
    /// [`add_css`]'s sheets, before every document's own
    sheets: RefCell<Vec<Rc<Stylesheet>>>,
    /// where every document's copy / cut / paste go (ADR-0081): in memory
    /// until a platform or the application sets one ([`set_clipboard`])
    clipboard: RefCell<Box<dyn rwg_clipboard::Clipboard>>,
    /// [`expose`]'s functions, in registration order; documents install
    /// what they haven't yet
    #[cfg(feature = "script")]
    exposed: RefCell<Vec<(String, ExposedFn)>>,
}

impl Host {
    fn new() -> Self {
        let mut behaviors = BehaviorRegistry::default();
        crate::behavior::register_builtins(&mut behaviors);
        Host {
            shared: HostShared::new(),
            diagnostics: Diagnostics::default(),
            resources: RefCell::new(ResourceCache::new()),
            docs: RefCell::new(HashMap::new()),
            next_doc: Cell::new(1),
            generation: Cell::new(0),
            css_functions: Rc::new(RefCell::new(CssFunctionRegistry::new_standard())),
            behaviors: RefCell::new(behaviors),
            behavior_rules: RefCell::new(Vec::new()),
            sheets: RefCell::new(Vec::new()),
            clipboard: RefCell::new(Box::new(rwg_clipboard::MemoryClipboard::default())),
            #[cfg(feature = "script")]
            exposed: RefCell::new(Vec::new()),
        }
    }

    /// Documents must take in a registration: a new generation, and a pump.
    fn changed(&self) {
        self.generation.set(self.generation.get() + 1);
        for d in self.docs.borrow().values() {
            d.dirty.set(true);
        }
    }
}

thread_local! {
    static HOST: Host = Host::new();
}

fn with<R>(f: impl FnOnce(&Host) -> R) -> R {
    HOST.with(f)
}

// --- for documents ----------------------------------------------------

/// Register a new document: its id, and the host's shared half for its
/// remotes.
pub(crate) fn add_document(dirty: Rc<Cell<bool>>, loaded: Rc<Cell<Option<bool>>>) -> DocId {
    with(|h| {
        let id = h.next_doc.get();
        h.next_doc.set(id + 1);
        h.docs.borrow_mut().insert(
            id,
            DocHooks {
                dirty,
                loaded,
                #[cfg(feature = "native-modules")]
                states: Vec::new(),
            },
        );
        id
    })
}

/// A document is gone. Safe from a destructor that runs after the host's
/// own (thread exit): then there's nothing left to tell.
pub(crate) fn remove_document(doc: DocId) {
    let _ = HOST.try_with(|h| {
        // Application state destructors may call back into the host.
        let hooks = h.docs.borrow_mut().remove(&doc);
        h.resources.borrow_mut().release(doc);
        drop(hooks);
    });
}

/// `doc` loaded a new page: what the old one asked for is no longer its.
pub(crate) fn release_resources(doc: DocId) {
    with(|h| h.resources.borrow_mut().release(doc));
}

/// Wake the platform's loop (the waker it set), from the UI thread.
pub(crate) fn wake() {
    with(|h| h.shared.wake());
}

pub(crate) fn shared() -> Arc<HostShared> {
    with(|h| Arc::clone(&h.shared))
}

pub(crate) fn diagnostics_handle() -> Diagnostics {
    with(|h| h.diagnostics.clone())
}

/// The registrations so far: a document seeing a newer one than it took in
/// rebuilds its sheets and restyles.
pub(crate) fn generation() -> u64 {
    with(|h| h.generation.get())
}

pub(crate) fn css_functions() -> SharedCssFunctions {
    with(|h| Rc::clone(&h.css_functions))
}

pub(crate) fn behavior(name: &str) -> Option<BehaviorFactory> {
    with(|h| h.behaviors.borrow().get(name))
}

pub(crate) fn behavior_rules() -> Vec<Rc<BehaviorRule>> {
    with(|h| h.behavior_rules.borrow().clone())
}

pub(crate) fn has_behavior_rules() -> bool {
    with(|h| !h.behavior_rules.borrow().is_empty())
}

/// The selector of the host's rule `id`, for `Document::behaviors_of`.
pub(crate) fn behavior_rule_source(id: u32) -> Option<String> {
    with(|h| {
        h.behavior_rules
            .borrow()
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.source.clone())
    })
}

pub(crate) fn sheets() -> Vec<Rc<Stylesheet>> {
    with(|h| h.sheets.borrow().clone())
}

/// The state of `url` for `doc`, starting its load the first time anything
/// asks.
pub(crate) fn resource(doc: DocId, url: &Url) -> ResourceState {
    with(|h| h.resources.borrow_mut().state(doc, url, &h.shared))
}

#[cfg(feature = "script")]
pub(crate) fn prefetch_resource(doc: DocId, url: &Url) {
    with(|h| {
        h.resources
            .borrow_mut()
            .prefetch(doc, url, &h.shared, crate::resources::Usage::Data)
    });
}

pub(crate) fn prefetch_image(doc: DocId, url: &Url) {
    with(|h| {
        h.resources
            .borrow_mut()
            .prefetch(doc, url, &h.shared, crate::resources::Usage::Paint)
    });
}

pub(crate) fn image_size(url: &Url) -> Option<(u32, u32)> {
    with(|h| h.resources.borrow().image_size(url))
}

pub(crate) fn image_stamp() -> u64 {
    with(|h| h.resources.borrow().stamp())
}

pub(crate) fn finish_images(doc: DocId, start: u64) {
    with(|h| {
        h.resources
            .borrow_mut()
            .finish_images(doc, start, &h.diagnostics)
    });
}

pub(crate) fn natural_image(doc: DocId, url: &str) -> Option<rwg_gfx::ImageHandle> {
    with(|h| {
        h.resources
            .borrow_mut()
            .image(doc, url, &h.shared, crate::resources::Usage::Intrinsic)
    })
}

pub(crate) fn pending_resources(doc: DocId) -> usize {
    with(|h| h.resources.borrow().pending(doc))
}

/// A `url(...)` / `src` decoded for `doc`'s paint, `None` until it's ready
/// (or when it failed).
pub(crate) fn resolve_image(doc: DocId, url: &str) -> Option<rwg_gfx::ImageHandle> {
    with(|h| {
        h.resources
            .borrow_mut()
            .image(doc, url, &h.shared, crate::resources::Usage::Paint)
    })
}

#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
pub(crate) fn image_animation(url: &str) -> Option<Arc<rwg_image::AnimatedImage>> {
    with(|h| h.resources.borrow().animation(url))
}

/// Take the loads that finished and mark the documents waiting for them
/// (`loaded`, and dirty so their `needs_pump` says so).
pub(crate) fn poll_resources() {
    with(|h| {
        if !h.shared.take_resource_done() {
            return;
        }
        h.resources
            .borrow_mut()
            .drain_ready(&h.diagnostics, |id, layout| {
                if let Some(d) = h.docs.borrow().get(&id) {
                    d.loaded
                        .set(Some(layout || d.loaded.get().unwrap_or(false)));
                    d.dirty.set(true);
                }
            });
    })
}

// --- for applications ------------------------------------------------

/// Register `handler` for its schemes ([`SchemeHandler::schemes`], `app`)
/// for every document of the thread, overriding any built-in default for it
/// (ADR-0041, ADR-0213). Any time: loads already started finish with the
/// handler they started with.
pub fn register_scheme(handler: impl SchemeHandler + 'static) {
    with(|h| h.resources.borrow_mut().register(handler));
}

/// Register a CSS function for every document of the thread, usable in any
/// typed property of their style sheets and inline styles - `color:
/// brand()`, `padding: gap()` (ADR-0075, ADR-0213). A document's own
/// function of the same name ([`crate::Document::register_css_function`])
/// wins in that document. Any time: live documents restyle. A built-in name
/// (`rgb`, `max`, ...) or one already registered is an error.
pub fn register_css_function(
    name: impl Into<String>,
    function: impl CssFunction + 'static,
) -> Result<(), CssFunctionError> {
    with(|h| {
        h.css_functions
            .borrow_mut()
            .register(name.into(), function)?;
        h.changed();
        Ok(())
    })
}

/// Register a native control under `name` for every document of the
/// thread: elements whose `behavior:` lists `name` get one (ADR-0031,
/// ADR-0213). A document's own registration of the name wins there;
/// registering a built-in's name (`checkbox`, `edit`, ...) replaces it. Any
/// time: live documents reconcile.
pub fn register_behavior<B: Behavior + 'static>(
    name: impl Into<byteyarn::Yarn>,
    factory: impl Fn(NodeId) -> B + 'static,
) {
    with(|h| {
        h.behaviors
            .borrow_mut()
            .set(name.into(), crate::behavior::boxed_factory(factory));
        h.changed();
    });
}

/// Attach a native control to every element matching `selector` in every
/// document of the thread - the Rust-only counterpart to a `behavior:` rule
/// (ADR-0031), after each document's own rules. Errors only on a selector
/// syntax error.
pub fn attach_behavior<B: Behavior + 'static>(
    selector: &str,
    factory: impl Fn(NodeId) -> B + 'static,
) -> Result<(), rwg_css::selector::SelectorParseError> {
    let list = rwg_css::selector::parse_selector_list(selector)?;
    with(|h| {
        let mut rules = h.behavior_rules.borrow_mut();
        let id = HOST_RULE | rules.len() as u32;
        rules.push(Rc::new(BehaviorRule {
            id,
            source: selector.to_string(),
            list,
            factory: crate::behavior::boxed_factory(factory),
        }));
        drop(rules);
        h.changed();
    });
    Ok(())
}

/// An author style sheet every document of the thread takes before its own
/// (the application's theme, ADR-0213): the page's rules win where they
/// tie. Any time: live documents restyle.
pub fn add_css(src: &str) {
    with(|h| {
        let sheet = Stylesheet::parse_with_diagnostics(src, &h.diagnostics);
        h.sheets.borrow_mut().push(Rc::new(sheet));
        h.changed();
    });
}

/// What an exposed Rust function knows of the call it answers
/// ([`expose`], ADR-0213): which document's script made it. A struct, so
/// more can join without changing the functions' signature.
#[cfg(feature = "script")]
#[derive(Clone, Debug)]
pub struct Call {
    pub(crate) doc: DocId,
}

#[cfg(feature = "script")]
impl Call {
    /// Fetch shared state registered on the calling document by
    /// [`crate::WindowBuilder::state`] or [`crate::Document::set_script_state`].
    /// Missing state returns an error suitable for propagation to JavaScript.
    #[cfg(feature = "native-modules")]
    pub fn state<T: 'static>(&self) -> Result<Rc<T>, String> {
        with(|h| {
            let docs = h.docs.borrow();
            let hooks = docs.get(&self.doc).ok_or("calling document is closed")?;
            hooks
                .states
                .iter()
                .find(|state| state.is::<T>())
                .cloned()
                .and_then(|state| state.downcast::<T>().ok())
                .ok_or_else(|| format!("missing document state: {}", std::any::type_name::<T>()))
        })
    }

    /// The window whose document's script called (ADR-0214); `None` for a
    /// document no window shows.
    pub fn window(&self) -> Option<crate::Window> {
        crate::window::window_of(self.doc)
    }
}

#[cfg(feature = "native-modules")]
impl crate::Document {
    /// Share a value with callbacks that request [`Call::state`].
    /// Replaces the previous value of the same type. State survives page
    /// replacement and is released when the document is dropped.
    pub fn set_script_state<T: 'static>(&mut self, state: Rc<T>) {
        let doc = self.inner.borrow().doc_id;
        let previous = with(|h| {
            let mut docs = h.docs.borrow_mut();
            let states = &mut docs.get_mut(&doc).expect("live document").states;
            if let Some(slot) = states.iter_mut().find(|s| s.is::<T>()) {
                Some(std::mem::replace(slot, state))
            } else {
                states.push(state);
                None
            }
        });
        drop(previous);
    }
}

/// A function [`expose`] registered.
#[cfg(feature = "script")]
pub(crate) type ExposedFn =
    Rc<dyn Fn(&Call, &[rwg_value::Value]) -> Result<rwg_value::Value, String>>;

/// Make `f` callable from the script of every document of the thread as
/// `path` (ADR-0167, ADR-0213): `rwg::expose("app.save", |call, args| ...)` ->
/// `app.save(...)` in JS. Arguments and the result are
/// [`rwg_value::Value`]s; `Err(msg)` throws an `Error` in script. Any time:
/// running scripts get it before their next pump or Rust-side call. A
/// registration at the same path replaces the previous one. A document's local
/// registration at that path takes precedence only in that document.
/// Registrations survive page JS realms. `f` runs inside the script call:
/// to change a document, post to it. Errors on invalid dotted identifiers.
#[cfg(feature = "script")]
pub fn expose(
    path: &str,
    f: impl Fn(&Call, &[rwg_value::Value]) -> Result<rwg_value::Value, String> + 'static,
) -> rwg_script::ScriptResult<()> {
    if !rwg_script::is_dotted_path(path) {
        return Err(rwg_script::ScriptError::Native(format!(
            "'{path}' is not a dotted path of identifiers"
        )));
    }
    with(|h| {
        h.exposed.borrow_mut().push((path.to_string(), Rc::new(f)));
        for d in h.docs.borrow().values() {
            d.dirty.set(true);
        }
    });
    Ok(())
}

/// How many functions [`expose`] registered so far.
#[cfg(feature = "script")]
pub(crate) fn exposed_count() -> usize {
    with(|h| h.exposed.borrow().len())
}

/// The functions [`expose`] registered after the first `from`.
#[cfg(feature = "script")]
pub(crate) fn exposed_since(from: usize) -> Vec<(String, ExposedFn)> {
    with(|h| h.exposed.borrow()[from..].to_vec())
}

/// The clipboard every document of the thread copies to and pastes from
/// (ADR-0081, ADR-0213): an in-memory one until this is called. The
/// Windows host sets the system's.
pub fn set_clipboard(clipboard: impl rwg_clipboard::Clipboard + 'static) {
    with(|h| *h.clipboard.borrow_mut() = Box::new(clipboard));
}

/// A document's way to the host's clipboard: each call goes to whatever
/// [`set_clipboard`] set last.
pub(crate) struct HostClipboard;

impl rwg_clipboard::Clipboard for HostClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), rwg_clipboard::ClipboardError> {
        with(|h| h.clipboard.borrow_mut().set_text(text))
    }
    fn text(&mut self) -> Result<Option<String>, rwg_clipboard::ClipboardError> {
        with(|h| h.clipboard.borrow_mut().text())
    }
}

/// The diagnostics every document of the thread reports to: script, CSS
/// and engine messages.
pub fn diagnostics() -> Diagnostics {
    diagnostics_handle()
}

/// Send the thread's diagnostics to `sink` (stderr by default): documents
/// made before follow too.
pub fn set_diagnostics(sink: impl DiagnosticSink) {
    with(|h| h.diagnostics.set_sink(sink));
}

/// Set the UI thread host's soft resource-cache budget (64 MiB by default).
///
/// Counts response bytes and retained decoded RGBA pixels, including all
/// animation frames. Over budget, the least recently used entries with no
/// registered document users are evicted. Pinned entries are retained even
/// over budget, with a diagnostic warning. Zero does not evict pinned entries.
///
/// A full repaint releases unused image-only registrations. Explicit data
/// requests remain registered until page replacement or drop. This is not a process-memory
/// limit: cache metadata, DOM/styles/JS, queues, decoder temporaries, native
/// image/font caches and rendering surfaces are outside the count. Eviction
/// does not force other holders or native renderers to release their copies.
/// See ADR-0215.
pub fn set_resource_cache_limit(bytes: usize) {
    with(|h| h.resources.borrow_mut().set_limit(bytes, &h.diagnostics));
}

// --- for platforms ---------------------------------------------------

/// Called from any thread when a resource load finishes or a
/// [`crate::DocumentRemote`] posts, so a loop that blocks waiting for input
/// wakes and pumps. A platform sets it; without one, documents are polled.
pub fn set_waker(waker: impl Fn() + Send + Sync + 'static) {
    with(|h| h.shared.set_waker(Some(Arc::new(waker))));
}

/// Drop every cached resource no live document uses - what a platform does
/// when a window that isn't the last one closes (ADR-0215).
pub fn purge_unused_resources() {
    with(|h| h.resources.borrow_mut().purge_unused());
}

/// (entries, bytes) of the resource cache, for tests.
#[cfg(test)]
pub(crate) fn resource_stats() -> (usize, usize) {
    with(|h| h.resources.borrow().stats())
}
