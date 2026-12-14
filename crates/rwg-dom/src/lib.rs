//! `rwg-dom` - the document tree.
//!
//! * arena storage ([`slotmap`]) keyed by [`NodeId`] - no `Rc` cycles, cheap
//!   `Copy` ids for the layout / paint / script layers, ABI-friendly (ADR-0008).
//! * identifiers (tag / id / class / attr names) are [`byteyarn::Yarn`] - inline
//!   for the <= 15-byte common case, no heap (ADR-0027); this is what makes
//!   sibling style sharing's whole-`attributes` compare cheap (ADR-0029).
//! * a permissive HTML parser ([`html`]) - not full HTML5, but tolerant.
//! * a [`rwg_css::ElementRef`] adapter so the selector engine can walk the tree.
//!
//! Mutation goes through `&mut Dom` methods that set invalidation
//! [`NodeFlags`]; the engine's frame pump consumes them (staged invalidation,
//! ADR-0025). Traversal helpers are stackless and allocation-free.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

#[cfg(all(test, feature = "table"))]
mod table_tests;

mod control_kind;
#[cfg(feature = "tree")]
mod native_tree;
mod select;
mod tree;

pub use control_kind::{ButtonKind, InputKind};
#[cfg(feature = "table")]
pub use tree::TableGap;

pub mod html;

pub mod matching;

pub use tree::{
    AttrName, DIRTY_FLAGS, Dom, ElementCursor, ElementData, Node, NodeFlags, NodeId, NodeKind,
    Pseudo, StateFlags,
};

/// A hash map keyed by [`NodeId`] - the engine's per-node side tables
/// (computed styles, layout boxes, hit bounds, scroll offsets, ...).
///
/// FxHash, not std's SipHash: a `NodeId` is a slotmap index + version that
/// document content can't choose, so SipHash's collision resistance buys
/// nothing here, and its cost dominated these lookups (ADR-0070). Keep
/// maps keyed by document-supplied data (URLs, names) on std's hasher.
/// Build one with `NodeMap::default()` /
/// `NodeMap::with_capacity_and_hasher(n, Default::default())`.
pub type NodeMap<V> = std::collections::HashMap<NodeId, V, rustc_hash::FxBuildHasher>;
/// A hash set of [`NodeId`]s - see [`NodeMap`].
pub type NodeSet = std::collections::HashSet<NodeId, rustc_hash::FxBuildHasher>;

pub use html::is_known_html_element;
pub use matching::{
    SelectorError, compile as compile_selectors, query_all_in, try_compile as try_compile_selectors,
};

/// Stable opaque `u64` for a [`NodeId`] - for FFI, script handles, and the
/// paint layer's per-node display-list spans. Round-trips via
/// [`node_from_key`].
pub fn node_key(id: NodeId) -> u64 {
    use slotmap::Key;
    id.data().as_ffi()
}

/// Inverse of [`node_key`]. A value that never came from `node_key` yields an
/// id that simply won't resolve in any `Dom`.
pub fn node_from_key(v: u64) -> NodeId {
    NodeId::from(slotmap::KeyData::from_ffi(v))
}

/// Reserved [`node_key`] value for the **window** - the root of the event
/// propagation path, one level above the document node (ADR-0034). A real
/// `node_key` always has a non-zero version in its high 32 bits, so this
/// low-only sentinel can never collide with a live node.
pub const WINDOW_KEY: u64 = 0xFFFF_FFFF;

/// Whether `key` is the [`WINDOW_KEY`] sentinel rather than a real node.
pub fn is_window_key(key: u64) -> bool {
    key == WINDOW_KEY
}

#[cfg(test)]
mod key_tests {
    use super::*;

    #[test]
    fn node_key_round_trips() {
        let mut d = Dom::new();
        let e = d.create_element("div");
        let k = node_key(e);
        assert_ne!(k, 0);
        assert_eq!(node_from_key(k), e);
        assert!(d.get(node_from_key(0xdead_beef_dead_beef)).is_none());
    }
}

/// Node type constants matching the DOM `Node.nodeType` values.
pub mod node_type {
    pub const ELEMENT: u16 = 1;
    pub const TEXT: u16 = 3;
    pub const CDATA_SECTION: u16 = 4;
    pub const PROCESSING_INSTRUCTION: u16 = 7;
    pub const COMMENT: u16 = 8;
    pub const DOCUMENT: u16 = 9;
    pub const DOCUMENT_TYPE: u16 = 10;
    pub const DOCUMENT_FRAGMENT: u16 = 11;
}

/// Element states (ADR-0191): what [`Dom::set_state`] / [`Dom::has_state`]
/// toggle and a `:name` pseudo-class tests. The engine's own are
/// [`StateKind`]s, stored as [`StateFlags`] bits; a custom one lives in
/// [`ElementData::custom_states`].
pub use rwg_css::state::{State, StateKind};
