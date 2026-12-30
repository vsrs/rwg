//! Native controls attached to elements by the `behavior:` CSS property
//! (`docs/adrs/ADR-0031.md`).
//!
//! Model:
//!
//! * The cascade resolves `behavior: <name>...` into
//!   [`ComputedStyle::behavior`](rwg_css::ComputedStyle) - a name list.
//! * After each restyle the engine **reconciles**
//!   ([`DocInner::reconcile_behaviors`](crate::DocInner)): per element it diffs
//!   the wanted list against the attached instances, calling [`Behavior::detached`]
//!   on the ones dropped and constructing + [`Behavior::attached`] on the ones
//!   added. A `behavior` change is a `Layout` change (attaching a control can
//!   move geometry).
//! * On the event walk ([`crate::events`], ADR-0030) a node's behaviors run
//!   **before** its user listeners, on the bubble pass.
//! * Two attachment paths, both driven from Rust, never from a stylesheet:
//!   [`Document::register_behavior`](crate::Document::register_behavior) binds a
//!   *name* (the element opts in with `behavior: <name>` in CSS; built-ins
//!   register in `Document::new`), and
//!   [`Document::attach_behavior`](crate::Document::attach_behavior) binds a
//!   *selector* for decorating standard elements without a `behavior:` rule. No
//!   dynamic-library / stylesheet callback path.
//!
//! Deliberately not implemented: a stylesheet property naming a script class
//! directly - script components will bind by tag, not by CSS.

use rwg_value::names::ident;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use byteyarn::Yarn;
use rwg_css::ComputedStyle;
use rwg_dom::{Dom, InputKind, NodeId, State, StateKind};
use rwg_geom::{Point, Rect, Size};
use rwg_gfx::Canvas;
use rwg_layout::TextMeasure;
use rwg_value::Value;

use crate::events::{
    EditAction, Event, EventData, EventKind, InputData, InputType, Modifiers, MouseButton,
    MouseData,
};
use crate::text_edit::{EditKind, TextEditCore};
use crate::{DocInner, EventType, Key, NamedKey};

mod button;
mod checkbox;
mod details;
mod dialog;
mod document;
mod edit;
mod frameset;
mod gauge;
mod hyperlink;
mod label;
mod radio;
#[cfg(feature = "script")]
mod script_component;
mod select;
mod split_button;
mod submit;
#[cfg(feature = "textarea")]
mod textarea;

pub use select::{PendingSelectPopup, SelectOption};

pub(crate) use button::Button;
pub(crate) use checkbox::{Checkbox, Indicator};
pub(crate) use edit::{Edit, caret_blink_ms, has_text_caret, overwrites};
// what the textarea shares with the one-line field
#[cfg(feature = "textarea")]
pub(crate) use edit::{Caret, fire_change, toggle_overwrite, word_bounds};
pub(crate) use hyperlink::Hyperlink;
pub(crate) use label::Label;
pub(crate) use radio::Radio;
#[cfg(feature = "script")]
pub(crate) use script_component::ScriptComponent;
pub(crate) use select::{Select, gather_options};

/// What a behavior may touch while it paints ([`Behavior::paint`]). Read-only
/// plus a canvas; the canvas is already positioned at the element's box, inside
/// its retained-list span and any scroll transform / clip.
/// Argument `i` of a script call as an offset: a number, at least 0.
pub(crate) fn arg_usize(args: &[Value], i: usize) -> Option<usize> {
    args.get(i)
        .and_then(|v| v.as_f64())
        .map(|f| f.max(0.0) as usize)
}

pub struct BehaviorPaintCtx<'a> {
    pub canvas: &'a mut dyn Canvas,
    pub dom: &'a Dom,
    /// the element being painted
    pub node: NodeId,
    /// its content box, document coordinates
    pub content_box: Rect,
    pub style: &'a ComputedStyle,
    /// whether to draw the text caret, including window activity and blink phase
    pub caret_on: bool,
}

/// A native control's own account of itself ([`Behavior::describe`],
/// ADR-0207), for screen readers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Describe {
    /// a WAI-ARIA role name: `"switch"`, `"slider"`, `"button"`, ...
    pub role: Option<&'static str>,
    /// its name, when the element has no label of its own
    pub label: Option<String>,
    /// its value as text (a slider's `"40%"`, a field's text)
    pub value: Option<String>,
    /// on / off (a switch, a checkbox)
    pub checked: Option<bool>,
    /// open / closed (a disclosure, a menu button)
    pub expanded: Option<bool>,
    /// `(value, min, max)` of a range: a slider, a gauge
    pub range: Option<(f64, f64, f64)>,
}

/// What a behavior may touch on the per-frame hook ([`Behavior::on_frame`]),
/// which runs once per pump after layout, for every element with a behavior: a
/// text measurer (for caret geometry / hit-testing, shaped glyph runs) plus
/// read access to the just-laid-out box and style.
pub struct BehaviorFrameCtx<'a> {
    pub(crate) d: &'a mut DocInner,
    pub measure: &'a mut dyn TextMeasure,
    /// the element this hook is running for
    pub node: NodeId,
}

impl BehaviorFrameCtx<'_> {
    pub fn dom(&self) -> &Dom {
        &self.d.dom
    }
    /// The element's content box, if it has been laid out.
    pub fn content_box(&self) -> Option<Rect> {
        self.d.layout.get(self.node).map(|b| b.content_box)
    }
    /// The content box in viewport coordinates, accounting for page and
    /// enclosing element scroll offsets. This does not apply CSS transforms.
    pub fn viewport_content_box(&self) -> Option<Rect> {
        let b = self.content_box()?;
        let offset = self.d.viewport_offset_of(self.node);
        Some(Rect::new(b.x - offset.x, b.y - offset.y, b.w, b.h))
    }

    /// Current viewport size, in logical pixels.
    pub fn viewport(&self) -> Size {
        self.d.viewport
    }

    /// The frame's time, ms - the animation clock (ADR-0094).
    pub fn now(&self) -> f64 {
        self.d.animations.now
    }
    /// An assistive technology has asked for the accessibility tree: a
    /// control may lay out what it would read beyond the view (ADR-0228).
    pub fn accessibility_wanted(&self) -> bool {
        #[cfg(feature = "a11y")]
        {
            self.d.a11y_wanted
        }
        #[cfg(not(feature = "a11y"))]
        {
            false
        }
    }
    /// Ask for another frame soon, as a running animation does: the host
    /// pumps again at its next frame and this hook runs again (ADR-0149).
    /// Ask again from that frame to keep them coming.
    pub fn request_frame(&mut self) {
        self.d.animations.frame_wanted = true;
    }
    /// The element's computed style, if any.
    pub fn style(&self) -> Option<Rc<ComputedStyle>> {
        self.d.styles.get(&self.node).cloned()
    }
    /// The computed style of a virtual `<tag class="classes...">` child of this
    /// element (ADR-0062): lets authors style parts of the control that
    /// aren't DOM elements with ordinary CSS (`log-view gutter { ... }`).
    /// Cached by the engine; cheap to ask every frame. Compare with
    /// `Rc::ptr_eq` to notice a change.
    pub fn virtual_style(&mut self, tag: &str, classes: &[&str]) -> Option<Rc<ComputedStyle>> {
        self.d.virtual_style(self.node, tag, classes)
    }
    /// The style of this element's pseudo-element `::name` that the control
    /// paints itself, `"selection"` (ADR-0194): `input::selection {
    /// background-color: ... }`. `None` when no rule selects it. Cached like
    /// [`virtual_style`](Self::virtual_style).
    pub fn pseudo_style(&mut self, name: &str) -> Option<Rc<ComputedStyle>> {
        self.d.pseudo_element_style(self.node, name)
    }
    /// A child this control placed (ADR-0140): its margin-box size and
    /// baseline (laid out on its own, shrink-to-fit up to the content
    /// width). `None` for an element that isn't one.
    pub fn placed_size(&mut self, child: NodeId) -> Option<(Size, Option<f32>)> {
        self.d.placed_size(child, &mut *self.measure)
    }
    /// Put a placed child's margin box at `pos` of this element's content
    /// box, or hide it (`None`: not painted, not hit).
    pub fn place(&mut self, child: NodeId, pos: Option<Point>) {
        self.d.place(child, pos);
    }
    /// Make `child` a child this control places, moving it under this
    /// element (ADR-0140). It is styled and laid out in the next pass of
    /// this pump (ADR-0151); until then [`placed_size`](Self::placed_size)
    /// has no size for it.
    pub fn adopt_placed(&mut self, child: NodeId) {
        self.d.adopt_placed(self.node, child);
    }
    /// End a placement; `remove` drops the element from the document.
    pub fn release_placed(&mut self, child: NodeId, remove: bool) {
        self.d.release_placed(child, remove);
    }
    /// Set an attribute, as [`BehaviorCtx::set_attribute`] does. A change
    /// from a frame hook is restyled and laid out in the next pass of this
    /// pump (ADR-0151).
    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        self.d.el_set_attr(node, name, value);
    }
    /// Remove an attribute; see [`set_attribute`](Self::set_attribute).
    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        self.d.el_remove_attr(node, name);
    }
    /// Toggle a pseudo / custom state (`"checked"`, `"open"`, ...); see
    /// [`set_attribute`](Self::set_attribute).
    pub fn set_state(&mut self, node: NodeId, state: impl Into<State>, on: bool) {
        self.d.el_set_state(node, state, on);
    }
    /// [`virtual_style`](Self::virtual_style) of a virtual element inside
    /// another one, `outer` = its (tag, classes): `textarea line.h1
    /// run.kw` matches and inherits through the `line` (ADR-0141 section 4).
    pub fn virtual_style_in(
        &mut self,
        outer: Option<(&str, &[&str])>,
        tag: &str,
        classes: &[&str],
    ) -> Option<Rc<ComputedStyle>> {
        self.d.virtual_style_in(self.node, outer, tag, classes)
    }
    /// Request a paint-only, subtree-scoped repaint of this element. From
    /// `on_frame` it lands in the current pump (frames run before paint).
    pub fn request_paint_subtree(&mut self) {
        let node = self.node;
        if !self.d.paint_dirty.contains(&node) {
            self.d.paint_dirty.push(node);
        }
        self.d.dirty_flag.set(true);
    }
    /// Whose conventions an editor reads its keys by (ADR-0243).
    pub fn key_bindings(&self) -> crate::KeyBindings {
        self.d.key_bindings
    }
    /// The document's clipboard (ADR-0081).
    pub fn clipboard(&mut self) -> &mut dyn rwg_clipboard::Clipboard {
        &mut *self.d.clipboard
    }
    /// Run `f` with the whole [`Document`](crate::Document) once this
    /// frame's hooks are done - e.g. a host callback.
    /// A preceding page replacement discards remaining old-page actions.
    pub fn post(&mut self, f: impl FnOnce(&mut crate::Document) + 'static) {
        self.d.deferred.push(DeferredAction {
            is_default_action: false,
            run: Box::new(f),
        });
        self.d.dirty_flag.set(true);
    }
}

/// A native control bound to an element. Every method has a no-op default; a
/// behavior overrides only what it needs.
pub trait Behavior: 'static {
    /// Just attached to `node` (its name appeared in the `behavior:` list).
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let _ = (node, ctx);
    }
    /// About to be dropped from `node` (name left the list, or the node was
    /// removed from the tree), or its page is being unloaded. Cleanup posted
    /// through the context runs before replacement; actions superseded by a
    /// reentrant navigation do not run against the new page.
    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let _ = (node, ctx);
    }
    /// A DOM event reached `node` on the capture / target / bubble walk. Runs
    /// on the bubble pass, before `node`'s user listeners. Mutate through
    /// `ctx`; use [`BehaviorCtx::post`] for anything that re-enters dispatch
    /// (firing `input` / `change`, calling a `Document` method).
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let _ = (node, event, ctx);
    }
    /// `node`'s computed style changed (any field).
    fn style_changed(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let _ = (node, ctx);
    }
    /// An attribute of `node` changed value (set, changed, or removed -
    /// `new` is `None` on removal, `old` is `None` when it was just added).
    /// Not fired for the element's initial markup attributes.
    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        old: Option<&str>,
        new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        let _ = (node, name, old, new, ctx);
    }
    /// Whether [`on_event`](Behavior::on_event) should be called for this event
    /// type. Defaults to every event; override with a `matches!` for a cheap
    /// pre-filter subscription mask.
    fn wants_event(&self, ty: &EventType) -> bool {
        let _ = ty;
        true
    }

    /// A method call from script (ADR-0132): `element.invoke(method,
    /// ...args)`, or `element.method(...args)` for a name listed in
    /// [`script_methods`](Behavior::script_methods). Runs synchronously on
    /// the UI thread, inside the script call.
    ///
    /// - `None`: not this behavior's method; the engine tries the next
    ///   behavior on the node, in attach order. When none answers, JS gets a
    ///   `TypeError`.
    /// - `Some(Ok(v))`: the result, JSON-passed back to JS
    ///   ([`Value::Undefined`] arrives as `undefined`).
    /// - `Some(Err(msg))`: JS gets an `Error` with `msg`.
    ///
    /// Mutate through `ctx`; `ctx.post` for anything that re-enters. The
    /// default answers nothing.
    fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        let _ = (node, method, args, ctx);
        None
    }

    /// The methods [`invoke`](Behavior::invoke) handles that script should
    /// also see as the element's own: `el.echo(x)` then calls
    /// `invoke("echo", [x])` (ADR-0132). A name the element already has
    /// (DOM API, a script component's member, an earlier behavior's method)
    /// and `then` are not added; `el.invoke(name)` still reaches them.
    fn script_methods(&self) -> &'static [&'static str] {
        &[]
    }

    /// The properties this behavior gives its element in script (ADR-0166):
    /// `el.name` reads [`get_property`](Behavior::get_property), and for a
    /// writable one `el.name = v` calls [`set_property`](Behavior::set_property).
    /// They shadow the `Element` API's members of the same name (a
    /// `<textarea>`'s `value`), not a script component's own.
    fn script_properties(&self) -> &'static [ScriptProperty] {
        &[]
    }

    /// The value of the property `name` of `node`; `None` when this
    /// behavior doesn't have it (the next one is asked).
    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        let _ = (node, name, ctx);
        None
    }

    /// Set the property `name` of `node`: `None` when this behavior doesn't
    /// have it, `Some(Err(msg))` for a value it refuses (thrown in script).
    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        let _ = (node, name, value, ctx);
        None
    }

    /// Once per pump, after layout, for **every** element with a behavior - the
    /// one place a control can measure text (caret geometry, pointer
    /// hit-testing, shaped glyph runs) against the frame's `TextMeasure`. Runs
    /// for focused and unfocused elements alike, so keep it cheap: return early
    /// once the cached geometry is still valid. Cache pixel geometry on `self`
    /// for [`paint`](Behavior::paint) to replay.
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let _ = ctx;
    }

    /// Paint the control's own content, on top of the element's box and inside
    /// its span / scroll transform. Pure - no measuring; draw the geometry
    /// [`on_frame`](Behavior::on_frame) cached.
    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let _ = ctx;
    }

    /// The hover tip for point `p` inside `node` (ADR-0060) - `p` and the
    /// returned [`TooltipHit::region`] are in the same document coordinates
    /// as the content box [`paint`](Behavior::paint) gets. Consulted before
    /// the element's own `title` attribute, so a control can give each part
    /// of itself (a log line's text run, a grid cell) its own tip. `None` =
    /// nothing here, the engine keeps looking (`title`, then ancestors); a
    /// hit with empty `text` suppresses any inherited tip at `p`. Must be
    /// cheap - it runs on every pointer move over the element.
    fn tooltip_at(&self, node: NodeId, p: Point) -> Option<TooltipHit> {
        let _ = (node, p);
        None
    }

    /// The pointer cursor for point `p` inside `node` (document coordinates,
    /// as for [`tooltip_at`](Behavior::tooltip_at)) - lets a control show,
    /// say, a hand over one clickable part of itself. `None` = the
    /// element's own computed `cursor`. Consulted by
    /// [`Document::cursor`](crate::Document::cursor) for the hovered element
    /// only; keep it cheap (it runs on every pointer move).
    fn cursor_at(&self, node: NodeId, p: Point) -> Option<crate::CursorIcon> {
        let _ = (node, p);
        None
    }

    /// What `node` is to an assistive technology, when its element alone
    /// doesn't say (ADR-0207): a native control that draws its own parts -
    /// a switch, a gauge - gives its role, name, value and state here.
    /// `None` (the default) = the element's tag and attributes say it all.
    /// The accessibility tree reads it whenever it's built.
    /// This hook and its types stay available without `a11y`, so third-party
    /// controls need no matching Cargo feature. Only `a11y` calls it in the
    /// engine; builtin controls use the default when that feature is off.
    fn describe(&self, node: NodeId) -> Option<Describe> {
        let _ = node;
        None
    }

    /// `node` takes text right now (it's an editable text control): its
    /// caret in document coordinates and whether it's a password field -
    /// what [`Document::text_input_state`](crate::Document::text_input_state)
    /// reports to the host for the IME (ADR-0083). `None` = it doesn't.
    fn text_input(&self, node: NodeId, dom: &Dom) -> Option<TextInputInfo> {
        let _ = (node, dom);
        None
    }

    /// Selected plaintext offered by the control to a primary selection.
    /// Password fields and controls without a selection must return None.
    fn primary_selection(&self, _node: NodeId, _dom: &Dom) -> Option<&str> {
        None
    }

    /// An editable field's text, for a screen reader reading it by
    /// character, word and line (ADR-0210): the text, the selection and,
    /// where it's laid out, each character's box. `None` (the default) =
    /// not a text field, or one whose text isn't told (a password).
    fn field_text(&self, node: NodeId, dom: &Dom) -> Option<FieldText> {
        let _ = (node, dom);
        None
    }

    /// Optional identity for the entire field snapshot, including geometry
    /// and selection. Return a new identity on any change, including when a
    /// control is replaced on the same DOM node. None always reads the field.
    fn field_text_revision(&self) -> Option<u64> {
        None
    }

    /// Select `anchor..caret` (byte offsets into the text
    /// [`field_text`](Self::field_text) gave), as a screen reader asks
    /// (ADR-0210). Whether it did.
    fn select_text(
        &mut self,
        node: NodeId,
        anchor: usize,
        caret: usize,
        ctx: &mut BehaviorCtx<'_>,
    ) -> bool {
        let _ = (node, anchor, caret, ctx);
        false
    }

    /// Carry out an editing action this control asked for once its events
    /// have run (ADR-0091): a copy whose `copy` / `cut` event wasn't
    /// cancelled, a deletion or an undo / redo `beforeinput` let through.
    /// Whether it did anything. A control asks with
    /// [`BehaviorCtx::post_default_action`] from its `keydown`, calling
    /// `Document::edit_input` / `clipboard_action`; text it inserts comes
    /// as `textinput` instead.
    fn edit(&mut self, node: NodeId, action: EditAction, ctx: &mut BehaviorCtx<'_>) -> bool {
        let _ = (node, action, ctx);
        false
    }
}

/// A behavior's answer to [`Behavior::text_input`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInputInfo {
    /// the caret, document coordinates (`None` before the first layout)
    pub caret: Option<Rect>,
    pub password: bool,
}

/// A behavior's answer to [`Behavior::field_text`] (ADR-0210).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldText {
    pub text: String,
    /// the selection's fixed end and the caret, byte offsets into `text`
    pub anchor: usize,
    pub caret: usize,
    /// it reads right to left
    pub rtl: bool,
    /// the boxes of the characters (grapheme clusters) laid out, document
    /// coordinates, each by its first byte, in the text's order; a
    /// `<textarea>` lays out only the lines in view (ADR-0212)
    pub boxes: Vec<(usize, Rect)>,
    /// where the rows a line wraps into start, byte offsets: a screen
    /// reader's lines (ADR-0212)
    pub rows: Vec<usize>,
    /// the directions of the text laid out: byte ranges in the text's
    /// order, `true` reading right to left - where a line mixes them, its
    /// pieces read each their own way (ADR-0228). Text not covered reads
    /// the field's way ([`rtl`](Self::rtl)).
    pub directions: Vec<(usize, usize, bool)>,
}

/// A behavior's answer to [`Behavior::tooltip_at`].
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipHit {
    /// plain text; `\n` starts a new line. Empty = suppress any tip here.
    pub text: String,
    /// the area (document coords) this tip covers - moving within it keeps
    /// the same tip instead of restarting the host's show delay.
    pub region: Rect,
}

/// Builds a fresh [`Behavior`] for an element. `Rc` so a registry entry can be
/// cloned out before the reconcile pass takes `&mut DocInner`.
pub type BehaviorFactory = Rc<dyn Fn(NodeId) -> Box<dyn Behavior>>;

/// An application's factory, returning its control by value, as a
/// [`BehaviorFactory`].
pub(crate) fn boxed_factory<B: Behavior + 'static>(
    factory: impl Fn(NodeId) -> B + 'static,
) -> BehaviorFactory {
    Rc::new(move |n| Box::new(factory(n)) as Box<dyn Behavior>)
}

/// A behavior action deferred to after the current `dispatch_event` unwinds -
/// see [`BehaviorCtx::post`] / [`BehaviorCtx::post_default_action`]. Run against
/// the live [`Document`](crate::Document).
pub(crate) struct DeferredAction {
    /// Only run if the event finished *without* `preventDefault()` - a DOM
    /// default action. `false` ignores event cancellation. Either kind is
    /// discarded if an earlier action replaces the page.
    pub(crate) is_default_action: bool,
    pub(crate) run: Box<dyn FnOnce(&mut crate::Document)>,
}

/// `name -> factory`. Filled by
/// [`Document::register_behavior`](crate::Document::register_behavior); the UA
/// and author stylesheets' `behavior:` values select from it.
#[derive(Default)]
pub(crate) struct BehaviorRegistry {
    map: HashMap<Yarn, BehaviorFactory>,
}

impl BehaviorRegistry {
    pub(crate) fn set(&mut self, name: Yarn, f: BehaviorFactory) {
        self.map.insert(name, f);
    }
    pub(crate) fn get(&self, name: &str) -> Option<BehaviorFactory> {
        self.map.get(name).cloned()
    }
}

/// A selector-driven attachment registered by
/// [`Document::attach_behavior`](crate::Document::attach_behavior): every
/// element matching `list` gets an instance from `factory`. The Rust-only
/// counterpart to a `behavior:` CSS rule - no stylesheet can add one.
pub(crate) struct BehaviorRule {
    pub(crate) id: u32,
    /// the selector text, for `behaviors_of` diagnostics
    pub(crate) source: String,
    pub(crate) list: rwg_css::selector::SelectorList,
    pub(crate) factory: BehaviorFactory,
}

/// Identifies a script component by the tag that resolved it (ADR-0032):
/// `tag` is the element's lowercased name, `ns` the raw `ns="..."` attribute
/// value (both distinguish otherwise-identical elements that resolve to
/// different classes).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
#[cfg(feature = "script")]
pub(crate) struct ComponentKey {
    pub(crate) tag: Yarn,
    pub(crate) ns: Option<Yarn>,
}

/// Identifies an attached behavior for the reconcile diff: a `behavior:` CSS
/// name, a [`BehaviorRule`] by id, or a resolved script component by tag.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum BehaviorKey {
    Named(Yarn),
    Rule(u32),
    #[cfg(feature = "script")]
    Component(ComponentKey),
}

/// Which end of a script component's lifecycle a deferred call should run.
#[derive(Clone, Copy, Debug)]
#[cfg(feature = "script")]
pub(crate) enum ComponentPhase {
    Attached,
    Detached,
}

/// How the pump should turn a pending pointer x into a text `<input>` caret /
/// selection (ADR-0038). Recorded by the `edit` behaviour on `mousedown` /
/// drag; resolved against measured text in `compute_edit_view`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditHitMode {
    /// place the caret, collapse the selection (a plain click)
    Set,
    /// move the caret, keep the anchor (Shift+click, drag)
    Extend,
    /// select the word under the point (double click)
    Word,
    /// select everything (triple click)
    All,
}

/// One attached behavior instance on an element.
pub(crate) struct Attached {
    pub(crate) key: BehaviorKey,
    pub(crate) ctl: Box<dyn Behavior>,
}

/// What a behavior may touch while it runs. Wider than [`crate::EventCtx`]:
/// same DOM / state mutators, plus relayout / repaint requests, a layout-box
/// read, and [`post`](BehaviorCtx::post). Like `EventCtx` it **cannot**
/// synchronously re-enter the pump or the event walk.
pub struct BehaviorCtx<'a> {
    pub(crate) d: &'a mut DocInner,
    pub(crate) dirty: &'a Cell<bool>,
}

impl BehaviorCtx<'_> {
    /// Read-only DOM access (walk the tree, read attributes / state).
    pub fn dom(&self) -> &Dom {
        &self.d.dom
    }
    /// Toggle a pseudo / custom state on a node (`"checked"`, `"open"`, ...).
    pub fn set_state(&mut self, node: NodeId, state: impl Into<State>, on: bool) {
        self.d.el_set_state(node, state, on);
    }
    pub fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
        self.d.el_set_attr(node, name, value);
    }
    pub fn remove_attribute(&mut self, node: NodeId, name: &str) {
        self.d.el_remove_attr(node, name);
    }
    /// Whose conventions an editor reads its keys by (ADR-0243).
    pub fn key_bindings(&self) -> crate::KeyBindings {
        self.d.key_bindings
    }
    /// The document's clipboard (ADR-0081).
    pub fn clipboard(&mut self) -> &mut dyn rwg_clipboard::Clipboard {
        &mut *self.d.clipboard
    }
    /// The element's border-box in document px, if it has been laid out.
    pub fn layout_rect(&self, node: NodeId) -> Option<Rect> {
        self.d.layout.get(node).map(|b| b.border_box)
    }
    /// The element's content box in document px, if it has been laid out -
    /// the same rect [`Behavior::paint`] gets.
    pub fn content_box(&self, node: NodeId) -> Option<Rect> {
        self.d.layout.get(node).map(|b| b.content_box)
    }
    /// A pointer event's position (`MouseData::pos`, viewport coordinates)
    /// in the document coordinates `node`'s layout boxes use - adding back
    /// every enclosing scroll offset (the page scroll unless `node` sits in
    /// the pinned title strip or a fixed box, ADR-0059, ADR-0177). Use it before comparing a pointer
    /// position against [`layout_rect`](Self::layout_rect) /
    /// [`content_box`](Self::content_box).
    pub fn document_point(&self, node: NodeId, viewport_point: Point) -> Point {
        let off = self.d.viewport_offset_of(node);
        Point::new(viewport_point.x + off.x, viewport_point.y + off.y)
    }
    /// `node`'s computed style, if it has one.
    pub fn style(&self, node: NodeId) -> Option<Rc<ComputedStyle>> {
        self.d.styles.get(&node).cloned()
    }
    /// The document's current viewport size.
    pub fn viewport(&self) -> Size {
        self.d.viewport
    }
    /// Force a relayout on the next pump.
    pub fn request_relayout(&mut self) {
        self.d.layout_cache.get_mut().invalidate();
        self.d.needs_layout = true;
        self.dirty.set(true);
    }
    /// Force a repaint on the next pump.
    pub fn request_repaint(&mut self) {
        self.d.needs_paint = true;
        self.dirty.set(true);
    }
    /// Request a paint-only, subtree-scoped repaint of `node` on the next pump
    /// (no restyle, no reflow) - a caret move, a text-field edit. For the
    /// focused element it also turns the text caret back on and restarts
    /// its blinking (activity resets the blink phase, ADR-0144).
    pub fn request_paint_subtree(&mut self, node: NodeId) {
        if !self.d.paint_dirty.contains(&node) {
            self.d.paint_dirty.push(node);
        }
        if self.d.dom.has_state(node, StateKind::Focus) {
            self.d.restart_caret(node);
        }
        self.dirty.set(true);
    }
    /// Run `f` against the live [`Document`](crate::Document) once the current
    /// event finishes dispatching, regardless of event cancellation. The
    /// escape hatch for work that would otherwise re-enter the event walk.
    /// A preceding page replacement discards remaining old-page actions.
    pub fn post(&mut self, f: impl FnOnce(&mut crate::Document) + 'static) {
        self.d.deferred.push(DeferredAction {
            is_default_action: false,
            run: Box::new(f),
        });
    }

    /// Like [`post`](Self::post), but the DOM-default-action semantics: `f`
    /// runs after the event completes **only if no listener called
    /// `preventDefault()`**. Behaviors run before user listeners, so a
    /// synchronous check would miss a later `preventDefault` - this defers
    /// the check to when the walk unwinds.
    pub fn post_default_action(&mut self, f: impl FnOnce(&mut crate::Document) + 'static) {
        self.d.deferred.push(DeferredAction {
            is_default_action: true,
            run: Box::new(f),
        });
    }
}

// ---------------------------------------------------------------------------
// Built-in behaviors
// ---------------------------------------------------------------------------

/// A single straight stroke of `thickness`, from `a` to `b`, filled with
/// `color` - built from `fill_rect` + a rotate/translate transform rather
/// than a new `Canvas`/`DrawCmd` primitive, since [`rwg_gfx::DecorationLine`]
/// is documented as horizontal-only (`p0.y == p1.y`, text decoration's own
/// invariant) and isn't safe to repurpose for an arbitrary-angle mark.
/// Shared by [`Checkbox`]'s checkmark and could be reused by any future
/// native control that needs a simple glyph-like stroke (ADR-0056).
fn stroke(
    canvas: &mut dyn Canvas,
    a: rwg_geom::Point,
    b: rwg_geom::Point,
    thickness: f32,
    color: rwg_value::Color,
) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx.hypot(dy);
    if len <= 0.0 {
        return;
    }
    let m = rwg_geom::Affine::rotate(dy.atan2(dx)).then(rwg_geom::Affine::translate(a.x, a.y));
    canvas.push_transform(m);
    canvas.fill_rect(Rect::new(0.0, -thickness / 2.0, len, thickness), color);
    canvas.pop_transform();
}

/// A click whose target is interactive content nested in `node` (a link in a
/// container checkbox's caption) belongs to that content, not to `node`.
fn click_is_nested_interactive(dom: &Dom, node: NodeId, event: &Event) -> bool {
    let mut n = Some(event.target);
    while let Some(x) = n {
        if x == node {
            return false;
        }
        if crate::events::is_interactive(dom, x) {
            return true;
        }
        n = dom.parent(x);
    }
    false
}

/// A script value as a boolean, the way JS converts it: what
/// `el.checked = v` / `el.open = v` take.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Undefined | Value::Null => false,
        Value::Int(i) => *i != 0,
        Value::Int64(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `event` is a `keydown` for the space bar (`" "`, or the legacy `"Spacebar"`
/// value some layouts/backends still report) - shared by every native
/// control whose real HTML counterpart activates on Space, never Enter
/// ([`Checkbox`], [`Radio`], [`Button`]).
fn is_space_key(event: &Event) -> bool {
    event.key().and_then(|k| k.key.ch()) == Some(' ')
}

/// A property a behavior gives its element in script
/// ([`Behavior::script_properties`], ADR-0166).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptProperty {
    pub name: &'static str,
    /// `el.name = v` reaches [`Behavior::set_property`]; otherwise the
    /// property is read-only
    pub writable: bool,
}

impl ScriptProperty {
    pub const fn read_only(name: &'static str) -> Self {
        ScriptProperty {
            name,
            writable: false,
        }
    }

    pub const fn read_write(name: &'static str) -> Self {
        ScriptProperty {
            name,
            writable: true,
        }
    }
}

/// Register the engine's built-in behaviors on a fresh document. Wired up by
/// the UA stylesheet (`input[type=checkbox] { behavior: checkbox }`, ...).
/// The built-in behaviors, registered once, in the host (ADR-0213).
pub(crate) fn register_builtins(registry: &mut BehaviorRegistry) {
    #[cfg(feature = "table")]
    registry.set(
        Yarn::from_static(ident::TABLE),
        Rc::new(|_| Box::<crate::table::NativeTable>::default()),
    );
    registry.set(
        Yarn::from_static(ident::CHECKBOX),
        Rc::new(|_n| Box::<Checkbox>::default()),
    );
    registry.set(
        Yarn::from_static(ident::RADIO),
        Rc::new(|_n| Box::<Radio>::default()),
    );
    registry.set(
        Yarn::from_static("hyperlink"),
        Rc::new(|_n| Box::new(Hyperlink)),
    );
    registry.set(
        Yarn::from_static(ident::EDIT),
        Rc::new(|_n| Box::<Edit>::default()),
    );
    #[cfg(feature = "textarea")]
    registry.set(
        Yarn::from_static(ident::TEXTAREA),
        Rc::new(|_n| Box::<textarea::TextArea>::default()),
    );
    registry.set(
        Yarn::from_static(ident::SELECT),
        Rc::new(|_n| Box::<Select>::default()),
    );
    #[cfg(feature = "tree")]
    registry.set(
        Yarn::from_static(ident::TREE),
        Rc::new(|_n| Box::<crate::tree::NativeTree>::default()),
    );
    registry.set(
        Yarn::from_static(ident::BUTTON),
        Rc::new(|_n| Box::new(Button)),
    );
    registry.set(
        Yarn::from_static("split-button"),
        Rc::new(|_n| Box::<split_button::SplitButton>::default()),
    );
    registry.set(
        Yarn::from_static(ident::LABEL),
        Rc::new(|_n| Box::new(Label)),
    );
    registry.set(
        Yarn::from_static(ident::DETAILS),
        Rc::new(|_n| Box::new(details::Details)),
    );
    registry.set(
        Yarn::from_static(ident::DIALOG),
        Rc::new(|_n| Box::<dialog::Dialog>::default()),
    );
    registry.set(
        Yarn::from_static(ident::FORM),
        Rc::new(|_n| Box::<submit::Form>::default()),
    );
    registry.set(
        Yarn::from_static(ident::FRAMESET),
        Rc::new(|_n| Box::<frameset::Frameset>::default()),
    );
    registry.set(
        Yarn::from_static(ident::PROGRESS),
        Rc::new(|_n| Box::new(gauge::Gauge::progress())),
    );
    registry.set(
        Yarn::from_static("progress-indeterminate"),
        Rc::new(|_n| Box::new(gauge::Gauge::indeterminate_progress())),
    );
    registry.set(
        Yarn::from_static(ident::METER),
        Rc::new(|_n| Box::new(gauge::Gauge::meter())),
    );
}

#[cfg(test)]
mod tests;
