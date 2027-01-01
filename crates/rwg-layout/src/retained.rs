//! Prepared layout retained between viewport changes, sparse label edits
//! and proven sibling permutations. Other DOM, resource and style changes invalidate
//! it. Complex independent sublayouts still use the ordinary builder.

use super::*;
use rwg_css::ident;
use std::rc::Rc;

pub(crate) type Lines = NodeMap<(u32, u32, u32, Rc<inline::InlineLayout>)>;

/// Capture and validate exactly the same containing blocks. The ordinary
/// DOM walk skips generated boxes, including transformed switch knobs.
pub(crate) fn page_elements<'a>(
    dom: &'a Dom,
    root: DomId,
    map: &'a NodeMap<taffy::NodeId>,
) -> impl Iterator<Item = DomId> + 'a {
    let pseudos = dom
        .has_pseudos()
        .then_some(map)
        .into_iter()
        .flat_map(|m| m.keys().copied())
        .filter(|&id| dom.is_pseudo(id));
    std::iter::once(root)
        .chain(dom.descendants_iter(root))
        .chain(pseudos)
        .filter(|&id| dom.node(id).is_element())
}

/// Prepared page layout for repeated viewport solves and sibling permutations.
/// Call [`Self::note_reorder`] for atomic same-parent moves, and [`Self::clear`]
/// after other DOM changes, intrinsic resources or layout-affecting styles.
/// A batch of plain text updates can instead use [`Self::note_text`].
/// Text backends must opt in with [`TextMeasure::layout_cache_key`]. This is
/// geometry-only state; display lists and interaction remain engine-owned.
#[derive(Default)]
pub struct LayoutCache {
    pub(crate) prepared: Option<Box<Prepared>>,
    #[cfg(feature = "table")]
    pub(crate) cells: Option<Box<table::CellText>>,
    pub(crate) valid: bool,
    pub(crate) last_viewport: Option<Size>,
    pub(crate) reorders: rwg_dom::NodeSet,
    pub(crate) labels: Vec<DomId>,
    first_edit: u64,
}

impl LayoutCache {
    /// Whether this page already owns a prepared arena. The revision,
    /// viewport and text backend still have to match before reuse.
    pub fn has_prepared(&self) -> bool {
        self.prepared.is_some()
    }

    pub(crate) fn wants_cache(&self, viewport: Size) -> bool {
        self.prepared.is_some()
            || !self.reorders.is_empty()
            || !self.labels.is_empty()
            || self.last_viewport.is_some_and(|old| old != viewport)
    }
    /// Discard page identity as well as prepared data on document replacement.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Drop expired geometry without losing edits queued before this pump.
    /// They may still prepare a fresh page for the following frame.
    pub fn release_prepared(&mut self) {
        self.prepared = None;
        self.valid = false;
    }

    pub fn clear(&mut self) {
        self.release_prepared();
        self.reorders.clear();
        self.labels.clear();
    }
    /// Mark inputs stale without freeing the arena in an input handler. The
    /// next layout rebuilds it. Even an attribute with unchanged CSS can feed
    /// intrinsic sizing directly, such as input size or image width.
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// Stage a same-parent move of existing nodes. Other input changes must
    /// still invalidate the cache; the DOM input revision is checked as well.
    pub fn note_reorder(&mut self, parent: DomId) {
        self.reorders.insert(parent);
    }

    /// Record one in-place text write that preserves whitespace emptiness.
    /// Each get_mut advances the DOM revision once, even for repeated writes
    /// to the same label. Any missing edit breaks the proof in is_text_edit.
    pub fn note_text(&mut self, dom: &Dom, parent: DomId, before: u64) {
        if self.last_viewport.is_none() || (self.prepared.is_none() && dom.len() < 64) {
            return;
        }
        // Dense replacements use the ordinary builder. Bound scratch storage
        // even if a script writes thousands of times before the next layout.
        if self.labels.len() >= (dom.len() / 16).clamp(1, 512) {
            return;
        }
        if self.labels.is_empty() {
            self.first_edit = before;
        }
        self.labels.push(parent);
    }

    /// A sparse batch with no intervening structural or intrinsic changes.
    pub fn is_text_edit(&self, dom: &Dom) -> bool {
        !self.labels.is_empty()
            && self.reorders.is_empty()
            && self.first_edit.wrapping_add(self.labels.len() as u64) == dom.layout_inputs_epoch()
            && self
                .prepared
                .as_ref()
                .is_none_or(|p| self.valid && p.inputs_epoch == self.first_edit)
    }

    /// Drop requests that an independent/fallback layout did not consume.
    pub fn finish_layout(&mut self) {
        if !self.reorders.is_empty() || !self.labels.is_empty() {
            self.clear();
        }
    }

    /// A first reorder may build and retain a tree; subsequent ones can patch
    /// its child lists. Mixed text/topology/intrinsic changes use a fresh path.
    pub fn is_reorder(&self, dom: &Dom) -> bool {
        !self.reorders.is_empty()
            && self
                .prepared
                .as_ref()
                .is_none_or(|p| self.valid && p.inputs_epoch == dom.layout_inputs_epoch())
    }
    /// Whether a prepared tree is available for a changed viewport.
    pub fn is_resize(&self, viewport: Size) -> bool {
        self.valid
            && self
                .prepared
                .as_ref()
                .is_some_and(|p| p.viewport != viewport)
    }
}

/// Keep owned and shared lines in separate maps: a shared slot then costs one
/// pointer instead of reserving room for an entire InlineLayout enum variant.
/// Cold output still stores lines by value without an allocation per line.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inlines {
    owned: NodeMap<inline::InlineLayout>,
    shared: NodeMap<Rc<inline::InlineLayout>>,
}

impl Inlines {
    pub fn reserve_owned(&mut self, count: usize) {
        self.owned.reserve(count);
    }

    pub fn reserve_shared(&mut self, count: usize) {
        self.shared.reserve(count);
    }

    pub fn get(&self, id: &DomId) -> Option<&inline::InlineLayout> {
        if self.shared.is_empty() {
            self.owned.get(id)
        } else {
            self.shared
                .get(id)
                .map(Rc::as_ref)
                .or_else(|| self.owned.get(id))
        }
    }

    pub fn insert_owned(&mut self, id: DomId, lines: inline::InlineLayout) {
        if !self.shared.is_empty() {
            self.shared.remove(&id);
        }
        self.owned.insert(id, lines);
    }

    pub fn insert_shared(&mut self, id: DomId, lines: Rc<inline::InlineLayout>) {
        if !self.owned.is_empty() {
            self.owned.remove(&id);
        }
        self.shared.insert(id, lines);
    }

    pub fn extend(&mut self, other: Self) {
        if self.shared.is_empty() && other.shared.is_empty() {
            self.owned.extend(other.owned);
        } else if self.owned.is_empty() && other.owned.is_empty() {
            self.shared.extend(other.shared);
        } else {
            for (id, lines) in other.owned {
                self.insert_owned(id, lines);
            }
            for (id, lines) in other.shared {
                self.insert_shared(id, lines);
            }
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &DomId> {
        self.owned.keys().chain(self.shared.keys())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&DomId, &inline::InlineLayout)> {
        self.owned
            .iter()
            .chain(self.shared.iter().map(|(id, lines)| (id, lines.as_ref())))
    }

    pub fn remove(&mut self, id: &DomId) {
        self.owned.remove(id);
        if !self.shared.is_empty() {
            self.shared.remove(id);
        }
    }
}

pub(crate) struct Prepared {
    pub taffy: LayoutArena<Leaf>,
    pub calcs: CalcTable,
    pub rcs: StyleRcs,
    pub map: NodeMap<taffy::NodeId>,
    pub text_boxes: Vec<(taffy::NodeId, DomId)>,
    pub auto_scroll: Vec<(taffy::NodeId, DomId)>,
    pub auto_styles: Vec<(taffy::NodeId, Style)>,
    pub atoms: NodeMap<LayoutTree>,
    pub root_node: taffy::NodeId,
    pub taffy_root: taffy::NodeId,
    pub viewport: Size,
    pub text_key: Option<u64>,
    pub root: DomId,
    pub lines: Lines,
    pub reusable: bool,
    pub containing: rwg_dom::NodeSet,
    pub inputs_epoch: u64,
}

impl Prepared {
    /// Update one synthetic text leaf, its longest-word floor and any
    /// shrink-wrap width. A failed proof discards the whole
    /// prepared tree, including any earlier edits in this batch.
    pub fn edit_label<'s>(
        &mut self,
        dom: &Dom,
        id: DomId,
        style_of: impl Fn(DomId) -> &'s ComputedStyle,
        measure: &mut dyn TextMeasure,
    ) -> Option<()> {
        let node = *self.map.get(&id)?;
        let &[leaf] = self.taffy.children(node) else {
            return None;
        };
        let mut children = dom.box_children(id);
        let NodeKind::Text(value) = &dom.node(children.next()?).kind else {
            return None;
        };
        let cs = style_of(id);
        // An absolute label has its own box under the actual containing
        // block (ADR-0182). Invalidating its leaf follows those Taffy
        // parents, including when they differ from the DOM parents.
        let absolute = cs.position == rwg_css::properties::Position::Absolute;
        if children.next().is_some()
            || value.trim().is_empty()
            || !(cs.display == CssDisplay::Block
                || absolute && matches!(cs.display, CssDisplay::Inline | CssDisplay::InlineBlock))
            || cs.overflow_x == CssOverflow::Auto
            || cs.overflow_y == CssOverflow::Auto
        {
            return None;
        }
        // Intrinsic widths and table tracks can be baked into ancestor styles
        // during construction, before Taffy's cache invalidation takes effect.
        for ancestor in std::iter::once(id).chain(dom.ancestors(id)) {
            let s = style_of(ancestor);
            #[cfg(feature = "table")]
            if s.display.is_table() {
                return None;
            }
            if s.width.is_intrinsic()
                || s.min_width.is_intrinsic()
                || s.max_width.is_intrinsic()
                || (is_out_of_flow(s) && !(ancestor == id && absolute))
            {
                return None;
            }
            if ancestor == self.root {
                break;
            }
        }
        let Leaf::Inline {
            items, cache, base, ..
        } = self.taffy.edit_context(leaf)?
        else {
            return None;
        };
        let [
            inline::InlineItem::Text {
                text,
                style,
                node: Some(owner),
            },
        ] = items.as_mut_slice()
        else {
            return None;
        };
        if *owner != id || style.as_ref() != cs {
            return None;
        }
        *text = shown_text(value, cs);
        cache.clear();
        self.lines.remove(&id);
        let min = (matches!(cs.min_width, LengthValue::Auto) && !cs.ellipsizes())
            .then(|| inline_measure_cached(items, cache, Some(0.0), measure, *base).w);
        let max = (is_inline_level(cs) && matches!(cs.width, LengthValue::Auto))
            .then(|| inline_measure_cached(items, cache, None, measure, *base).w);
        if min.is_some() || max.is_some() {
            let mut s = self.taffy.style(node).clone();
            if let Some(min) = min {
                s.min_size.width = LengthPercentageAuto::length(min.ceil() + 1.0);
            }
            if let Some(max) = max {
                let lc = taffy_adapter::LenCtx {
                    vp: self.viewport,
                    container: None,
                    calcs: &self.calcs,
                };
                s.size.width = inline_auto_width(cs, lc, max);
            }
            self.taffy.set_style(node, s);
        }
        Some(())
    }

    /// Prove every changed list before patching any. This first path only
    /// permutes in-flow element boxes under their existing Taffy parent.
    pub fn reorder<'s, S>(
        &mut self,
        dom: &Dom,
        root: DomId,
        vp: Size,
        style_of: S,
        key: Option<u64>,
        parents: &rwg_dom::NodeSet,
    ) -> bool
    where
        S: Fn(DomId) -> &'s ComputedStyle + Copy,
    {
        if self.root != root
            || self.viewport != vp
            || key.is_none()
            || self.text_key != key
            || !self.reusable
            || self.inputs_epoch != dom.layout_inputs_epoch()
        {
            return false;
        }
        // A paint-only transform can change an out-of-flow containing block.
        // Such changes are not necessarily reported as a layout-style diff.
        for id in page_elements(dom, root, &self.map) {
            if self.containing.contains(&id) != style_of(id).contains_fixed() {
                return false;
            }
        }
        let mut plans = Vec::with_capacity(parents.len());
        let mut walk = Vec::new();
        for &parent in parents {
            let Some(&node) = self.map.get(&parent) else {
                return false;
            };
            let Some(element) = dom.node(parent).as_element() else {
                return false;
            };
            if matches!(&*element.name, ident::FRAMESET | ident::DETAILS)
                || is_inline_context(dom, parent, style_of)
            {
                return false;
            }
            #[cfg(feature = "table")]
            if style_of(parent).display.is_table() {
                return false;
            }
            let mut children = Vec::with_capacity(self.taffy.children(node).len());
            for child in dom.box_children(parent) {
                match &dom.node(child).kind {
                    NodeKind::Text(text) if text.trim().is_empty() => continue,
                    NodeKind::Comment(_) => continue,
                    NodeKind::Element(_) => {}
                    _ => return false,
                }
                if style_of(child).display == CssDisplay::None {
                    continue;
                }
                let Some(&box_id) = self.map.get(&child) else {
                    return false;
                };
                if self.taffy.parent(box_id) != Some(node) || is_out_of_flow(style_of(child)) {
                    return false;
                }
                // Moving these subtrees would also reorder containing-block
                // tails or change an inside marker's cached intrinsic width.
                walk.push(child);
                while let Some(id) = walk.pop() {
                    if dom.node(id).is_element() {
                        let cs = style_of(id);
                        if is_out_of_flow(cs) || marker::has_inside_marker(cs) {
                            return false;
                        }
                        // Pseudo boxes are not ordinary DOM descendants.
                        walk.extend(dom.box_children(id));
                    }
                }
                children.push(box_id);
            }
            // Unique DOM children map to unique boxes. Same count and same
            // parent prove this is a permutation, with no synthetic children.
            if children.len() != self.taffy.children(node).len() {
                return false;
            }
            plans.push((node, children));
        }
        for (parent, children) in plans {
            self.taffy.reorder_children(parent, &children);
        }
        true
    }

    pub fn can_resize<'s, S>(
        &self,
        dom: &Dom,
        root: DomId,
        vp: Size,
        style_of: S,
        key: Option<u64>,
    ) -> bool
    where
        S: Fn(DomId) -> &'s ComputedStyle + Copy,
    {
        if self.root != root
            || key.is_none()
            || self.text_key != key
            || !self.atoms.is_empty()
            || self.inputs_epoch != dom.layout_inputs_epoch()
        {
            return false;
        }
        // Most lengths stay px/% across a viewport change. Compare the actual
        // adapter inputs as well, covering direct vw/vh and expression callers.
        for id in page_elements(dom, root, &self.map) {
            let s = style_of(id);
            if self.containing.contains(&id) != s.contains_fixed() {
                return false;
            }
            let old = CalcTable::default();
            let new = CalcTable::default();
            let lc = |vp, calcs| taffy_adapter::LenCtx {
                vp,
                container: None,
                calcs,
            };
            if taffy_adapter::to_taffy_style(s, lc(self.viewport, &old))
                != taffy_adapter::to_taffy_style(s, lc(vp, &new))
                || !old.same_values(&new)
                || taffy_adapter::inline_edges(s, lc(self.viewport, &old))
                    != taffy_adapter::inline_edges(s, lc(vp, &new))
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absorbing_and_removing_mixed_inline_trees_preserves_replacement_semantics() {
        let mut dom = Dom::new();
        let root = rwg_dom::html::parse_document(&mut dom, "<div></div><p></p>");
        let body = rwg_dom::html::body_of(&dom, root);
        let ids: Vec<_> = dom.children(body).collect();
        let lines = |width| inline::InlineLayout {
            size: Size::new(width, 10.0),
            ..Default::default()
        };
        let mut tree = LayoutTree::default();
        tree.inline.insert_owned(ids[0], lines(10.0));
        let mut part = LayoutTree::default();
        part.inline.insert_shared(ids[1], Rc::new(lines(20.0)));
        let retained_part = part.clone();
        tree.absorb(part);
        assert_eq!(tree.inline_of(ids[0]).unwrap().size.w, 10.0);
        assert_eq!(tree.inline_of(ids[1]).unwrap().size.w, 20.0);
        let mut replacement = LayoutTree::default();
        replacement
            .inline
            .insert_shared(ids[0], Rc::new(lines(30.0)));
        replacement.inline.insert_owned(ids[1], lines(40.0));
        tree.absorb(replacement);
        assert_eq!(tree.inline.iter().count(), 2);
        assert_eq!(tree.inline_of(ids[0]).unwrap().size.w, 30.0);
        assert_eq!(tree.inline_of(ids[1]).unwrap().size.w, 40.0);
        assert_eq!(retained_part.inline_of(ids[1]).unwrap().size.w, 20.0);
        tree.remove_all_of(&retained_part);
        assert!(tree.inline_of(ids[0]).is_some());
        assert!(tree.inline_of(ids[1]).is_none());
    }
}
