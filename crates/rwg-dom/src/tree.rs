//! Arena, node model, traversal and mutation.
//!
//! Nodes live in a [`slotmap`] arena keyed by [`NodeId`] - a `Copy`, ABI-safe
//! handle, stable until the node is removed (the slot is versioned so a stale
//! id can't alias a fresh node). Tree links are `Option<NodeId>` fields, not
//! `Rc`, so there are no reference cycles; the whole tree is single-owned
//! (ADR-0008).
//!
//! **Identifiers are [`byteyarn::Yarn`]** (ADR-0027): on 64-bit targets the
//! 16-byte value stores up to 15 bytes inline, and static strings can be
//! borrowed without allocation. Long owned strings can allocate and copy;
//! there is no global interner. Compact storage helps sibling style sharing
//! (ADR-0029), which compares two elements' whole `attributes` vectors.
//!
//! **Invalidation.** Every `&mut Dom` mutator sets [`NodeFlags`] bits
//! (`RESTYLE_SELF` / `RESTYLE_SUBTREE` / `RELAYOUT` / `REPAINT`); the engine's
//! frame pump reads and clears them (staged invalidation, ADR-0025). The
//! `Dom` also records every node whose dirty bits go from none to some
//! ([`Dom::dirty_nodes`]), so the pump touches only those instead of
//! walking the whole tree each frame (ADR-0069). A
//! state / attribute change sets only the restyle bits - whether it also forces
//! relayout is decided later by diffing the recomputed `ComputedStyle`.
//! Pseudo-class state (`:hover`, `:checked`, `:focus`, ...) is a [`StateFlags`]
//! bitmask on the element, not per-node strings; rare non-standard states fall
//! back to [`ElementData::custom_states`].
//!
//! Traversal helpers ([`Dom::descendants_iter`], [`Dom::children_rev`],
//! [`Dom::ancestors`]) are stackless and **allocation-free** - the frame pump
//! and hit-testing walk the tree every interaction (ADR-0025 perf notes).

use crate::{State, StateKind};
use byteyarn::Yarn;
use rwg_value::names::ident;
use slotmap::{SlotMap, new_key_type};
use smallvec::SmallVec;

new_key_type! {
    /// Handle to a node in a [`Dom`]. `Copy`, cheap, stable until the node is
    /// removed (slotmap versions the slot so a stale id can't alias a new node).
    pub struct NodeId;
}

// Keep the default DOM compact; optional native collections need more bits.
#[cfg(not(any(feature = "tree", feature = "table")))]
type StateBits = u32;
#[cfg(any(feature = "tree", feature = "table"))]
type StateBits = u64;

bitflags::bitflags! {
    /// Frame-pump invalidation flags, set by mutation, cleared by the engine.
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct NodeFlags: u16 {
        /// this element's own computed style is stale
        const RESTYLE_SELF    = 1 << 0;
        /// this element and all descendants need restyle
        const RESTYLE_SUBTREE = 1 << 1;
        /// layout of the nearest layout root is stale
        const RELAYOUT        = 1 << 2;
        /// needs repaint (geometry unchanged)
        const REPAINT         = 1 << 3;
        /// attached to the live document (vs. a detached fragment)
        const IN_DOCUMENT     = 1 << 4;
        /// has a script wrapper / listeners (JsBits present) - see architecture section 5
        const HAS_JS_BITS     = 1 << 5;
        /// a `::before` / `::after` node (ADR-0180): its parent is its
        /// owner element, but it isn't one of the owner's children
        const PSEUDO          = 1 << 6;
        /// Ordinary children are known to be in strictly increasing
        /// `node_key` order. Absence of the bit gives no ordering guarantee.
        const CHILDREN_IN_KEY_ORDER = 1 << 7;
    }
}

/// Which generated box of an element a pseudo-element node is (ADR-0180).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pseudo {
    Before,
    After,
}

impl Pseudo {
    /// The name selectors use: `before`, `after`.
    pub fn name(self) -> &'static str {
        match self {
            Pseudo::Before => "before",
            Pseudo::After => "after",
        }
    }
}

bitflags::bitflags! {
    /// Interaction / form pseudo-class state. Custom `:name` states live in
    /// [`ElementData::custom_states`]. The underlying word (including the
    /// return type of `bits()`) is `u64` with `tree` or `table`, otherwise
    /// `u32`. Collection-only flags are absent when their feature is off.
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct StateFlags: StateBits {
        const HOVER         = 1 << 0;
        const ACTIVE        = 1 << 1;
        const FOCUS         = 1 << 2;
        const FOCUS_WITHIN  = 1 << 3;
        const FOCUS_VISIBLE  = 1 << 4;
        const CHECKED       = 1 << 5;
        const DISABLED      = 1 << 6;
        const READONLY      = 1 << 7;
        const EXPANDED      = 1 << 8;
        const COLLAPSED     = 1 << 9;
        const CURRENT       = 1 << 10;
        const VISITED       = 1 << 11;
        const LINK          = 1 << 12;
        const TARGET        = 1 << 13;
        const DEFAULT       = 1 << 14;
        const EMPTY_OVERRIDE = 1 << 15;
        const INDETERMINATE = 1 << 16;
        const WINDOW_INACTIVE = 1 << 17;
        const ACCESSKEYS    = 1 << 18;
        const OVERWRITE     = 1 << 19;
        const MODAL         = 1 << 20;
        const RWG_MODAL     = 1 << 21;
        const WINDOW        = 1 << 22;
        const DARK          = 1 << 23;
        const OWNS_POPUP    = 1 << 24;
        const POPUP         = 1 << 25;
        const KEYBOARD_HOVER = 1 << 26;
        const PRIMARY_HOVER = 1 << 27;
        const PRIMARY_ACTIVE = 1 << 28;
        #[cfg(feature = "table")]
        const SELECTED = 1 << 29;
        #[cfg(feature = "table")]
        const ODD = 1 << 30;
        #[cfg(feature = "table")]
        const EVEN = 1 << 31;
        #[cfg(feature = "table")]
        const TABLE_FILTERED = 1 << 32;
        #[cfg(feature = "table")]
        const TABLE_EDITING = 1 << 33;
        #[cfg(feature = "tree")]
        const TREE_ROW_HOVER = 1 << 34;
        #[cfg(feature = "tree")]
        const TREE_CONTENT_HOVER = 1 << 35;
        #[cfg(feature = "tree")]
        const TREE_EXPANDER_HOVER = 1 << 36;
        #[cfg(feature = "tree")]
        const TREE_EXPANDER_ACTIVE = 1 << 37;
        #[cfg(feature = "tree")]
        const TREE_LOADING = 1 << 38;
        #[cfg(feature = "tree")]
        const TREE_ERROR = 1 << 39;
        #[cfg(feature = "tree")]
        const TREE_EDITING = 1 << 40;
    }
}

impl StateFlags {
    /// The bit a known state is stored as.
    fn of(k: StateKind) -> StateFlags {
        match k {
            StateKind::Hover => StateFlags::HOVER,
            StateKind::Active => StateFlags::ACTIVE,
            StateKind::Focus => StateFlags::FOCUS,
            StateKind::FocusWithin => StateFlags::FOCUS_WITHIN,
            StateKind::FocusVisible => StateFlags::FOCUS_VISIBLE,
            StateKind::Checked => StateFlags::CHECKED,
            StateKind::Disabled => StateFlags::DISABLED,
            StateKind::ReadOnly => StateFlags::READONLY,
            StateKind::Expanded => StateFlags::EXPANDED,
            StateKind::Collapsed => StateFlags::COLLAPSED,
            StateKind::Current => StateFlags::CURRENT,
            StateKind::Visited => StateFlags::VISITED,
            StateKind::Link => StateFlags::LINK,
            StateKind::Target => StateFlags::TARGET,
            StateKind::Default => StateFlags::DEFAULT,
            StateKind::Indeterminate => StateFlags::INDETERMINATE,
            StateKind::WindowInactive => StateFlags::WINDOW_INACTIVE,
            StateKind::AccessKeys => StateFlags::ACCESSKEYS,
            StateKind::Overwrite => StateFlags::OVERWRITE,
            StateKind::Modal => StateFlags::MODAL,
            StateKind::RwgModal => StateFlags::RWG_MODAL,
            StateKind::Window => StateFlags::WINDOW,
            StateKind::Dark => StateFlags::DARK,
            StateKind::OwnsPopup => StateFlags::OWNS_POPUP,
            StateKind::Popup => StateFlags::POPUP,
            StateKind::KeyboardHover => StateFlags::KEYBOARD_HOVER,
            StateKind::PrimaryHover => StateFlags::PRIMARY_HOVER,
            StateKind::PrimaryActive => StateFlags::PRIMARY_ACTIVE,
            #[cfg(feature = "table")]
            StateKind::Selected => StateFlags::SELECTED,
            #[cfg(feature = "table")]
            StateKind::Odd => StateFlags::ODD,
            #[cfg(feature = "table")]
            StateKind::Even => StateFlags::EVEN,
            #[cfg(feature = "table")]
            StateKind::TableFiltered => StateFlags::TABLE_FILTERED,
            #[cfg(feature = "table")]
            StateKind::TableEditing => StateFlags::TABLE_EDITING,
            #[cfg(feature = "tree")]
            StateKind::TreeRowHover => StateFlags::TREE_ROW_HOVER,
            #[cfg(feature = "tree")]
            StateKind::TreeContentHover => StateFlags::TREE_CONTENT_HOVER,
            #[cfg(feature = "tree")]
            StateKind::TreeExpanderHover => StateFlags::TREE_EXPANDER_HOVER,
            #[cfg(feature = "tree")]
            StateKind::TreeExpanderActive => StateFlags::TREE_EXPANDER_ACTIVE,
            #[cfg(feature = "tree")]
            StateKind::TreeLoading => StateFlags::TREE_LOADING,
            #[cfg(feature = "tree")]
            StateKind::TreeError => StateFlags::TREE_ERROR,
            #[cfg(feature = "tree")]
            StateKind::TreeEditing => StateFlags::TREE_EDITING,
        }
    }
}

/// Attribute / tag / id / class names in compact `Yarn` storage. Short names
/// fit inline; known static names can use `Yarn::from_static`.
pub type AttrName = Yarn;

#[derive(Clone, Debug)]
pub struct ElementData {
    /// lowercase local name
    pub name: Yarn,
    /// author attribute order preserved; `id` and `class` are mirrored below.
    /// One attribute (typically `class`) is stored inline, more spill
    /// (ADR-0131).
    pub attributes: SmallVec<[(AttrName, Yarn); 1]>,
    pub id: Option<Yarn>,
    /// 0-2 classes is the overwhelming common case (inline); more spills
    pub classes: SmallVec<[Yarn; 2]>,
    pub states: StateFlags,
    /// a disabled scope host (ADR-0134): its `disabled` reaches the form
    /// controls inside it, as a `<fieldset disabled>`'s does
    pub disabled_scope: bool,
    /// almost always empty - a plain `Vec` so the empty case costs 0 bytes of
    /// heap and 24 of struct (vs a 64-byte inline `SmallVec`)
    pub custom_states: Vec<Yarn>,
}

impl ElementData {
    fn new(name: impl Into<Yarn>) -> Self {
        ElementData {
            name: name.into(),
            attributes: SmallVec::new(),
            id: None,
            classes: SmallVec::new(),
            states: StateFlags::empty(),
            disabled_scope: false,
            custom_states: Vec::new(),
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn recompute_id_class(&mut self) {
        self.id = self.attr(ident::ID).map(Yarn::copy);
        self.classes = self
            .attr(ident::CLASS)
            .map(|c| c.split_ascii_whitespace().map(Yarn::copy).collect())
            .unwrap_or_default();
    }
}

#[derive(Clone, Debug)]
// `Element` dominates the size; boxing it would add an indirection on the common
// path. Its identifiers already use compact `Yarn` storage (ADR-0027).
#[allow(clippy::large_enum_variant)]
pub enum NodeKind {
    Document,
    DocType(String),
    Element(ElementData),
    Text(String),
    Comment(String),
    /// detached tree root created by `create_fragment` / `parse_fragment`
    Fragment,
}

/// Internal estimated extent before a materialized table row, or at group end.
/// It contributes geometry without creating a fake DOM/accessibility record.
#[cfg(feature = "table")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableGap {
    pub before: Option<NodeId>,
    pub height: f64,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub kind: NodeKind,
    pub flags: NodeFlags,
}

impl Node {
    fn new(kind: NodeKind) -> Self {
        Node {
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            kind,
            flags: NodeFlags::empty(),
        }
    }

    pub fn is_element(&self) -> bool {
        matches!(self.kind, NodeKind::Element(_))
    }
    pub fn is_text(&self) -> bool {
        matches!(self.kind, NodeKind::Text(_))
    }
    pub fn as_element(&self) -> Option<&ElementData> {
        match &self.kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn as_element_mut(&mut self) -> Option<&mut ElementData> {
        match &mut self.kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text(t) | NodeKind::Comment(t) => Some(t),
            _ => None,
        }
    }
    pub fn node_type(&self) -> u16 {
        use crate::node_type::*;
        match &self.kind {
            NodeKind::Document => DOCUMENT,
            NodeKind::DocType(_) => DOCUMENT_TYPE,
            NodeKind::Element(_) => ELEMENT,
            NodeKind::Text(_) => TEXT,
            NodeKind::Comment(_) => COMMENT,
            NodeKind::Fragment => DOCUMENT_FRAGMENT,
        }
    }
}

/// The invalidation bits ([`NodeFlags`]) the frame pump consumes.
pub const DIRTY_FLAGS: NodeFlags = NodeFlags::RESTYLE_SELF
    .union(NodeFlags::RESTYLE_SUBTREE)
    .union(NodeFlags::RELAYOUT)
    .union(NodeFlags::REPAINT);

/// The document arena.
pub struct Dom {
    nodes: SlotMap<NodeId, Node>,
    document: NodeId,
    /// every node whose [`DIRTY_FLAGS`] went from empty to non-empty since
    /// the last [`Dom::clear_dirty_in_document`] - see [`Dom::dirty_nodes`]
    dirty: Vec<NodeId>,
    /// composite control host -> the control it stands for (ADR-0134)
    control_targets: crate::NodeMap<NodeId>,
    /// bumped by every change to a child list: what [`SiblingMemo`] is
    /// valid for
    structure: u64,
    /// Content/topology changes other than an atomic same-parent reorder.
    /// CSS-only attributes are validated by the host's computed-style diff.
    layout_inputs: u64,
    /// bumped whenever a `<title>` element enters or leaves the document
    /// ([`Dom::title_epoch`])
    titles: u64,
    /// element positions among siblings, as structural selectors ask for
    /// them - remembered until the structure changes (ADR-0142)
    memo: std::cell::RefCell<SiblingMemo>,
    /// each element's `::before` / `::after` nodes (ADR-0180)
    pseudos: crate::NodeMap<[Option<NodeId>; 2]>,
    /// Detached, inert template fragments; never ordinary document children.
    #[cfg(any(feature = "table", feature = "vtree"))]
    template_contents: crate::NodeMap<NodeId>,
    #[cfg(feature = "table")]
    table_gaps: crate::NodeMap<Vec<TableGap>>,
    #[cfg(feature = "table")]
    table_widths: crate::NodeMap<std::collections::BTreeMap<usize, f32>>,
}

/// Remembered sibling positions (ADR-0142): `:nth-child()` and friends
/// for every element of a long list cost O(1) each once the element before
/// it is known, instead of a walk back over all the earlier siblings.
#[derive(Default)]
struct SiblingMemo {
    /// the [`Dom::structure`] these are for
    structure: u64,
    /// 1-based element index among the parent's element children
    index: crate::NodeMap<u32>,
    /// the same, counting only elements with the same name
    type_index: crate::NodeMap<u32>,
    /// a parent's element children
    count: crate::NodeMap<u32>,
    /// the element children with the same name as this one
    type_count: crate::NodeMap<u32>,
}

impl Default for Dom {
    fn default() -> Self {
        Self::new()
    }
}

impl Dom {
    pub fn new() -> Self {
        let mut nodes = SlotMap::with_key();
        let document = nodes.insert(Node::new(NodeKind::Document));
        nodes[document].flags = NodeFlags::IN_DOCUMENT;
        Dom {
            nodes,
            document,
            dirty: Vec::new(),
            control_targets: crate::NodeMap::default(),
            structure: 0,
            layout_inputs: 0,
            titles: 0,
            memo: Default::default(),
            pseudos: crate::NodeMap::default(),
            #[cfg(any(feature = "table", feature = "vtree"))]
            template_contents: crate::NodeMap::default(),
            #[cfg(feature = "table")]
            table_gaps: crate::NodeMap::default(),
            #[cfg(feature = "table")]
            table_widths: crate::NodeMap::default(),
        }
    }

    pub fn document(&self) -> NodeId {
        self.document
    }

    /// Bumped whenever a `<title>` element enters or leaves the document:
    /// while it stands still, the document's first `<title>` is the one
    /// found before (`html::title_of` walks the tree; a document that asks
    /// for its title every frame keeps the answer and this number).
    pub fn title_epoch(&self) -> u64 {
        self.titles
    }

    /// A conservative revision of box inputs other than sibling order.
    /// Raw mutable node access also advances it. Hosts must still invalidate
    /// cached layout when computed layout styles, resources or behaviors change.
    pub fn layout_inputs_epoch(&self) -> u64 {
        self.layout_inputs
    }

    /// Child-list revision, including permutations which keep layout inputs.
    pub fn structure_epoch(&self) -> u64 {
        self.structure
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    // --- raw access ------------------------------------------------------

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.nodes.get_mut(id)
    }
    #[track_caller]
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }
    #[track_caller]
    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        &mut self.nodes[id]
    }

    pub fn cursor(&self, id: NodeId) -> ElementCursor<'_> {
        ElementCursor { dom: self, id }
    }

    // --- creation ------------------------------------------------------

    pub fn create_element(&mut self, name: &str) -> NodeId {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        let e = ElementData::new(name.to_ascii_lowercase());
        self.nodes.insert(Node::new(NodeKind::Element(e)))
    }
    pub fn create_text(&mut self, text: impl Into<String>) -> NodeId {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.nodes.insert(Node::new(NodeKind::Text(text.into())))
    }
    pub fn create_comment(&mut self, text: impl Into<String>) -> NodeId {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.nodes.insert(Node::new(NodeKind::Comment(text.into())))
    }
    pub fn create_fragment(&mut self) -> NodeId {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.nodes.insert(Node::new(NodeKind::Fragment))
    }

    /// The inert content of a template, outside the document's descendant tree.
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub fn template_content(&self, template: NodeId) -> Option<NodeId> {
        self.template_contents.get(&template).copied()
    }

    /// Internal virtual extents of a row group, in table layout coordinates.
    #[cfg(feature = "table")]
    pub fn table_gaps(&self, group: NodeId) -> &[TableGap] {
        self.table_gaps.get(&group).map_or(&[], Vec::as_slice)
    }

    /// User-resized column tracks, shared by every row group and template.
    #[cfg(feature = "table")]
    pub fn table_column_widths(
        &self,
        table: NodeId,
    ) -> Option<&std::collections::BTreeMap<usize, f32>> {
        self.table_widths.get(&table)
    }

    /// Record a validated manual column width without per-cell inline styles.
    #[cfg(feature = "table")]
    pub fn set_table_column_width(&mut self, table: NodeId, column: usize, width: f32) {
        if self.table_widths.get(&table).and_then(|w| w.get(&column)) == Some(&width) {
            return;
        }
        self.table_widths
            .entry(table)
            .or_default()
            .insert(column, width);
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.mark_relayout(table);
    }

    /// Replace virtual extents. Identical extents leave layout clean.
    #[cfg(feature = "table")]
    pub fn set_table_gaps(&mut self, group: NodeId, gaps: Vec<TableGap>) {
        if self.get(group).is_none() || self.table_gaps(group) == gaps {
            return;
        }
        if gaps.is_empty() {
            self.table_gaps.remove(&group);
        } else {
            self.table_gaps.insert(group, gaps);
        }
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.mark_relayout(group);
    }

    /// Create a template's detached content fragment on first use.
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub fn ensure_template_content(&mut self, template: NodeId) -> Option<NodeId> {
        if !self
            .get(template)?
            .as_element()
            .is_some_and(|e| e.name == ident::TEMPLATE)
        {
            return None;
        }
        if let Some(content) = self.template_content(template) {
            return Some(content);
        }
        let content = self.create_fragment();
        self.template_contents.insert(template, content);
        Some(content)
    }

    /// Clone structure and author attributes without runtime states/listeners.
    /// Inert template fragments are cloned separately and remain inert.
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub fn clone_subtree(&mut self, source: NodeId) -> Option<NodeId> {
        let target = self.clone_shallow(source)?;
        let mut pending = vec![(source, target)];
        while let Some((source, target)) = pending.pop() {
            let children: Vec<_> = self.children(source).collect();
            for child in children {
                if let Some(copy) = self.clone_shallow(child) {
                    self.append_child(target, copy);
                    pending.push((child, copy));
                }
            }
            if let Some(content) = self.template_content(source) {
                let copy = self.create_fragment();
                self.template_contents.insert(target, copy);
                pending.push((content, copy));
            }
        }
        Some(target)
    }
    #[cfg(any(feature = "table", feature = "vtree"))]
    fn clone_shallow(&mut self, source: NodeId) -> Option<NodeId> {
        Some(match self.get(source)?.kind.clone() {
            NodeKind::Element(e) => {
                let n = self.create_element(&e.name);
                for (key, value) in e.attributes {
                    self.set_attribute(n, &key, &value);
                }
                n
            }
            NodeKind::Text(s) => self.create_text(s),
            NodeKind::Comment(s) => self.create_comment(s),
            NodeKind::Fragment => self.create_fragment(),
            _ => return None,
        })
    }

    // --- attributes ---------------------------------------------------

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        self.update_attribute(id, name, Some(value), true);
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        self.update_attribute(id, name, None, true);
    }

    /// Set an attribute, or remove it for `None`. A host that knows a class
    /// or ID edit cannot affect siblings or their parent can pass `false` to
    /// restyle just the edited subtree. The ordinary setters assume sibling
    /// combinators may be present.
    pub fn update_attribute(
        &mut self,
        id: NodeId,
        name: &str,
        value: Option<&str>,
        restyle_siblings: bool,
    ) {
        let name_l = name.to_ascii_lowercase();
        let mut ident = false;
        let mut changed = false;
        if let Some(el) = self.nodes[id].as_element_mut() {
            if let Some(value) = value {
                match el.attributes.iter_mut().find(|(k, _)| *k == name_l) {
                    Some(slot) => {
                        changed = &*slot.1 != value;
                        slot.1 = Yarn::copy(value);
                    }
                    None => {
                        changed = true;
                        el.attributes
                            .push((Yarn::from_string(name_l.clone()), Yarn::copy(value)));
                    }
                }
            } else {
                let count = el.attributes.len();
                el.attributes.retain(|(k, _)| *k != name_l);
                changed = el.attributes.len() != count;
            }
            if name_l == ident::ID || name_l == ident::CLASS {
                el.recompute_id_class();
                ident = true;
            }
        }
        if changed && !matches!(name_l.as_str(), ident::ID | ident::CLASS | ident::STYLE) {
            self.layout_inputs = self.layout_inputs.wrapping_add(1);
        }
        let target = if ident && restyle_siblings {
            self.nodes[id].parent.unwrap_or(id)
        } else {
            id
        };
        self.mark_restyle_subtree(target);
    }

    pub fn get_attribute(&self, id: NodeId, name: &str) -> Option<&str> {
        self.nodes.get(id)?.as_element()?.attr(name)
    }

    /// Whether `id` is disabled (ADR-0118, ADR-0134): its own `disabled`
    /// attribute; or, for a form control or a disabled scope host, a
    /// `disabled` ancestor that is a `<fieldset>` (unless `id` is inside
    /// its first `<legend>`, as HTML says), an `<optgroup>` for options,
    /// or a disabled scope host. What
    /// the engine's controls, focus, Tab order, label activation and
    /// clicks check; `:disabled` agrees.
    pub fn is_disabled(&self, id: NodeId) -> bool {
        let Some(el) = self.nodes.get(id).and_then(|n| n.as_element()) else {
            return false;
        };
        if el.attr(ident::DISABLED).is_some() {
            return true;
        }
        if !self.is_disableable(id) {
            return false;
        }
        let mut child = id;
        while let Some(p) = self.parent(child) {
            if let Some(e) = self.nodes[p].as_element()
                && e.attr(ident::DISABLED).is_some()
                && ((&*e.name == ident::FIELDSET && !self.is_first_legend(child))
                    || (el.name == ident::OPTION && e.name == ident::OPTGROUP)
                    || e.disabled_scope)
            {
                return true;
            }
            child = p;
        }
        false
    }

    /// A form control (`button`, `input`, `select`, `textarea`,
    /// `optgroup`, `option`) or a disabled scope host: what a disabled
    /// ancestor can disable (ADR-0134).
    pub fn is_disableable(&self, id: NodeId) -> bool {
        const CONTROLS: [&str; 6] = [
            ident::BUTTON,
            ident::INPUT,
            ident::SELECT,
            ident::TEXTAREA,
            ident::OPTGROUP,
            ident::OPTION,
        ];
        self.nodes
            .get(id)
            .and_then(|n| n.as_element())
            .is_some_and(|el| el.disabled_scope || CONTROLS.contains(&&*el.name))
    }

    /// Make `id` a disabled scope host, or stop (ADR-0134): with its own
    /// `disabled`, every form control and nested scope host inside it is
    /// disabled too, as inside a `<fieldset disabled>`, without copying
    /// the attribute onto them. Other elements are untouched.
    pub fn set_disabled_scope(&mut self, id: NodeId, on: bool) {
        if let Some(el) = self.nodes.get_mut(id).and_then(|n| n.as_element_mut())
            && el.disabled_scope != on
        {
            el.disabled_scope = on;
            self.mark_restyle_subtree(id);
        }
    }

    /// Whether `id` is a disabled scope host (ADR-0134).
    pub fn is_disabled_scope(&self, id: NodeId) -> bool {
        self.nodes
            .get(id)
            .and_then(|n| n.as_element())
            .is_some_and(|el| el.disabled_scope)
    }

    /// Make `target` the control composite `host` stands for (ADR-0134):
    /// what a `<label for>` naming the host, an access key on it and
    /// focusing it reach. `None` drops the link. `target` must be inside
    /// `host`; whether the link was set.
    pub fn set_control_target(&mut self, host: NodeId, target: Option<NodeId>) -> bool {
        match target {
            None => {
                self.control_targets.remove(&host);
                true
            }
            Some(t) => {
                if self.nodes.get(t).is_none() || !self.ancestors(t).any(|a| a == host) {
                    return false;
                }
                self.control_targets.insert(host, t);
                true
            }
        }
    }

    /// The control `host` stands for (ADR-0134), following a target that
    /// is itself a host (a nested component). `None` without a link, or
    /// once the target has left `host`.
    pub fn control_target(&self, host: NodeId) -> Option<NodeId> {
        if self.control_targets.is_empty() {
            return None;
        }
        let (mut h, mut found) = (host, None);
        // a few levels of nesting at most
        for _ in 0..8 {
            let Some(&t) = self.control_targets.get(&h) else {
                break;
            };
            if self.nodes.get(t).is_none() || !self.ancestors(t).any(|a| a == h) {
                break;
            }
            found = Some(t);
            h = t;
        }
        found
    }

    /// The `<legend>` that `fieldset` shows on its border (ADR-0263): its
    /// first `<legend>` child. `None` when `fieldset` isn't a `<fieldset>`.
    pub fn fieldset_legend(&self, fieldset: NodeId) -> Option<NodeId> {
        let is = |n: NodeId, name: &str| {
            self.nodes
                .get(n)
                .and_then(Node::as_element)
                .is_some_and(|e| &*e.name == name)
        };
        if !is(fieldset, ident::FIELDSET) {
            return None;
        }
        self.children(fieldset).find(|&c| is(c, ident::LEGEND))
    }

    /// `id` is a `<legend>` with no `<legend>` before it among its siblings.
    fn is_first_legend(&self, id: NodeId) -> bool {
        let legend = |n: NodeId| {
            self.nodes[n]
                .as_element()
                .is_some_and(|e| &*e.name == ident::LEGEND)
        };
        if !legend(id) {
            return false;
        }
        let mut prev = self.prev_element_sibling(id);
        while let Some(p) = prev {
            if legend(p) {
                return false;
            }
            prev = self.prev_element_sibling(p);
        }
        true
    }

    // --- states -----------------------------------------------------

    /// Put `id` in `state` or take it out; restyles its subtree when that
    /// changed something.
    pub fn set_state(&mut self, id: NodeId, state: impl Into<State>, on: bool) {
        self.update_state(id, state.into(), on, true);
    }

    /// Update the queryable hover chain even when the stylist has proved
    /// that no selector or native control observes the transition.
    pub fn set_hover(&mut self, id: NodeId, on: bool, restyle: bool) {
        self.update_state(id, State::Known(StateKind::Hover), on, restyle);
    }

    fn update_state(&mut self, id: NodeId, state: State, on: bool, restyle: bool) {
        let mut changed = false;
        if let Some(el) = self.nodes[id].as_element_mut() {
            match state {
                State::Known(k) => {
                    let flag = StateFlags::of(k);
                    if el.states.contains(flag) != on {
                        el.states.set(flag, on);
                        changed = true;
                    }
                }
                State::Custom(name) => {
                    let pos = el.custom_states.iter().position(|s| *s == name);
                    match (pos, on) {
                        (None, true) => {
                            el.custom_states.push(name);
                            changed = true;
                        }
                        (Some(i), false) => {
                            el.custom_states.remove(i);
                            changed = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if changed && restyle {
            self.mark_restyle_subtree(id);
        }
    }

    /// Whether `id` is in `state`.
    pub fn has_state(&self, id: NodeId, state: impl Into<State>) -> bool {
        self.in_state(id, &state.into())
    }

    /// [`Self::has_state`] for a state at hand (a selector's).
    pub fn in_state(&self, id: NodeId, state: &State) -> bool {
        let Some(el) = self.nodes.get(id).and_then(|n| n.as_element()) else {
            return false;
        };
        match state {
            State::Known(k) => el.states.contains(StateFlags::of(*k)),
            State::Custom(name) => el.custom_states.iter().any(|s| s == name),
        }
    }

    // --- tree mutation --------------------------------------------

    /// Append `child` as the last child of `parent`. Detaches `child` first.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        let reorder = self.parent(child) == Some(parent) && !self.is_pseudo(child);
        let inputs = self.layout_inputs;
        self.detach(child);
        self.layout_inputs = if reorder {
            inputs
        } else {
            self.layout_inputs.wrapping_add(1)
        };
        self.structure += 1;
        let old_last = self.nodes[parent].last_child;
        self.nodes[child].parent = Some(parent);
        self.nodes[child].prev_sibling = old_last;
        self.nodes[child].next_sibling = None;
        match old_last {
            Some(last) => {
                self.nodes[last].next_sibling = Some(child);
                // Removing a child preserves increasing order. Check
                // the new edge even when a slot was reused (ADR-0350).
                if crate::node_key(last) >= crate::node_key(child) {
                    self.nodes[parent]
                        .flags
                        .remove(NodeFlags::CHILDREN_IN_KEY_ORDER);
                }
            }
            None => {
                self.nodes[parent].first_child = Some(child);
                self.nodes[parent]
                    .flags
                    .insert(NodeFlags::CHILDREN_IN_KEY_ORDER);
            }
        }
        self.nodes[parent].last_child = Some(child);
        if self.nodes[parent].flags.contains(NodeFlags::IN_DOCUMENT) {
            self.set_in_document(child, true);
        }
        self.mark_restyle_subtree(child);
        self.mark_relayout(parent);
    }

    /// Insert `child` immediately before `reference` (a child of `parent`).
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, reference: Option<NodeId>) {
        let Some(reference) = reference else {
            self.append_child(parent, child);
            return;
        };
        if reference == child {
            return;
        }
        debug_assert_eq!(self.nodes[reference].parent, Some(parent));
        let reorder = self.parent(child) == Some(parent) && !self.is_pseudo(child);
        let inputs = self.layout_inputs;
        self.detach(child);
        self.layout_inputs = if reorder {
            inputs
        } else {
            self.layout_inputs.wrapping_add(1)
        };
        self.structure += 1;
        let prev = self.nodes[reference].prev_sibling;
        // An insertion before a sibling can break either adjacent edge.
        self.nodes[parent]
            .flags
            .remove(NodeFlags::CHILDREN_IN_KEY_ORDER);
        self.nodes[child].parent = Some(parent);
        self.nodes[child].prev_sibling = prev;
        self.nodes[child].next_sibling = Some(reference);
        self.nodes[reference].prev_sibling = Some(child);
        match prev {
            Some(p) => self.nodes[p].next_sibling = Some(child),
            None => self.nodes[parent].first_child = Some(child),
        }
        if self.nodes[parent].flags.contains(NodeFlags::IN_DOCUMENT) {
            self.set_in_document(child, true);
        }
        self.mark_restyle_subtree(child);
        self.mark_relayout(parent);
    }

    /// Unlink `id` from its parent (node and subtree stay allocated).
    pub fn detach(&mut self, id: NodeId) {
        self.unlink(id, false);
    }

    fn unlink(&mut self, id: NodeId, freeing: bool) {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        let (parent, prev, next) = {
            let n = &self.nodes[id];
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        let Some(parent) = parent else { return };
        // a pseudo-element isn't in its owner's child list (ADR-0180)
        if self.nodes[id].flags.contains(NodeFlags::PSEUDO) {
            if let Some(slots) = self.pseudos.get_mut(&parent) {
                for s in slots.iter_mut().filter(|s| **s == Some(id)) {
                    *s = None;
                }
                if *slots == [None, None] {
                    self.pseudos.remove(&parent);
                }
            }
            // the restyle that drops it reports the layout change
            self.nodes[id].parent = None;
            return;
        }
        self.structure += 1;
        match prev {
            Some(p) => self.nodes[p].next_sibling = next,
            None => self.nodes[parent].first_child = next,
        }
        match next {
            Some(nx) => self.nodes[nx].prev_sibling = prev,
            None => self.nodes[parent].last_child = prev,
        }
        let n = &mut self.nodes[id];
        n.parent = None;
        n.prev_sibling = None;
        n.next_sibling = None;
        if !freeing {
            self.set_in_document(id, false);
        }
        self.mark_relayout(parent);
    }

    /// Detach and free `id` and its whole subtree.
    pub fn remove(&mut self, id: NodeId) {
        // No detached subtree will be observed. Account for live titles
        // while freeing the nodes instead of walking them twice.
        self.unlink(id, true);
        let mut stack: SmallVec<[NodeId; 8]> = smallvec::smallvec![id];
        while let Some(n) = stack.pop() {
            if self.nodes[n].flags.contains(NodeFlags::IN_DOCUMENT) && self.is_title(n) {
                self.titles += 1;
            }
            #[cfg(any(feature = "table", feature = "vtree"))]
            if let Some(content) = self.template_contents.remove(&n) {
                stack.push(content);
            }
            #[cfg(feature = "table")]
            self.table_gaps.remove(&n);
            #[cfg(feature = "table")]
            self.table_widths.remove(&n);
            let mut c = self.nodes[n].first_child;
            while let Some(cc) = c {
                stack.push(cc);
                c = self.nodes[cc].next_sibling;
            }
            // and its pseudo-elements (ADR-0180)
            if !self.pseudos.is_empty()
                && let Some(slots) = self.pseudos.remove(&n)
            {
                stack.extend(slots.into_iter().flatten());
            }
            self.nodes.remove(n);
            if !self.control_targets.is_empty() {
                self.control_targets.remove(&n);
            }
        }
    }

    /// Remove all children of `id`, freeing them.
    pub fn clear_children(&mut self, id: NodeId) {
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        let mut c = self.nodes[id].first_child;
        while let Some(cc) = c {
            let next = self.nodes[cc].next_sibling;
            self.remove(cc);
            c = next;
        }
        self.nodes[id].first_child = None;
        self.nodes[id].last_child = None;
        self.structure += 1;
        self.mark_relayout(id);
    }

    // --- traversal ---------------------------------------------------

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id).and_then(|n| n.parent)
    }
    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id).and_then(|n| n.first_child)
    }
    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id).and_then(|n| n.next_sibling)
    }

    /// `owner`'s `which` pseudo-element node, if it has one (ADR-0180).
    pub fn pseudo(&self, owner: NodeId, which: Pseudo) -> Option<NodeId> {
        if self.pseudos.is_empty() {
            return None;
        }
        self.pseudos.get(&owner)?[which as usize]
    }

    /// Whether any element has a pseudo-element node.
    pub fn has_pseudos(&self) -> bool {
        !self.pseudos.is_empty()
    }

    /// `owner`'s `which` pseudo-element node, made now if it has none: an
    /// element named `::before` / `::after` whose parent is `owner`, so its
    /// style inherits and the ancestor walks go through `owner`, but which
    /// isn't one of `owner`'s children, so a selector, a script or the
    /// markup never meets it (ADR-0180). Its text is
    /// [`Self::set_pseudo_text`]'s.
    pub fn ensure_pseudo(&mut self, owner: NodeId, which: Pseudo) -> NodeId {
        if let Some(n) = self.pseudo(owner, which) {
            return n;
        }
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        let name = match which {
            Pseudo::Before => "::before",
            Pseudo::After => "::after",
        };
        let n = self
            .nodes
            .insert(Node::new(NodeKind::Element(ElementData::new(
                name.to_string(),
            ))));
        let flags = self.nodes[owner].flags & NodeFlags::IN_DOCUMENT;
        let node = &mut self.nodes[n];
        node.parent = Some(owner);
        node.flags = NodeFlags::PSEUDO | flags;
        self.pseudos.entry(owner).or_insert([None, None])[which as usize] = Some(n);
        n
    }

    /// Free `owner`'s `which` pseudo-element node, if it has one.
    pub fn remove_pseudo(&mut self, owner: NodeId, which: Pseudo) {
        if let Some(n) = self.pseudo(owner, which) {
            self.remove(n);
        }
    }

    /// Make `text` the whole content of the pseudo-element node `pseudo`:
    /// one text child, overwritten in place. `false` when it already was.
    pub fn set_pseudo_text(&mut self, pseudo: NodeId, text: &str) -> bool {
        if let Some(c) = self.nodes[pseudo].first_child
            && let NodeKind::Text(t) = &mut self.nodes[c].kind
        {
            if t == text {
                return false;
            }
            self.layout_inputs = self.layout_inputs.wrapping_add(1);
            *t = text.to_string();
            return true;
        }
        let t = self
            .nodes
            .insert(Node::new(NodeKind::Text(text.to_string())));
        self.layout_inputs = self.layout_inputs.wrapping_add(1);
        self.nodes[t].parent = Some(pseudo);
        self.nodes[t].flags = self.nodes[pseudo].flags & NodeFlags::IN_DOCUMENT;
        self.nodes[pseudo].first_child = Some(t);
        self.nodes[pseudo].last_child = Some(t);
        true
    }

    /// `id` is a `::before` / `::after` node (ADR-0180).
    pub fn is_pseudo(&self, id: NodeId) -> bool {
        self.nodes
            .get(id)
            .is_some_and(|n| n.flags.contains(NodeFlags::PSEUDO))
    }

    /// The children a box tree has (ADR-0180): `::before`, the children,
    /// `::after`. A closed `<details>` has its summary only (ADR-0264).
    pub fn box_children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let [before, after] = if self.pseudos.is_empty() {
            [None, None]
        } else {
            self.pseudos.get(&id).copied().unwrap_or([None, None])
        };
        before
            .into_iter()
            .chain(self.shown_children(id))
            .chain(after)
    }

    /// The children of `id` that are shown: all of them, but a closed
    /// `<details>`' summary only (ADR-0264). What boxes and the
    /// accessibility tree are made of.
    pub fn shown_children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let shown = self.closed_details_shows(id);
        self.children(id)
            .filter(move |&c| shown.is_none_or(|s| s == Some(c)))
            .filter(move |&c| {
                #[cfg(feature = "tree")]
                {
                    self.tree_child_shown(id, c)
                }
                #[cfg(not(feature = "tree"))]
                {
                    let _ = c;
                    true
                }
            })
    }

    /// [`Self::box_children`] last->first.
    pub fn box_children_rev(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let [before, after] = if self.pseudos.is_empty() {
            [None, None]
        } else {
            self.pseudos.get(&id).copied().unwrap_or([None, None])
        };
        let shown = self.closed_details_shows(id);
        let children = self
            .children_rev(id)
            .filter(move |&c| shown.is_none_or(|s| s == Some(c)))
            .filter(move |&c| {
                #[cfg(feature = "tree")]
                {
                    self.tree_child_shown(id, c)
                }
                #[cfg(not(feature = "tree"))]
                {
                    let _ = c;
                    true
                }
            });
        after.into_iter().chain(children).chain(before)
    }

    /// The summary of a `<details>` (ADR-0264): its first `<summary>`
    /// child. `None` when `details` isn't a `<details>` or has none.
    pub fn details_summary(&self, details: NodeId) -> Option<NodeId> {
        let is = |n: NodeId, name: &str| {
            self.nodes
                .get(n)
                .and_then(Node::as_element)
                .is_some_and(|e| &*e.name == name)
        };
        if !is(details, ident::DETAILS) {
            return None;
        }
        self.children(details).find(|&c| is(c, ident::SUMMARY))
    }

    /// `Some(the child it shows)` for a closed `<details>`: its summary,
    /// or nothing (`Some(None)`); `None` for any other node.
    fn closed_details_shows(&self, id: NodeId) -> Option<Option<NodeId>> {
        let el = self.nodes.get(id)?.as_element()?;
        if &*el.name != ident::DETAILS || el.attr(ident::OPEN).is_some() {
            return None;
        }
        Some(self.details_summary(id))
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        ChildIter {
            dom: self,
            next: self.nodes.get(id).and_then(|n| n.first_child),
        }
    }

    /// Children last->first, without allocating (paint / hit-test order).
    pub fn children_rev(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        RevChildIter {
            dom: self,
            next: self.nodes.get(id).and_then(|n| n.last_child),
        }
    }

    pub fn child_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.children(id)
            .filter(move |c| self.nodes[*c].is_element())
    }

    /// Order two nodes of the same tree by document (pre-order) position -
    /// an ancestor sorts before its descendants. O(depth + siblings between
    /// the two branches); meant for sorting a handful of nodes, not for
    /// hot loops. Nodes in different trees compare `Equal`.
    pub fn cmp_document_order(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if a == b {
            return Ordering::Equal;
        }
        let path = |n: NodeId| {
            let mut p: smallvec::SmallVec<[NodeId; 8]> =
                std::iter::once(n).chain(self.ancestors(n)).collect();
            p.reverse();
            p
        };
        let (pa, pb) = (path(a), path(b));
        if pa[0] != pb[0] {
            return Ordering::Equal;
        }
        let common = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
        match (pa.get(common), pb.get(common)) {
            (None, _) => Ordering::Less,    // `a` is an ancestor of `b`
            (_, None) => Ordering::Greater, // `b` is an ancestor of `a`
            (Some(&ca), Some(&cb)) => {
                // siblings under the common ancestor: is `cb` after `ca`?
                let mut c = self.nodes[ca].next_sibling;
                while let Some(x) = c {
                    if x == cb {
                        return Ordering::Less;
                    }
                    c = self.nodes[x].next_sibling;
                }
                Ordering::Greater
            }
        }
    }

    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        AncestorIter {
            dom: self,
            next: self.nodes[id].parent,
        }
    }

    /// Depth-first pre-order over the subtree rooted at `id` (excluding `id`),
    /// as a **lazy, stackless, non-allocating** iterator. Prefer this over
    /// [`descendants`](Self::descendants) - the `Vec` form only exists for
    /// callers that mutate the tree while iterating.
    pub fn descendants_iter(&self, id: NodeId) -> DescendantIter<'_> {
        DescendantIter {
            dom: self,
            root: id,
            next: self.nodes[id].first_child,
        }
    }

    /// First element with exactly this `id` attribute, in document order - the
    /// `getElementById` primitive (case-sensitive string match, **not** a
    /// selector). O(n) scan; there is no id index yet.
    pub fn element_by_id(&self, id: &str) -> Option<NodeId> {
        self.descendants_iter(self.document).find(|&n| {
            self.nodes
                .get(n)
                .and_then(Node::as_element)
                .and_then(|e| e.id.as_deref())
                == Some(id)
        })
    }

    /// Depth-first pre-order over the subtree rooted at `id` (excluding `id`),
    /// materialised. Use when the tree is mutated during the walk.
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        self.descendants_iter(id).collect()
    }

    pub fn prev_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let mut p = self.nodes[id].prev_sibling;
        while let Some(pp) = p {
            if self.nodes[pp].is_element() {
                return Some(pp);
            }
            p = self.nodes[pp].prev_sibling;
        }
        None
    }

    /// 1-based index of `id` among its element siblings.
    /// The memo, emptied first if the structure changed since it was
    /// filled.
    fn memo(&self) -> std::cell::RefMut<'_, SiblingMemo> {
        let mut m = self.memo.borrow_mut();
        if m.structure != self.structure {
            *m = SiblingMemo {
                structure: self.structure,
                ..SiblingMemo::default()
            };
        }
        m
    }

    /// `id`'s 1-based position among its parent's element children. Walks
    /// back only to the nearest sibling already known (ADR-0142).
    pub fn element_index(&self, id: NodeId) -> u32 {
        self.index_walk(id, false)
    }

    /// As [`element_index`](Self::element_index), counting only the
    /// elements named like `id`.
    pub fn element_type_index(&self, id: NodeId) -> u32 {
        self.index_walk(id, true)
    }

    fn index_walk(&self, id: NodeId, same_type: bool) -> u32 {
        let name = |n: NodeId| self.nodes[n].as_element().map(|e| &e.name);
        let mine = name(id);
        let counts = |n: NodeId| match (same_type, name(n)) {
            (false, Some(_)) => true,
            (true, Some(nm)) => Some(nm) == mine,
            _ => false,
        };
        // a short list: walking it is cheaper than the memo
        {
            let mut i = 0u32;
            let mut steps = 0;
            let mut p = Some(id);
            while let Some(n) = p {
                if counts(n) {
                    i += 1;
                }
                steps += 1;
                if steps > 16 {
                    break;
                }
                p = self.nodes[n].prev_sibling;
            }
            if p.is_none() {
                return i;
            }
        }
        let mut memo = self.memo();
        let get = |m: &SiblingMemo, n: NodeId| {
            if same_type {
                m.type_index.get(&n).copied()
            } else {
                m.index.get(&n).copied()
            }
        };
        if let Some(i) = get(&memo, id) {
            return i;
        }
        // back to the nearest counted sibling already known, or the start
        let mut path: smallvec::SmallVec<[NodeId; 8]> = smallvec::SmallVec::new();
        let mut base = 0;
        let mut p = Some(id);
        while let Some(n) = p {
            if counts(n) {
                if let Some(i) = get(&memo, n) {
                    base = i;
                    break;
                }
                path.push(n);
            }
            p = self.nodes[n].prev_sibling;
        }
        for &n in path.iter().rev() {
            base += 1;
            if same_type {
                memo.type_index.insert(n, base);
            } else {
                memo.index.insert(n, base);
            }
        }
        base
    }

    pub fn element_sibling_count(&self, id: NodeId) -> u32 {
        let Some(p) = self.nodes[id].parent else {
            return 1;
        };
        let mut memo = self.memo();
        if let Some(&c) = memo.count.get(&p) {
            return c;
        }
        let c = self.child_elements(p).count() as u32;
        memo.count.insert(p, c);
        c
    }

    /// How many of `id`'s parent's element children are named like it.
    pub fn same_type_count(&self, id: NodeId) -> u32 {
        let (Some(p), Some(el)) = (self.nodes[id].parent, self.nodes[id].as_element()) else {
            return 1;
        };
        let mut memo = self.memo();
        if let Some(&c) = memo.type_count.get(&id) {
            return c;
        }
        let same: smallvec::SmallVec<[NodeId; 16]> = self
            .child_elements(p)
            .filter(|&c| {
                self.nodes[c]
                    .as_element()
                    .is_some_and(|e| e.name == el.name)
            })
            .collect();
        let c = same.len() as u32;
        for n in same {
            memo.type_count.insert(n, c);
        }
        c
    }

    // --- text content ----------------------------------------------

    pub fn text_content(&self, id: NodeId) -> String {
        let mut s = String::new();
        self.collect_text(id, &mut s);
        s
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        let Some(node) = self.nodes.get(id) else {
            return;
        };
        match &node.kind {
            NodeKind::Text(t) => out.push_str(t),
            NodeKind::Element(_) | NodeKind::Document | NodeKind::Fragment => {
                for c in self.children(id) {
                    self.collect_text(c, out);
                }
            }
            _ => {}
        }
    }

    /// Serialize `id`'s **children** back to HTML (`element.innerHTML`). Round
    /// trips through [`html::parse_fragment`](crate::html::parse_fragment): void
    /// elements self-close, `<script>` / `<style>` text is verbatim, other text
    /// and attribute values are entity-escaped. Attribute order is the parsed
    /// order. Stale key -> `""`.
    pub fn inner_html(&self, id: NodeId) -> String {
        let mut s = String::new();
        #[cfg(any(feature = "table", feature = "vtree"))]
        let id = self.template_content(id).unwrap_or(id);
        if self.nodes.get(id).is_some() {
            for c in self.children(id) {
                self.serialize_node(c, &mut s);
            }
        }
        s
    }

    /// Serialize `id` itself and its subtree (`element.outerHTML`).
    pub fn outer_html(&self, id: NodeId) -> String {
        let mut s = String::new();
        if self.nodes.get(id).is_some() {
            self.serialize_node(id, &mut s);
        }
        s
    }

    fn serialize_node(&self, id: NodeId, out: &mut String) {
        let Some(node) = self.nodes.get(id) else {
            return;
        };
        match &node.kind {
            NodeKind::Text(t) => escape_text(t, out),
            NodeKind::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            NodeKind::DocType(d) => {
                out.push_str("<!DOCTYPE ");
                out.push_str(d);
                out.push('>');
            }
            NodeKind::Element(el) => {
                out.push('<');
                out.push_str(&el.name);
                for (k, v) in &el.attributes {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    escape_attr(v, out);
                    out.push('"');
                }
                out.push('>');
                if crate::html::is_void(&el.name) {
                    return;
                }
                if crate::html::is_raw_text(&el.name) {
                    for c in self.children(id) {
                        if let NodeKind::Text(t) = &self.nodes[c].kind {
                            out.push_str(t);
                        }
                    }
                } else {
                    #[cfg(any(feature = "table", feature = "vtree"))]
                    let id = self.template_content(id).unwrap_or(id);
                    for c in self.children(id) {
                        self.serialize_node(c, out);
                    }
                }
                out.push_str("</");
                out.push_str(&el.name);
                out.push('>');
            }
            NodeKind::Document | NodeKind::Fragment => {
                for c in self.children(id) {
                    self.serialize_node(c, out);
                }
            }
        }
    }

    // --- invalidation --------------------------------------------

    /// Mark `id`'s subtree for restyle. Does **not** force relayout/repaint -
    /// the engine diffs the recomputed styles and decides whether geometry
    /// moved (see `ComputedStyle::diff_kind`). Structural mutations call
    /// [`mark_relayout`](Self::mark_relayout) separately.
    pub fn mark_restyle_subtree(&mut self, id: NodeId) {
        self.set_dirty(id, NodeFlags::RESTYLE_SUBTREE);
    }
    pub fn mark_relayout(&mut self, id: NodeId) {
        let mut cur = Some(id);
        while let Some(c) = cur {
            let Some(n) = self.nodes.get(c) else {
                break;
            };
            if n.flags.contains(NodeFlags::RELAYOUT) {
                break;
            }
            cur = n.parent;
            self.set_dirty(c, NodeFlags::RELAYOUT | NodeFlags::REPAINT);
        }
    }
    pub fn mark_repaint(&mut self, id: NodeId) {
        self.set_dirty(id, NodeFlags::REPAINT);
    }

    /// The one place dirty bits are set, so [`Self::dirty_nodes`] stays
    /// complete: a node is recorded when it goes from clean to dirty.
    fn set_dirty(&mut self, id: NodeId, flags: NodeFlags) {
        if let Some(n) = self.nodes.get_mut(id) {
            if !n.flags.intersects(DIRTY_FLAGS) {
                self.dirty.push(id);
            }
            n.flags |= flags;
        }
    }

    /// Every node that became dirty (any of [`DIRTY_FLAGS`]) since the last
    /// [`Self::clear_dirty_in_document`], in the order it did, each once.
    /// May include nodes freed since, detached ones, or ones whose bits were
    /// cleared individually ([`Self::clear_flags`]) - callers check the
    /// node's current flags. A superset of the dirty nodes, never missing
    /// one: the frame pump reads this instead of walking the whole tree.
    pub fn dirty_nodes(&self) -> &[NodeId] {
        &self.dirty
    }

    /// Clear [`DIRTY_FLAGS`] on every recorded node that is in the
    /// document, and forget them. Dirty nodes outside it (a detached
    /// subtree, a fragment) keep their bits and stay recorded, so they're
    /// seen once attached; freed ones are dropped.
    pub fn clear_dirty_in_document(&mut self) {
        let nodes = &mut self.nodes;
        self.dirty.retain(|&id| {
            let Some(n) = nodes.get_mut(id) else {
                return false;
            };
            if n.flags.contains(NodeFlags::IN_DOCUMENT) {
                n.flags.remove(DIRTY_FLAGS);
                return false;
            }
            n.flags.intersects(DIRTY_FLAGS)
        });
    }

    /// Clear the given flags on a node.
    pub fn clear_flags(&mut self, id: NodeId, flags: NodeFlags) {
        if let Some(n) = self.nodes.get_mut(id) {
            n.flags.remove(flags);
        }
    }

    fn next_descendant(&self, root: NodeId, cur: NodeId) -> Option<NodeId> {
        // pre-order successor: first child, else next sibling, else climb to an
        // ancestor's next sibling - but never step onto or past `root`.
        if let Some(c) = self.nodes[cur].first_child {
            Some(c)
        } else {
            let mut n = cur;
            loop {
                if n == root {
                    break None;
                }
                if let Some(s) = self.nodes[n].next_sibling {
                    break Some(s);
                }
                match self.nodes[n].parent {
                    Some(p) if p != root => n = p,
                    _ => break None,
                }
            }
        }
    }

    // Child links are stable during this walk. Parsed fragments and new
    // leaves often have no membership change at all.
    fn set_in_document(&mut self, root: NodeId, attached: bool) {
        if self.nodes[root].flags.contains(NodeFlags::IN_DOCUMENT) == attached {
            return;
        }
        let mut next = Some(root);
        while let Some(id) = next {
            self.nodes[id].flags.set(NodeFlags::IN_DOCUMENT, attached);
            if self.is_title(id) {
                self.titles += 1;
            }
            next = self.next_descendant(root, id);
        }
    }

    fn is_title(&self, n: NodeId) -> bool {
        self.nodes[n]
            .as_element()
            .is_some_and(|e| e.name == ident::TITLE)
    }
}

// --- HTML serialization helpers -----------------------------------

fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

// --- iterators ------------------------------------------------------

struct ChildIter<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}
impl<'a> Iterator for ChildIter<'a> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.dom.nodes[cur].next_sibling;
        Some(cur)
    }
}

struct RevChildIter<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}
impl<'a> Iterator for RevChildIter<'a> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.dom.nodes[cur].prev_sibling;
        Some(cur)
    }
}

struct AncestorIter<'a> {
    dom: &'a Dom,
    next: Option<NodeId>,
}
impl<'a> Iterator for AncestorIter<'a> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.dom.nodes[cur].parent;
        Some(cur)
    }
}

/// Lazy depth-first pre-order walk of a subtree (see [`Dom::descendants_iter`]).
pub struct DescendantIter<'a> {
    dom: &'a Dom,
    root: NodeId,
    next: Option<NodeId>,
}
impl<'a> Iterator for DescendantIter<'a> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        let cur = self.next?;
        self.next = self.dom.next_descendant(self.root, cur);
        Some(cur)
    }
}

// --- selector adapter --------------------------------------------------

/// Read-only `Copy` handle to an element used for selector matching and public
/// DOM read APIs.
#[derive(Clone, Copy)]
pub struct ElementCursor<'a> {
    pub dom: &'a Dom,
    pub id: NodeId,
}

impl<'a> ElementCursor<'a> {
    pub fn id(self) -> NodeId {
        self.id
    }
    pub fn node(self) -> &'a Node {
        &self.dom.nodes[self.id]
    }
    pub fn element(self) -> Option<&'a ElementData> {
        self.dom.nodes[self.id].as_element()
    }
    fn nearest_element(self) -> Option<NodeId> {
        let mut cur = Some(self.id);
        while let Some(c) = cur {
            if self.dom.nodes[c].is_element() {
                return Some(c);
            }
            cur = self.dom.nodes[c].parent;
        }
        None
    }
}

impl<'a> rwg_css::ElementRef for ElementCursor<'a> {
    fn parent(self) -> Option<Self> {
        let mut p = self.dom.nodes[self.id].parent;
        while let Some(pp) = p {
            if self.dom.nodes[pp].is_element() {
                return Some(ElementCursor {
                    dom: self.dom,
                    id: pp,
                });
            }
            p = self.dom.nodes[pp].parent;
        }
        None
    }
    fn prev_sibling_element(self) -> Option<Self> {
        self.dom
            .prev_element_sibling(self.id)
            .map(|id| ElementCursor { dom: self.dom, id })
    }
    fn has_local_name(self, name: &str) -> bool {
        self.element()
            .is_some_and(|e| e.name.eq_ignore_ascii_case(name))
    }
    fn has_id(self, id: &str) -> bool {
        self.element().and_then(|e| e.id.as_deref()) == Some(id)
    }
    fn has_class(self, class: &str) -> bool {
        self.element()
            .is_some_and(|e| e.classes.iter().any(|c| c == class))
    }
    fn index_keys(self, f: &mut dyn FnMut(rwg_css::selector::IndexKey<'_>)) -> bool {
        use rwg_css::selector::IndexKey;
        let Some(e) = self.element() else {
            return false;
        };
        f(IndexKey::Tag(&e.name));
        if let Some(id) = e.id.as_deref() {
            f(IndexKey::Id(id));
        }
        for c in &e.classes {
            f(IndexKey::Class(c));
        }
        true
    }
    fn attr(self, name: &str) -> Option<String> {
        self.element()
            .and_then(|e| e.attr(name))
            .map(str::to_string)
    }
    fn has_attr(self, name: &str) -> bool {
        self.element().is_some_and(|e| e.attr(name).is_some())
    }
    fn attr_matches(self, name: &str, f: &mut dyn FnMut(&str) -> bool) -> bool {
        self.element().and_then(|e| e.attr(name)).is_some_and(f)
    }
    fn is_root(self) -> bool {
        match self.dom.nodes[self.id].parent {
            None => false,
            Some(p) => matches!(self.dom.nodes[p].kind, NodeKind::Document),
        }
    }
    fn is_empty_element(self) -> bool {
        self.dom
            .children(self.id)
            .all(|c| match &self.dom.nodes[c].kind {
                NodeKind::Text(t) => t.trim().is_empty(),
                NodeKind::Comment(_) => true,
                _ => false,
            })
    }
    fn nth_child_index(self) -> u32 {
        self.dom.element_index(self.id)
    }
    fn nth_of_type_index(self) -> u32 {
        if self.element().is_none() {
            return 1;
        }
        self.dom.element_type_index(self.id)
    }
    fn sibling_element_count(self) -> u32 {
        self.dom.element_sibling_count(self.id)
    }
    fn same_type_sibling_count(self) -> u32 {
        if self.element().is_none() {
            return 1;
        }
        self.dom.same_type_count(self.id)
    }
    fn has_state(self, state: &State) -> bool {
        let _ = self.nearest_element();
        self.dom.in_state(self.id, state)
    }
    fn is_disabled_scope(self) -> bool {
        self.dom.is_disabled_scope(self.id)
    }
}

#[cfg(test)]
mod tests;
