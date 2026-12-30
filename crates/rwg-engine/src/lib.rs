//! `rwg-engine` - the [`Document`]: DOM + stylist + computed styles + layout +
//! display list, the [`Document::pump`] that reconciles them, the DOM
//! [`events`] model driving input, and (with the `script` feature) a QuickJS
//! runtime wired to the DOM.
//!
//! # Frame pipeline (`../../docs/architecture.md` section 2.3)
//!
//! ```text
//! mutate -> dirty flags -> pump():
//!   restyle -> relayout -> repaint -> DisplayList
//! ```
//!
//! Invalidation determines which phases run. Restyle and repaint can work on
//! affected subtrees; resize can reuse a prepared page layout (ADR-0323):
//!
//! * **restyle** - a document-level invalidation (`load_html`, `set_viewport`,
//!   `set_media`) recomputes every element; a state / attribute mutation
//!   recomputes just the flagged subtree(s) (`restyle_roots`). Computed styles
//!   are deduplicated into a shared [`Rc`] pool (`StylePool`, ADR-0027) and
//!   an identical previous element sibling's style is reused without running
//!   the cascade at all (sibling style sharing, ADR-0029).
//! * **relayout** - runs for structural / viewport invalidation or when the
//!   restyle's worst `ComputedStyle::diff_kind` is `Layout` (ADR-0025).
//!   A `:hover` colour flip skips layout. When required, document layout is
//!   rebuilt using fresh rwg layout arenas. Measurement caches and gutter
//!   re-solves reuse an arena within a layout call, not across frames;
//!   persistent incremental layout is future work (ADR-0080).
//! * **repaint** - a paint-only change (or an element scroll) re-emits just the
//!   affected subtree's [`rwg_gfx::DrawCmd`]s and splices them into the retained
//!   display list, returning a damage rect (`PumpStats::damage`, ADR-0028).
//!   A structural / viewport change rebuilds it whole.
//!
//! `Document::needs_pump` is O(1): every mutation path sets `dirty_flag`, a
//! `needs_*` flag, or a `NodeFlags` bit the pump scans.
//!
//! # Threading
//!
//! Single UI thread; the mutable state lives behind `Rc<RefCell<DocInner>>`
//! (ADR-0008) so the script bindings and event listeners can call back into it
//! without a self-referential borrow. **Never hold that borrow across a script
//! call or `dispatch_event`.**

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

use rwg_value::names::ident;
use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;
#[cfg(feature = "script")]
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rwg_css::cascade::{MediaContext, Stylist};
use rwg_css::functions::{CssFunction, CssFunctionError};
use rwg_css::parser::Stylesheet;
use rwg_css::{ComputedStyle, Origin};
pub use rwg_diagnostics::{
    Diagnostic, DiagnosticLevel, DiagnosticSink, Diagnostics, SourceLocation,
};
use rwg_dom::{Dom, ElementCursor, NodeFlags, NodeId, NodeKind, NodeMap, State, StateKind, html};
use rwg_geom::{Point, Rect, Size};
use rwg_gfx::{Canvas, DisplayList, RecordingCanvas};
use rwg_layout::{LayoutTree, TextMeasure};
use smallvec::SmallVec;

/// A per-frame set of dirty node ids (scroll / paint-only). Usually one or two;
/// stays inline, `std::mem::take` costs no allocation.
type DirtyNodes = SmallVec<[NodeId; 8]>;

pub use rwg_css::system_colors::SystemColors;
pub use rwg_gfx::TextRun;
pub use rwg_layout::{CrudeText, crude_text_measure};

pub mod behavior;
pub use behavior::{
    Behavior, BehaviorCtx, Describe, FieldText, PendingSelectPopup, ScriptProperty, SelectOption,
    TooltipHit,
};

pub mod events;
pub use events::{
    AnimationData, ChromeHit, ClipboardData, CommandData, Composition, CompositionData, EditAction,
    Event, EventCtx, EventData, InputData, InputType, KeyData, ListenerId, Modifiers, MouseButton,
    MouseData, PendingChromeCommand, Phase, TextInputState, TransitionData, WheelData,
};

#[cfg(feature = "script")]
mod script_host;
#[cfg(feature = "script")]
pub use rwg_script::{ScriptError, ScriptResult};
#[doc(hidden)]
#[cfg(feature = "native-modules")]
pub mod __native {
    pub use rwg_script::native::*;
    pub use rwg_script::native::{Ctx, Module, Object};

    pub fn call(ctx: &Ctx<'_>) -> Result<crate::host::Call> {
        Ok(crate::host::Call {
            doc: native_document_id(ctx)?,
        })
    }
}

/// Source-loading budgets for one page's static JavaScript module graphs.
/// Limits are copied when HTML loads; changing them affects the next page.
#[cfg(feature = "script")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleLimits {
    /// Distinct module entries, including inline and external root modules.
    pub max_modules: usize,
    /// Maximum bytes per module: UTF-8 source or versioned bytecode artifact.
    pub max_source_bytes: usize,
    /// Maximum total resource bytes processed for the page's module graphs.
    pub max_total_source_bytes: usize,
}

#[cfg(feature = "script")]
impl Default for ModuleLimits {
    fn default() -> Self {
        Self {
            max_modules: 128,
            max_source_bytes: 256 << 10,
            max_total_source_bytes: 2 << 20,
        }
    }
}

pub mod host;
mod resources;
pub use resources::ResourceState;

mod remote;

#[cfg(feature = "a11y")]
mod a11y;
#[cfg(feature = "a11y")]
pub use a11y::AccessibilitySent;
#[cfg(feature = "a11y")]
pub use accesskit;
mod animation;
mod computed;
mod document_assets;
#[cfg(feature = "system-drag-drop")]
pub mod drag_drop;
mod image_events;
#[cfg(feature = "system-drag-drop")]
pub use drag_drop::{DropError, DropHandler, DropOutcome, FileDropHandler};
mod event_type;
mod form;
#[cfg(feature = "textarea")]
pub mod highlight;
mod hit;
#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
mod image_animation;
mod keys;
mod keys_gen;
mod layout_phase;
mod lifecycle;
pub use lifecycle::UnloadReason;
#[cfg(feature = "system-dialogs")]
pub use window::system_dialogs;
#[cfg(feature = "vsync")]
mod frame_clock;
mod mutation;
mod paint_phase;
mod picker;
mod placed;
mod popup;
mod pump;

/// Temporary opt-branch hook. A probe must not call back into the engine:
/// measurements can be taken while a document is mutably borrowed.
#[cfg(feature = "frame-probe")]
#[doc(hidden)]
pub static FRAME_PROBE: std::sync::OnceLock<FrameProbe> = std::sync::OnceLock::new();
#[cfg(feature = "frame-probe")]
#[doc(hidden)]
pub type FrameProbe = fn(&'static str, [i64; 4]);

// Select the macro here so the Linux host and engine share one Cargo
// feature. With the feature off, even the arguments disappear.
#[cfg(feature = "frame-probe")]
#[doc(hidden)]
#[macro_export]
macro_rules! frame_mark {
    (@enabled $block:block) => {
        if $crate::FRAME_PROBE.get().is_some() $block
    };
    ($name:expr, $a:expr, $b:expr, $c:expr, $d:expr $(,)?) => {
        if let Some(record) = $crate::FRAME_PROBE.get() {
            record($name, [$a as i64, $b as i64, $c as i64, $d as i64]);
        }
    };
}

#[cfg(not(feature = "frame-probe"))]
#[doc(hidden)]
#[macro_export]
macro_rules! frame_mark {
    ($($args:tt)*) => {};
}

#[cfg(feature = "vsync")]
pub use frame_clock::FramePacing;
mod reconcile;
mod scroll;
mod sticky;
mod style;
#[cfg(feature = "table")]
pub mod table;
#[cfg(any(feature = "table", feature = "vtree"))]
mod template;
#[cfg(test)]
mod tests;
mod text_edit;
pub mod tip;
mod title;
#[cfg(feature = "tree")]
pub mod tree;
pub mod view_transition;
mod views;
pub mod window;
mod window_size;
pub use event_type::{EventKind, EventType};
pub use keys::{Key, KeyBindings, Location};
pub use keys_gen::{Code, NamedKey};
pub use popup::popup_placement;
pub use views::ViewRequest;
pub use window_size::ContentSize;

use paint_phase::viewport_offset;
pub use remote::DocumentRemote;
pub use window::{
    QuitWhen, SelectPopupPlacement, Window, WindowBuilder, WindowError, WindowPlacement, WindowSpec,
};

/// Closures [`Window::post`] queued for a document's next frame.
pub(crate) type LocalTasks = Rc<RefCell<Vec<Box<dyn FnOnce(&mut Document)>>>>;
pub use rwg_resources::{ErrorCode, LoadError, Response as ResourceResponse, SchemeHandler};
// the `url` crate's own page (docs.rs), not a copy of it here
#[doc(no_inline)]
pub use rwg_resources::Url;
use style::{StylePool, VirtualStyleEntry};

/// Mutable document state. Shared (via `Rc<RefCell<_>>`) between [`Document`] and
/// the script bindings. Pointer / focus / capture state is **not** here - it
/// lives in [`events::InteractionState`] owned directly by [`Document`], so
/// input synthesis runs without this borrow (review2 P2.2).
/// The UA theme a document starts with (ADR-0256): the platform's - but
/// the engine's own tests assert the Windows theme's measures on every
/// platform; the Mac theme's tests pick it.
#[cfg(not(test))]
const UA_THEME: rwg_css::ua::Theme = rwg_css::ua::Theme::NATIVE;
#[cfg(test)]
const UA_THEME: rwg_css::ua::Theme = rwg_css::ua::Theme::Windows;

pub struct DocInner {
    #[cfg(all(feature = "table", feature = "script"))]
    pub(crate) script_tables: Option<std::rc::Rc<std::cell::RefCell<table::script::Bridge>>>,
    #[cfg(feature = "table")]
    pub(crate) tables: rwg_dom::NodeMap<table::State>,
    #[cfg(feature = "tree")]
    pub(crate) trees: rwg_dom::NodeMap<tree::State>,
    #[cfg(all(feature = "vtree", feature = "script"))]
    pub(crate) script_trees: Option<std::rc::Rc<std::cell::RefCell<tree::source::script::Bridge>>>,
    #[cfg(feature = "tree")]
    pub(crate) tree_layout_epoch: u64,
    #[cfg(feature = "table")]
    pub(crate) table_interactions: rwg_dom::NodeMap<table::Interaction>,
    #[cfg(feature = "table")]
    pub(crate) table_layout_epoch: u64,
    #[cfg(feature = "table")]
    pub(crate) table_span_rows: rwg_dom::NodeMap<Vec<NodeId>>,
    pub dom: Dom,
    stylist: Stylist,
    /// the UA sheet - the shared built-in one unless the host replaced it
    /// ([`Document::set_user_agent_css`])
    ua_sheet: Rc<Stylesheet>,
    /// the UA theme (ADR-0256): the platform's, or the app's choice with
    /// the feature `ua-themes`
    ua_theme: rwg_css::ua::Theme,
    /// the host's system colours, light and dark (ADR-0257); `None` keeps
    /// the theme's defaults
    system_colors: Option<Box<(SystemColors, SystemColors)>>,
    author_sheets: Vec<Rc<Stylesheet>>,
    base_url: Option<Url>,
    external_styles: Option<Box<document_assets::ExternalStyles>>,
    initial_ready: bool,
    lifecycle: lifecycle::Lifecycle,
    /// per-element computed style, **shared** - identical computed styles across
    /// the tree point at one `Rc` from `style_pool`.
    /// A restyle that lands on an already-pooled value is a refcount bump, and
    /// `diff_kind` short-circuits on `Rc::ptr_eq`.
    styles: NodeMap<Rc<ComputedStyle>>,
    pending_images: NodeMap<Option<Url>>,
    style_pool: StylePool,
    layout: LayoutTree,
    /// Prepared body layout across pure viewport changes. Geometry-input
    /// changes clear it; complex independent sublayouts keep the fresh path.
    layout_cache: RefCell<rwg_layout::LayoutCache>,
    /// Moved or removed children awaiting one selector check per parent.
    changed_siblings: rwg_dom::NodeSet,
    /// content-box (width, height) of every element with `container-type` set
    /// (ADR-0054), as of the *last completed* [`Self::relayout`] - the size
    /// `@container` rules and `cq*` length units resolve against. Only ever
    /// non-empty when [`Stylist::has_container_queries`] is true; a document
    /// that never uses the feature keeps this empty at zero cost.
    container_boxes: NodeMap<(f32, f32)>,
    /// Set by [`Self::relayout`] when `container_boxes` changed - read (and
    /// consumed) by [`Document::pump_once`]'s *next* pass to force another
    /// restyle+layout, and by [`Document::has_pending_work`] so
    /// `pump_timed`'s settle loop doesn't stop first. Deliberately **not**
    /// one of the flags `pump_once` resets unconditionally at the end of
    /// every pass (`needs_restyle` et al.) - it's set from *inside* that
    /// same reset's enclosing pass, for the pass *after*, the same way a
    /// deferred action's DOM mutation (run after that reset) leaves fresh
    /// dirty state for `pump_timed` to pick up.
    container_dirty: bool,
    /// per-element scroll offset (px); `root` key = page scroll
    scroll: NodeMap<Point>,
    viewport: Size,
    /// reserved width of the page's vertical scrollbar gutter (0 = no page bar).
    /// Taken out of the layout viewport width so content reflows around it, the
    /// same reserved-gutter model element scroll frames use.
    page_sb: f32,
    /// reserved height of the page's horizontal scrollbar, off the
    /// viewport's bottom (0 = none; ADR-0218)
    page_sb_h: f32,
    /// The pinned custom-chrome `<title>` strip (ADR-0059): `(node, height)`
    /// when [`Self::chrome_title`] has a layout box. Set by
    /// [`Self::relayout`], which lays that subtree out on its own at the top
    /// of the viewport (full width, never narrowed by the page gutter) and
    /// `<body>`'s remaining content below it. The page scroller's scrollport
    /// is then `[height, viewport.h)` - the strip and everything inside it
    /// (including its own scroll containers) never takes the page scroll
    /// offset; see [`Self::page_scroll_for`] / [`Self::viewport_offset_of`] /
    /// [`Self::hit_viewport`].
    pinned: Option<(NodeId, f32)>,
    /// The subtrees laid out and painted apart from the page, which never
    /// take the page scroll: the pinned title (first, when there is one)
    /// and the `position: fixed` boxes (ADR-0177), in paint order. Set by
    /// [`Self::relayout`].
    unscrolled: Vec<NodeId>,
    /// Where the fixed boxes end in [`Self::unscrolled`]: the view roots
    /// (ADR-0188) follow, painted into lists of their own.
    fixed_end: usize,
    /// The elements shown in windows of their own (ADR-0188).
    views: Vec<views::View>,
    /// The windows the host is asked to open or close.
    view_requests: Vec<ViewRequest>,
    /// The host shows views in windows (`Document::set_window_views`).
    window_views: bool,
    dialog_views: bool,
    /// Host can display authored SplitButton views independently of pickers.
    split_popup_views: bool,
    /// The view the pointer events come from, `None` for the page.
    pointer_view: Option<NodeId>,
    /// Per-element hit bounds for pruning hit-tests (`hit_recurse`): the
    /// border box union every descendant's bounds (a clipping container: just its
    /// own box), mapped through the element's own `transform`. Built lazily
    /// on the first hit-test after an invalidation (`None`): relayout, a full
    /// restyle, or a subtree restyle that changed a `transform`.
    hit_bounds: RefCell<Option<hit::HitBounds>>,
    /// Where restyled boxes painted *outside* their border box before the
    /// restyle (`rwg_paint::ink_overflow` of the old style: shadow, focus
    /// ring), in document coordinates. `repaint_incremental` adds these to
    /// the damage - the new style may no longer reach there, so without them
    /// a removed outline / shadow stays on screen. Cleared every pump.
    stale_ink: Vec<(NodeId, Rect)>,
    /// where copy / cut / paste go: the host's clipboard ([`host::set_clipboard`],
    /// ADR-0081, ADR-0213)
    clipboard: Box<dyn rwg_clipboard::Clipboard>,
    /// The page was scrolled since the last pump. Cheaper than `needs_paint`:
    /// the retained list is patched (`patch_page_scroll`) instead of
    /// re-recorded.
    page_scroll_dirty: bool,
    /// a mouse wheel's notches scroll smoothly (ADR-0111)
    smooth_wheel: bool,
    /// whose conventions the editors read keys by (ADR-0243)
    key_bindings: KeyBindings,
    /// Index of the page scroller's `PushTransform` in the display list the
    /// last full [`Self::repaint`] recorded - before every body command, so
    /// incremental splices never move it.
    page_transform_at: Option<usize>,
    root: NodeId,
    needs_restyle: bool,
    needs_layout: bool,
    needs_paint: bool,
    /// element scroll frames whose offset changed since the last pump - a
    /// paint-only update confined to their subtree (transform + scrollbar
    /// thumb), never a full repaint. Page scroll (`root`) is not listed here:
    /// its transform is document-level and its damage is the whole viewport.
    scroll_dirty: DirtyNodes,
    /// reused across incremental repaints so they allocate nothing per frame
    paint_scratch: RecordingCanvas,
    /// bumped whenever a mutation needs a pump (shared with [`Document`] and the
    /// script host); a [`BehaviorCtx`] sets it too
    dirty_flag: Rc<Cell<bool>>,
    /// native DOM event listeners (see [`events`])
    listeners: events::ListenerTable,
    /// `name -> factory` for `behavior:` (ADR-0031); built-ins registered in
    /// [`Document::new`], app ones via `Document::register_behavior`
    behavior_registry: behavior::BehaviorRegistry,
    /// selector-driven attachments from `Document::attach_behavior` (Rust-only)
    behavior_rules: Vec<behavior::BehaviorRule>,
    next_behavior_rule_id: u32,
    /// attached native-control instances, per element (reconciled after restyle)
    behaviors: NodeMap<Vec<behavior::Attached>>,
    /// textarea highlighters a host set, with the generation they were set
    /// in (ADR-0141 section 5)
    #[cfg(feature = "textarea")]
    highlighters: NodeMap<(u64, Rc<dyn highlight::DynHighlighter>)>,
    #[cfg(feature = "textarea")]
    hl_generation: u64,
    /// script highlighter batches for the pump to run, and their answers
    #[cfg(all(feature = "textarea", feature = "script"))]
    hl_batches: Vec<highlight::ScriptBatch>,
    #[cfg(all(feature = "textarea", feature = "script"))]
    hl_answers: NodeMap<Vec<highlight::ScriptAnswer>>,
    /// textarea mark layers a host set (layer, version, marks; `None`
    /// clears), for the textarea's next frame (ADR-0141 section 7)
    #[cfg(feature = "textarea")]
    mark_ops: NodeMap<Vec<highlight::MarkOp>>,
    /// child elements placed by a control (ADR-0140), and the hosts whose
    /// children changed size in the last relayout
    placed: NodeMap<placed::Placed>,
    placed_resized: std::collections::HashSet<NodeId>,
    /// elements whose state changed after this pass's restyle - set by a
    /// behavior as it attached (a checkbox's `checked`, ADR-0199), or the
    /// dark scheme (ADR-0200): restyled in the next pass
    restyle_next: Vec<NodeId>,
    /// distinct element tags in the current tree that are **not** standard HTML
    /// elements - candidates for script-component upgrade (ADR-0032). Refreshed
    /// on `load_html` / structural change; consumed by the component resolver.
    #[cfg(feature = "script")]
    unresolved_tags: HashSet<String>,
    /// `(tag, ns)` pairs the script resolver has bound to a component class
    /// (stored in JS `__rwg_components`). An element matching one gets a
    /// [`behavior::ScriptComponent`] on the next reconcile.
    #[cfg(feature = "script")]
    resolved_components: HashSet<behavior::ComponentKey>,
    /// Hosts with a node-specific JSX constructor (ADR-0310). Constructors
    /// stay in QuickJS; this set only selects the shared behavior lifecycle.
    #[cfg(feature = "script")]
    jsx_components: HashSet<NodeId>,
    /// a structural mutation (`set_inner_html`, `appendChild`) may have added
    /// unknown tags - the next pump refreshes `unresolved_tags` and re-runs the
    /// component resolver before reconciling (ADR-0032). Only consumed with the
    /// `script` feature.
    #[cfg(feature = "script")]
    needs_component_rescan: bool,
    /// `(node, reason)` for elements whose component `new Class()` / `attached()`
    /// did not complete cleanly - a half-initialised or inert component. Cleared
    /// on `load_html` and on a clean re-attach / detach (review2 P2.3).
    #[cfg(feature = "script")]
    component_failures: Vec<(NodeId, &'static str)>,
    /// The focused element, mirrored from `Document`'s interaction state for
    /// what only has `DocInner` (`document.activeElement`, dialogs).
    pub(crate) focused: Option<NodeId>,
    /// Origin of the native composition, retained until the host ends it.
    pub(crate) composition_origin: Option<NodeId>,
    /// Open modal dialogs, bottom to top, each with the element focused
    /// before it opened (ADR-0185).
    pub(crate) modal: Vec<(NodeId, Option<NodeId>)>,
    /// Dialogs `window.showModal` made, to open modal with these options
    /// once their behavior attaches (ADR-0189).
    pub(crate) pending_modal: Vec<(NodeId, rwg_value::Value)>,
    /// What the script's `MutationObserver`s watch (ADR-0179): each node, and
    /// whether its subtree too. Empty: no change is recorded.
    #[cfg(feature = "script")]
    mutation_watch: Vec<(NodeId, bool)>,
    /// Changes under a watched node, for delivery after the turn.
    #[cfg(feature = "script")]
    mutation_log: Vec<mutation::MutationRec>,
    /// What the script's `ResizeObserver`s watch (ADR-0179), with the sizes
    /// last reported (`None`: report it next whatever its size).
    #[cfg(feature = "script")]
    resize_watch: Vec<(NodeId, Option<mutation::BoxSizes>)>,
    /// Boxes that changed size, for delivery after the pump.
    #[cfg(feature = "script")]
    resize_log: Vec<(NodeId, mutation::BoxSizes)>,
    /// FFI keys of DOM nodes freed by a structural mutation since the last
    /// [`Document::reap_script_side`] - their QuickJS listeners are dropped
    /// there, out of the `DocInner` borrow (review2 P0).
    #[cfg(feature = "script")]
    removed_node_keys: Vec<u64>,
    /// Nodes whose behaviors' [`Behavior::script_methods`] may have changed
    /// since the last [`Document::reap_script_side`], which hands JS the
    /// current set (ADR-0132).
    #[cfg(feature = "script")]
    native_method_nodes: Vec<NodeId>,
    /// The non-reentrant event walk keeps its target alive (ADR-0366).
    dispatch_target: Option<NodeId>,
    /// Removed branches that held the target. Empty on ordinary dispatch.
    detached_during_dispatch: Vec<NodeId>,
    /// behavior actions queued via [`BehaviorCtx::post`], drained against the
    /// live `Document` after the current `dispatch_event` / `pump`
    deferred: Vec<behavior::DeferredAction>,
    /// a `<select>` asking to show its dropdown (ADR-0057) - set by
    /// [`Document::request_select_popup`], taken by
    /// [`Document::take_pending_select_popup`]. The engine never creates a
    /// popup itself (ADR-0008): this is the entire hand-off to the host.
    pending_select_popup: Option<behavior::PendingSelectPopup>,
    /// the `<select>` dropdown open as a view (ADR-0222)
    picker: Option<Box<picker::Picker>>,
    /// Cold popup lifecycle and SplitButton data (ADR-0288, ADR-0291).
    popups: Option<Box<popup::PopupState>>,
    /// the open hover tip's `<rwg-tip>`, a view (ADR-0223)
    tip: Option<NodeId>,
    /// an accessibility tree was asked for: an assistive technology
    /// listens, and controls lay out what it may read beyond the view
    /// (ADR-0228)
    #[cfg(feature = "a11y")]
    a11y_wanted: bool,
    #[cfg(feature = "a11y")]
    a11y_revision: u64,
    /// controls' labels measured once (ADR-0224)
    label_widths: layout_phase::LabelWidths,
    /// a custom title bar's minimize/maximize/close element was clicked
    /// (ADR-0058) - set by the always-registered internal chrome click
    /// watcher, taken by [`Document::take_pending_chrome_command`]. Like
    /// `pending_select_popup`, the engine never touches a real `HWND`
    /// itself; the host (`rwg-win`) turns this into `ShowWindow`/`WM_CLOSE`.
    pending_chrome_command: Option<events::PendingChromeCommand>,
    /// whether the OS window is currently the active/foreground one
    /// (ADR-0058) - mirrored onto `:window-inactive` (the root element) and
    /// a bubbling `activate`/`deactivate` window-level event by
    /// [`Document::set_window_active`]. Assumed active until told otherwise
    /// (a freshly created, shown window normally is).
    window_active: bool,
    /// `<title>`'s `NodeId`, cached once per [`Self::load_html`] (ADR-0058) -
    /// `Some` only when it has element children (custom chrome active).
    /// Restyle reads this to override the UA sheet's `title { display: none
    /// }` for exactly that node ([`Self::restyle`]/[`Self::restyle_subtree`]);
    /// it must be a cached field, not `Self::chrome_title_node()` called
    /// fresh per restyle, since a subtree restyle runs once per *dirty
    /// region* and re-scanning the whole DOM for `<title>` on every one of
    /// those turns a widely-scattered edit into O(nodes^2) (caught by
    /// `xtask bench`'s `scattered_dirty` case).
    chrome_title: Option<NodeId>,
    /// Floor for the chrome `<title>`'s own `min-height` (engine/logical px,
    /// ADR-0058 point 8): a Win32 host sets this to its native caption
    /// cluster's real height (`chrome::effective_caption_height`) so body
    /// layout never reserves *less* space for the title strip than DWM
    /// itself will visually treat as caption - otherwise `.content`'s first
    /// child starts inside the area the render-level `punch` unconditionally
    /// clears every frame (ADR-0058 point 10) and gets silently erased at
    /// the top. Only applied when the title's own CSS doesn't already set a
    /// `min-height` (restyle/restyle_subtree, same "override the default
    /// only" shape as the `display: none` override below). Zero (the
    /// default) is a no-op for `type=custom` and plain titles, which never
    /// read it.
    chrome_min_height: f32,
    /// Native nonvisible top frame inside the client surface (ADR-0295).
    chrome_top_inset: f32,
    /// What the system's caption buttons take at the left and the right
    /// end of a `type=system` title strip (DIP, ADR-0253): added to the
    /// `<title>`'s padding, so its content lays out beside them.
    chrome_reserved: (f32, f32),
    /// Computed styles of **virtual elements** (ADR-0062) - style-only
    /// stand-ins a native control resolves through the cascade without them
    /// existing in the DOM (`log-view run.error`, `log-view gutter`), keyed
    /// by their parent element. Dropped for a parent whenever a restyle
    /// covers it ([`Self::invalidate_virtual_styles`]).
    virtual_styles: NodeMap<Vec<VirtualStyleEntry>>,
    /// text-caret blink phase - `true` = drawn. Flipped by
    /// [`Document::blink_caret`]; forced back to `true` on any edit / caret
    /// move (via [`BehaviorCtx::request_paint_subtree`]). Read by
    /// [`Behavior::paint`](behavior::Behavior::paint).
    caret_phase: bool,
    /// the system's caret blink time in ms, what `caret-blink-time: auto`
    /// means; `None`: the system's caret doesn't blink (ADR-0144)
    system_caret_blink: Option<f32>,
    /// bumped whenever activity in the focused field turns the caret back
    /// on: the host restarts its blink timer (ADR-0144)
    caret_epoch: u64,
    /// nodes needing an incremental **paint-only** subtree repaint next pump
    /// (a caret move, a blink, a value edit - none of which restyle or reflow).
    paint_dirty: DirtyNodes,
    /// the pump's repaint roots, kept between frames for its capacity: a
    /// `:hover` allocates nothing for them (ADR-0173)
    repaint_buf: Vec<NodeId>,
    /// the laid-out `position: sticky` boxes, rebuilt after each layout
    /// (ADR-0174)
    sticky_nodes: Vec<NodeId>,
    /// running CSS transitions and the animation clock (ADR-0094)
    animations: animation::Animations,
    #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
    image_animations: image_animation::ImageAnimations,
    /// this document's id in the thread's host, which loads and caches its
    /// resources (ADR-0213, ADR-0215)
    doc_id: host::DocId,
    /// set by the host when a load this document waited for landed;
    /// taken by [`Self::poll_resources`]
    resources_loaded: Rc<Cell<Option<bool>>>,
    /// the host's registrations this document has taken in
    /// ([`host::generation`])
    host_generation: u64,
    /// the first `<title>` as last found, good while the DOM's
    /// `title_epoch` is `title_epoch` (ADR-0216)
    title_node: Option<NodeId>,
    title_epoch: u64,
    /// what the window shows when `<title>` has markup and no
    /// `[role=label]` to take the title it was given
    title_fallback: Option<String>,
    /// what [`Document::take_title_change`] last reported
    title_reported: Option<String>,
    /// shared with [`Document::diagnostics`] -- kept here too so `load_html`'s
    /// own `Stylesheet::parse_with_diagnostics` call (author `<style>` tags)
    /// can reach it without borrowing `Document` from inside a `DocInner`
    /// method.
    diagnostics: rwg_diagnostics::Diagnostics,
}

impl DocInner {
    /// [`Document::viewport_rect_of`]: `id`'s border box where it's drawn.
    pub(crate) fn viewport_rect_of(&self, id: NodeId) -> Option<Rect> {
        let mut b = self.layout.get(id)?.border_box;
        let off = self.viewport_offset_of(id);
        // stuck boxes, it or around it, move it too (ADR-0174)
        if !self.sticky_nodes.is_empty() {
            for a in std::iter::once(id).chain(self.dom.ancestors(id)) {
                b = b.translate(self.layout.sticky_offset(a));
            }
        }
        Some(b.translate(Point::new(-off.x, -off.y)))
    }

    fn new(dirty_flag: Rc<Cell<bool>>, diagnostics: rwg_diagnostics::Diagnostics) -> Self {
        let resources_loaded = Rc::new(Cell::new(None));
        let doc_id = host::add_document(dirty_flag.clone(), resources_loaded.clone());
        let dom = Dom::new();
        let root = dom.document();
        let mut stylist = Stylist::with_ua();
        stylist.set_diagnostics(diagnostics.clone());
        stylist.set_shared_css_functions(host::css_functions());
        DocInner {
            dom,
            stylist,
            ua_sheet: rwg_css::ua::shared_sheet_for(UA_THEME),
            ua_theme: UA_THEME,
            system_colors: None,
            author_sheets: Vec::new(),
            base_url: None,
            external_styles: None,
            initial_ready: true,
            lifecycle: lifecycle::Lifecycle::default(),
            styles: NodeMap::default(),
            pending_images: NodeMap::default(),
            style_pool: StylePool::default(),
            layout: LayoutTree::default(),
            layout_cache: Default::default(),
            changed_siblings: Default::default(),
            container_boxes: NodeMap::default(),
            container_dirty: false,
            scroll: NodeMap::default(),
            viewport: Size::new(800.0, 600.0),
            page_sb: 0.0,
            page_sb_h: 0.0,
            pinned: None,
            unscrolled: Vec::new(),
            fixed_end: 0,
            views: Vec::new(),
            view_requests: Vec::new(),
            window_views: false,
            dialog_views: false,
            split_popup_views: false,
            pointer_view: None,
            hit_bounds: RefCell::new(None),
            stale_ink: Vec::new(),
            clipboard: Box::new(host::HostClipboard),
            page_scroll_dirty: false,
            smooth_wheel: true,
            key_bindings: KeyBindings::default(),
            page_transform_at: None,
            root,
            needs_restyle: true,
            needs_layout: true,
            needs_paint: true,
            scroll_dirty: DirtyNodes::new(),
            paint_scratch: RecordingCanvas::new(Size::new(0.0, 0.0)),
            dirty_flag,
            listeners: events::ListenerTable::default(),
            #[cfg(all(feature = "table", feature = "script"))]
            script_tables: None,
            #[cfg(feature = "table")]
            tables: Default::default(),
            #[cfg(feature = "tree")]
            trees: Default::default(),
            #[cfg(all(feature = "vtree", feature = "script"))]
            script_trees: None,
            #[cfg(feature = "tree")]
            tree_layout_epoch: 0,
            #[cfg(feature = "table")]
            table_interactions: Default::default(),
            #[cfg(feature = "table")]
            table_layout_epoch: 0,
            #[cfg(feature = "table")]
            table_span_rows: Default::default(),
            behavior_registry: behavior::BehaviorRegistry::default(),
            behavior_rules: Vec::new(),
            next_behavior_rule_id: 0,
            behaviors: NodeMap::default(),
            #[cfg(feature = "textarea")]
            highlighters: NodeMap::default(),
            #[cfg(feature = "textarea")]
            hl_generation: 0,
            #[cfg(all(feature = "textarea", feature = "script"))]
            hl_batches: Vec::new(),
            #[cfg(all(feature = "textarea", feature = "script"))]
            hl_answers: NodeMap::default(),
            #[cfg(feature = "textarea")]
            mark_ops: NodeMap::default(),
            placed: NodeMap::default(),
            placed_resized: std::collections::HashSet::new(),
            restyle_next: Vec::new(),
            #[cfg(feature = "script")]
            unresolved_tags: HashSet::new(),
            #[cfg(feature = "script")]
            resolved_components: HashSet::new(),
            #[cfg(feature = "script")]
            jsx_components: HashSet::new(),
            #[cfg(feature = "script")]
            needs_component_rescan: false,
            #[cfg(feature = "script")]
            component_failures: Vec::new(),
            focused: None,
            composition_origin: None,
            modal: Vec::new(),
            pending_modal: Vec::new(),
            #[cfg(feature = "script")]
            mutation_watch: Vec::new(),
            #[cfg(feature = "script")]
            mutation_log: Vec::new(),
            #[cfg(feature = "script")]
            resize_watch: Vec::new(),
            #[cfg(feature = "script")]
            resize_log: Vec::new(),
            #[cfg(feature = "script")]
            removed_node_keys: Vec::new(),
            #[cfg(feature = "script")]
            native_method_nodes: Vec::new(),
            dispatch_target: None,
            detached_during_dispatch: Vec::new(),
            deferred: Vec::new(),
            pending_select_popup: None,
            picker: None,
            popups: None,
            tip: None,
            #[cfg(feature = "a11y")]
            a11y_wanted: false,
            #[cfg(feature = "a11y")]
            a11y_revision: 0,
            label_widths: Default::default(),
            pending_chrome_command: None,
            window_active: true,
            chrome_title: None,
            chrome_min_height: 0.0,
            chrome_top_inset: 0.0,
            chrome_reserved: (0.0, 0.0),
            virtual_styles: NodeMap::default(),
            caret_phase: true,
            system_caret_blink: Some(DEFAULT_CARET_BLINK_MS),
            caret_epoch: 0,
            paint_dirty: DirtyNodes::new(),
            repaint_buf: Vec::new(),
            sticky_nodes: Vec::new(),
            animations: animation::Animations::default(),
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            image_animations: image_animation::ImageAnimations::default(),
            doc_id,
            resources_loaded,
            host_generation: host::generation(),
            title_node: None,
            title_epoch: u64::MAX,
            title_fallback: None,
            title_reported: None,
            diagnostics,
        }
    }

    /// The cached state of `url`, kicking off a load first if this is the
    /// first time any document has asked for it (ADR-0215).
    pub(crate) fn resource(&self, url: &Url) -> ResourceState {
        host::resource(self.doc_id, url)
    }

    /// Some if a subscribed load finished, with whether layout can change.
    fn poll_resources(&self) -> Option<bool> {
        host::poll_resources();
        self.resources_loaded.take()
    }

    /// Resolve a `background-image: url(...)` / `<img src>` value for paint
    /// through the host's cache. `&self`, so it can be called from the `Fn`
    /// closures `repaint`/`repaint_incremental` pass to `rwg_paint`.
    pub(crate) fn resolve_image(&self, url_str: &str) -> Option<rwg_gfx::ImageHandle> {
        self.image_for(url_str, false)
    }

    pub(crate) fn natural_image(&self, url_str: &str) -> Option<rwg_gfx::ImageHandle> {
        self.image_for(url_str, true)
    }

    fn image_for(&self, url_str: &str, intrinsic: bool) -> Option<rwg_gfx::ImageHandle> {
        let resolved;
        let url_str = if let Some(base) = &self.base_url {
            resolved = document_assets::resolve_url(url_str, Some(base))?;
            resolved.as_str()
        } else {
            url_str
        };
        if intrinsic {
            return host::natural_image(self.doc_id, url_str);
        }
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        return self
            .image_animations
            .resolve(self.doc_id, url_str, self.animations.now);
        #[cfg(not(any(feature = "animated-gif", feature = "animated-webp")))]
        host::resolve_image(self.doc_id, url_str)
    }

    fn body(&self) -> NodeId {
        html::body_of(&self.dom, self.root)
    }

    /// [`Document::background`].
    fn background(&self) -> rwg_value::Color {
        let opaque = |c: rwg_value::Color| (c.a == 255).then_some(c);
        let body = self.body();
        self.styles
            .get(&body)
            .and_then(|s| opaque(s.background_color))
            .or_else(|| {
                let html = self.dom.parent(body)?;
                self.styles
                    .get(&html)
                    .and_then(|s| opaque(s.background_color))
            })
            .unwrap_or(rwg_value::Color::WHITE)
    }

    fn invalidate_all(&mut self) {
        self.needs_restyle = true;
        self.needs_layout = true;
        self.needs_paint = true;
    }

    /// Rebuild [`unresolved_tags`](Self::unresolved_tags) from the current tree:
    /// every element whose lowercased tag is not a standard HTML element. Cheap
    /// (one tree walk, a handful of short-string inserts) - called after
    /// `load_html` and structural mutations.
    #[cfg(feature = "script")]
    fn rescan_unresolved_tags(&mut self) {
        #[cfg(feature = "script")]
        self.unresolved_tags.clear();
        for n in self.dom.descendants_iter(self.root) {
            if let Some(e) = self.dom.node(n).as_element()
                && !rwg_dom::is_known_html_element(&e.name)
                && !self.unresolved_tags.contains(e.name.as_str())
            {
                self.unresolved_tags.insert(e.name.to_string());
            }
        }
    }

    /// Reload the stylist's sheets - the UA one, then the author ones - in
    /// place: media, root font size, diagnostics and the host's CSS
    /// functions stay. Sheets are shared `Rc`s, never re-parsed or copied.
    pub(crate) fn rebuild_stylist(&mut self) {
        self.refresh_external_sheets();
        self.stylist.clear();
        self.stylist
            .add_shared_sheet(Origin::UserAgent, self.ua_sheet.clone());
        // the dark controls, while the page is dark (ADR-0200)
        let dark = self
            .html_element()
            .is_some_and(|h| self.dom.has_state(h, rwg_dom::StateKind::Dark));
        if dark {
            self.stylist.add_shared_sheet(
                Origin::UserAgent,
                rwg_css::ua::shared_dark_sheet_for(self.ua_theme),
            );
        }
        // the platform's own colours, for the page's scheme (ADR-0257)
        let theme = rwg_css::ua::default_system_colors_for(self.ua_theme, dark);
        let palette = match &self.system_colors {
            Some(c) => if dark { &c.1 } else { &c.0 }.over(&theme),
            None => theme,
        };
        // what `sys-color()` reads: the host's over the theme's
        self.stylist.set_system_colors(palette);
        // the application's sheets (ADR-0213), then the page's
        for s in host::sheets()
            .into_iter()
            .chain(self.author_sheets.iter().cloned())
        {
            self.stylist.add_shared_sheet(Origin::Author, s);
        }
    }

    fn load_html(&mut self, src: &str) {
        // Old-page actions and metadata must not target reused node handles.
        self.dispatch_target = None;
        self.detached_during_dispatch.clear();
        self.deferred.clear();
        #[cfg(feature = "script")]
        {
            self.removed_node_keys.clear();
            self.native_method_nodes.clear();
        }
        // Capture popup serials before replacing the tree/controller state.
        // Node IDs may be reused by the new document before native closure.
        for view in std::mem::take(&mut self.views).into_iter().rev() {
            let request = if let Some(popup) = self.popup_instance(view.root) {
                ViewRequest::PopupClose {
                    root: view.root,
                    serial: popup.serial,
                }
            } else {
                ViewRequest::Close { root: view.root }
            };
            self.view_requests.push(request);
        }
        self.picker = None;
        self.tip = None;
        // what the old page asked for is no longer this document's
        host::release_resources(self.doc_id);
        // a new page, a new `<title>` (the new DOM's epoch starts over)
        self.title_epoch = u64::MAX;
        self.title_fallback = None;
        self.label_widths.clear();
        self.layout_cache.get_mut().reset();
        self.changed_siblings.clear();
        *self.hit_bounds.get_mut() = None;
        self.dom = Dom::new();
        #[cfg(feature = "table")]
        self.tables.clear();
        #[cfg(feature = "tree")]
        self.trees.clear();
        #[cfg(all(feature = "vtree", feature = "script"))]
        {
            self.script_trees = None;
        }
        #[cfg(all(feature = "table", feature = "script"))]
        {
            self.script_tables = None;
        }
        #[cfg(feature = "table")]
        self.table_interactions.clear();
        let doc = html::parse_document(&mut self.dom, src);
        self.root = doc;
        self.initial_ready = false;
        self.pending_images.clear();
        self.resources_loaded.set(None);
        self.collect_document_styles();
        self.scroll.clear();
        self.animations.clear();
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        self.image_animations.clear();
        // the previous document's control instances / listeners / interaction
        // state all reference a tree that no longer exists - drop them (the
        // reconcile after the full restyle re-attaches behaviors against the new
        // tree). Registries persist.
        self.behaviors.clear();
        #[cfg(feature = "script")]
        self.jsx_components.clear();
        self.popups = None;
        #[cfg(feature = "script")]
        self.component_failures.clear();
        self.focused = None;
        self.composition_origin = None;
        self.modal.clear();
        self.pending_modal.clear();
        // the observed nodes are gone with the old tree (ADR-0179)
        #[cfg(feature = "script")]
        self.mutation_watch.clear();
        #[cfg(feature = "script")]
        self.mutation_log.clear();
        #[cfg(feature = "script")]
        self.resize_watch.clear();
        #[cfg(feature = "script")]
        self.resize_log.clear();
        self.container_boxes.clear();
        self.container_dirty = false;
        self.listeners.reset_document();
        // survives every `load_html` (unlike a per-node listener, this isn't
        // tied to any element that just got thrown away) -- ADR-0058.
        events::install_chrome_click_watcher_on(&mut self.listeners);
        self.scroll_dirty.clear();
        self.chrome_title = self.chrome_title_node();
        self.pinned = None; // re-derived by the next `relayout`
        self.unscrolled.clear();
        self.fixed_end = 0;
        self.pointer_view = None;
        // `Document::load_html` resets `interaction` (it owns that now).
        self.rebuild_stylist();
        #[cfg(feature = "script")]
        self.rescan_unresolved_tags();
        self.invalidate_all();
    }
}

/// Max passes [`Document::pump_timed`] runs before it gives up on the tree
/// settling (a component `attached()` in a mutate loop) - a bounded
/// reconcile loop.
const MAX_PUMP_PASSES: u32 = 4;

/// Per-phase wall-clock timing from [`Document::pump_timed`]. A phase that did
/// not run is `Duration::ZERO`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PumpStats {
    pub restyle: std::time::Duration,
    pub layout: std::time::Duration,
    pub paint: std::time::Duration,
    /// whether the display list changed (same as [`Document::pump`]'s return)
    pub changed: bool,
    /// region that actually changed this frame (a backend can redraw just
    /// this): the boxes an incremental repaint re-emitted (ADR-0028), or,
    /// when the whole list was re-recorded (a relayout), where it paints
    /// differently from the last one (ADR-0259). `None`: redraw everything
    /// - the first paint, a new viewport size, a page scroll.
    pub damage: Option<Rect>,
    /// the views' display lists were repainted (ADR-0188): their windows
    /// redraw
    pub views: bool,
}

impl PumpStats {
    pub fn total(&self) -> std::time::Duration {
        self.restyle + self.layout + self.paint
    }
}

/// Windows' default caret blink time, ms (`GetCaretBlinkTime`).
const DEFAULT_CARET_BLINK_MS: f32 = 530.0;

/// How the focused field's caret blinks, from
/// [`Document::caret_blink`] (ADR-0144). Compare whole values: a change -
/// another field, another interval, or activity that turned the caret
/// back on - means restarting the blink timer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretBlink {
    /// how long the caret stays on, then off
    pub interval: std::time::Duration,
    node: NodeId,
    epoch: u64,
}

/// A hover tip resolved by [`Document::tooltip`] (ADR-0060).
#[derive(Clone, Debug, PartialEq)]
pub struct Tooltip {
    /// plain text; `\n` starts a new line
    pub text: String,
    /// markup to show instead of `text` (ADR-0169): one root element with
    /// `role="tooltip"` - a `tooltip="..."` attribute's HTML in a `<popup>`,
    /// or a `tooltipid`'s element. A host with window views shows it as a
    /// view of the page ([`Document::open_tip`], ADR-0223).
    pub html: Option<String>,
    /// the owner listens for `tooltiprequest`: the content comes from
    /// [`Document::resolve_tooltip`] (ADR-0170)
    request: bool,
    /// the area the tip belongs to, in viewport coordinates - the element
    /// carrying the `title`, or the part of a control its behavior named
    pub region: Rect,
    /// identifies the tip's source (element + region) - a host restarts its
    /// show delay only when this changes, not on every pointer move inside
    /// the same region
    pub key: TooltipKey,
}

/// A `tooltipid` element's markup as a tip's root (ADR-0169): `role` set
/// to `tooltip` on its start tag, any `role` of its own dropped.
pub(crate) fn tooltip_root(outer: &str) -> String {
    let Some(end) = outer.find('>') else {
        return outer.to_string();
    };
    let (open, rest) = outer.split_at(end);
    let name_end = open.find(|c: char| c.is_whitespace()).unwrap_or(open.len());
    let (tag, attrs) = open.split_at(name_end);
    // drop an existing `role="..."`
    let attrs = match attrs.find(" role=\"") {
        Some(i) => {
            let after = &attrs[i + 7..];
            let close = after.find('"').map_or(after.len(), |j| j + 1);
            format!("{}{}", &attrs[..i], &after[close..])
        }
        None => attrs.to_string(),
    };
    format!("{tag} role=\"tooltip\"{attrs}{rest}")
}

/// See [`Tooltip::key`]. Opaque; compare for equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TooltipKey {
    node: NodeId,
    region: [u32; 4],
}

impl TooltipKey {
    fn new(node: NodeId, region: Rect) -> Self {
        TooltipKey {
            node,
            region: [
                region.x.to_bits(),
                region.y.to_bits(),
                region.w.to_bits(),
                region.h.to_bits(),
            ],
        }
    }
}

/// How `<title>` decides window chrome (ADR-0058), from
/// [`Document::title_chrome_mode`]. `None` there (not a variant here) means
/// plain text - the standard OS title bar, no frame change at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleChromeMode {
    /// The author draws every caption button (`app-region: minimize` /
    /// `maximize` / `close`) - the default when `<title type="...">` omits
    /// `type` or spells it `custom`.
    Custom,
    /// `<title type="system">` / `type="system-light"` / `type="system-dark"` -
    /// all caption buttons are native (`DwmDefWindowProc`); the author's
    /// markup fills the rest (drag surface, tabs, whatever). The payload is
    /// which theme the native frame should use: the effective CSS scheme
    /// for `Auto`, or a forced choice. Explicit choices also fix the media
    /// preference through [`Document::set_dark_mode`].
    System(ThemePreference),
}

impl TitleChromeMode {
    /// Native frame theme after a pump (ADR-0300). Bare `system` and custom
    /// chrome follow the document's used CSS scheme. Explicit title modes
    /// override the frame only; they do not rewrite an explicit CSS scheme.
    pub fn frame_dark_scheme(self, document_dark: bool) -> bool {
        match self {
            Self::System(ThemePreference::Light) => false,
            Self::System(ThemePreference::Dark) => true,
            _ => document_dark,
        }
    }
}

/// `<title type="...">`'s value -> [`TitleChromeMode`] - shared by
/// [`Document::title_chrome_mode`] (the public query) and `DocInner`'s own
/// internal restyle-time use (deciding whether to suppress background
/// painting, ADR-0058 point 8's follow-up: `type=system` must show DWM's
/// own caption/Mica paint through the *entire* title strip, not just around
/// the native buttons - a `background` anywhere in that strip competes with
/// it the same way painting over the button cluster itself did).
fn parse_title_type(attr: Option<&str>) -> TitleChromeMode {
    match attr {
        Some(t) if t.eq_ignore_ascii_case("system") => {
            TitleChromeMode::System(ThemePreference::Auto)
        }
        Some(t) if t.eq_ignore_ascii_case("system-light") => {
            TitleChromeMode::System(ThemePreference::Light)
        }
        Some(t) if t.eq_ignore_ascii_case("system-dark") => {
            TitleChromeMode::System(ThemePreference::Dark)
        }
        _ => TitleChromeMode::Custom,
    }
}

/// `type=system`'s theme choice (ADR-0058). Bare `type="system"` is `Auto`;
/// `type="system-light"` / `type="system-dark"` force a choice regardless of
/// the current OS setting and the page's explicit CSS scheme for the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemePreference {
    /// Follow the effective CSS scheme for the frame. `light dark` chooses
    /// from the live OS preference; explicit `light` or `dark` overrides it.
    Auto,
    Light,
    Dark,
}

/// The window material a host uses for `<title material="...">` (ADR-0270):
/// the first of the page's `asked` names that `parse` knows - each host
/// has its own set, Windows' backdrops and the Mac's materials, not mixed.
/// When the page asked for some and none is known, a `host.material`
/// warning names them and the platform; `None` then, as with nothing
/// asked.
pub fn choose_material<M>(
    asked: &[String],
    platform: &str,
    parse: impl Fn(&str) -> Option<M>,
    diagnostics: &Diagnostics,
) -> Option<M> {
    if let Some(m) = asked.iter().find_map(|n| parse(n)) {
        return Some(m);
    }
    if !asked.is_empty() {
        diagnostics.emit(Diagnostic::new(
            DiagnosticLevel::Warn,
            "host.material",
            format!(
                "<title material=\"{}\">: not a material on {platform}",
                asked.join(" ")
            ),
        ));
    }
    None
}

/// A live document.
pub struct Document {
    inner: Rc<RefCell<DocInner>>,
    display_list: DisplayList,
    /// the viewport and the [`background`](Self::background) `display_list`
    /// was last recorded with in full: a list for another size, or over
    /// another background, damages everything (ADR-0259)
    painted: (Size, rwg_value::Color),
    /// each view's display list (ADR-0188), as of the last paint
    view_lists: Vec<(NodeId, DisplayList)>,
    /// pointer / focus / capture state - owned here, not in the shared
    /// `DocInner`, so input synthesis runs without the engine-wide borrow
    /// (review2 P2.2).
    interaction: events::InteractionState,
    /// the host delivers entered text itself (`WM_CHAR`, IME) - a property
    /// of the host, so it outlives `load_html` (ADR-0083)
    host_text_input: bool,
    #[cfg(feature = "vsync")]
    frames: frame_clock::Frames,
    #[cfg(feature = "script")]
    script_queue: Option<Box<document_assets::ScriptQueue>>,
    /// set by the script bindings (and mutation helpers) to request a pump
    dirty_flag: Rc<Cell<bool>>,
    diagnostics: Diagnostics,
    /// tasks posted from other threads via [`DocumentRemote`] (ADR-0061)
    remote: Arc<remote::RemoteShared>,
    /// tasks posted on the UI thread via [`Window::post`] (ADR-0214)
    local_tasks: LocalTasks,
    #[cfg(feature = "script")]
    script: Option<rwg_script::ScriptEngine<script_host::EngineHost>>,
    /// how many of the host's exposed functions the runtime has (ADR-0213)
    #[cfg(feature = "script")]
    host_exposed: usize,
    /// Document-owned Rust registrations survive replacement of the JS realm.
    #[cfg(feature = "script")]
    own_exposed: Vec<(String, host::ExposedFn)>,
    #[cfg(feature = "script")]
    module_limits: ModuleLimits,
}

impl Drop for Document {
    fn drop(&mut self) {
        // outstanding remotes now refuse new tasks; queued ones are dropped
        self.remote.shut_down();
        // the host's cache no longer counts it as a user (ADR-0215)
        host::remove_document(self.inner.borrow().doc_id);
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Count style records whose exact generational node ID is no longer live.
    /// Linear scan for explicit diagnostics outside the measured frame only.
    #[cfg(feature = "frame-probe")]
    #[doc(hidden)]
    pub fn probe_style_counts(&self) -> (usize, usize) {
        let d = self.inner.borrow();
        (
            d.styles.len(),
            d.styles
                .keys()
                .filter(|&&id| d.dom.get(id).is_none())
                .count(),
        )
    }

    /// A document of the thread's host (ADR-0213): its scheme handlers,
    /// resource cache and diagnostics (`rwg_engine::host`).
    pub fn new() -> Self {
        let dirty_flag = Rc::new(Cell::new(true));
        let diagnostics = host::diagnostics_handle();
        Document {
            inner: Rc::new(RefCell::new(DocInner::new(
                dirty_flag.clone(),
                diagnostics.clone(),
            ))),
            display_list: DisplayList::new(),
            painted: (Size::ZERO, rwg_value::Color::WHITE),
            view_lists: Vec::new(),
            interaction: events::InteractionState::default(),
            host_text_input: false,
            #[cfg(feature = "vsync")]
            frames: Default::default(),
            #[cfg(feature = "script")]
            script_queue: None,
            dirty_flag,
            diagnostics,
            remote: remote::RemoteShared::new(host::shared()),
            local_tasks: LocalTasks::default(),
            #[cfg(feature = "script")]
            script: None,
            #[cfg(feature = "script")]
            host_exposed: 0,
            #[cfg(feature = "script")]
            own_exposed: Vec::new(),
            #[cfg(feature = "script")]
            module_limits: ModuleLimits::default(),
        }
    }

    /// The diagnostics this document reports to: the host's
    /// ([`host::diagnostics`]).
    pub fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }

    /// A `Send + Sync` handle for running code against this document from
    /// another thread (ADR-0061): [`DocumentRemote::post`] queues a closure
    /// for the UI thread and wakes the platform through the host's waker
    /// ([`host::set_waker`]).
    pub fn remote(&self) -> DocumentRemote {
        DocumentRemote::new(Arc::clone(&self.remote))
    }

    /// Run every task posted through a [`DocumentRemote`] since the last
    /// pump, in posting order. Called at the start of [`Self::pump_timed`].
    fn run_remote_tasks(&mut self) {
        for task in self.remote.drain() {
            task(self);
        }
        // and the UI thread's, from `Window::post` (ADR-0214)
        let local = std::mem::take(&mut *self.local_tasks.borrow_mut());
        for task in local {
            task(self);
        }
    }

    /// The clipboard copy / cut / paste use: the host's, in memory until
    /// the platform or the application sets one ([`host::set_clipboard`],
    /// ADR-0081).
    pub fn with_clipboard<R>(
        &mut self,
        f: impl FnOnce(&mut dyn rwg_clipboard::Clipboard) -> R,
    ) -> R {
        f(&mut *self.inner.borrow_mut().clipboard)
    }

    /// Repaint `node`'s subtree on the next pump - paint only, no restyle or
    /// reflow. For content a native control draws from its own state (a
    /// [`Behavior::paint`]) that changed outside any DOM mutation, e.g. data
    /// a [`DocumentRemote`] task just delivered. A node no longer in the
    /// tree is ignored.
    pub fn request_paint(&mut self, node: NodeId) {
        let mut d = self.inner.borrow_mut();
        if d.dom.get(node).is_none() {
            return;
        }
        if !d.paint_dirty.contains(&node) {
            d.paint_dirty.push(node);
        }
        drop(d);
        self.dirty_flag.set(true);
    }

    /// Register a document-local CSS function, usable in any typed property
    /// of this document's stylesheets and inline styles - `color: brand()`,
    /// `padding: gap()`, `width: max(gap(), 10px)` (ADR-0075). It survives
    /// [`load_html`](Self::load_html) and [`add_author_css`](Self::add_author_css);
    /// registering restyles everything. A built-in name (`rgb`, `max`, ...) or
    /// one already registered is an error.
    ///
    /// Functions are evaluated on the UI thread during style computation and
    /// may therefore capture `Rc` application state. Changing captured state
    /// must be followed by a style invalidation (the richer
    /// application-context revision API is next).
    pub fn register_css_function(
        &mut self,
        name: impl Into<String>,
        function: impl CssFunction + 'static,
    ) -> Result<(), CssFunctionError> {
        let mut d = self.inner.borrow_mut();
        d.stylist.register_css_function(name, function)?;
        d.invalidate_all();
        drop(d);
        self.dirty_flag.set(true);
        Ok(())
    }

    /// The cached state of `url` - kicks off a load the first time anything
    /// asks. A style/paint pass calls this to resolve `url(...)`.
    pub fn resource(&self, url: &Url) -> ResourceState {
        self.inner.borrow().resource(url)
    }

    // --- content -------------------------------------------------------

    /// Replace the document from HTML, loading initial JS/CSS resources.
    /// Retire the old page's JS environment and start a fresh, lazy one.
    /// Rust function registrations survive with their original scopes. Inline classic scripts run
    /// synchronously; external sources and module graphs resume in
    /// later pumps. See [`Self::is_ready`] and [`Self::load_html_with_base`].
    pub fn load_html(&mut self, src: &str) {
        let generation = self.inner.borrow().lifecycle.generation;
        self.finish_unload(UnloadReason::Load);
        if self.inner.borrow().lifecycle.generation != generation {
            return;
        }
        #[cfg(feature = "script")]
        {
            self.script_queue = None;
            self.script.take();
            self.host_exposed = 0;
        }
        #[cfg(feature = "vsync")]
        {
            self.frames.animation = None;
        }
        self.inner.borrow_mut().lifecycle.begin();
        self.inner.borrow_mut().load_html(src);
        self.interaction = events::InteractionState::default();
        self.dirty_flag.set(true);
        self.parsed();
        #[cfg(feature = "script")]
        self.run_document_scripts();
        #[cfg(not(feature = "script"))]
        self.advance_document_assets();
    }

    pub fn add_author_css(&mut self, src: &str) {
        {
            let mut d = self.inner.borrow_mut();
            let parsed = document_assets::parse_sheet(src, d.base_url.as_ref(), &self.diagnostics);
            d.append_sheet(Rc::new(parsed), None);
            d.poll_styles();
            d.rebuild_stylist();
            d.invalidate_all();
        }
        self.dirty_flag.set(true);
        self.advance_document_assets();
    }

    /// Add `other`'s author style sheets (its `<style>`s and
    /// [`Self::add_author_css`] ones) to this document, shared, not
    /// re-parsed - what a host's secondary document uses to look like the
    /// page. Call after
    /// [`Self::load_html`], which replaces the author sheets.
    pub fn add_author_css_from(&mut self, other: &Document) {
        let sheets = other.inner.borrow().author_sheets.clone();
        {
            let mut d = self.inner.borrow_mut();
            for sheet in sheets {
                d.append_sheet(sheet, None);
            }
            d.poll_styles();
            d.rebuild_stylist();
            d.invalidate_all();
        }
        self.dirty_flag.set(true);
    }

    /// Replace the built-in UA stylesheet with `src` for this document -
    /// for every later page too ([`load_html`](Self::load_html) keeps it).
    pub fn set_user_agent_css(&mut self, src: &str) {
        let parsed = Stylesheet::parse_with_diagnostics(src, &self.diagnostics);
        let mut d = self.inner.borrow_mut();
        // kept, so a later `load_html` / `add_author_css` doesn't fall back
        // to the built-in sheet
        d.ua_sheet = Rc::new(parsed);
        d.rebuild_stylist();
        d.invalidate_all();
        drop(d);
        self.dirty_flag.set(true);
    }

    /// The platform's system colours (ADR-0257) - `AccentColor`,
    /// `Highlight`, ... and the UA theme's controls that use them - for a
    /// light page and for a dark one; what's `None` keeps the theme's
    /// default. The host sets them for a new document and again when the
    /// user changes them (the accent colour). Whether they changed (then
    /// the page restyles).
    pub fn set_system_colors(&mut self, light: &SystemColors, dark: &SystemColors) -> bool {
        let mut d = self.inner.borrow_mut();
        if d.system_colors
            .as_ref()
            .is_some_and(|c| c.0 == *light && c.1 == *dark)
        {
            return false;
        }
        d.system_colors = Some(Box::new((light.clone(), dark.clone())));
        d.rebuild_stylist();
        d.invalidate_all();
        drop(d);
        self.dirty_flag.set(true);
        true
    }

    /// Use `theme`'s UA sheet (ADR-0256) - the Windows look on a Mac, say -
    /// for this document and every later page; its controls, dialogs,
    /// dropdowns, tips and system colour defaults. Needs the feature
    /// `ua-themes` (a build has only its platform's theme otherwise).
    #[cfg(any(test, feature = "ua-themes"))]
    pub fn set_ua_theme(&mut self, theme: rwg_css::ua::Theme) {
        let mut d = self.inner.borrow_mut();
        d.ua_theme = theme;
        d.ua_sheet = rwg_css::ua::shared_sheet_for(theme);
        d.rebuild_stylist();
        d.invalidate_all();
        drop(d);
        self.dirty_flag.set(true);
    }

    // --- viewport / media --------------------------------------------

    /// Set the layout viewport. Non-finite or negative dimensions are clamped
    /// (NaN/infinity -> 0) so a bogus `WM_SIZE` / DPI value can't poison layout math.
    pub fn set_viewport(&mut self, size: Size) {
        let size = size.non_negative();
        let mut d = self.inner.borrow_mut();
        if (size.w - d.viewport.w).abs() > 0.01 || (size.h - d.viewport.h).abs() > 0.01 {
            d.viewport = size;
            let before = d.stylist.media;
            d.stylist.media.viewport_w = size.w;
            d.stylist.media.viewport_h = size.h;
            // Keep pending full and scoped style work. Always reflow, even
            // when only layout-time lengths depend on the viewport.
            if d.external_styles
                .as_ref()
                .is_some_and(|s| s.media_changed(&d.stylist, &before))
            {
                d.rebuild_stylist();
                d.needs_restyle = true;
            } else if !d.needs_restyle {
                // Custom chrome resolves percentage padding during cascade.
                d.needs_restyle =
                    d.chrome_title.is_some() || d.stylist.viewport_affects_style(&before);
            }
            d.needs_layout = true;
            d.needs_paint = true;
        }
    }

    pub fn viewport(&self) -> Size {
        self.inner.borrow().viewport
    }

    pub fn set_media(&mut self, media: MediaContext) {
        let mut d = self.inner.borrow_mut();
        d.stylist.media = media;
        if d.external_styles.is_some() {
            d.rebuild_stylist();
        }
        d.invalidate_all();
    }

    /// Floor (engine/logical px) for the chrome `<title>`'s own `min-height`
    /// (ADR-0058 point 8) - a Win32 host's native caption cluster height,
    /// converted out of physical px by its own DPI scale. A no-op for plain
    /// titles and `type=custom` (nothing reads `chrome_min_height` unless
    /// there's a chrome title in the first place); harmless to call anytime,
    /// including before `load_html` (the value is just stored, read again on
    /// the next restyle). See [`Self::title_chrome_content_height`] for the
    /// matching read-back: the host still has to grow its own DWM
    /// `extend_frame` margin when author content ends up taller than this
    /// floor, since that direction isn't something engine-side layout can
    /// signal on its own.
    pub fn set_chrome_min_height(&mut self, dip: f32) {
        let dip = dip.max(0.0);
        let mut d = self.inner.borrow_mut();
        if (d.chrome_min_height - dip).abs() > 0.01 {
            d.chrome_min_height = dip;
            d.invalidate_all();
        }
    }

    /// Keep authored caption content below a native top frame hidden outside
    /// the work area. The frame still belongs to the pinned strip and native
    /// composition, but not to its visible content height (ADR-0295).
    pub fn set_chrome_top_inset(&mut self, dip: f32) {
        let dip = if dip.is_finite() { dip.max(0.0) } else { 0.0 };
        let mut d = self.inner.borrow_mut();
        if (d.chrome_top_inset - dip).abs() > 0.01 {
            d.chrome_top_inset = dip;
            d.needs_layout = true;
            d.dirty_flag.set(true);
        }
    }

    /// The widths the system's caption buttons take at the `left` and the
    /// `right` end of the title strip (DIP, ADR-0253) - macOS's traffic
    /// lights at the left, Windows' buttons at the right. The chrome
    /// `<title>` gets them on top of its own padding, so whatever it holds
    /// lays out beside the buttons, never under them, at any width. Like
    /// [`Self::set_chrome_min_height`], harmless to call anytime; a host
    /// sets it for `type=system`, whose buttons are the system's.
    pub fn set_chrome_reserved(&mut self, left: f32, right: f32) {
        let r = (left.max(0.0), right.max(0.0));
        let mut d = self.inner.borrow_mut();
        let (l0, r0) = d.chrome_reserved;
        if (l0 - r.0).abs() > 0.01 || (r0 - r.1).abs() > 0.01 {
            d.chrome_reserved = r;
            d.invalidate_all();
        }
    }

    /// `prefers-reduced-motion: reduce` when `reduce` (ADR-0114) - a host
    /// follows the system's animation setting. `true` when this changed
    /// anything, like [`set_dark_mode`](Self::set_dark_mode).
    pub fn set_reduced_motion(&mut self, reduce: bool) -> bool {
        let mut d = self.inner.borrow_mut();
        if d.stylist.media.reduced_motion != reduce {
            d.stylist.media.reduced_motion = reduce;
            if d.external_styles.is_some() {
                d.rebuild_stylist();
            }
            d.invalidate_all();
            true
        } else {
            false
        }
    }

    /// `true` when this actually changed anything (mirrors
    /// [`Document::set_window_active`]'s return-if-changed shape) - a caller
    /// re-deriving the same theme on every `WM_ACTIVATE`/settings poll can
    /// use this to skip an unnecessary `pump_and_present`.
    pub fn set_dark_mode(&mut self, dark: bool) -> bool {
        let mut d = self.inner.borrow_mut();
        if d.stylist.media.dark != dark {
            d.stylist.media.dark = dark;
            if d.external_styles.is_some() {
                d.rebuild_stylist();
            }
            d.invalidate_all();
            true
        } else {
            false
        }
    }

    /// Clear colour a backend should use before replaying the display list.
    pub fn background(&self) -> rwg_value::Color {
        self.inner.borrow().background()
    }

    /// Rebuild the whole display list from scratch (bypassing the incremental
    /// path). A backend calls this after it lost and recreated its device, or
    /// when it can't trust a partial redraw.
    pub fn repaint_full(&mut self) {
        let mut d = self.inner.borrow_mut();
        let (list, at) = d.repaint();
        d.page_transform_at = Some(at);
        d.page_scroll_dirty = false;
        self.view_lists = d.paint_views();
        drop(d);
        self.display_list = list;
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        {
            let d = self.inner.borrow();
            d.image_animations.sync(
                d.animations.now,
                std::iter::once(&self.display_list)
                    .chain(self.view_lists.iter().map(|(_, list)| list)),
            );
        }
    }

    /// Flip the text-caret blink phase (ADR-0038). A windowing backend calls
    /// this on its blink timer, every [`caret_blink`](Self::caret_blink)
    /// interval. Returns `true` when a caret is actually blinking - i.e. an
    /// editable field is focused and the backend should pump + present;
    /// `false` means nothing to do.
    pub fn blink_caret(&mut self) -> bool {
        let editing = self.caret_blink().map(|b| b.node);
        let mut d = self.inner.borrow_mut();
        match editing {
            Some(n) => {
                d.caret_phase = !d.caret_phase;
                if !d.paint_dirty.contains(&n) {
                    d.paint_dirty.push(n);
                }
                drop(d);
                self.dirty_flag.set(true);
                true
            }
            None => {
                // keep it solid for the next field that takes focus
                d.caret_phase = true;
                false
            }
        }
    }

    /// How the focused field's caret blinks (ADR-0144): its
    /// `caret-blink-time`, or the system's, unless its `caret-animation` is
    /// `manual`. Returns `None` while the window is inactive, no text field
    /// is focused or its caret doesn't blink. A windowing backend reads it
    /// after every pump and (re)starts
    /// its blink timer when the value changes - activity in the field
    /// changes it too, so the caret stays on a whole interval after a key.
    pub fn caret_blink(&self) -> Option<CaretBlink> {
        let node = self.interaction.focus?;
        let d = self.inner.borrow();
        if !d.window_active {
            return None;
        }
        // a focused node freed since the last pump (ADR-0274)
        d.dom.get(node)?;
        if !behavior::has_text_caret(&d.dom, node) || !d.behaviors.contains_key(&node) {
            return None;
        }
        let ms = behavior::caret_blink_ms(d.styles.get(&node)?, d.system_caret_blink)?;
        Some(CaretBlink {
            interval: std::time::Duration::from_micros((ms * 1000.0).round() as u64),
            node,
            epoch: d.caret_epoch,
        })
    }

    /// The system's caret blink time - what `caret-blink-time: auto` is;
    /// `None` when the system's caret doesn't blink (ADR-0144). 530 ms
    /// until a host says otherwise. Whether it changed: then the caret
    /// needs a repaint.
    pub fn set_system_caret_blink(&mut self, every: Option<std::time::Duration>) -> bool {
        let ms = every
            .map(|d| d.as_secs_f32() * 1000.0)
            .filter(|&ms| ms > 0.0);
        let mut d = self.inner.borrow_mut();
        if d.system_caret_blink == ms {
            return false;
        }
        d.system_caret_blink = ms;
        d.caret_phase = true;
        d.needs_paint = true;
        true
    }

    // --- tree access ------------------------------------------------

    pub fn document(&self) -> NodeId {
        self.inner.borrow().root
    }

    pub fn body(&self) -> NodeId {
        self.inner.borrow().body()
    }

    /// Whether the page's used colour scheme is dark, as of the last pump
    /// (ADR-0200): `color-scheme: dark` on `:root`, or `light dark` on a
    /// dark system. A platform darkens the window's own frame with it.
    pub fn dark_scheme(&self) -> bool {
        let d = self.inner.borrow();
        d.html_element()
            .is_some_and(|h| d.dom.has_state(h, rwg_dom::StateKind::Dark))
    }

    /// How `<title>` decides window chrome (ADR-0058): text-only content
    /// (or no `<title>` at all) -> `None`, the standard OS title bar
    /// (`SetWindowText`, no frame change). Element children present ->
    /// `Some`, activated automatically - `type=system`/`system-light`/
    /// `system-dark` if the attribute says so, `Custom` otherwise (the
    /// default when `type` is omitted or unrecognized).
    pub fn title_chrome_mode(&self) -> Option<TitleChromeMode> {
        let d = self.inner.borrow();
        let node = rwg_dom::html::title_of(&d.dom, d.root)?;
        let has_element_child = d.dom.children(node).any(|c| d.dom.node(c).is_element());
        if !has_element_child {
            return None;
        }
        Some(parse_title_type(d.dom.get_attribute(node, ident::TYPE)))
    }

    /// `<title material="...">` (ADR-0058, ADR-0270): the materials the
    /// page asks for, in its order, ASCII-lowercased - a list, so that one
    /// page can name a Windows backdrop and a Mac material
    /// (`material="mica-alt sidebar"`). The engine doesn't know the names:
    /// each host takes the first of its own ([`choose_material`]). Empty
    /// without the attribute or a `<title>`. Independent of
    /// [`Self::title_chrome_mode`].
    pub fn title_materials(&self) -> Vec<String> {
        let d = self.inner.borrow();
        let Some(node) = rwg_dom::html::title_of(&d.dom, d.root) else {
            return Vec::new();
        };
        d.dom
            .get_attribute(node, ident::MATERIAL)
            .map(|v| {
                v.split_ascii_whitespace()
                    .map(|t| t.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Borrow the DOM for reads (traversal, `querySelector` via `rwg_dom`).
    pub fn dom(&self) -> Ref<'_, Dom> {
        Ref::map(self.inner.borrow(), |d| &d.dom)
    }

    /// Elements whose script component did not initialise cleanly (constructor
    /// or `attached()` threw, or the class went missing) - `(node, reason)`.
    /// Cleared on `load_html` and when the element re-attaches cleanly or is
    /// removed (review2 P2.3). Empty without the `script` feature.
    #[cfg(feature = "script")]
    pub fn component_failures(&self) -> Vec<(NodeId, &'static str)> {
        self.inner.borrow().component_failures.clone()
    }

    /// Distinct element tags in the current tree that are not standard HTML
    /// elements - the candidates the script-component resolver works on
    /// (ADR-0032). Sorted, for stable test assertions.
    #[cfg(feature = "script")]
    pub fn unresolved_tags(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .inner
            .borrow()
            .unresolved_tags
            .iter()
            .cloned()
            .collect();
        v.sort();
        v
    }

    /// First element with exactly this `id` (case-sensitive), in document
    /// order - `document.getElementById`. Faster and less surprising than
    /// `query("#id")` for an untrusted id (no selector parsing).
    pub fn element_by_id(&self, id: &str) -> Option<NodeId> {
        self.inner.borrow().dom.element_by_id(id)
    }

    /// `document.querySelector`: the first element of the whole document
    /// matching `selectors`, `<html>` and `<head>` included (ADR-0161).
    /// `None` also for a selector that doesn't parse; [`Self::try_query`]
    /// tells the two apart.
    pub fn query(&self, selectors: &str) -> Option<NodeId> {
        let d = self.inner.borrow();
        let list = rwg_dom::compile_selectors(selectors)?;
        d.dom.query_selector(d.root, &list)
    }

    /// [`Self::query`], with an error for a selector that doesn't parse
    /// (ADR-0164).
    pub fn try_query(&self, selectors: &str) -> Result<Option<NodeId>, DocumentError> {
        rwg_dom::try_compile_selectors(selectors)?;
        Ok(self.query(selectors))
    }

    /// `document.querySelectorAll`: every matching element of the document;
    /// empty also for a selector that doesn't parse ([`Self::try_query_all`]).
    pub fn query_all(&self, selectors: &str) -> Vec<NodeId> {
        let d = self.inner.borrow();
        match rwg_dom::compile_selectors(selectors) {
            Some(list) => d.dom.query_selector_all(d.root, &list),
            None => Vec::new(),
        }
    }

    /// [`Self::query_all`], with an error for a selector that doesn't parse.
    pub fn try_query_all(&self, selectors: &str) -> Result<Vec<NodeId>, DocumentError> {
        rwg_dom::try_compile_selectors(selectors)?;
        Ok(self.query_all(selectors))
    }

    /// The computed style of a virtual `<tag class="classes...">` child of
    /// `parent` (ADR-0062) - how a native control lets authors style parts
    /// of itself that aren't DOM elements (`log-view gutter { ... }`,
    /// `log-view run.error { ... }`) with ordinary CSS. Matched by the normal
    /// cascade (media queries, `var()`, ancestor states all apply) and
    /// inheriting from `parent`. `None` until `parent` is styled. Cached;
    /// a restyle covering `parent` refreshes it. Behaviors use the same
    /// thing through `BehaviorFrameCtx::virtual_style`.
    pub fn virtual_style(
        &self,
        parent: NodeId,
        tag: &str,
        classes: &[&str],
    ) -> Option<Rc<ComputedStyle>> {
        self.inner.borrow_mut().virtual_style(parent, tag, classes)
    }

    pub fn computed_style(&self, id: NodeId) -> Option<ComputedStyle> {
        self.inner.borrow().styles.get(&id).map(|r| (**r).clone())
    }

    /// `getComputedStyle(el).getPropertyValue(name)` (ADR-0163): `name`'s
    /// value for `id` as CSS text, as of the last frame - used px from
    /// layout for the box sizes, typed values for what animates, keywords
    /// by name. `None` for an unstyled node or a property it can't report.
    pub fn computed_value(&self, id: NodeId, name: &str) -> Option<String> {
        let d = self.inner.borrow();
        let cs = d.styles.get(&id)?;
        computed::value(cs, d.layout.get(id), name)
    }

    pub fn box_of(&self, id: NodeId) -> Option<Rect> {
        self.inner.borrow().layout.get(id).map(|b| b.border_box)
    }

    /// `id`'s border box where it's actually drawn right now, in viewport
    /// coords: [`Self::box_of`] (document coords) minus every enclosing
    /// scroll container's offset - the page scroll included, unless `id`
    /// sits in the pinned custom-chrome `<title>` strip or a `position:
    /// fixed` box, which never scroll with the page (ADR-0059, ADR-0177). What a host needs to anchor a native popup
    /// (a `<select>` dropdown) to an element. Ignores CSS `transform`.
    pub fn viewport_rect_of(&self, id: NodeId) -> Option<Rect> {
        self.inner.borrow().viewport_rect_of(id)
    }

    /// The chrome `<title>`'s laid-out height plus its native top inset (DIP),
    /// `None` before the first layout or with no chrome title at all. A
    /// Win32 host needs this for `type=system`'s `extend_frame` margin
    /// (ADR-0058 point 8): the margin must cover *whichever is taller*, the
    /// real native button cluster (`DWMWA_CAPTION_BUTTON_BOUNDS`) or the
    /// author's own title-strip content - a margin shorter than the
    /// author's content leaves the excess a real hole into the desktop
    /// behind the window, not just a hidden seam, now that a `type=system`
    /// title's own background is always forced transparent (this same
    /// point): nothing opaque is left to paper over the gap the way an
    /// ordinary opaque background used to.
    pub fn title_chrome_content_height(&self) -> Option<f32> {
        let d = self.inner.borrow();
        let node = d.chrome_title?;
        d.layout
            .get(node)
            .map(|b| b.border_box.h + d.chrome_top_inset)
    }

    pub fn display_list(&self) -> &DisplayList {
        &self.display_list
    }
}

/// Node id <-> opaque u64 for the script boundary - re-exported from `rwg-dom`
/// (also used by `rwg-paint` for display-list node spans).
#[cfg(feature = "script")]
pub(crate) use rwg_dom::node_from_key as u64_to_node;
#[cfg(feature = "script")]
pub(crate) use rwg_dom::node_key as node_to_u64;

/// A resolved pointer-cursor shape (from the CSS `cursor` property of the
/// element under the pointer) for a window backend to map to an OS cursor.
/// Unmapped keywords fall back to [`Default`](CursorIcon::Default).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CursorIcon {
    #[default]
    Default,
    Pointer,
    Text,
    Wait,
    Progress,
    Help,
    Crosshair,
    Move,
    NotAllowed,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    /// CSS `cursor: none` - hide the pointer
    Hidden,
}

impl CursorIcon {
    /// Map a CSS `cursor` keyword (already lower-case, as computed) to an
    /// icon; unknown keywords give [`CursorIcon::Default`]. Public so a
    /// behavior choosing a cursor per region (`Behavior::cursor_at`) maps
    /// CSS values exactly as the engine does.
    pub fn from_css(kw: &str) -> Self {
        match kw {
            "pointer" => Self::Pointer,
            ident::TEXT | "vertical-text" => Self::Text,
            "wait" => Self::Wait,
            ident::PROGRESS => Self::Progress,
            "help" => Self::Help,
            "crosshair" | ident::CELL => Self::Crosshair,
            "move" | "grab" | "grabbing" | "all-scroll" => Self::Move,
            "not-allowed" | "no-drop" => Self::NotAllowed,
            "ew-resize" | "col-resize" | "e-resize" | "w-resize" => Self::EwResize,
            "ns-resize" | "row-resize" | "n-resize" | "s-resize" => Self::NsResize,
            "nesw-resize" | "ne-resize" | "sw-resize" => Self::NeswResize,
            "nwse-resize" | "nw-resize" | "se-resize" => Self::NwseResize,
            ident::NONE => Self::Hidden,
            _ => Self::Default, // default / auto / context-menu / zoom-* / ...
        }
    }
}

/// Axis of a scrollbar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SbAxis {
    X,
    Y,
}

/// What a fallible [`Document`] call fails with (ADR-0164); the plain call
/// next to each `try_` one ignores it, as the DOM does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentError {
    /// a selector that doesn't parse
    Selector(rwg_dom::SelectorError),
    /// the node was freed (or never belonged to this document)
    NoSuchNode(NodeId),
    /// the call needs an element (or, for text, a text node)
    NotAnElement(NodeId),
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocumentError::Selector(e) => e.fmt(f),
            DocumentError::NoSuchNode(id) => write!(f, "no node {id:?} in the document"),
            DocumentError::NotAnElement(id) => write!(f, "node {id:?} is not an element"),
        }
    }
}

impl std::error::Error for DocumentError {}

impl From<rwg_dom::SelectorError> for DocumentError {
    fn from(e: rwg_dom::SelectorError) -> Self {
        DocumentError::Selector(e)
    }
}

/// A point identified within a scrollbar (from [`Document::scrollbar_at`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ScrollbarPart {
    pub node: NodeId,
    pub axis: SbAxis,
    /// `true` = on the draggable thumb, `false` = on the track (page jump).
    pub on_thumb: bool,
    /// thumb start edge along the axis, document px (for drag anchoring)
    pub thumb_start: f32,
}

/// Presence of `RWG_TRACE_HOVER` enables hover / hit-test Trace diagnostics.
/// The first check is cached process-wide, including absence; values such
/// as `0` and `false` still enable it. Messages use the document's diagnostic
/// sink, which writes to stderr by default (ADR-0052).
pub(crate) fn trace_hover() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RWG_TRACE_HOVER").is_some())
}

/// Offset delta to bring an item at `rel` (position relative to the scroll
/// port's start edge, with the current offset already subtracted) of length
/// `size` into a `port`-long viewport: 0 if already visible, otherwise the
/// minimal move that aligns the near edge (clamped so an over-long item aligns
/// to its start rather than pushing that off-screen).
fn scroll_align_delta(rel: f32, size: f32, port: f32) -> f32 {
    if rel < 0.0 {
        rel
    } else if rel + size > port {
        (rel + size - port).min(rel)
    } else {
        0.0
    }
}

/// Per-side `scroll-margin` / `scroll-padding` values off the raw bag
/// (unrecognised longhands -> stored verbatim), as `top, right, bottom, left`.
/// `Some(px)` is an explicit length (`10px` / `10` / `0`); `None` is `auto`
/// (the property's initial), `%` (unsupported), unparseable, or a missing
/// side. The caller substitutes for the `None`s - `0` for `scroll-margin`
/// and inner containers, the body's `padding` for the page's `scroll-padding`.
fn scroll_sides(cs: Option<&Rc<ComputedStyle>>, prefix: &str) -> [Option<f32>; 4] {
    let Some(cs) = cs else { return [None; 4] };
    // `10px` / `10` / `0` -> the number; `auto`, `%`, unparseable -> `None`.
    let px = |s: &str| -> Option<f32> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("auto") {
            return None;
        }
        s.strip_suffix("px").unwrap_or(s).trim().parse::<f32>().ok()
    };
    // t, r, b, l
    let mut e = [None; 4];
    if let Some(sh) = cs.raw_get(prefix) {
        let v: Vec<Option<f32>> = sh.split_whitespace().map(&px).collect();
        e = match v[..] {
            [a] => [a, a, a, a],
            [vt, h] => [vt, h, vt, h],
            [t, h, b] => [t, h, b, h],
            [t, r, b, l, ..] => [t, r, b, l],
            [] => [None; 4],
        };
    }
    for (i, suffix) in ["-top", "-right", "-bottom", "-left"].iter().enumerate() {
        if let Some(raw) = cs.raw_get(&format!("{prefix}{suffix}")) {
            e[i] = px(raw); // explicit longhand present: `auto` -> None wins
        }
    }
    e
}

/// Resolve per-side `scroll_sides` into `Edges`, substituting `default` for
/// every `auto` / unset side.
fn edges_or(sides: [Option<f32>; 4], default: rwg_geom::Edges) -> rwg_geom::Edges {
    rwg_geom::Edges {
        top: sides[0].unwrap_or(default.top),
        right: sides[1].unwrap_or(default.right),
        bottom: sides[2].unwrap_or(default.bottom),
        left: sides[3].unwrap_or(default.left),
    }
}

/// A double-quoted CSS string literal (for `[id="..."]` / `[name="..."]` lookups
/// built from an untrusted URL fragment).
fn css_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn geom_hit(g: rwg_paint::ScrollbarGeom, p: Point, node: NodeId) -> Option<ScrollbarPart> {
    if !g.v_track.is_empty() && g.v_track.contains(p) {
        return Some(ScrollbarPart {
            node,
            axis: SbAxis::Y,
            on_thumb: g.v_thumb.contains(p),
            thumb_start: g.v_thumb.y,
        });
    }
    if !g.h_track.is_empty() && g.h_track.contains(p) {
        return Some(ScrollbarPart {
            node,
            axis: SbAxis::X,
            on_thumb: g.h_thumb.contains(p),
            thumb_start: g.h_thumb.x,
        });
    }
    None
}
