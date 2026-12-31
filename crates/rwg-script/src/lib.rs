//! `rwg-script` - QuickJS scripting (via `rwg-rquickjs`), host-agnostic.
//!
//! The engine implements [`BindingHost`]; `rwg-script` owns the VM and exposes a
//! small DOM surface to JS. Everything is **UI-thread only** (`!Send`).
//!
//! ## Object model
//!
//! Native globals (`__rwg_*`) do the work; a JS [prelude](PRELUDE) wraps them in
//! `Element` / `document` / `window` / `console` so scripts read normally:
//!
//! ```js
//! const btn = document.querySelector("#ok");
//! btn.textContent = "Saved";
//! btn.on("click", e => console.log("clicked", e.target.tagName));
//! ```
//!
//! ## Lifetime / GC (ADR-0009 spike outcome)
//!
//! DOM nodes are **not** JS objects - `Element` just wraps a `u64` id. JS->DOM
//! refs (event listeners) are held on the Rust side as `Persistent<Function>`
//! keyed by node+event, and dropped **deterministically** when the host calls
//! [`ScriptEngine::drop_node_listeners`] (on `el.remove()` / document unload).
//! No tracing GC is needed for this design: there is no native object graph for
//! `ferris-gc` / `rust-cc` to own - the DOM arena is tree-owned in `rwg-dom`,
//! and the only cross-boundary edge (listener closure -> captures `Element`) is
//! severed on node removal. If a future feature introduces a real native object
//! graph reachable from JS, revisit `ferris-gc` then.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]

use rwg_value::names::ident;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use rwg_diagnostics::{Diagnostic, DiagnosticLevel, Diagnostics};
use rwg_rquickjs::{
    CatchResultExt, Context, Ctx, Function, Object, Persistent, Runtime, Value as JsValue,
    context::EvalOptions,
};
use rwg_value::Value;
use rwg_value::names::pascal_case;

#[cfg(feature = "system-drag-drop")]
mod drag_value;
mod globals;
mod inline_style;
mod modules;
#[cfg(feature = "native-modules")]
pub mod native;
mod reconcile;
#[cfg(feature = "system-drag-drop")]
use drag_value::transfer_value;
pub use globals::is_dotted_path;

use globals::*;

/// JS prelude source (defines `Element`, `document`, `window`, `console`).
pub const PRELUDE: &str = include_str!(concat!(env!("OUT_DIR"), "/prelude.js"));

#[cfg(any(feature = "table", feature = "vtree"))]
mod source_value;
#[cfg(feature = "table")]
mod table;
#[cfg(feature = "vtree")]
mod vtree;
/// `kbd.Key`, `kbd.Code`, `kbd.Location` (ADR-0190): generated from
/// `rwg-engine/keys.txt` (`cargo run -p xtask -- gen-keys`), run after the
/// prelude.
pub const KBD: &str = include_str!("kbd.js");

fn eval_compiled(ctx: &Ctx<'_>, bytes: &[u8]) -> ScriptResult<()> {
    let payload = rwg_value::bytecode::decode(
        bytes,
        rwg_value::bytecode::Kind::Script,
        rwg_rquickjs::version(),
    )
    .map_err(|e| ScriptError::Compile(e.to_string()))?;
    // Executable resources are supplied by the host's trusted compiler.
    unsafe { ctx.eval_script_bytecode::<()>(payload) }
        .catch(ctx)
        .map_err(|e| ScriptError::Exception {
            message: e.to_string(),
        })
}

/// Reserved node key for the **window** - the outermost event-propagation
/// target (ADR-0034). Script window listeners are stored with this as their
/// `Listener::node`. Kept in lock-step with `rwg_dom::WINDOW_KEY` (this crate
/// is deliberately host-agnostic and does not depend on `rwg-dom`); an engine
/// test asserts the two are equal.
pub const WINDOW_KEY: u64 = 0xFFFF_FFFF;

#[derive(Debug)]
pub enum ScriptError {
    Exception { message: String },
    Compile(String),
    Native(String),
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptError::Exception { message } => write!(f, "JS exception: {message}"),
            ScriptError::Compile(m) => write!(f, "compile error: {m}"),
            ScriptError::Native(m) => write!(f, "native error: {m}"),
        }
    }
}
impl std::error::Error for ScriptError {}

pub type ScriptResult<T> = Result<T, ScriptError>;

/// What the script layer calls back into. Implemented by `rwg-engine`.
///
/// Node ids are the host's opaque `u64` (a `rwg_dom::NodeId` bit-cast). `0` is
/// "none".
pub trait BindingHost {
    #[cfg(feature = "vtree")]
    fn tree_command(
        &mut self,
        node: u64,
        token: &str,
        op: &str,
        data: Value,
    ) -> Result<Value, String> {
        let _ = (node, token, op, data);
        Err("virtual tree sources are unavailable in this host".into())
    }
    /// Native table provider bridge. User JS is dispatched in a later turn.
    #[cfg(feature = "table")]
    fn table_command(
        &mut self,
        node: u64,
        token: &str,
        op: &str,
        data: Value,
    ) -> Result<Value, String> {
        let _ = (node, token, op, data);
        Err("table sources are unavailable in this host".into())
    }
    /// Resolve a static import against its importing module's URL.
    fn resolve_module(&self, _base: &str, specifier: &str) -> Result<String, String> {
        Err(format!("module imports are not configured: {specifier}"))
    }
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    fn perform_drag(&mut self, _options: Value, _token: u64) -> Result<(), String> {
        Err("drag sources are unsupported by this host".into())
    }
    /// Optional owned native file selection. Token Some requests deferred delivery.
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &mut self,
        _save: bool,
        _options: &Value,
        _token: Option<u64>,
    ) -> Result<Value, String> {
        Err("system file dialogs are unsupported by this host".into())
    }
    /// Owned folder selection, sharing file-dialog async tokens/completion.
    #[cfg(feature = "system-dialogs")]
    fn folder_dialog(&mut self, _options: &Value, _token: Option<u64>) -> Result<Value, String> {
        Err("system folder dialogs are unsupported by this host".into())
    }
    fn query_selector(&mut self, scope: u64, sel: &str) -> u64;
    /// Why `sel` doesn't parse, `None` when it does: a search that found
    /// nothing throws a `SyntaxError` with it (ADR-0164).
    fn selector_error(&mut self, sel: &str) -> Option<String> {
        let _ = sel;
        None
    }
    fn query_selector_all(&mut self, scope: u64, sel: &str) -> Vec<u64>;
    fn closest(&mut self, node: u64, sel: &str) -> u64;
    /// Close an interactive popup root (ADR-0288).
    fn close_popup(&mut self, node: u64) -> bool {
        let _ = node;
        false
    }
    fn matches(&mut self, node: u64, sel: &str) -> bool;

    fn tag_name(&mut self, node: u64) -> Option<String>;
    /// Whether a component's element handle still names a live node.
    /// Used before a queued render, which can run before deferred removed-node
    /// cleanup.
    fn node_alive(&mut self, node: u64) -> bool {
        self.tag_name(node).is_some()
    }
    fn get_attr(&mut self, node: u64, name: &str) -> Option<String>;
    /// Invoke `read` exactly once with a temporary attribute borrow. Readers
    /// must not run JS or mutate the host while borrowed. The default copies
    /// via get_attr; native hosts can avoid copying the whole attribute for
    /// CSSOM scans (ADR-0314).
    fn with_attr(&mut self, node: u64, name: &str, read: &mut dyn FnMut(Option<&str>)) {
        let text = self.get_attr(node, name);
        read(text.as_deref());
    }
    /// Every attribute name currently set on `node`, in document order. Used by
    /// `patch` to drop attributes a re-render no longer produces.
    fn attr_names(&mut self, node: u64) -> Vec<String>;
    /// Visit attribute names in order under a temporary borrow. Readers must
    /// not execute JS or mutate the host. The default copies names; native
    /// hosts can filter/convert names without copying unrelated data (ADR-0315).
    fn visit_attr_names(&mut self, node: u64, read: &mut dyn FnMut(&str)) {
        for name in self.attr_names(node) {
            read(&name);
        }
    }
    /// Every `[name, value]` pair on `node`, in document order - one call for
    /// building a component's `this(props)` object.
    fn attrs(&mut self, node: u64) -> Vec<(String, String)>;
    fn set_attr(&mut self, node: u64, name: &str, value: &str);
    fn remove_attr(&mut self, node: u64, name: &str);
    fn class_list(&mut self, node: u64) -> Vec<String>;
    fn set_class(&mut self, node: u64, class: &str, on: bool);
    fn set_state(&mut self, node: u64, name: &str, on: bool);
    fn has_state(&mut self, node: u64, name: &str) -> bool;

    fn text_content(&mut self, node: u64) -> String;
    fn set_text_content(&mut self, node: u64, text: &str);
    fn set_inner_html(&mut self, node: u64, html: &str);
    fn get_inner_html(&mut self, node: u64) -> String;
    fn get_outer_html(&mut self, node: u64) -> String;

    fn parent(&mut self, node: u64) -> u64;
    fn children(&mut self, node: u64) -> Vec<u64>;
    /// First child element. Override to avoid collecting native siblings.
    fn first_element_child(&mut self, node: u64) -> u64 {
        self.children(node).into_iter().next().unwrap_or(0)
    }
    /// Every child **node** (text nodes included), in document order. `patch`
    /// reconciles against this so JSX text and elements can be siblings.
    fn child_nodes(&mut self, node: u64) -> Vec<u64>;
    /// Try a JSX leaf update against the live tree. For an empty parent
    /// append the requested text, if any. For a sole text child update
    /// it in place. Return true even on an exact match. Other changes,
    /// including removal, return false for ordinary reconciliation.
    fn patch_leaf(&mut self, _parent: u64, _text: Option<String>) -> bool {
        false
    }
    fn append_child(&mut self, parent: u64, child: u64);
    /// Insert `child` under `parent` immediately before `reference`; a
    /// `reference` of `0` appends at the end (like DOM `insertBefore(c, null)`).
    fn insert_before(&mut self, parent: u64, child: u64, reference: u64);
    /// Place the successful keyed patch's hosts with the fewest existing-node
    /// moves. Unused old nodes have already been reaped by the JS reconciler.
    fn reorder_children(&mut self, parent: u64, desired: &[u64]) {
        let current = self.child_nodes(parent);
        if current == desired {
            return;
        }
        if current.is_empty() {
            for &id in desired {
                self.insert_before(parent, id, 0);
            }
            return;
        }
        for (id, reference) in reconcile::moves(&current, desired) {
            self.insert_before(parent, id, reference);
        }
    }
    fn remove_node(&mut self, node: u64);
    fn create_element(&mut self, tag: &str) -> u64;
    /// Bind a JSX host to its explicit constructor on the script side
    /// (ADR-0310). The host participates in the normal behavior lifecycle.
    fn bind_jsx_component(&mut self, node: u64) {
        let _ = node;
    }
    /// A detached text node with the given content.
    fn create_text(&mut self, text: &str) -> u64;
    /// Overwrite a **text node**'s content in place (no-op on an element).
    fn set_node_text(&mut self, node: u64, text: &str);

    /// `document.documentElement`: the `<html>` element; `0` if none.
    fn document_element(&mut self) -> u64;
    /// Whether initial document scripts/styles have settled.
    fn document_ready(&mut self) -> bool {
        true
    }
    /// Operational state of the current page.
    fn document_ready_state(&mut self) -> &'static str {
        if self.document_ready() {
            ident::COMPLETE
        } else {
            ident::LOADING
        }
    }
    /// Resolve the host's known-event aliases before listener bookkeeping.
    fn event_name(&mut self, name: &str) -> String {
        name.to_string()
    }

    /// `document.title` (ADR-0216): what the window shows, `""` if none.
    fn document_title(&mut self) -> String {
        String::new()
    }
    /// `document.title = title`.
    fn set_document_title(&mut self, title: &str) {
        let _ = title;
    }
    /// The document node itself: the script's `document` object, where
    /// `document.addEventListener` listens (ADR-0161).
    fn document_node(&mut self) -> u64;
    fn body_element(&mut self) -> u64;
    /// `document.getElementById` - exact, case-sensitive id match; `0` if none.
    fn element_by_id(&mut self, id: &str) -> u64;

    /// `el.focus()` (`on`) / `el.blur()` (ADR-0181): done once the
    /// current script turn ends, like a behavior's posted action.
    fn focus(&mut self, node: u64, on: bool) {
        let _ = (node, on);
    }
    /// `window.showModal(content, options)` (ADR-0189): open the new
    /// `<dialog>` `node` modal, with `options` (`window`, `title`,
    /// `value`), once its behavior attaches.
    fn request_modal(&mut self, node: u64, options: &Value) {
        let _ = (node, options);
    }
    /// `document.activeElement` (ADR-0185): the focused element, else
    /// `<body>`.
    fn active_element(&mut self) -> u64 {
        0
    }
    /// What the script's `MutationObserver`s watch now (ADR-0179): each
    /// node, and whether its subtree too - the union over every observer.
    fn watch_mutations(&mut self, watch: Vec<(u64, bool)>) {
        let _ = watch;
    }
    /// The changes recorded so far this turn, as `__rwgDeliverMutations`
    /// takes them - for `takeRecords()` (ADR-0179).
    fn take_mutations(&mut self) -> Value {
        Value::Array(Vec::new())
    }
    /// What the script's `ResizeObserver`s watch now (ADR-0179); `fresh`
    /// (`0` for none) was just observed and is reported after the next
    /// layout whatever its size.
    fn watch_resize(&mut self, nodes: Vec<u64>, fresh: u64) {
        let _ = (nodes, fresh);
    }

    /// A behavior / native-control call (`element.invoke`, ADR-0132):
    /// `None` when no behavior on `node` handles `method`, `Err` for a
    /// native failure (thrown in JS as an `Error`).
    fn invoke(&mut self, node: u64, method: &str, args: &[Value]) -> Option<Result<Value, String>>;

    /// `el.name` for a property a behavior declared (ADR-0166); `None` when
    /// none has it.
    fn get_property(&mut self, node: u64, name: &str) -> Option<Value> {
        let _ = (node, name);
        None
    }

    /// `el.name = value` for a writable behavior property (ADR-0166):
    /// `None` when none has it, `Err` thrown in JS as an `Error`.
    fn set_property(&mut self, node: u64, name: &str, value: &Value) -> Option<Result<(), String>> {
        let _ = (node, name, value);
        None
    }

    /// Fire a script-authored event (`el.dispatchEvent` / `window.dispatchEvent`)
    /// through the engine's capture / target / bubble walk rooted at `node`
    /// (`0xFFFF_FFFF` = the window). **Deferred** - queued to run after the
    /// current turn unwinds. `detail_json` is `JSON.stringify(ev.detail)`,
    /// re-attached to the listener's event object as `.detail` / `.data`.
    fn dispatch_event(
        &mut self,
        node: u64,
        ty: &str,
        bubbles: bool,
        cancelable: bool,
        detail_json: &str,
    );

    /// Host-side effect after any mutation: schedule a frame pump.
    fn request_update(&mut self);

    /// `startViewTransition` (ADR-0098): snapshot `node` (`0` = the page)
    /// before the change the script is about to make. `effect` is a name
    /// like `blend` / `slide-left`, `ease` a timing function. `false` when
    /// it couldn't start (no box, an unknown effect) - the change still
    /// happens.
    fn start_view_transition(
        &mut self,
        node: u64,
        effect: &str,
        duration_ms: f64,
        ease: &str,
    ) -> bool {
        let _ = (node, effect, duration_ms, ease);
        false
    }

    /// `setTimeout` / `setInterval` (ADR-0099): schedule a timer `delay_ms`
    /// from now on the host's clock; its id. The callback stays on the
    /// script side.
    fn timer_add(&mut self, delay_ms: f64, repeat: bool) -> u64 {
        let _ = (delay_ms, repeat);
        0
    }

    /// `clearTimeout` / `clearInterval`.
    fn timer_clear(&mut self, id: u64) {
        let _ = id;
    }

    /// `requestAnimationFrame`: the host runs the queued callbacks at its
    /// next frame.
    fn request_frame(&mut self) {}

    /// `el.disabledScope = on` (ADR-0134): `node`'s `disabled` reaches the
    /// form controls inside it.
    fn set_disabled_scope(&mut self, node: u64, on: bool) {
        let _ = (node, on);
    }

    /// `el.disabledScope`.
    fn disabled_scope(&mut self, node: u64) -> bool {
        let _ = node;
        false
    }

    /// The `controlTarget` JSX marker (ADR-0134): link composite control
    /// `host` to `target` inside it (`0` drops the link); whether it was
    /// set.
    fn set_control_target(&mut self, host: u64, target: u64) -> bool {
        let _ = (host, target);
        false
    }

    /// `el.controlTarget`: the control `host` stands for, `0` if none.
    fn control_target(&mut self, host: u64) -> u64 {
        let _ = host;
        0
    }

    /// `scrollLeft` / `scrollTop` of `node` (`0` = the page) - ADR-0101.
    fn scroll_pos(&mut self, node: u64) -> (f64, f64) {
        let _ = node;
        (0.0, 0.0)
    }

    /// `scrollTo` (`by == false`) / `scrollBy`: `behavior` is `"smooth"`,
    /// `"instant"` or `"auto"` (the container's `scroll-behavior`).
    fn scroll(&mut self, node: u64, x: f64, y: f64, by: bool, behavior: &str) {
        let _ = (node, x, y, by, behavior);
    }

    /// `scrollIntoView({ behavior })`.
    fn scroll_into_view(&mut self, node: u64, behavior: &str) {
        let _ = (node, behavior);
    }

    /// `getBoundingClientRect()` (ADR-0163): `node`'s border box where it's
    /// drawn, `[x, y, width, height]` in viewport px; `None` without a box.
    fn client_rect(&mut self, node: u64) -> Option<[f64; 4]> {
        let _ = node;
        None
    }

    /// Scalar DOM measurements, including viewport metrics at node zero.
    fn dom_metric(&mut self, _node: u64, _name: &str) -> f64 {
        0.0
    }

    /// An element relation, or zero when absent.
    fn related_element(&mut self, _node: u64, _name: &str) -> u64 {
        0
    }

    /// Hit test in viewport coordinates.
    fn element_from_point(&mut self, _x: f64, _y: f64) -> u64 {
        0
    }

    /// Resolved source, or the document base URL for node zero.
    fn source_url(&mut self, _node: u64) -> String {
        String::new()
    }

    /// `getComputedStyle(node).getPropertyValue(name)` (ADR-0163); `None`
    /// reads as `""`.
    fn computed_style(&mut self, node: u64, name: &str) -> Option<String> {
        let _ = (node, name);
        None
    }

    /// `el.animate(keyframes, options)` (ADR-0102): run `anim` on `node`;
    /// its id, `0` when it couldn't start.
    fn animate(&mut self, node: u64, anim: &ScriptAnimation) -> u64 {
        let _ = (node, anim);
        0
    }

    /// `cancel` / `finish` / `pause` / `play` animation `id`.
    fn animation_control(&mut self, id: u64, op: &str) {
        let _ = (id, op);
    }
}

struct Listener {
    node: u64,
    event: String,
    func: Persistent<Function<'static>>,
    once: bool,
    /// fire on the capture pass (root -> target) rather than target + bubble
    capture: bool,
}

/// The script listeners, grouped by node (ADR-0135): a dispatch step looks
/// up its own node's instead of scanning the document's, and a node's fire
/// in the order they were added, as in the DOM.
#[derive(Default)]
struct Listeners {
    /// per node, `(id, listener)` in registration order
    by_node: HashMap<u64, Vec<(u64, Listener)>>,
    /// listener id -> its node, for `removeEventListener`
    node_of: HashMap<u64, u64>,
}

impl Listeners {
    fn insert(&mut self, id: u64, li: Listener) {
        self.node_of.insert(id, li.node);
        self.by_node.entry(li.node).or_default().push((id, li));
    }

    fn remove(&mut self, id: u64) {
        let Some(node) = self.node_of.remove(&id) else {
            return;
        };
        if let Some(list) = self.by_node.get_mut(&node) {
            list.retain(|(i, _)| *i != id);
            if list.is_empty() {
                self.by_node.remove(&node);
            }
        }
    }

    fn drop_node(&mut self, node: u64) {
        for (id, _) in self.by_node.remove(&node).unwrap_or_default() {
            self.node_of.remove(&id);
        }
    }

    fn clear(&mut self) {
        self.by_node.clear();
        self.node_of.clear();
    }

    fn len(&self) -> usize {
        self.node_of.len()
    }

    /// `node`'s listeners for `kind` on the `capture` pass, in order.
    fn matching(
        &self,
        node: u64,
        kind: &str,
        capture: bool,
    ) -> impl Iterator<Item = &(u64, Listener)> {
        self.by_node
            .get(&node)
            .into_iter()
            .flatten()
            .filter(move |(_, li)| li.event == kind && li.capture == capture)
    }

    fn listens_to(&self, ty: &str) -> bool {
        self.by_node
            .values()
            .flatten()
            .any(|(_, li)| li.event == ty)
    }
}

/// What a node's script listeners did with an event - the engine merges this
/// into its native capture / target / bubble walk (ADR-0030).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventOutcome {
    /// a listener called `preventDefault()`
    pub prevented: bool,
    /// a listener called `stopPropagation()` / `stopImmediatePropagation()`
    pub stop_propagation: bool,
    /// a clipboard event: the text a listener set with
    /// `clipboardData.setData` (`Some("")` after `clearData`) - ADR-0091
    pub clipboard_text: Option<String>,
    /// what a listener set as the event's [`EventInit::answer`] property
    /// (ADR-0170)
    pub answer: Option<EventAnswer>,
}

/// A listener's answer to an event that asks for one (`e.tooltip = ...`,
/// ADR-0170).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventAnswer {
    Text(String),
    /// an element (its node id)
    Node(u64),
}

/// `el.animate()`'s keyframes and options, flattened by the prelude
/// (ADR-0102).
#[derive(Clone, Debug, Default)]
pub struct ScriptAnimation {
    /// per keyframe: its offset (NaN = spread evenly), easing (`""` = the
    /// animation's), and declarations as inline-style text
    pub offsets: Vec<f64>,
    pub easings: Vec<String>,
    pub decls: Vec<String>,
    /// ms
    pub duration: f64,
    /// ms
    pub delay: f64,
    /// `f64::INFINITY` = `Infinity`
    pub iterations: f64,
    pub easing: String,
    /// `normal` / `reverse` / `alternate` / `alternate-reverse`
    pub direction: String,
    /// `none` / `forwards` / `backwards` / `both` (`auto` = `none`)
    pub fill: String,
}

/// What an event carries to script listeners besides its type and target.
#[derive(Clone, Copy, Debug, Default)]
pub struct EventInit<'a> {
    #[cfg(feature = "system-drag-drop")]
    pub drag: Option<DragInit<'a>>,
    /// JSON, parsed into `event.detail` / `event.data`
    pub detail: Option<&'a str>,
    /// a JSON object whose keys become the event's own properties
    /// (`inputType`, `key`) - ADR-0091
    pub props: Option<&'a str>,
    /// a clipboard event: `event.clipboardData`, holding this text (`None`
    /// inside = empty) - ADR-0091
    pub clipboard: Option<Option<&'a str>>,
    /// a property a listener may set as the event's answer, read back into
    /// [`EventOutcome::answer`] (`"tooltip"`, ADR-0170)
    pub answer: Option<&'a str>,
}

/// An external session's two projections; native objects never cross here.
#[derive(Clone, Copy, Debug)]
#[cfg(feature = "system-drag-drop")]
pub struct DragInit<'a> {
    pub session: u64,
    pub preview: &'a Value,
    pub data: Option<&'a Value>,
    pub related_target: Option<u64>,
}

/// Owns the QuickJS runtime + context and the listener registry.
///
/// Field order matters for drop: `listeners` (holding `Persistent`s) must drop
/// *before* `ctx` / `rt`. A `Drop` impl also clears it explicitly and pumps the
/// runtime so QuickJS's debug `gc_obj_list` assertion is satisfied.
/// A Rust function script calls by name ([`ScriptEngine::expose`],
/// ADR-0167): the arguments as [`Value`]s; `Err(msg)` throws an `Error`.
pub type HostFn = Box<dyn FnMut(&[Value]) -> Result<Value, String>>;

/// The exposed functions: by id, and the id each path got. A slot is empty
/// while its function runs (a re-entrant call is refused).
#[derive(Default)]
struct HostFns {
    slots: Vec<Option<HostFn>>,
    ids: std::collections::HashMap<String, usize>,
}

pub struct ScriptEngine<H: BindingHost + 'static> {
    modules: RefCell<Option<modules::Modules>>,
    #[cfg(feature = "system-drag-drop")]
    drag_transfer: RefCell<Option<Box<DragTransfer>>>,
    listeners: Rc<RefCell<Listeners>>,
    host: Rc<RefCell<H>>,
    host_fns: Rc<RefCell<HostFns>>,
    ctx: Context,
    rt: Runtime,
    diagnostics: Diagnostics,
}

#[cfg(feature = "system-drag-drop")]
struct DragTransfer {
    session: u64,
    object: Persistent<Object<'static>>,
    data_ready: bool,
}

impl<H: BindingHost + 'static> Drop for ScriptEngine<H> {
    fn drop(&mut self) {
        #[cfg(feature = "system-drag-drop")]
        self.drag_transfer.get_mut().take();
        self.listeners.borrow_mut().clear();
        // Page replacement discards jobs. Running them here can execute old
        // application code during teardown (ADR-0319). JS_FreeRuntime frees them.
        self.modules.get_mut().take();
    }
}

impl<H: BindingHost + 'static> ScriptEngine<H> {
    pub fn new(host: Rc<RefCell<H>>) -> ScriptResult<Self> {
        Self::new_with_diagnostics(host, Diagnostics::default())
    }

    /// Create an engine whose `console.*` messages use `diagnostics`.
    pub fn new_with_diagnostics(
        host: Rc<RefCell<H>>,
        diagnostics: Diagnostics,
    ) -> ScriptResult<Self> {
        #[cfg(feature = "native-modules")]
        native::validate_registrations().map_err(ScriptError::Native)?;
        let rt = Runtime::new().map_err(qerr)?;
        let ctx = Context::full(&rt).map_err(qerr)?;
        ctx.with(|ctx| ctx.set_static_modules_only(true));
        let listeners: Rc<RefCell<Listeners>> = Rc::new(RefCell::new(Listeners::default()));
        let next_id = Rc::new(Cell::new(1u64));
        let host_fns: Rc<RefCell<HostFns>> = Rc::default();

        ctx.with(|ctx| -> ScriptResult<()> {
            install_globals(&ctx, &host, &listeners, &next_id, &diagnostics)?;
            // exposed Rust functions (ADR-0167): "=json" a result, "!msg" an
            // error, the way `invoke` answers
            let fns = host_fns.clone();
            let call = Function::new(
                ctx.clone(),
                move |id: f64, args: rwg_rquickjs::function::Rest<JsValue>| -> String {
                    let id = id as usize;
                    let taken = fns.borrow_mut().slots.get_mut(id).and_then(Option::take);
                    let Some(mut f) = taken else {
                        return "!a Rust function can't call itself back".to_string();
                    };
                    let vargs: Vec<Value> = args.0.iter().map(js_to_value).collect();
                    let r = f(&vargs);
                    if let Some(slot) = fns.borrow_mut().slots.get_mut(id)
                        && slot.is_none()
                    {
                        *slot = Some(f);
                    }
                    match r {
                        Ok(Value::Undefined) => "=".to_string(),
                        Ok(v) => format!("={}", value_to_json(&v)),
                        Err(msg) => format!("!{msg}"),
                    }
                },
            )
            .map_err(qerr)?;
            ctx.globals().set("__rwg_callHost", call).map_err(qerr)?;
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/prelude.js.qbc")),
            )?;
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/kbd.js.qbc")),
            )?;
            #[cfg(all(
                any(windows, target_os = "macos", target_os = "linux"),
                feature = "system-drag-drop"
            ))]
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/drag_source.js.qbc")),
            )?;
            #[cfg(feature = "system-dialogs")]
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/system_dialogs.js.qbc")),
            )?;
            #[cfg(feature = "table")]
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/table.js.qbc")),
            )?;
            #[cfg(feature = "vtree")]
            eval_compiled(
                &ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/vtree.js.qbc")),
            )?;
            Ok(())
        })?;

        Ok(ScriptEngine {
            modules: RefCell::new(None),
            #[cfg(feature = "system-drag-drop")]
            drag_transfer: RefCell::new(None),
            listeners,
            host,
            host_fns,
            ctx,
            rt,
            diagnostics,
        })
    }

    /// The shared diagnostics routing handle used by this runtime.
    pub fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }

    #[cfg(feature = "system-drag-drop")]
    pub fn clear_drag_transfer(&self, session: u64) {
        let mut transfer = self.drag_transfer.borrow_mut();
        if transfer.as_ref().is_some_and(|t| t.session == session) {
            transfer.take();
        }
    }

    /// Make `f` callable from script as `path` (ADR-0167): `"save"` a global
    /// function, `"app.files.save"` one inside (created) plain objects.
    /// Exposing a path again replaces its function. Each segment must be an
    /// identifier.
    pub fn expose(&self, path: &str, f: HostFn) -> ScriptResult<()> {
        if !is_dotted_path(path) {
            return Err(ScriptError::Native(format!(
                "'{path}' is not a dotted path of identifiers"
            )));
        }
        let id = {
            let mut fns = self.host_fns.borrow_mut();
            match fns.ids.get(path).copied() {
                Some(id) => {
                    fns.slots[id] = Some(f);
                    return Ok(());
                }
                None => {
                    fns.slots.push(Some(f));
                    let id = fns.slots.len() - 1;
                    fns.ids.insert(path.to_string(), id);
                    id
                }
            }
        };
        self.call_component_fn("__rwgExpose", (path.to_string(), id as f64))
            .map(|_| ())
    }

    /// Call the script function at `path` (`"render"`, `"app.ui.refresh"`)
    /// with `args`; its result (ADR-0168). The function's `this` is the
    /// object it was found on. A path that doesn't reach a function is a
    /// [`ScriptError::Native`]; a throw is a [`ScriptError::Exception`]. A
    /// returned promise isn't awaited.
    pub fn call(&self, path: &str, args: &[Value]) -> ScriptResult<Value> {
        let missing = || ScriptError::Native(format!("'{path}' is not a function"));
        if !is_dotted_path(path) {
            return Err(missing());
        }
        self.ctx.with(|ctx| {
            let mut this: JsValue = ctx.globals().into_value();
            let mut target = this.clone();
            for (i, seg) in path.split('.').enumerate() {
                let mut next: JsValue = target
                    .as_object()
                    .ok_or_else(missing)?
                    .get(seg)
                    .map_err(qerr)?;
                // a top-level `const` / `let` / `class` isn't on the global
                // object: the bare name, as `resolve_component` reads it
                // (`seg` is an identifier, checked above)
                if i == 0 && next.is_undefined() {
                    next = ctx
                        .eval::<JsValue, _>(seg)
                        .catch(&ctx)
                        .map_err(|_| missing())?;
                }
                this = std::mem::replace(&mut target, next);
            }
            let f = target.into_function().ok_or_else(missing)?;
            let json = format!(
                "[{}]",
                args.iter().map(value_to_json).collect::<Vec<_>>().join(",")
            );
            let list: Vec<JsValue> = match ctx.json_parse(json).map_err(qerr)?.into_array() {
                Some(a) => a
                    .iter()
                    .collect::<rwg_rquickjs::Result<_>>()
                    .map_err(qerr)?,
                None => Vec::new(),
            };
            let r: JsValue = f
                .call((
                    rwg_rquickjs::function::This(this),
                    rwg_rquickjs::function::Rest(list),
                ))
                .catch(&ctx)
                .map_err(|e| ScriptError::Exception {
                    message: e.to_string(),
                })?;
            Ok(js_to_value(&r))
        })
    }

    /// Evaluate a classic script; returns the result stringified (for logging).
    pub fn eval(&self, src: &str) -> ScriptResult<String> {
        self.eval_named(src, "eval_script")
    }

    /// Execute versioned global-script bytecode supplied by the trusted host.
    pub fn eval_bytecode(&self, bytes: &[u8]) -> ScriptResult<()> {
        self.ctx.with(|ctx| eval_compiled(&ctx, bytes))
    }

    /// Evaluate a classic script, retaining its source URL in exceptions.
    pub fn eval_named(&self, src: &str, filename: &str) -> ScriptResult<String> {
        self.ctx.with(|ctx| {
            let mut opts = EvalOptions::default();
            opts.filename = Some(filename.to_string());
            opts.global = true;
            opts.strict = false;
            let v: JsValue = ctx.eval_with_options(src, opts).catch(&ctx).map_err(|e| {
                ScriptError::Exception {
                    message: e.to_string(),
                }
            })?;
            Ok(stringify(&v))
        })
    }

    /// Resolve a script-component class for an unknown tag (ADR-0032).
    ///
    /// `ns` is the raw `ns="a::b"` attribute value (or `None`); `tag` is the
    /// element's lowercased tag name. Each `ns` segment is used **verbatim**;
    /// the tag is tried as `PascalCase(tag)` then, if it is a valid identifier,
    /// verbatim. The first segment resolves as a bare name in global script
    /// scope (so a top-level `class` is found), each later segment by property
    /// access. On success the class is stored in `globalThis.__rwg_components`
    /// keyed by [`component_key`] and [`ComponentResolution::Registered`] is
    /// returned.
    pub fn resolve_component(
        &self,
        ns: Option<&str>,
        tag: &str,
    ) -> ScriptResult<ComponentResolution> {
        let ns_parts: Vec<&str> = ns
            .map(|s| s.split("::").collect::<Vec<_>>())
            .unwrap_or_default();
        if !ns_parts.iter().all(|p| is_js_ident(p)) {
            return Ok(ComponentResolution::Invalid);
        }

        let pascal = pascal_case(tag);
        let mut cands: Vec<String> = Vec::with_capacity(2);
        if !pascal.is_empty() {
            cands.push(pascal.clone());
        }
        if is_js_ident(tag) && tag != pascal {
            cands.push(tag.to_string());
        }
        if cands.is_empty() {
            return Ok(ComponentResolution::Missing);
        }

        let key = component_key(ns, tag);
        let nsp: Vec<String> = ns_parts.iter().map(|s| s.to_string()).collect();
        let out = self.call_component_fn("__rwgResolveComponent", (nsp, cands, key))?;
        Ok(match out.as_str() {
            "ok" => ComponentResolution::Registered,
            "not-element" => ComponentResolution::NotAComponent,
            _ => ComponentResolution::Missing,
        })
    }

    /// Call a prelude `__rwg*` function with `args` and return its string
    /// result. The component-lifecycle bodies live in `prelude.js` - this is
    /// how the Rust side invokes them (no `format!`-built source, ADR-0032).
    fn call_component_fn<A>(&self, name: &str, args: A) -> ScriptResult<String>
    where
        A: for<'js> rwg_rquickjs::function::IntoArgs<'js>,
    {
        self.ctx.with(|ctx| -> ScriptResult<String> {
            let f: Function = ctx.globals().get(name).map_err(qerr)?;
            let r: JsValue = f
                .call(args)
                .catch(&ctx)
                .map_err(|e| ScriptError::Exception {
                    message: e.to_string(),
                })?;
            Ok(r.as_string()
                .and_then(|s| s.to_string().ok())
                .unwrap_or_default())
        })
    }

    /// Run the callbacks of the timers `ids` (due, in order) - ADR-0099. A
    /// throw is logged; the others still run.
    pub fn fire_timers(&self, ids: &[u64]) {
        let ids: Vec<f64> = ids.iter().map(|&i| i as f64).collect();
        if let Err(e) = self.call_component_fn("__rwg_fireTimers", (ids,)) {
            eprintln!("rwg-script: timer error: {e}");
        }
    }

    /// Tell the script `el.animate()` animations `ids` finished (ADR-0102):
    /// their `finished` promises resolve, `onfinish` runs.
    pub fn fire_animations_finished(&self, ids: &[u64]) {
        let ids: Vec<f64> = ids.iter().map(|&i| i as f64).collect();
        if let Err(e) = self.call_component_fn("__rwg_animFinished", (ids,)) {
            eprintln!("rwg-script: animation finish error: {e}");
        }
    }

    /// Run the queued `requestAnimationFrame` callbacks with the frame's
    /// time `now` (ms); ones they queue wait for the next frame.
    pub fn fire_animation_frames(&self, now: f64) {
        if let Err(e) = self.call_component_fn("__rwg_fireFrames", (now,)) {
            eprintln!("rwg-script: animation frame error: {e}");
        }
    }

    /// Instantiate a resolved component for `node`: `new Class(node)`, seed the
    /// `__els` identity cache with it (so `querySelector` returns the instance),
    /// then run the mount lifecycle - `this(props, kids)`, `attached()`,
    /// `patch(render())`. Only `this()` receives inputs; `render()` always
    /// takes zero arguments (ADR-0316). JSX hosts use their node-specific
    /// constructor and typed props/text-vnode kids (ADR-0310). Markup hosts
    /// use string attributes and original child `Element` wrappers. A throw
    /// at any step is logged and
    /// reflected in the return so the engine can flag a half-initialised
    /// component (`Document::component_failures`).
    pub fn component_attach(&self, key: &str, node: u64) -> ScriptResult<ComponentAttach> {
        let out = self.call_component_fn("__rwgMountComponent", (node as f64, key.to_string()))?;
        Ok(match out.as_str() {
            "ok" => ComponentAttach::Ok,
            "ctor-threw" => ComponentAttach::CtorThrew,
            "this-threw" => ComponentAttach::ThisThrew,
            "attached-threw" => ComponentAttach::AttachedThrew,
            "render-threw" => ComponentAttach::RenderThrew,
            _ => ComponentAttach::NoClass,
        })
    }

    /// `instance.attributeChanged?.(name, old, new)` for the component bound to
    /// `node` - a no-op if there's no instance or no such method. `old` / `new`
    /// are `None` for add / remove respectively.
    pub fn component_attr_changed(
        &self,
        node: u64,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
    ) -> ScriptResult<()> {
        self.call_component_fn(
            "__rwgAttrChanged",
            (
                node as f64,
                name.to_string(),
                old.map(str::to_string),
                new.map(str::to_string),
            ),
        )
        .map(|_| ())
    }

    /// `node`'s behaviors now declare `names` as script methods (ADR-0132):
    /// its element wrapper gets them as own methods, minus names it already
    /// has. An empty list removes them.
    pub fn set_native_methods(&self, node: u64, names: Vec<String>) -> ScriptResult<()> {
        self.call_component_fn("__rwgNativeMethods", (node as f64, names))
            .map(|_| ())
    }

    /// `instance.detached?.()` then drop it from the `__els` identity cache.
    /// Run a `<textarea>`'s script highlighter (ADR-0141 section 5) over `texts`,
    /// starting in `state` (JSON): per line `[runs, lineClass, stateJson]`.
    pub fn highlight_lines(
        &self,
        node: u64,
        state: &str,
        texts: Vec<String>,
    ) -> ScriptResult<Value> {
        self.ctx.with(|ctx| -> ScriptResult<Value> {
            let f: Function = ctx.globals().get("__rwgHighlight").map_err(qerr)?;
            let r: JsValue = f
                .call((node as f64, state.to_string(), texts))
                .catch(&ctx)
                .map_err(|e| ScriptError::Exception {
                    message: e.to_string(),
                })?;
            Ok(js_to_value(&r))
        })
    }

    pub fn component_detach(&self, node: u64) -> ScriptResult<()> {
        self.call_component_fn("__rwgDetachComponent", (node as f64,))
            .map(|_| ())
    }

    /// Finish old-page component instances before clearing subscriptions.
    pub fn detach_page_components(&self) -> ScriptResult<()> {
        self.call_component_fn("__rwgDetachPageComponents", ())
            .map(|_| ())
    }

    /// Fire the script listeners registered for `node` and `kind` (one node -
    /// the engine walks capture / target / bubble). Reports back
    /// `preventDefault` and `stopPropagation` via [`EventOutcome`].
    pub fn dispatch_event(
        &self,
        node: u64,
        kind: &str,
        target: u64,
        capture: bool,
    ) -> ScriptResult<EventOutcome> {
        self.dispatch_event_with_detail(node, kind, target, capture, None)
    }

    /// As [`dispatch_event`](Self::dispatch_event), but `detail` (a JSON string
    /// from `JSON.stringify(ev.detail)`) is parsed and set on the listener's
    /// event object as `event.detail` / `event.data` - for script-authored
    /// custom events (`el.dispatchEvent(new Event(t, { data }))`).
    pub fn dispatch_event_with_detail(
        &self,
        node: u64,
        kind: &str,
        target: u64,
        capture: bool,
        detail: Option<&str>,
    ) -> ScriptResult<EventOutcome> {
        let init = EventInit {
            detail,
            ..EventInit::default()
        };
        self.dispatch_event_with(node, kind, target, capture, &init)
    }

    /// As [`dispatch_event`](Self::dispatch_event), with what
    /// [`EventInit`] adds to the listener's event object.
    pub fn dispatch_event_with(
        &self,
        node: u64,
        kind: &str,
        target: u64,
        capture: bool,
        init: &EventInit<'_>,
    ) -> ScriptResult<EventOutcome> {
        let fire: Vec<(u64, Persistent<Function<'static>>, bool)> = {
            let l = self.listeners.borrow();
            l.matching(node, kind, capture)
                .map(|(id, li)| (*id, li.func.clone(), li.once))
                .collect()
        };
        if fire.is_empty() {
            return Ok(EventOutcome::default());
        }
        let outcome = self.ctx.with(|ctx| {
            let ev = Object::new(ctx.clone()).unwrap();
            let _ = ev.set(ident::TYPE, kind);
            let _ = ev.set(ident::TARGET, make_element(&ctx, target));
            // 1 capturing, 2 at the target, 3 bubbling (ADR-0161)
            let phase = if node == target {
                2
            } else if capture {
                1
            } else {
                3
            };
            let _ = ev.set(ident::EVENT_PHASE, phase);
            if let Some(json) = init.detail {
                let d = ctx
                    .json_parse(json)
                    .unwrap_or_else(|_| JsValue::new_null(ctx.clone()));
                let _ = ev.set(ident::DETAIL, d.clone());
                let _ = ev.set(ident::DATA, d);
            }
            #[cfg(feature = "system-drag-drop")]
            if let Some(drag) = init.drag {
                let existing = self
                    .drag_transfer
                    .borrow()
                    .as_ref()
                    .filter(|t| t.session == drag.session)
                    .and_then(|t| t.object.clone().restore(&ctx).ok());
                let transfer = existing.unwrap_or_else(|| {
                    let object = Object::new(ctx.clone()).unwrap();
                    let _ = object.set(ident::PREVIEW, transfer_value(&ctx, drag.preview).unwrap());
                    let _ = object.set(ident::DATA, JsValue::new_undefined(ctx.clone()));
                    *self.drag_transfer.borrow_mut() = Some(Box::new(DragTransfer {
                        session: drag.session,
                        object: Persistent::save(&ctx, object.clone()),
                        data_ready: false,
                    }));
                    object
                });
                if let Some(data) = drag.data {
                    // One conversion, shared by every listener of this drop.
                    if self
                        .drag_transfer
                        .borrow()
                        .as_ref()
                        .is_some_and(|t| !t.data_ready)
                    {
                        let _ = transfer.set(ident::DATA, transfer_value(&ctx, data).unwrap());
                        self.drag_transfer.borrow_mut().as_mut().unwrap().data_ready = true;
                    }
                }
                let _ = ev.set(ident::DATA_TRANSFER, transfer);
                let related = drag
                    .related_target
                    .map_or_else(|| JsValue::new_null(ctx.clone()), |n| make_element(&ctx, n));
                let _ = ev.set(ident::RELATED_TARGET, related);
            }
            if let Some(props) = init.props
                && let Ok(v) = ctx.json_parse(props)
                && let Some(o) = v.into_object()
            {
                for (k, v) in o.props::<String, JsValue>().flatten() {
                    let _ = ev.set(k, v);
                }
                // a key event: `getModifierState(name)` (ADR-0165)
                if ev.contains_key("ctrlKey").unwrap_or(false)
                    && let Ok(f) = ctx.globals().get::<_, Function>("__rwgModifierState")
                {
                    let _ = ev.set(ident::GET_MODIFIER_STATE, f);
                }
            }
            let clip = init
                .clipboard
                .map(|t| Rc::new(RefCell::new((t.map(str::to_owned), false))));
            if let Some(clip) = &clip {
                let _ = ev.set(ident::CLIPBOARD_DATA, clipboard_data(&ctx, clip));
            }
            if node == WINDOW_KEY {
                // the window has no Element wrapper - `currentTarget` is the
                // global object itself (ADR-0034)
                let _ = ev.set(ident::CURRENT_TARGET, ctx.globals());
                let _ = ev.set(ident::AT_WINDOW, true);
            } else {
                let _ = ev.set(ident::CURRENT_TARGET, make_element(&ctx, node));
            }

            let prevented = Rc::new(Cell::new(false));
            let stop = Rc::new(Cell::new(false));
            let stop_now = Rc::new(Cell::new(false));

            let pf = prevented.clone();
            let _ = ev.set(
                ident::PREVENT_DEFAULT,
                Function::new(ctx.clone(), move || pf.set(true)).unwrap(),
            );
            let sp = stop.clone();
            let _ = ev.set(
                ident::STOP_PROPAGATION,
                Function::new(ctx.clone(), move || sp.set(true)).unwrap(),
            );
            let sp = stop.clone();
            let sn = stop_now.clone();
            let _ = ev.set(
                ident::STOP_IMMEDIATE_PROPAGATION,
                Function::new(ctx.clone(), move || {
                    sp.set(true);
                    sn.set(true);
                })
                .unwrap(),
            );

            for (id, func, once) in fire {
                if stop_now.get() {
                    break;
                }
                if let Ok(f) = func.clone().restore(&ctx) {
                    let _ = f.call::<_, ()>((ev.clone(),)).catch(&ctx).map_err(|e| {
                        eprintln!("rwg-script: listener error: {e}");
                    });
                }
                if once {
                    self.listeners.borrow_mut().remove(id);
                }
            }
            // a string, or an element (a wrapper with its node id)
            let answer = init.answer.and_then(|name| {
                let v: JsValue = ev.get(name).ok()?;
                if let Some(s) = v.as_string() {
                    return s.to_string().ok().map(EventAnswer::Text);
                }
                let nid: JsValue = v.as_object()?.get(ident::NID).ok()?;
                nid.as_number()
                    .or_else(|| nid.as_int().map(f64::from))
                    .map(|n| EventAnswer::Node(n as u64))
            });
            EventOutcome {
                prevented: prevented.get(),
                stop_propagation: stop.get(),
                clipboard_text: clip.and_then(|c| {
                    let (text, set) = c.take();
                    set.then(|| text.unwrap_or_default())
                }),
                answer,
            }
        });
        self.host.borrow_mut().request_update();
        Ok(outcome)
    }

    /// Drop every listener and JS-owned per-node cache entry bound to `node`
    /// (call on node removal / unload). A mounted script component keeps its
    /// identity until its deferred `detached()` lifecycle call.
    pub fn drop_node_listeners(&self, node: u64) {
        self.drop_nodes(&[node]);
    }

    /// Retire nodes in the supplied order with one context entry. Keep each
    /// call isolated so an exception on one wrapper cannot strand the rest.
    pub fn drop_nodes(&self, nodes: &[u64]) {
        if nodes.is_empty() {
            return;
        }
        self.ctx.with(|ctx| {
            let drop_node = ctx
                .globals()
                .get::<_, Function>("__rwgDropNode")
                .catch(&ctx);
            for &node in nodes {
                self.listeners.borrow_mut().drop_node(node);
                if let Ok(f) = &drop_node {
                    let _ = f.call::<_, ()>((node as f64,)).catch(&ctx);
                }
            }
        });
    }

    /// Clear page subscriptions after managed teardown. The owning Document
    /// discards this runtime before loading the replacement page (ADR-0319).
    pub fn clear_page_listeners(&self) {
        #[cfg(all(
            any(windows, target_os = "macos", target_os = "linux"),
            feature = "system-drag-drop"
        ))]
        let _ = self.call_component_fn("__rwgResetDrags", ());
        #[cfg(feature = "system-dialogs")]
        let _ = self.call_component_fn("__rwgResetFileDialogs", ());
        self.listeners.borrow_mut().clear();
        let _ = self.call_component_fn("__rwgResetPageSubscriptions", ());
    }

    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    pub fn complete_drag(&self, token: u64, result: Result<&str, String>) {
        let (ok, message) = match result {
            Ok(effect) => (true, effect.to_owned()),
            Err(error) => (false, error),
        };
        let _ = self.call_component_fn("__rwgFinishDrag", (token as f64, ok, message));
    }

    /// Deliver a file result to this page's pending Promise, outside a native call.
    #[cfg(feature = "system-dialogs")]
    pub fn complete_file_dialog(&self, token: u64, result: Result<Value, String>) {
        let response = match result {
            Ok(v) => format!("={}", v.to_json()),
            Err(e) => format!("!{e}"),
        };
        let _ = self.call_component_fn("__rwgFinishFileDialog", (token as f64, response));
    }

    /// Whether `node` has a script listener for `kind` on the `capture`
    /// pass - the engine asks before building an event's JSON (ADR-0135).
    pub fn has_listeners(&self, node: u64, kind: &str, capture: bool) -> bool {
        self.listeners
            .borrow()
            .matching(node, kind, capture)
            .next()
            .is_some()
    }

    pub fn listener_count(&self) -> usize {
        self.listeners.borrow().len()
    }

    /// Live QuickJS-managed bytes, excluding Rust-side DOM and resource caches.
    /// Intended for diagnostics and resident-memory regression measurements.
    pub fn heap_bytes(&self) -> usize {
        self.rt.memory_usage().memory_used_size as usize
    }

    /// Whether any script listener takes events of type `ty`.
    pub fn listens_to(&self, ty: &str) -> bool {
        self.listeners.borrow().listens_to(ty)
    }

    /// Run pending promise jobs. Returns `true` if any ran.
    pub fn run_jobs(&self) -> bool {
        let mut any = false;
        while self.rt.execute_pending_job().unwrap_or(false) {
            any = true;
        }
        any
    }

    /// Is a promise job queued but not yet run? The engine's pump checks this so
    /// a `componentUpdate()` microtask (ADR-0035 step C) is drained in the same
    /// frame it was scheduled.
    pub fn has_pending_jobs(&self) -> bool {
        self.rt.is_job_pending()
    }
}

fn qerr(e: rwg_rquickjs::Error) -> ScriptError {
    ScriptError::Native(e.to_string())
}

/// Outcome of [`ScriptEngine::resolve_component`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentResolution {
    /// A class extending `Element` was found and stored in `__rwg_components`.
    Registered,
    /// Nothing resolved at that path.
    Missing,
    /// A value resolved, but it is not a class extending `Element`.
    NotAComponent,
    /// An `ns` segment was not a valid identifier - never probed.
    Invalid,
}

/// Outcome of [`ScriptEngine::component_attach`] (review2 P2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentAttach {
    /// instance constructed, `__els` seeded, `attached()` returned normally
    Ok,
    /// `key` was not in `__rwg_components` (a stale resolve) - nothing attached
    NoClass,
    /// the class constructor threw - no instance; the behavior is inert
    CtorThrew,
    /// `this(props, kids)` threw - the instance exists but props weren't
    /// processed; `attached()` / `render()` were skipped
    ThisThrew,
    /// `attached()` threw - the instance exists (in `__els`) but is
    /// half-initialised; `detached()` will still fire on removal
    AttachedThrew,
    /// the initial `patch(render())` threw - the instance is mounted and
    /// `attached()` ran, but its subtree is missing / partial
    RenderThrew,
}

/// The `__rwg_components` map key for a `(ns, tag)` pair: `"a::b::tag"` when
/// namespaced, otherwise just `"tag"`.
pub fn component_key(ns: Option<&str>, tag: &str) -> String {
    match ns {
        Some(n) if !n.is_empty() => format!("{n}::{tag}"),
        _ => tag.to_string(),
    }
}

/// A valid JS identifier: `[A-Za-z_$][A-Za-z0-9_$]*`.
fn is_js_ident(s: &str) -> bool {
    let mut it = s.chars();
    match it.next() {
        Some(c) if c == '_' || c == '$' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    it.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}

fn stringify(v: &JsValue<'_>) -> String {
    if v.is_undefined() {
        return "undefined".into();
    }
    if v.is_null() {
        return "null".into();
    }
    let ctx = v.ctx();
    ctx.json_stringify(v.clone())
        .ok()
        .flatten()
        .and_then(|s| s.to_string().ok())
        .or_else(|| v.as_string().and_then(|s| s.to_string().ok()))
        .unwrap_or_else(|| format!("{v:?}"))
}

/// A clipboard event's text, and whether a listener set it.
type ClipboardCell = Rc<RefCell<(Option<String>, bool)>>;

#[cfg(test)]
mod tests;
