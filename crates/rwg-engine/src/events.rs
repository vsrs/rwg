//! DOM event model - capture -> target -> bubble dispatch with
//! `preventDefault` / `stopPropagation`, native (Rust) listeners on one path
//! (script listeners join the same path later).
//!
//! Design (`docs/architecture.md` section 10,
//! `docs/adrs/ADR-0030.md`):
//!
//! * [`Event`] carries the type, the `target` / `current_target` pair, the
//!   [`Phase`], and a typed [`EventData`] payload (mouse / wheel / key) - the
//!   single value every listener sees.
//! * Listeners are `FnMut(&mut EventCtx, &mut Event)`. [`EventCtx`] is a
//!   curated view of the document a listener may mutate synchronously (set
//!   state / attributes). It cannot re-enter dispatch or the frame pump - that
//!   keeps the borrow model simple, and matches how the DOM forbids running the
//!   event loop from inside a listener.
//! * `dispatch_event` moves the listener table aside (O(1) pointer swap) while
//!   firing, so a listener touching `EventCtx` never aliases the table, and the
//!   set fired at each node is the one registered when the node was reached.

#[cfg(feature = "script")]
use rwg_value::names::ident;
use std::cell::Cell;

use rwg_diagnostics::{Diagnostic, DiagnosticLevel};
use rwg_dom::{Dom, InputKind, NodeId, NodeMap, State, StateKind};
use rwg_geom::Point;
use smallvec::SmallVec;

use crate::{Code, DocInner, Key, Location, NamedKey};

pub(crate) mod input;

pub use input::InteractionState;
pub(crate) use input::{is_focusable, is_interactive, labeled_control};

/// An element + its ancestor chain (`:hover` / `:focus-within`), leaf-first.
/// Inline for the common shallow tree; spills for deep nesting.
pub(crate) type NodeChain = SmallVec<[NodeId; 8]>;

/// Propagation phase, mirrors the DOM `Event.eventPhase`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Capturing,
    AtTarget,
    Bubbling,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Windows / Command
    pub meta: bool,
    /// AltGr (ADR-0165). Windows reports it as Ctrl + Alt as well, so
    /// `ctrl` and `alt` are set too, and an AltGr chord still types.
    pub alt_graph: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    None,
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// Held-button bitmask (matches the DOM `MouseEvent.buttons`).
pub mod buttons {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const MIDDLE: u8 = 4;
}

#[derive(Clone, Copy, Debug)]
pub struct MouseData {
    /// document coordinates (px)
    pub pos: Point,
    /// the button that changed for this event (`None` for `mousemove`)
    pub button: MouseButton,
    /// bitmask of buttons currently held ([`buttons`])
    pub buttons: u8,
    pub mods: Modifiers,
    /// click count (`1` single, `2` double, ...)
    pub detail: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct WheelData {
    pub mouse: MouseData,
    pub delta_x: f32,
    pub delta_y: f32,
}

#[derive(Clone, Debug)]
pub struct KeyData {
    /// what the key means: a named key, or the text it types (ADR-0190)
    pub key: Key,
    /// the physical key, whatever the layout
    pub code: Code,
    pub mods: Modifiers,
    pub repeat: bool,
}

impl KeyData {
    /// W3C `KeyboardEvent.location` (ADR-0165), from the physical `code`.
    pub fn location(&self) -> Location {
        self.code.location()
    }

    /// It's the `letter` of a shortcut (`Ctrl+A`: `'a'`), ignoring case:
    /// the letter the layout types, or - when the layout types no Latin
    /// letter there (Cyrillic, Greek) - the one on the physical key, so a
    /// shortcut works on any layout (ADR-0190).
    pub fn shortcut(&self, letter: char) -> bool {
        match self.key.ch() {
            Some(c) if c.is_ascii_alphabetic() => c.eq_ignore_ascii_case(&letter),
            _ => self.code.letter() == Some(letter.to_ascii_lowercase()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CommandData {
    /// The activated menu item's stable value, independent of its label.
    pub value: String,
}

#[derive(Clone, Debug)]
pub enum EventData {
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    DragRequest {
        start: Point,
        mouse: MouseData,
    },
    #[cfg(feature = "system-drag-drop")]
    Drag(std::rc::Rc<crate::drag_drop::DragData>),
    None,
    /// A SplitButton menu command (ADR-0288).
    Command(CommandData),
    /// Document closure origin (ADR-0284).
    DocumentUnload(crate::UnloadReason),
    Mouse(MouseData),
    Wheel(WheelData),
    Key(KeyData),
    /// `beforeinput` / `textinput` / `input`: what the edit does and the
    /// text it inserts (ADR-0083, ADR-0091)
    Input(InputData),
    /// `copy` / `cut` / `paste`: the clipboard's text (ADR-0091)
    Clipboard(ClipboardData),
    /// `tooltiprequest`: the tip a listener answers with (ADR-0170)
    TooltipRequest(TooltipRequestData),
    /// `transitionrun` / `-start` / `-end` / `-cancel` (ADR-0094)
    Transition(TransitionData),
    /// `animationstart` / `-iteration` / `-end` / `-cancel` (ADR-0097)
    Animation(AnimationData),
    /// `compositionstart` / `compositionupdate` / `compositionend` (ADR-0083)
    Composition(CompositionData),
    /// A script-authored custom event's `detail`, as a JSON string
    /// (`el.dispatchEvent(new Event(t, { data }))`). Re-parsed into
    /// `event.detail` / `event.data` for script listeners.
    Custom(String),
}

/// A custom title bar's minimize/maximize/close element was clicked
/// (ADR-0058) - `Document::take_pending_chrome_command` hands this to the
/// host, which turns it into `ShowWindow`/`PostMessage(WM_CLOSE)`. The
/// engine never touches a real `HWND` itself (ADR-0008).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingChromeCommand {
    Minimize,
    /// toggle, not "maximize": the host decides `SW_MAXIMIZE` vs
    /// `SW_RESTORE` from its own current window state.
    ToggleMaximize,
    Close,
}

/// What a screen point over a custom title bar's (fully client-extended)
/// window means for chrome purposes (ADR-0058) - `WM_NCHITTEST`'s payload,
/// computed from `app-region` on whatever element ordinary hit-testing
/// resolves to at that point (`Document::hit_test_chrome`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChromeHit {
    /// ordinary content - `HTCLIENT`
    #[default]
    Client,
    /// `HTCAPTION` - window-drag surface
    Drag,
    /// `HTMINBUTTON`
    Minimize,
    /// `HTMAXBUTTON` - reported even for an author-drawn button so Windows
    /// 11's Snap Layouts hover flyout keeps working regardless of who
    /// paints it (ADR-0058).
    Maximize,
    /// `HTCLOSE`
    Close,
}

pub use crate::event_type::{EventKind, EventType};

/// What an edit does - the `inputType` of `beforeinput` / `input` (Input
/// Events), the subset a single-line field produces (ADR-0091).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputType {
    /// a typed character, the emoji panel's pick
    InsertText,
    /// an IME's committed text
    InsertCompositionText,
    InsertFromPaste,
    /// Enter in a multi-line field (ADR-0141)
    InsertLineBreak,
    /// Backspace (or the selection)
    DeleteContentBackward,
    /// Delete (or the selection)
    DeleteContentForward,
    /// Ctrl+Backspace
    DeleteWordBackward,
    /// Ctrl+Delete
    DeleteWordForward,
    /// a cut, after the `cut` event
    DeleteByCut,
    HistoryUndo,
    HistoryRedo,
    /// Tab on lines of a `tab-key: insert` textarea (ADR-0158)
    FormatIndent,
    /// Shift+Tab there
    FormatOutdent,
}

impl InputType {
    /// The `inputType` string scripts see.
    pub fn as_str(self) -> &'static str {
        match self {
            InputType::InsertText => "insertText",
            InputType::InsertCompositionText => "insertCompositionText",
            InputType::InsertFromPaste => "insertFromPaste",
            InputType::DeleteContentBackward => "deleteContentBackward",
            InputType::DeleteContentForward => "deleteContentForward",
            InputType::DeleteWordBackward => "deleteWordBackward",
            InputType::DeleteWordForward => "deleteWordForward",
            InputType::DeleteByCut => "deleteByCut",
            InputType::HistoryUndo => "historyUndo",
            InputType::HistoryRedo => "historyRedo",
            InputType::InsertLineBreak => "insertLineBreak",
            InputType::FormatIndent => "formatIndent",
            InputType::FormatOutdent => "formatOutdent",
        }
    }
}

/// `beforeinput` / `textinput` / `input`'s payload (ADR-0091).
#[derive(Clone, Debug, PartialEq)]
pub struct InputData {
    pub input_type: InputType,
    /// the text an insertion puts in; `None` for a deletion or undo / redo
    pub data: Option<String>,
}

/// `copy` / `cut` / `paste`'s payload (ADR-0091): for a paste, the text on
/// the clipboard; for a copy / cut, what a listener put there with
/// [`Event::set_clipboard_text`] - used only if it also cancels the event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipboardData {
    pub text: Option<String>,
}

/// A `tooltiprequest`'s answer (ADR-0170): the tip's markup, one root with
/// `role="tooltip"`. A native listener sets it; a script one sets
/// `e.tooltip` to HTML or an element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TooltipRequestData {
    pub html: Option<String>,
}

/// A transition event's payload (ADR-0094).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionData {
    /// the longhand that transitioned (`opacity`, `border-top-color`, ...)
    pub property_name: &'static str,
    /// seconds into the transition (not counting its delay)
    pub elapsed_time: f32,
}

/// An animation event's payload (ADR-0097).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationData {
    /// its `animation-name`
    pub animation_name: String,
    /// seconds into the animation (not counting its delay)
    pub elapsed_time: f32,
}

/// An editing action a control is asked to carry out once its events have
/// run ([`Behavior::edit`](crate::Behavior::edit), ADR-0091).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAction {
    /// put the selection on the clipboard: `copy` / `cut` wasn't cancelled
    Copy,
    /// a deletion or an undo / redo that `beforeinput` let through
    Input(InputType),
}

/// An IME's in-progress text (`compositionupdate`, ADR-0083): shown inline
/// at the selection, not yet part of the value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompositionData {
    pub text: String,
    /// caret, a byte offset into `text`
    pub caret: usize,
    /// the clause being converted, byte range into `text`
    pub target: Option<(usize, usize)>,
}

/// What a host reports about an IME composition ([`Document::composition`](crate::Document::composition)).
#[derive(Clone, Debug, PartialEq)]
pub enum Composition {
    Start,
    Update(CompositionData),
    /// over: committed (the text came as [`Document::text_input`](crate::Document::text_input)
    /// just before) or cancelled - either way the in-progress text goes
    End,
}

/// Where text input goes now ([`Document::text_input_state`](crate::Document::text_input_state)):
/// what a host needs to switch the IME on / off and place its windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInputState {
    /// the focused text control
    pub node: NodeId,
    /// its caret, viewport coordinates (`None` before its first layout)
    pub caret: Option<rwg_geom::Rect>,
    /// a password field: no IME (its text must not reach a dictionary)
    pub password: bool,
}

/// A dispatched DOM event. Build with [`Event::new`] + the `with_*` / `no_*`
/// builders, then hand to [`crate::Document::dispatch_event`].
pub struct Event {
    ty: EventType,
    pub target: NodeId,
    pub current_target: NodeId,
    pub phase: Phase,
    /// does this type bubble (`click`, `keydown`) or not (`mouseenter`, `focus`)
    pub bubbles: bool,
    pub cancelable: bool,
    /// set only while the **window**-level listeners run (ADR-0034): there is no
    /// window `NodeId`, so `current_target` stays the document node - a native
    /// consumer checks this flag, the script wrapper maps it to
    /// `event.currentTarget === window`.
    pub at_window: bool,
    pub data: EventData,
    default_prevented: bool,
    prop_stopped: bool,
    immediate_stopped: bool,
}

impl Event {
    #[cfg(feature = "system-drag-drop")]
    pub fn drop_payload<T: 'static>(&self) -> Option<std::cell::Ref<'_, T>> {
        match &self.data {
            EventData::Drag(d) => d.payload(),
            _ => None,
        }
    }
    /// A bubbling, cancelable event with no payload.
    pub fn new(ty: impl Into<EventType>, target: NodeId) -> Self {
        Event {
            ty: ty.into(),
            target,
            current_target: target,
            phase: Phase::AtTarget,
            bubbles: true,
            cancelable: true,
            at_window: false,
            data: EventData::None,
            default_prevented: false,
            prop_stopped: false,
            immediate_stopped: false,
        }
    }
    pub fn with_data(mut self, data: EventData) -> Self {
        self.data = data;
        self
    }
    pub fn no_bubble(mut self) -> Self {
        self.bubbles = false;
        self
    }
    pub fn not_cancelable(mut self) -> Self {
        self.cancelable = false;
        self
    }

    pub fn type_(&self) -> &EventType {
        &self.ty
    }
    /// Its kind, if the engine knows its type.
    pub fn kind(&self) -> Option<EventKind> {
        self.ty.kind()
    }
    /// Its type is the kind `k`.
    pub fn is(&self, k: EventKind) -> bool {
        self.ty.is(k)
    }
    pub fn prevent_default(&mut self) {
        if self.cancelable {
            self.default_prevented = true;
        }
    }
    pub fn default_prevented(&self) -> bool {
        self.default_prevented
    }
    /// Stop the event reaching further nodes; listeners already on the current
    /// node still run.
    pub fn stop_propagation(&mut self) {
        self.prop_stopped = true;
    }
    /// Stop the event immediately - no further listeners at all.
    pub fn stop_immediate_propagation(&mut self) {
        self.prop_stopped = true;
        self.immediate_stopped = true;
    }
    pub fn propagation_stopped(&self) -> bool {
        self.prop_stopped
    }

    pub fn mouse(&self) -> Option<&MouseData> {
        match &self.data {
            EventData::Mouse(m) => Some(m),
            #[cfg(all(
                any(windows, target_os = "macos", target_os = "linux"),
                feature = "system-drag-drop"
            ))]
            EventData::DragRequest { mouse, .. } => Some(mouse),
            EventData::Wheel(w) => Some(&w.mouse),
            _ => None,
        }
    }
    pub fn wheel(&self) -> Option<&WheelData> {
        match &self.data {
            EventData::Wheel(w) => Some(w),
            _ => None,
        }
    }
    pub fn key(&self) -> Option<&KeyData> {
        match &self.data {
            EventData::Key(k) => Some(k),
            _ => None,
        }
    }

    /// The text a `beforeinput` / `textinput` / `input` inserts.
    pub fn text(&self) -> Option<&str> {
        match &self.data {
            EventData::Input(i) => i.data.as_deref(),
            _ => None,
        }
    }
    /// A `beforeinput` / `textinput` / `input` event's `inputType` and text
    /// (ADR-0091).
    pub fn input(&self) -> Option<&InputData> {
        match &self.data {
            EventData::Input(i) => Some(i),
            _ => None,
        }
    }
    /// A transition event's property and elapsed time (ADR-0094).
    pub fn transition(&self) -> Option<&TransitionData> {
        match &self.data {
            EventData::Transition(t) => Some(t),
            _ => None,
        }
    }
    /// An animation event's name and elapsed time (ADR-0097).
    pub fn animation(&self) -> Option<&AnimationData> {
        match &self.data {
            EventData::Animation(a) => Some(a),
            _ => None,
        }
    }
    /// A clipboard event's text: what a paste would insert, or what a copy /
    /// cut listener has set (ADR-0091).
    pub fn clipboard_text(&self) -> Option<&str> {
        match &self.data {
            EventData::Clipboard(c) => c.text.as_deref(),
            _ => None,
        }
    }
    /// In a `copy` / `cut` listener: the text to put on the clipboard
    /// instead of the selection - takes effect if the listener also cancels
    /// the event, as `clipboardData.setData` does in browsers.
    pub fn set_clipboard_text(&mut self, text: impl Into<String>) {
        if let EventData::Clipboard(c) = &mut self.data {
            c.text = Some(text.into());
        }
    }

    /// A `compositionupdate` event's in-progress text.
    pub fn composition(&self) -> Option<&CompositionData> {
        match &self.data {
            EventData::Composition(c) => Some(c),
            _ => None,
        }
    }
}

/// Opaque handle to a registered listener; pass to
/// [`crate::Document::remove_listener`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ListenerId(u64);

type Callback = Box<dyn FnMut(&mut EventCtx, &mut Event)>;

struct Registration {
    id: ListenerId,
    ty: EventType,
    capture: bool,
    once: bool,
    cb: Callback,
    /// an engine-installed listener (the ADR-0058 chrome click watcher, so
    /// far the only one) - excluded from [`ListenerTable::count`] so it
    /// doesn't show up in an application's own leak-detection use of
    /// [`crate::Document::listener_count`], which predates it and counts
    /// only listeners *the application* registered.
    internal: bool,
}

/// Per-node listener registry. Registration order is preserved so listeners
/// fire in that order (DOM semantics). [`window`](Self::window) holds the
/// window-level listeners - the root of the propagation path, above the
/// document node (ADR-0034).
#[derive(Default)]
pub(crate) struct ListenerTable {
    next: u64,
    by_node: NodeMap<Vec<Registration>>,
    window: Vec<Registration>,
}

impl ListenerTable {
    /// A new page keeps native container subscriptions, not old node handlers.
    pub(crate) fn reset_document(&mut self) {
        self.by_node.clear();
        self.window.retain(|r| !r.internal);
    }
    /// Whether `node` has a non-capture listener for `ty` (a
    /// `tooltiprequest` one, ADR-0170).
    pub(crate) fn listens(&self, node: NodeId, ty: EventKind) -> bool {
        self.by_node
            .get(&node)
            .is_some_and(|regs| regs.iter().any(|r| !r.capture && r.ty == ty))
    }

    fn add(
        &mut self,
        node: NodeId,
        ty: EventType,
        capture: bool,
        once: bool,
        cb: Callback,
    ) -> ListenerId {
        self.next += 1;
        let id = ListenerId(self.next);
        self.by_node.entry(node).or_default().push(Registration {
            id,
            ty,
            capture,
            once,
            cb,
            internal: false,
        });
        id
    }
    fn add_window(&mut self, ty: EventType, capture: bool, once: bool, cb: Callback) -> ListenerId {
        self.add_window_impl(ty, capture, once, cb, false)
    }
    /// Like [`Self::add_window`], but excluded from [`Self::count`] - for
    /// the one engine-installed listener (ADR-0058), never for application
    /// code.
    fn add_window_internal(
        &mut self,
        ty: EventType,
        capture: bool,
        once: bool,
        cb: Callback,
    ) -> ListenerId {
        self.add_window_impl(ty, capture, once, cb, true)
    }
    fn add_window_impl(
        &mut self,
        ty: EventType,
        capture: bool,
        once: bool,
        cb: Callback,
        internal: bool,
    ) -> ListenerId {
        self.next += 1;
        let id = ListenerId(self.next);
        self.window.push(Registration {
            id,
            ty,
            capture,
            once,
            cb,
            internal,
        });
        id
    }
    fn remove(&mut self, id: ListenerId) -> bool {
        for v in self.by_node.values_mut() {
            if let Some(i) = v.iter().position(|r| r.id == id) {
                v.remove(i);
                return true;
            }
        }
        if let Some(i) = self.window.iter().position(|r| r.id == id) {
            self.window.remove(i);
            return true;
        }
        false
    }
    pub(crate) fn remove_node(&mut self, node: NodeId) {
        self.by_node.remove(&node);
    }
    pub(crate) fn count(&self) -> usize {
        self.by_node.values().map(Vec::len).sum::<usize>()
            + self.window.iter().filter(|r| !r.internal).count()
    }

    /// Whether any listener, on any node or the window, takes `ty`.
    pub(crate) fn listens_to(&self, ty: &EventType) -> bool {
        self.by_node.values().flatten().any(|r| &r.ty == ty)
            || self.window.iter().any(|r| &r.ty == ty)
    }
}

/// What a listener may do to the document while it runs. Deliberately narrow:
/// it can mutate the tree/state but not re-enter dispatch or the frame pump.
pub struct EventCtx<'a> {
    pub(crate) d: &'a mut DocInner,
    pub(crate) dirty: &'a Cell<bool>,
}

impl EventCtx<'_> {
    /// Run work requiring the full Document after this event walk unwinds.
    /// A page replacement discards remaining actions from the previous page.
    pub fn post(&mut self, f: impl FnOnce(&mut crate::Document) + 'static) {
        self.d.deferred.push(crate::behavior::DeferredAction {
            is_default_action: false,
            run: Box::new(f),
        });
    }
    /// Read-only DOM access (walk the tree, read attributes).
    pub fn dom(&self) -> &Dom {
        &self.d.dom
    }
    // The mutators go through the shared element-mutation surface
    // (`mutation.rs`, ADR-0032 section A), as `Document`'s and a script's do: a
    // control on the node hears about an attribute change (a field adopts a
    // `value` a listener sets).

    /// Toggle a pseudo / custom state on a node (`"hover"`, `"checked"`, ...).
    pub fn set_state(&mut self, node: NodeId, state: impl Into<State>, on: bool) {
        self.d.el_set_state(node, state, on);
        self.dirty.set(true);
    }
    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        self.d.el_set_attr(node, name, value);
        self.dirty.set(true);
    }
    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        self.d.el_remove_attr(node, name);
        self.dirty.set(true);
    }
    /// The document's current viewport size.
    pub fn viewport(&self) -> rwg_geom::Size {
        self.d.viewport
    }
}

/// Propagation path `document -> ...elements... -> target`, or `None` if `target`
/// isn't an element. The window is not in this vec - it has no `NodeId`; the
/// dispatcher fires it separately as the step beyond the document node
/// (ADR-0034).
fn event_path(dom: &Dom, target: NodeId) -> Option<NodeChain> {
    // `target` can be stale: a listener / behavior / component `render()` on an
    // earlier event may have removed it before this dispatch. A freed key is a
    // silent no-op, never a panic.
    if target == dom.document() {
        return Some(std::iter::once(target).collect());
    }
    if !dom.get(target).is_some_and(|n| n.is_element()) {
        return None;
    }
    let mut p = NodeChain::new();
    p.push(target);
    let mut cur = dom.parent(target);
    let mut root = target;
    while let Some(a) = cur {
        if dom.node(a).is_element() {
            p.push(a);
        }
        root = a;
        cur = dom.parent(a);
    }
    // route through the document node (and, in the dispatcher, the window) only
    // for a connected tree - a detached subtree keeps an elements-only path.
    if root == dom.document() {
        p.push(dom.document());
    }
    p.reverse();
    Some(p)
}

impl crate::Document {
    /// Register a listener. `capture` = fire during the capture phase (root ->
    /// target) rather than the bubble phase. Returns a handle for
    /// [`remove_listener`](Self::remove_listener).
    pub fn add_listener(
        &mut self,
        node: NodeId,
        ty: impl Into<EventType>,
        capture: bool,
        cb: impl FnMut(&mut EventCtx, &mut Event) + 'static,
    ) -> ListenerId {
        self.inner
            .borrow_mut()
            .listeners
            .add(node, ty.into(), capture, false, Box::new(cb))
    }

    /// [`add_listener`](Self::add_listener) that fires at most once.
    pub fn add_listener_once(
        &mut self,
        node: NodeId,
        ty: impl Into<EventType>,
        capture: bool,
        cb: impl FnMut(&mut EventCtx, &mut Event) + 'static,
    ) -> ListenerId {
        self.inner
            .borrow_mut()
            .listeners
            .add(node, ty.into(), capture, true, Box::new(cb))
    }

    /// Convenience for a bubble-phase listener (`el.addEventListener(type, cb)`).
    pub fn on(
        &mut self,
        node: NodeId,
        ty: impl Into<EventType>,
        cb: impl FnMut(&mut EventCtx, &mut Event) + 'static,
    ) -> ListenerId {
        self.add_listener(node, ty, false, cb)
    }

    /// Register a **window**-level listener (`window.addEventListener`) - the
    /// root of the propagation path, one stop above the document node
    /// (ADR-0034). Fires during capture *before* the document node, during
    /// bubble *after* it (bubbling events only). Remove with
    /// [`remove_listener`](Self::remove_listener).
    pub fn add_window_listener(
        &mut self,
        ty: impl Into<EventType>,
        capture: bool,
        cb: impl FnMut(&mut EventCtx, &mut Event) + 'static,
    ) -> ListenerId {
        self.inner
            .borrow_mut()
            .listeners
            .add_window(ty.into(), capture, false, Box::new(cb))
    }

    /// Bubble-phase [`add_window_listener`](Self::add_window_listener).
    pub fn on_window(
        &mut self,
        ty: impl Into<EventType>,
        cb: impl FnMut(&mut EventCtx, &mut Event) + 'static,
    ) -> ListenerId {
        self.add_window_listener(ty, false, cb)
    }

    pub fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.inner.borrow_mut().listeners.remove(id)
    }

    /// Drop every listener on `node` (call when removing the node from the tree).
    pub fn remove_node_listeners(&mut self, node: NodeId) {
        self.inner.borrow_mut().listeners.remove_node(node);
    }

    /// Number of registered listeners (for tests / diagnostics).
    pub fn listener_count(&self) -> usize {
        self.inner.borrow().listeners.count()
    }

    /// Dispatch `event` to `event.target` with full capture -> target -> bubble
    /// propagation. The target stays readable along the original path even
    /// if a listener removes it. Returns `true` if a listener called
    /// `prevent_default()` and the caller should skip the default action.
    pub fn dispatch_event(&mut self, event: Event) -> bool {
        self.dispatch(event).default_prevented
    }

    /// [`dispatch_event`](Self::dispatch_event), handing the event back -
    /// for a payload listeners may change (a clipboard event's text).
    pub(crate) fn dispatch(&mut self, mut event: Event) -> Event {
        let (path, doc_node, popup_activation) = {
            let mut d = self.inner.borrow_mut();
            let Some(path) = event_path(&d.dom, event.target) else {
                return event;
            };
            // Listener work that can re-enter dispatch is queued until after
            // this walk. Keep the target alive through the window step too.
            debug_assert!(d.dispatch_target.is_none());
            d.dispatch_target = Some(event.target);
            (path, d.dom.document(), d.popup_activation(&event))
        };
        let target = event.target;
        let last = path.len() - 1;
        // a connected tree routes through the document node (`path[0]`) and then
        // the window; a detached subtree does neither (ADR-0034).
        let connected = path.first() == Some(&doc_node);

        // capture: window -> document -> ... -> parent(target)
        if connected && !event.prop_stopped {
            event.current_target = doc_node;
            event.phase = Phase::Capturing;
            event.at_window = true;
            self.fire_window(&mut event, true);
            event.at_window = false;
        }
        for &n in &path[..last] {
            if event.prop_stopped {
                break;
            }
            event.current_target = n;
            event.phase = Phase::Capturing;
            self.fire_at(n, &mut event, true);
        }
        // target: capture-registered then bubble-registered listeners
        if !event.prop_stopped {
            event.current_target = target;
            event.phase = Phase::AtTarget;
            self.fire_at(target, &mut event, true);
            if !event.immediate_stopped {
                self.fire_at(target, &mut event, false);
            }
        }
        // bubble: parent(target) -> ... -> document -> window
        if event.bubbles {
            for &n in path[..last].iter().rev() {
                if event.prop_stopped {
                    break;
                }
                event.current_target = n;
                event.phase = Phase::Bubbling;
                self.fire_at(n, &mut event, false);
            }
            if connected && !event.prop_stopped {
                event.current_target = doc_node;
                event.phase = Phase::Bubbling;
                event.at_window = true;
                self.fire_window(&mut event, false);
                event.at_window = false;
            }
        }
        self.inner.borrow_mut().finish_event_walk();
        // behavior actions queued via `BehaviorCtx::post{,_default_action}`
        // (ADR-0031) - default actions skipped if a listener prevented default
        self.drain_deferred(event.default_prevented);
        if let Some(activation) = popup_activation {
            self.finish_popup_activation(activation, event.default_prevented);
        }
        event
    }

    /// Fire the `capture`-matching listeners registered on `node` for
    /// `event.type_()`. The table is swapped out (O(1)) for the duration so a
    /// listener's `EventCtx` never aliases it. Script listeners (bubble phase
    /// only, for now) join here too.
    fn fire_at(&mut self, node: NodeId, event: &mut Event, capture: bool) {
        // A node's attached native controls run before its user listeners,
        // on the bubble pass only (ADR-0030 / ADR-0031).
        if !capture {
            self.fire_behaviors_at(node, event);
            if event.immediate_stopped {
                return;
            }
        }

        let mut table = std::mem::take(&mut self.inner.borrow_mut().listeners);
        if let Some(regs) = table.by_node.get_mut(&node) {
            let mut i = 0;
            while i < regs.len() {
                if event.immediate_stopped {
                    break;
                }
                let r = &mut regs[i];
                if r.capture == capture && &r.ty == event.type_() {
                    {
                        let mut d = self.inner.borrow_mut();
                        let mut ctx = EventCtx {
                            d: &mut d,
                            dirty: &self.dirty_flag,
                        };
                        (r.cb)(&mut ctx, event);
                    }
                    if regs[i].once {
                        regs.remove(i);
                        continue;
                    }
                }
                i += 1;
            }
        }
        self.inner.borrow_mut().listeners = table;

        // Script listeners share the path - capture-registered on the capture
        // pass, the rest on target + bubble (no `self.inner` borrow held here).
        #[cfg(feature = "script")]
        self.fire_script(rwg_dom::node_key(node), event, capture);
    }

    /// Fire `key`'s script listeners (a node, or the window) and merge what
    /// they did into `event`.
    #[cfg(feature = "script")]
    fn fire_script(&self, key: u64, event: &mut Event, capture: bool) {
        let Some(s) = &self.script else { return };
        // most steps of a path have no script listener: no JSON, no frame
        // (ADR-0135)
        if !s.has_listeners(key, event.type_().as_str(), capture) {
            return;
        }
        let detail = script_detail(&event.data);
        // a key's properties are its detail
        let is_key = matches!(event.data, EventData::Key(_));
        let props = if is_key {
            None
        } else {
            script_props(&event.data)
        };
        // Script features may also be enabled by another dependency edge.
        // Fill optional fields this engine configuration does not produce.
        #[allow(clippy::needless_update)]
        let init = rwg_script::EventInit {
            detail: detail.as_deref(),
            props: if is_key {
                detail.as_deref()
            } else {
                props.as_deref()
            },
            clipboard: match &event.data {
                EventData::Clipboard(c) => Some(c.text.as_deref()),
                _ => None,
            },
            answer: matches!(event.data, EventData::TooltipRequest(_)).then_some(ident::TOOLTIP),
            #[cfg(feature = "system-drag-drop")]
            drag: match &event.data {
                EventData::Drag(d) => Some(rwg_script::DragInit {
                    session: d.session,
                    preview: &d.preview,
                    data: d.data.as_deref(),
                    related_target: d.related_target.map(rwg_dom::node_key),
                }),
                _ => None,
            },
            ..Default::default()
        };
        let out = s
            .dispatch_event_with(
                key,
                event.type_().as_str(),
                rwg_dom::node_key(event.target),
                capture,
                &init,
            )
            .unwrap_or_default();
        if out.prevented {
            event.prevent_default();
        }
        if out.stop_propagation {
            event.stop_propagation();
        }
        if let Some(t) = out.clipboard_text {
            event.set_clipboard_text(t);
        }
        if let (Some(answer), EventData::TooltipRequest(req)) = (out.answer, &mut event.data) {
            req.html = match answer {
                rwg_script::EventAnswer::Text(html) => {
                    Some(format!("<popup role=tooltip>{html}</popup>"))
                }
                rwg_script::EventAnswer::Node(nid) => {
                    let d = self.inner.borrow();
                    let n = rwg_dom::node_from_key(nid);
                    d.dom
                        .get(n)
                        .is_some()
                        .then(|| crate::tooltip_root(&d.dom.outer_html(n)))
                }
            };
        }
        self.dirty_flag.set(true);
    }

    /// Fire the `capture`-matching **window** listeners for `event.type_()`
    /// (ADR-0034). Same table-swap + `once` handling as [`fire_at`](Self::fire_at);
    /// no behaviors (the window has none). Script window listeners
    /// (keyed by [`rwg_dom::WINDOW_KEY`]) join here.
    fn fire_window(&mut self, event: &mut Event, capture: bool) {
        let mut table = std::mem::take(&mut self.inner.borrow_mut().listeners);
        {
            let regs = &mut table.window;
            let mut i = 0;
            while i < regs.len() {
                if event.immediate_stopped {
                    break;
                }
                if regs[i].capture == capture && &regs[i].ty == event.type_() {
                    {
                        let mut d = self.inner.borrow_mut();
                        let mut ctx = EventCtx {
                            d: &mut d,
                            dirty: &self.dirty_flag,
                        };
                        (regs[i].cb)(&mut ctx, event);
                    }
                    if regs[i].once {
                        regs.remove(i);
                        continue;
                    }
                }
                i += 1;
            }
        }
        self.inner.borrow_mut().listeners = table;

        #[cfg(feature = "script")]
        self.fire_script(rwg_dom::WINDOW_KEY, event, capture);
    }

    /// Run `node`'s attached native controls' [`on_event`](crate::Behavior::on_event).
    /// The list is lifted out for the duration so a [`BehaviorCtx`](crate::BehaviorCtx)
    /// can borrow the rest of `DocInner` without aliasing it (same trick as the
    /// listener table).
    fn fire_behaviors_at(&mut self, node: NodeId, event: &mut Event) {
        if event.is(EventKind::KeyDown) && self.popup_is_composing(event.target) {
            return;
        }
        let mut list = match self.inner.borrow_mut().behaviors.remove(&node) {
            Some(l) => l,
            None => return,
        };
        for a in &mut list {
            if event.immediate_stopped {
                break;
            }
            if !a.ctl.wants_event(event.type_()) {
                continue;
            }
            let mut d = self.inner.borrow_mut();
            let mut ctx = crate::BehaviorCtx {
                d: &mut d,
                dirty: &self.dirty_flag,
            };
            a.ctl.on_event(node, event, &mut ctx);
        }
        self.restore_behaviors(node, list);
    }

    /// Ask `node`'s controls to carry out `action` (ADR-0091) - the first
    /// that does wins. Whether one did; what it posted (`input` / `change`)
    /// has run by the time this returns.
    fn run_edit(&mut self, node: NodeId, action: EditAction) -> bool {
        let mut list = match self.inner.borrow_mut().behaviors.remove(&node) {
            Some(l) => l,
            None => return false,
        };
        let mut done = false;
        for a in &mut list {
            let mut d = self.inner.borrow_mut();
            let mut ctx = crate::BehaviorCtx {
                d: &mut d,
                dirty: &self.dirty_flag,
            };
            if a.ctl.edit(node, action, &mut ctx) {
                done = true;
                break;
            }
        }
        self.restore_behaviors(node, list);
        self.drain_deferred(false);
        done
    }

    /// Put back a node's controls lifted out for a call.
    pub(crate) fn restore_behaviors(&mut self, node: NodeId, list: Vec<crate::behavior::Attached>) {
        // a reconcile can't run mid-dispatch, so a plain re-insert is safe;
        // guard anyway in case one somehow appeared
        let mut d = self.inner.borrow_mut();
        match d.behaviors.get_mut(&node) {
            Some(existing) => {
                for (i, a) in list.into_iter().enumerate() {
                    existing.insert(i, a);
                }
            }
            None => {
                d.behaviors.insert(node, list);
            }
        }
    }
}

/// What a script listener gets as `event.detail` / `event.data`: a custom
/// event's JSON, entered text as a JSON string (ADR-0085), a key's or a
/// composition's fields (ADR-0089).
#[cfg(feature = "script")]
fn script_detail(data: &EventData) -> Option<std::borrow::Cow<'_, str>> {
    match data {
        EventData::Command(command) => Some(
            format!("{{\"value\":{}}}", json_string(&command.value)).into(),
        ),
        EventData::Custom(j) => Some(j.as_str().into()),
        // entered text: `e.data` is the text, `null` for a deletion
        EventData::Input(i) => Some(
            i.data
                .as_deref()
                .map_or_else(|| "null".to_string(), json_string)
                .into(),
        ),
        // a key: `e.detail.key` / `.code` / `.keyCode` (ADR-0232) / the
        // modifiers (ADR-0089)
        EventData::Key(k) => Some(
            format!(
                "{{\"key\":{},\"code\":{},\"keyCode\":{},\"ctrlKey\":{},\"shiftKey\":{},\"altKey\":{},\"metaKey\":{},\"altGraphKey\":{},\"location\":{},\"repeat\":{}}}",
                json_string(k.key.as_str()),
                json_string(k.code.as_str()),
                k.code.key_code(),
                k.mods.ctrl,
                k.mods.shift,
                k.mods.alt,
                k.mods.meta,
                k.mods.alt_graph,
                k.location() as u8,
                k.repeat
            )
            .into(),
        ),
        // a composition: its text, caret and target clause, offsets in
        // UTF-16 units as JS counts them (ADR-0089)
        EventData::Composition(c) => {
            let u16_at = |b: usize| c.text[..b.min(c.text.len())].encode_utf16().count();
            let target = c.target.map_or_else(
                || "null".to_string(),
                |(a, b)| format!("[{},{}]", u16_at(a), u16_at(b)),
            );
            Some(
                format!(
                    "{{\"data\":{},\"caret\":{},\"target\":{}}}",
                    json_string(&c.text),
                    u16_at(c.caret),
                    target
                )
                .into(),
            )
        }
        _ => None,
    }
}

/// Properties a script listener gets on the event itself, as browsers put
/// them there: `inputType` (ADR-0091). A key's `key` / `code` / modifiers
/// are its [`script_detail`], passed as both.
#[cfg(feature = "script")]
fn script_props(data: &EventData) -> Option<String> {
    match data {
        #[cfg(all(
            any(windows, target_os = "macos", target_os = "linux"),
            feature = "system-drag-drop"
        ))]
        EventData::DragRequest { start, mouse: m } => Some(format!(
            "{{\"startX\":{},\"startY\":{},\"clientX\":{},\"clientY\":{},\"x\":{},\"y\":{},\"button\":0,\"buttons\":{},\"ctrlKey\":{},\"shiftKey\":{},\"altKey\":{},\"metaKey\":{}}}",
            start.x,
            start.y,
            m.pos.x,
            m.pos.y,
            m.pos.x,
            m.pos.y,
            m.buttons,
            m.mods.ctrl,
            m.mods.shift,
            m.mods.alt,
            m.mods.meta
        )),
        #[cfg(feature = "system-drag-drop")]
        EventData::Drag(d) => Some(format!(
            "{{\"clientX\":{},\"clientY\":{},\"x\":{},\"y\":{},\"ctrlKey\":{},\"shiftKey\":{},\"altKey\":{},\"metaKey\":{}}}",
            d.pos.x, d.pos.y, d.pos.x, d.pos.y, d.mods.ctrl, d.mods.shift, d.mods.alt, d.mods.meta
        )),
        EventData::DocumentUnload(reason) => Some(format!("{{\"reason\":{}}}", *reason as u8)),
        EventData::Input(i) => Some(format!("{{\"inputType\":\"{}\"}}", i.input_type.as_str())),
        // `e.propertyName` / `e.elapsedTime` (ADR-0094)
        EventData::Transition(t) => Some(format!(
            "{{\"propertyName\":\"{}\",\"elapsedTime\":{}}}",
            t.property_name, t.elapsed_time
        )),
        // `e.animationName` / `e.elapsedTime` (ADR-0097)
        EventData::Animation(a) => Some(format!(
            "{{\"animationName\":{},\"elapsedTime\":{}}}",
            json_string(&a.animation_name),
            a.elapsed_time
        )),
        _ => None,
    }
}

/// `s` as a JSON string literal.
#[cfg(feature = "script")]
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Install the one always-on, internal window-level `click` listener that
/// turns a click on a `minimize`/`maximize`/`close` `app-region` element
/// into a [`PendingChromeCommand`] (ADR-0058). Not a `behavior:`-attached
/// listener - `app-region`'s *value* isn't something a CSS selector can
/// match against to wire one up - and deliberately passive: it never calls
/// `stop_propagation`/`prevent_default`, so an author's own listener on the
/// same element (or an ancestor) still runs normally alongside it. `drag`
/// isn't handled here at all - it needs a real non-client hit-test code
/// (`Document::hit_test_chrome`), not a click.
///
/// Takes the table directly (not `&Rc<RefCell<DocInner>>`) because
/// `DocInner::load_html` replaces `self.listeners` wholesale on every load -
/// a per-node listener dies with the tree it was attached to anyway, but a
/// window-level one has no element to die with, so it must be re-installed
/// right there, not just once at `Document::new()`.
pub(crate) fn install_chrome_click_watcher_on(listeners: &mut ListenerTable) {
    use rwg_css::properties::AppRegion;
    listeners.add_window_internal(
        EventKind::Click.into(),
        false,
        false,
        Box::new(|ctx: &mut EventCtx, event: &mut Event| {
            let region = ctx
                .d
                .styles
                .get(&event.target)
                .map(|cs| cs.rare().app_region)
                .unwrap_or_default();
            let cmd = match region {
                AppRegion::Minimize => PendingChromeCommand::Minimize,
                AppRegion::Maximize => PendingChromeCommand::ToggleMaximize,
                AppRegion::Close => PendingChromeCommand::Close,
                AppRegion::None | AppRegion::Drag => return,
            };
            ctx.d.pending_chrome_command = Some(cmd);
            ctx.dirty.set(true);
        }),
    );
}

impl crate::Document {
    /// Dispatch a simple named DOM event (`"click"`, `"input"`, ...) at `node`
    /// with full capture -> target -> bubble propagation. Fires native **and**
    /// script listeners on the one path. Returns whether `preventDefault()` was
    /// called. (Thin wrapper over [`dispatch_event`](Self::dispatch_event); kept
    /// for the script bindings and simple call sites.)
    pub fn dispatch_dom_event(&mut self, node: NodeId, kind: impl Into<EventType>) -> bool {
        self.dispatch_event(crate::events::Event::new(kind, node))
    }

    /// Dispatch a **script-authored** custom event (`el.dispatchEvent` /
    /// `window.dispatchEvent`). `detail` is `JSON.stringify(ev.detail)` - it
    /// rides on the event ([`events::EventData::Custom`]) and is re-parsed into
    /// `event.detail` / `event.data` for script listeners. `node` may be
    /// [`rwg_dom::WINDOW_KEY`] for a window-targeted event. Available with the
    /// `script` feature; called deferred from `EngineHost::dispatch_event`.
    #[cfg(feature = "script")]
    pub(crate) fn dispatch_custom_event(
        &mut self,
        node_key: u64,
        kind: &str,
        bubbles: bool,
        cancelable: bool,
        detail_json: &str,
    ) {
        let node = if node_key == rwg_dom::WINDOW_KEY {
            // window-targeted: dispatch at the document element, window step
            // included by the walk (ADR-0034)
            self.inner.borrow().root
        } else {
            let n = rwg_dom::node_from_key(node_key);
            if self.inner.borrow().dom.get(n).is_none() {
                return; // stale node id
            }
            n
        };
        let mut ev = crate::events::Event::new(EventType::parse(kind), node)
            .with_data(crate::events::EventData::Custom(detail_json.to_owned()));
        if !bubbles {
            ev = ev.no_bubble();
        }
        if !cancelable {
            ev = ev.not_cancelable();
        }
        self.dispatch_event(ev);
    }
}

#[cfg(test)]
mod tests;
