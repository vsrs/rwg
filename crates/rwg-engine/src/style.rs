//! The style phase: staged-dirt scan, cascade of one element, full and
//! subtree restyle, sibling style sharing (ADR-0029), the style intern pool,
//! virtual-element styles (ADR-0062), and the chrome `<title>` overrides
//! (ADR-0058).

use super::*;
use rwg_value::names::ident;

/// Limit individual ancestor checks in [`DocInner::restyle_roots`].
pub(crate) const RESTYLE_ROOTS_WALK_MAX: usize = 64;

// Two equivalent siblings have already shared their own style. Walk the
// earlier one's children once as candidates for the later one's children.
// Losing the cursor to a nested pair only costs a possible hit.
struct SharedChildren {
    parent: NodeId,
    previous: NodeId,
    next: Option<NodeId>,
}

impl SharedChildren {
    fn candidate(&mut self, dom: &Dom) -> Option<NodeId> {
        while let Some(n) = self.next {
            self.next = dom.next_sibling(n);
            if dom.node(n).is_element() {
                return Some(n);
            }
        }
        None
    }
}

fn same_element(a: &rwg_dom::ElementData, b: &rwg_dom::ElementData) -> bool {
    a.name == b.name
        && a.attributes == b.attributes
        && a.states == b.states
        && a.disabled_scope == b.disabled_scope
        && a.custom_states == b.custom_states
}

/// Deduplicating pool of computed styles. Keyed by [`ComputedStyle::fingerprint`]
/// with a `PartialEq` confirm; holds only `Weak`s, so it never keeps a style
/// alive and self-cleans on lookup.
#[derive(Default)]
pub(crate) struct StylePool {
    buckets: HashMap<u64, Vec<Weak<ComputedStyle>>>,
    /// entries added since the last [`sweep`](Self::sweep)
    added: usize,
}

/// New entries between two sweeps of the pool's dead `Weak`s. A dead
/// `Weak` still holds its `Rc` allocation, and a bucket is only cleaned
/// when a lookup lands in it: a transition on an inherited property makes
/// a fresh style per descendant per frame, whose buckets are never looked
/// up again (ADR-0094).
const POOL_SWEEP_EVERY: usize = 4096;

impl StylePool {
    /// Return a shared `Rc` equal to `cs` - an existing one if the pool has it,
    /// otherwise a fresh entry.
    fn intern(&mut self, cs: ComputedStyle) -> Rc<ComputedStyle> {
        let bucket = self.buckets.entry(cs.fingerprint()).or_default();
        let mut i = 0;
        while i < bucket.len() {
            match bucket[i].upgrade() {
                Some(existing) if *existing == cs => return existing,
                Some(_) => i += 1,
                None => {
                    bucket.swap_remove(i);
                }
            }
        }
        let rc = Rc::new(cs);
        bucket.push(Rc::downgrade(&rc));
        self.added += 1;
        if self.added >= POOL_SWEEP_EVERY {
            self.sweep();
        }
        rc
    }

    /// Drop the dead entries and the buckets left empty.
    fn sweep(&mut self) {
        self.added = 0;
        self.buckets.retain(|_, b| {
            b.retain(|w| w.strong_count() > 0);
            !b.is_empty()
        });
    }
}

/// An [`ElementCursor`] plus the two engine-owned caches
/// [`rwg_css::selector::ElementRef::nearest_container`] needs (ADR-0054):
/// per-node computed styles (for `container-type`/`container-name`, which
/// only exist as style fields, not DOM state `ElementCursor` alone can see)
/// and the container-type elements' cached content-box sizes from the last
/// completed layout. Exists only to keep `rwg-css` generic over `ElementRef` -
/// it has no idea styles are stored in a `NodeMap<Rc<ComputedStyle>>`
/// and shouldn't need to.
#[derive(Clone, Copy)]
pub(crate) struct CursorWithContainers<'a> {
    cursor: ElementCursor<'a>,
    styles: &'a NodeMap<Rc<ComputedStyle>>,
    container_boxes: &'a NodeMap<(f32, f32)>,
}

impl<'a> rwg_css::selector::ElementRef for CursorWithContainers<'a> {
    fn parent(self) -> Option<Self> {
        self.cursor
            .parent()
            .map(|cursor| CursorWithContainers { cursor, ..self })
    }
    fn prev_sibling_element(self) -> Option<Self> {
        self.cursor
            .prev_sibling_element()
            .map(|cursor| CursorWithContainers { cursor, ..self })
    }
    fn has_local_name(self, name: &str) -> bool {
        self.cursor.has_local_name(name)
    }
    fn has_id(self, id: &str) -> bool {
        self.cursor.has_id(id)
    }
    fn has_class(self, class: &str) -> bool {
        self.cursor.has_class(class)
    }
    fn index_keys(self, f: &mut dyn FnMut(rwg_css::selector::IndexKey<'_>)) -> bool {
        self.cursor.index_keys(f)
    }
    fn attr(self, name: &str) -> Option<String> {
        self.cursor.attr(name)
    }
    fn has_attr(self, name: &str) -> bool {
        self.cursor.has_attr(name)
    }
    fn attr_matches(self, name: &str, f: &mut dyn FnMut(&str) -> bool) -> bool {
        self.cursor.attr_matches(name, f)
    }
    fn is_root(self) -> bool {
        self.cursor.is_root()
    }
    fn is_empty_element(self) -> bool {
        self.cursor.is_empty_element()
    }
    fn nth_child_index(self) -> u32 {
        self.cursor.nth_child_index()
    }
    fn nth_of_type_index(self) -> u32 {
        self.cursor.nth_of_type_index()
    }
    fn sibling_element_count(self) -> u32 {
        self.cursor.sibling_element_count()
    }
    fn same_type_sibling_count(self) -> u32 {
        self.cursor.same_type_sibling_count()
    }
    fn has_state(self, state: &rwg_dom::State) -> bool {
        self.cursor.has_state(state)
    }
    fn is_disabled_scope(self) -> bool {
        self.cursor.is_disabled_scope()
    }

    fn nearest_container(self, name: Option<&str>) -> Option<rwg_css::selector::ContainerInfo> {
        let mut cur = rwg_css::selector::ElementRef::parent(self);
        while let Some(c) = cur {
            if let Some(info) = c.container_info(name) {
                return Some(info);
            }
            cur = rwg_css::selector::ElementRef::parent(c);
        }
        None
    }
}

impl CursorWithContainers<'_> {
    /// This element itself as a size query container matching `name`, if it
    /// is one (ADR-0054).
    fn container_info(self, name: Option<&str>) -> Option<rwg_css::selector::ContainerInfo> {
        let id = self.cursor.id();
        let cs = self.styles.get(&id)?;
        if cs.rare().container_type == rwg_css::properties::ContainerType::Normal {
            return None;
        }
        if name.is_some() && cs.rare().container_name.as_deref() != name {
            return None;
        }
        Some(rwg_css::selector::ContainerInfo {
            container_type: cs.rare().container_type,
            name: cs.rare().container_name.as_deref().map(str::to_string),
            size: self.container_boxes.get(&id).copied(),
        })
    }
}

/// One cached virtual-element style (ADR-0062), see
/// `DocInner::virtual_styles`.
pub(crate) struct VirtualStyleEntry {
    /// the virtual parent it sits in, if any (ADR-0141 section 4)
    outer: Option<(String, Vec<String>)>,
    tag: String,
    classes: Vec<String>,
    style: Rc<ComputedStyle>,
}

/// A virtual element's tag and classes.
pub(crate) type VirtualSpec<'a> = (&'a str, &'a [&'a str]);

/// What the cascade matches selectors against when computing a style: a real
/// DOM element, or a virtual child of one (ADR-0062). One type because
/// [`rwg_css::selector::ElementRef::parent`] must return `Self`.
#[derive(Clone, Copy)]
pub(crate) enum StyleTarget<'a> {
    Real(CursorWithContainers<'a>),
    /// `<tag class="classes...">`, the only child of `parent`: no id, no
    /// other attributes, no siblings, no dynamic state of its own. With
    /// `outer`, it is the only child of that virtual element instead,
    /// itself the only child of `parent` (a textarea's `line` > `run`,
    /// ADR-0141 section 4).
    Virtual {
        parent: CursorWithContainers<'a>,
        outer: Option<VirtualSpec<'a>>,
        tag: &'a str,
        classes: &'a [&'a str],
    },
}

impl rwg_css::selector::ElementRef for StyleTarget<'_> {
    fn parent(self) -> Option<Self> {
        match self {
            StyleTarget::Real(c) => c.parent().map(StyleTarget::Real),
            StyleTarget::Virtual {
                parent,
                outer: Some((tag, classes)),
                ..
            } => Some(StyleTarget::Virtual {
                parent,
                outer: None,
                tag,
                classes,
            }),
            StyleTarget::Virtual { parent, .. } => Some(StyleTarget::Real(parent)),
        }
    }
    fn prev_sibling_element(self) -> Option<Self> {
        match self {
            StyleTarget::Real(c) => c.prev_sibling_element().map(StyleTarget::Real),
            StyleTarget::Virtual { .. } => None,
        }
    }
    fn has_local_name(self, name: &str) -> bool {
        match self {
            StyleTarget::Real(c) => c.has_local_name(name),
            StyleTarget::Virtual { tag, .. } => tag.eq_ignore_ascii_case(name),
        }
    }
    fn has_id(self, id: &str) -> bool {
        match self {
            StyleTarget::Real(c) => c.has_id(id),
            StyleTarget::Virtual { .. } => false,
        }
    }
    fn has_class(self, class: &str) -> bool {
        match self {
            StyleTarget::Real(c) => c.has_class(class),
            StyleTarget::Virtual { classes, .. } => classes.contains(&class),
        }
    }
    fn index_keys(self, f: &mut dyn FnMut(rwg_css::selector::IndexKey<'_>)) -> bool {
        use rwg_css::selector::IndexKey;
        match self {
            StyleTarget::Real(c) => c.index_keys(f),
            StyleTarget::Virtual { tag, classes, .. } => {
                f(IndexKey::Tag(tag));
                for c in classes {
                    f(IndexKey::Class(c));
                }
                true
            }
        }
    }
    fn attr(self, name: &str) -> Option<String> {
        match self {
            StyleTarget::Real(c) => c.attr(name),
            StyleTarget::Virtual { classes, .. } => {
                (name == ident::CLASS && !classes.is_empty()).then(|| classes.join(" "))
            }
        }
    }
    fn has_attr(self, name: &str) -> bool {
        match self {
            StyleTarget::Real(c) => c.has_attr(name),
            StyleTarget::Virtual { classes, .. } => name == ident::CLASS && !classes.is_empty(),
        }
    }
    fn attr_matches(self, name: &str, f: &mut dyn FnMut(&str) -> bool) -> bool {
        match self {
            StyleTarget::Real(c) => c.attr_matches(name, f),
            // a virtual element's `class` is joined from its list
            StyleTarget::Virtual { .. } => self.attr(name).is_some_and(|v| f(&v)),
        }
    }
    fn is_root(self) -> bool {
        match self {
            StyleTarget::Real(c) => c.is_root(),
            StyleTarget::Virtual { .. } => false,
        }
    }
    fn is_empty_element(self) -> bool {
        match self {
            StyleTarget::Real(c) => c.is_empty_element(),
            StyleTarget::Virtual { .. } => true,
        }
    }
    fn nth_child_index(self) -> u32 {
        match self {
            StyleTarget::Real(c) => c.nth_child_index(),
            StyleTarget::Virtual { .. } => 1,
        }
    }
    fn nth_of_type_index(self) -> u32 {
        match self {
            StyleTarget::Real(c) => c.nth_of_type_index(),
            StyleTarget::Virtual { .. } => 1,
        }
    }
    fn sibling_element_count(self) -> u32 {
        match self {
            StyleTarget::Real(c) => c.sibling_element_count(),
            StyleTarget::Virtual { .. } => 1,
        }
    }
    fn same_type_sibling_count(self) -> u32 {
        match self {
            StyleTarget::Real(c) => c.same_type_sibling_count(),
            StyleTarget::Virtual { .. } => 1,
        }
    }
    fn has_state(self, state: &rwg_dom::State) -> bool {
        match self {
            StyleTarget::Real(c) => c.has_state(state),
            StyleTarget::Virtual { classes, .. } => {
                // Native parts encode dynamic states in their existing cache key.
                // No persistent state slot is added to ordinary virtual elements.
                #[cfg(feature = "tree")]
                return classes
                    .iter()
                    .any(|c| c.strip_prefix('\0') == Some(state.as_str()));
                #[cfg(not(feature = "tree"))]
                {
                    let _ = classes;
                    false
                }
            }
        }
    }
    fn is_disabled_scope(self) -> bool {
        match self {
            StyleTarget::Real(c) => c.is_disabled_scope(),
            StyleTarget::Virtual { .. } => false,
        }
    }
    fn nearest_container(self, name: Option<&str>) -> Option<rwg_css::selector::ContainerInfo> {
        match self {
            StyleTarget::Real(c) => c.nearest_container(name),
            // the nearest ancestor of a virtual child starts at its parent
            // itself, which the real cursor's own search (never `self`)
            // would skip
            StyleTarget::Virtual { parent, .. } => parent
                .container_info(name)
                .or_else(|| parent.nearest_container(name)),
        }
    }
}

/// Whether a restyle changed what `transform` paints - the paint-only change
/// that still moves where a box is hit.
pub(crate) fn transform_differs(old: &ComputedStyle, new: &ComputedStyle) -> bool {
    old.raw_get(ident::TRANSFORM) != new.raw_get(ident::TRANSFORM)
        || old.raw_get(ident::TRANSFORM_ORIGIN) != new.raw_get(ident::TRANSFORM_ORIGIN)
}

/// What an element's `::before` / `::after` is to be after a restyle
/// (ADR-0180): its style and text, or `None` for none.
type PseudoPlan = (NodeId, rwg_dom::Pseudo, Option<(ComputedStyle, String)>);

impl DocInner {
    #[cfg(feature = "tree")]
    pub(crate) fn tree_part_style(
        &self,
        owner: NodeId,
        base: &ComputedStyle,
        styles: &NodeMap<Rc<ComputedStyle>>,
        outer: Option<VirtualSpec<'_>>,
        tag: &str,
        classes: &[&str],
    ) -> ComputedStyle {
        let target = StyleTarget::Virtual {
            parent: CursorWithContainers {
                cursor: self.dom.cursor(owner),
                styles,
                container_boxes: &self.container_boxes,
            },
            outer,
            tag,
            classes,
        };
        self.stylist.compute(target, Some(base), &[])
    }
    /// Which phases the staged `NodeFlags` ask for. Reads only the nodes the
    /// DOM recorded as dirty ([`Dom::dirty_nodes`], ADR-0069), not the tree.
    pub(crate) fn scan_dom_dirty(&self) -> (bool, bool, bool) {
        let (mut restyle, mut layout, mut paint) = (false, false, false);
        for &n in self.dom.dirty_nodes() {
            let Some(node) = self.dom.get(n) else {
                continue; // freed since
            };
            let f = node.flags;
            if !f.contains(NodeFlags::IN_DOCUMENT) {
                continue;
            }
            restyle |= f.intersects(NodeFlags::RESTYLE_SELF | NodeFlags::RESTYLE_SUBTREE);
            layout |= f.contains(NodeFlags::RELAYOUT);
            paint |= f.contains(NodeFlags::REPAINT);
            if restyle && layout && paint {
                break;
            }
        }
        (restyle, layout, paint)
    }

    pub(crate) fn clear_dom_dirty(&mut self) {
        self.dom.clear_dirty_in_document();
    }

    /// `styles_so_far` is the map [`CursorWithContainers::nearest_container`]
    /// walks ancestors through - **not** always `&self.styles`: a full
    /// [`restyle`](Self::restyle) builds its result into a fresh local map
    /// and only commits it to `self.styles` at the very end (so
    /// `max_style_change` can diff old vs. new), so passing `&self.styles`
    /// there would see every ancestor as unstyled, even ones already
    /// processed earlier in the very same pass. [`restyle_subtree`] commits
    /// into `self.styles` as it goes, so it passes that directly.
    pub(crate) fn compute_style_of(
        &self,
        n: NodeId,
        parent: Option<&ComputedStyle>,
        styles_so_far: &NodeMap<Rc<ComputedStyle>>,
    ) -> ComputedStyle {
        let inline = self
            .dom
            .get_attribute(n, ident::STYLE)
            .map(rwg_css::parser::parse_inline_style)
            .unwrap_or_default();
        let el = CursorWithContainers {
            cursor: self.dom.cursor(n),
            styles: styles_so_far,
            container_boxes: &self.container_boxes,
        };
        self.stylist.compute(el, parent, &inline)
    }

    /// The computed style of a virtual `<tag class="classes...">` child of
    /// `parent` (ADR-0062): matched by the ordinary cascade - author rules
    /// like `log-view run.error { ... }`, media queries, `var()`, an
    /// ancestor's state - and inheriting from `parent`'s computed style,
    /// exactly as a real child element would, but without existing in the
    /// DOM. `None` while `parent` has no computed style (not styled yet, or
    /// gone). Cached until a restyle covers `parent`.
    pub(crate) fn virtual_style(
        &mut self,
        parent: NodeId,
        tag: &str,
        classes: &[&str],
    ) -> Option<Rc<ComputedStyle>> {
        self.virtual_style_in(parent, None, tag, classes)
    }

    /// [`virtual_style`](Self::virtual_style) of a virtual element inside
    /// the virtual element `outer` (itself a child of `parent`): matched
    /// with `outer` as its parent (`textarea line.h1 run.kw`) and inheriting
    /// from `outer`'s style (ADR-0141 section 4).
    pub(crate) fn virtual_style_in(
        &mut self,
        parent: NodeId,
        outer: Option<VirtualSpec<'_>>,
        tag: &str,
        classes: &[&str],
    ) -> Option<Rc<ComputedStyle>> {
        let same = |e: &VirtualStyleEntry| {
            let outer_same = match (&e.outer, outer) {
                (None, None) => true,
                (Some((ot, oc)), Some((t, c))) => {
                    ot == t && oc.iter().map(String::as_str).eq(c.iter().copied())
                }
                _ => false,
            };
            outer_same
                && e.tag == tag
                && e.classes
                    .iter()
                    .map(String::as_str)
                    .eq(classes.iter().copied())
        };
        if let Some(hit) = self
            .virtual_styles
            .get(&parent)
            .and_then(|v| v.iter().find(|e| same(e)))
        {
            return Some(Rc::clone(&hit.style));
        }
        let parent_style = match outer {
            Some((t, c)) => self.virtual_style_in(parent, None, t, c)?,
            None => Rc::clone(self.styles.get(&parent)?),
        };
        let el = StyleTarget::Virtual {
            parent: CursorWithContainers {
                cursor: self.dom.cursor(parent),
                styles: &self.styles,
                container_boxes: &self.container_boxes,
            },
            outer,
            tag,
            classes,
        };
        let cs = self.stylist.compute(el, Some(&parent_style), &[]);
        let style = self.style_pool.intern(cs);
        self.virtual_styles
            .entry(parent)
            .or_default()
            .push(VirtualStyleEntry {
                outer: outer
                    .map(|(t, c)| (t.to_string(), c.iter().map(|s| s.to_string()).collect())),
                tag: tag.to_string(),
                classes: classes.iter().map(|c| c.to_string()).collect(),
                style: Rc::clone(&style),
            });
        Some(style)
    }

    /// The style of `node`'s pseudo-element `::name` that has no box of its
    /// own - `::selection`, painted by the control (ADR-0194): `None` when
    /// no rule selects it. Cached with the virtual styles, and dropped with
    /// them when a restyle covers `node`.
    pub(crate) fn pseudo_element_style(
        &mut self,
        node: NodeId,
        name: &str,
    ) -> Option<Rc<ComputedStyle>> {
        let is_it = |e: &VirtualStyleEntry| {
            e.outer.is_none() && e.classes.is_empty() && e.tag.strip_prefix("::") == Some(name)
        };
        if let Some(hit) = self
            .virtual_styles
            .get(&node)
            .and_then(|v| v.iter().find(|e| is_it(e)))
        {
            return Some(Rc::clone(&hit.style));
        }
        let owner = Rc::clone(self.styles.get(&node)?);
        let el = CursorWithContainers {
            cursor: self.dom.cursor(node),
            styles: &self.styles,
            container_boxes: &self.container_boxes,
        };
        let cs = self.stylist.compute_pseudo(el, name, &owner)?;
        let style = self.style_pool.intern(cs);
        self.virtual_styles
            .entry(node)
            .or_default()
            .push(VirtualStyleEntry {
                outer: None,
                tag: format!("::{name}"),
                classes: Vec::new(),
                style: Rc::clone(&style),
            });
        Some(style)
    }

    /// Drop cached virtual styles whose parent is `root` or inside it - a
    /// subtree restyle may have changed what their selectors match (an
    /// ancestor's state, a class on the parent) - and those of removed
    /// elements.
    pub(crate) fn invalidate_virtual_styles(&mut self, root: NodeId) {
        // A caption descendant can change the authored disclosure or label
        // without changing its owning row's computed style or geometry.
        #[cfg(feature = "tree")]
        let caption_owner = if self.trees.is_empty() || self.dom.get(root).is_none() {
            None
        } else {
            std::iter::once(root)
                .chain(self.dom.ancestors(root))
                .find(|n| self.layout.native_rows.contains_key(n))
        };
        #[cfg(feature = "tree")]
        for tree in self.trees.values_mut() {
            tree.visuals.retain(|&n, _| {
                self.dom.get(n).is_some()
                    && Some(n) != caption_owner
                    && n != root
                    && !self.dom.ancestors(n).any(|a| a == root)
            });
        }
        if self.virtual_styles.is_empty() {
            return;
        }
        let dom = &self.dom;
        // a removed element's entries go too: its id may be reused
        self.virtual_styles.retain(|&p, _| {
            dom.get(p).is_some() && p != root && !dom.ancestors(p).any(|a| a == root)
        });
    }

    /// Reuse the base style before animations. Children of equal siblings
    /// must also inherit the same actual style: their parents may be at
    /// different points in an animation or define different container sizes.
    fn try_share_style(
        &self,
        n: NodeId,
        el: &rwg_dom::ElementData,
        resolved: &NodeMap<Rc<ComputedStyle>>,
        pair: &mut Option<SharedChildren>,
    ) -> Option<Rc<ComputedStyle>> {
        let matches = |other: NodeId| {
            Some(other) != self.chrome_title
                && self
                    .dom
                    .node(other)
                    .as_element()
                    .is_some_and(|e| same_element(el, e))
        };
        let candidate = if let Some(row) = pair
            && self.dom.parent(n) == Some(row.parent)
        {
            let other = row.candidate(&self.dom);
            let parents = (row.parent, row.previous);
            if row.next.is_none() {
                *pair = None;
            }
            other.filter(|&o| matches(o)).filter(|_| {
                resolved
                    .get(&parents.0)
                    .zip(resolved.get(&parents.1))
                    .is_some_and(|(a, b)| Rc::ptr_eq(a, b))
            })
        } else {
            None
        };
        let prev =
            candidate.or_else(|| self.dom.prev_element_sibling(n).filter(|&p| matches(p)))?;
        // Only the first legend gets the border position. Chrome and tree
        // formatting also depend on more than the element's own attributes.
        if !self.stylist.can_share_style(&el.name, self.dom.cursor(n))
            || el.name == ident::LEGEND
            || Some(n) == self.chrome_title
        {
            return None;
        }
        #[cfg(feature = "tree")]
        if el.name == ident::LI && el.attr(ident::TREE_ITEM).is_some() {
            return None;
        }
        let shared = self
            .base_style(prev)
            .or_else(|| resolved.get(&prev))?
            .clone();
        if candidate.is_none()
            && self.dom.first_child(n).is_some()
            && let Some(first) = self.dom.first_child(prev)
            && (self.dom.node(first).is_element() || self.dom.next_sibling(first).is_some())
            && self.stylist.parent_style_sharing().allows(&el.name)
            && shared.rare().container_type == rwg_css::properties::ContainerType::Normal
        {
            #[cfg(feature = "tree")]
            if shared.tree.is_some() {
                return Some(shared);
            }
            *pair = Some(SharedChildren {
                parent: n,
                previous: prev,
                next: Some(first),
            });
        }
        Some(shared)
    }

    /// `<title>`'s `NodeId`, but only when it has element children - i.e. only
    /// when it's acting as custom-chrome markup (ADR-0058, point 2), never for
    /// a plain text-only `<title>`. Used to override the UA sheet's blanket
    /// `title { display: none }` (`ua.rs`) for exactly that one element: a
    /// chrome title must actually lay out and paint (it *is* the window's
    /// title bar now), and "activated automatically" (the ADR's own words)
    /// means an author shouldn't have to also remember a `title { display:
    /// ... }` override just to make their own markup visible.
    ///
    /// O(nodes) (scans for `<title>`, then its children) - called only from
    /// [`Self::load_html`], which caches the result in `self.chrome_title`.
    /// Restyle reads that cache, never this directly (see its doc comment).
    pub(crate) fn chrome_title_node(&self) -> Option<NodeId> {
        let t = html::title_of(&self.dom, self.root)?;
        self.dom
            .children(t)
            .any(|c| self.dom.node(c).is_element())
            .then_some(t)
    }

    /// `n`'s computed style ([`Self::compute_style_of`]) plus the engine's
    /// own overrides for the custom-chrome `<title>` (ADR-0058): shown
    /// despite the UA sheet's `title { display: none }`, never shorter
    /// than [`Self::chrome_min_height`] unless its CSS sets a `min-height`,
    /// and padded past the system's caption buttons (ADR-0253).
    pub(crate) fn cascade_element(
        &self,
        n: NodeId,
        parent: Option<&ComputedStyle>,
        styles: &NodeMap<Rc<ComputedStyle>>,
    ) -> ComputedStyle {
        #[cfg(feature = "tree")]
        let parent = self
            .dom
            .parent(n)
            .and_then(|p| {
                (self.dom.tree_group(p) != Some(n))
                    .then(|| styles.get(&p)?.tree.as_ref().map(|t| &t.content))
                    .flatten()
            })
            .or(parent);
        let mut cs = self.compute_style_of(n, parent, styles);
        #[cfg(feature = "tree")]
        if self
            .dom
            .get(n)
            .and_then(|n| n.as_element())
            .is_some_and(|e| e.name == ident::LI)
            && self.dom.get_attribute(n, ident::TREE_ITEM).is_some()
            && self.dom.tree_root(n).is_some()
        {
            cs.tree = Some(std::rc::Rc::new(crate::tree::presentation::formatting(
                self, n, &cs, styles,
            )));
        }
        if Some(n) == self.chrome_title {
            if cs.display == rwg_css::properties::Display::None {
                cs.display = rwg_css::properties::Display::Block;
            }
            if cs.min_height == rwg_css::values::LengthValue::Auto {
                cs.min_height = rwg_css::values::LengthValue::Dip(self.chrome_min_height);
            }
            // the system's caption buttons' room, on top of the title's own
            // padding (ADR-0253)
            let (left, right) = self.chrome_reserved;
            if left > 0.0 || right > 0.0 {
                let width = self.viewport.w;
                let font = cs.font_size;
                let add = |v: rwg_css::values::LengthValue, r: f32| {
                    use rwg_css::values::LengthValue as L;
                    let own = match v {
                        L::Auto => 0.0,
                        L::Dip(x) => x,
                        L::Em(x) => x * font,
                        L::Percent(p) | L::Vw(p) => p * width / 100.0,
                        // something the cascade can't resolve here: kept
                        // as it is, the room not added
                        other => return other,
                    };
                    L::Dip(own + r)
                };
                if left > 0.0 {
                    cs.padding.left = add(cs.padding.left, left);
                }
                if right > 0.0 {
                    cs.padding.right = add(cs.padding.right, right);
                }
            }
        }
        if let Some(fieldset) = parent
            && self
                .dom
                .node(n)
                .as_element()
                .is_some_and(|e| &*e.name == ident::LEGEND)
        {
            self.place_legend(n, &mut cs, fieldset);
        }
        cs
    }

    /// A `<fieldset>`'s first `<legend>` (ADR-0263) sits in the fieldset's
    /// top border and padding, as in browsers: pulled up by the two, and
    /// its bottom margin grown by the padding, so the content below starts
    /// where it would without a legend, past it. Paint draws the top border
    /// through the legend's middle. A legend taken out of flow, or a length
    /// the cascade can't resolve here (a percentage), keeps its margins.
    fn place_legend(&self, n: NodeId, cs: &mut ComputedStyle, fieldset: &ComputedStyle) {
        use rwg_css::properties::Position;
        use rwg_css::values::LengthValue as L;
        if matches!(cs.position, Position::Absolute | Position::Fixed)
            || self.dom.parent(n).and_then(|p| self.dom.fieldset_legend(p)) != Some(n)
        {
            return;
        }
        let px = |v: L, font: f32| match v {
            L::Auto => Some(0.0),
            L::Dip(x) => Some(x),
            L::Em(x) => Some(x * font),
            _ => None,
        };
        let (Some(pad), Some(top), Some(bottom)) = (
            px(fieldset.padding.top, fieldset.font_size),
            px(cs.margin.top, cs.font_size),
            px(cs.margin.bottom, cs.font_size),
        ) else {
            return;
        };
        cs.margin.top = L::Dip(top - pad - fieldset.border_width.top);
        cs.margin.bottom = L::Dip(bottom + pad);
    }

    /// `<html>`'s `:dark` state: on while the system is dark and the page
    /// takes a dark scheme - `color-scheme: dark` or `light dark` on
    /// `:root`. While it is, the stylist has the dark UA sheet after the
    /// light one (ADR-0200). A page that says nothing stays light.
    /// Whether the page's used colour scheme is dark, as CSS has it:
    /// `color-scheme` on `<html>` lists `dark` and not `light` (dark whatever
    /// the system), or both and the system is dark; `light` or nothing is
    /// light.
    fn dark_scheme_of(&self, html: NodeId) -> bool {
        let Some(v) = self
            .styles
            .get(&html)
            .and_then(|s| s.raw_get(ident::COLOR_SCHEME))
        else {
            return false;
        };
        let has = |want: &str| {
            v.split_ascii_whitespace()
                .any(|w| w.eq_ignore_ascii_case(want))
        };
        has(ident::DARK) && (!has("light") || self.stylist.media.dark)
    }

    pub(crate) fn sync_dark_scheme(&mut self) {
        let Some(html) = self.html_element() else {
            return;
        };
        let on = self.dark_scheme_of(html);
        if self.dom.has_state(html, rwg_dom::StateKind::Dark) != on {
            self.dom.set_state(html, rwg_dom::StateKind::Dark, on);
            self.rebuild_stylist();
            self.restyle_next.push(html);
        }
    }

    /// `<html>`, styled first so `:root` / `html` rules - custom properties
    /// (`--rwg-check-size`), `font-size`, `color` - inherit into `<body>`
    /// (ADR-0073). Only the element itself: `<head>` isn't styled. `None`
    /// when `<body>` hangs off the document directly.
    pub(crate) fn html_element(&self) -> Option<NodeId> {
        let body = self.body();
        self.dom
            .parent(body)
            .filter(|&p| self.dom.node(p).is_element())
    }

    /// `n` appears - new to the tree, or out of `display: none` - as
    /// `after`, which declares transitions: its starting style, the
    /// cascade with the `@starting-style` rules applying, for them to
    /// start from (ADR-0108). `None` when no sheet has such a rule, or `n`
    /// was shown already.
    fn starting_style(
        &self,
        n: NodeId,
        before: Option<&Rc<ComputedStyle>>,
        after: &ComputedStyle,
        styles: &NodeMap<Rc<ComputedStyle>>,
    ) -> Option<Rc<ComputedStyle>> {
        let none = |cs: &ComputedStyle| cs.display == rwg_css::properties::Display::None;
        if after.transition().is_none()
            || none(after)
            || before.is_some_and(|b| !none(b))
            || !self.stylist.has_starting_style()
        {
            return None;
        }
        let parent = self.dom.parent(n).and_then(|p| styles.get(&p)).cloned();
        let cs = self
            .stylist
            .with_starting_style(|| self.cascade_element(n, parent.as_deref(), styles));
        Some(Rc::new(cs))
    }

    /// `n`'s `width` / `height` leaving `auto` for a length, with
    /// `interpolate-size: allow-keywords` and a transition declared: the
    /// before-change style with its laid-out size in place of `auto`, so
    /// the transition runs from there (ADR-0109). `None` otherwise, or
    /// when it has no box.
    fn measured_auto_sizes(
        &self,
        n: NodeId,
        before: Option<&Rc<ComputedStyle>>,
        after: &ComputedStyle,
    ) -> Option<Rc<ComputedStyle>> {
        use rwg_css::values::LengthValue as L;
        let b = before?;
        if after.transition().is_none() || !after.inh().interpolate_size {
            return None;
        }
        let w = b.width == L::Auto && after.width != L::Auto;
        let h = b.height == L::Auto && after.height != L::Auto;
        if !w && !h {
            return None;
        }
        let bl = self.layout.get(n)?;
        let (bw, bh) = if b.box_sizing == rwg_css::properties::BoxSizing::BorderBox {
            (bl.border_box.w, bl.border_box.h)
        } else {
            (bl.content_box.w, bl.content_box.h)
        };
        let mut cs = (**b).clone();
        if w {
            cs.width = L::Dip(bw);
        }
        if h {
            cs.height = L::Dip(bh);
        }
        Some(Rc::new(cs))
    }

    /// Full document restyle (used on load / viewport / media change).
    /// `prev` is the styles before it - what a change transitions from.
    /// Returns the worst change of the pseudo-elements' content, which
    /// `max_style_change` can't see (ADR-0180).
    pub(crate) fn restyle(
        &mut self,
        prev: &NodeMap<Rc<ComputedStyle>>,
    ) -> Option<rwg_css::ChangeKind> {
        let body = self.body();
        let chrome_title = self.chrome_title;
        let prev_len = self.styles.len().max(16);
        let mut new_styles = NodeMap::with_capacity_and_hasher(prev_len, Default::default());
        let html = self.html_element();
        let pseudos = self.pseudos_in_play();
        let mut pending: Vec<PseudoPlan> = Vec::new();
        let mut pair = None;
        for n in html
            .into_iter()
            .chain(std::iter::once(body))
            .chain(self.dom.descendants_iter(body))
        {
            let Some(el) = self.dom.node(n).as_element() else {
                continue;
            };
            if el.name == ident::IMG && !prev.contains_key(&n) {
                self.pending_images.insert(n, self.source_url(n));
            }
            if Some(n) == html {
                // `rem` in `<html>`'s own declarations: the initial size
                self.stylist.root_font_size = rwg_css::properties::INITIAL_FONT_SIZE;
            }
            let rc = match self.try_share_style(n, el, &new_styles, &mut pair) {
                Some(shared) => shared,
                None => {
                    let parent_style: Option<Rc<ComputedStyle>> =
                        self.dom.parent(n).and_then(|p| new_styles.get(&p)).cloned();
                    let mut cs = self.cascade_element(n, parent_style.as_deref(), &new_styles);
                    if Some(n) == html {
                        cs.inh_mut().root_font_size = cs.font_size;
                    }
                    self.style_pool.intern(cs)
                }
            };
            if Some(n) == html {
                self.stylist.root_font_size = rc.font_size;
            }
            let rc = if self.animations.idle(n, &rc) {
                rc
            } else {
                let ctx = crate::animation::UpdateCtx {
                    stylist: &self.stylist,
                    parent_fs: self
                        .dom
                        .parent(n)
                        .and_then(|p| new_styles.get(&p))
                        .map_or(self.stylist.root_font_size, |s| s.font_size),
                };
                let start = self.starting_style(n, prev.get(&n), &rc, &new_styles);
                let before = start.or_else(|| prev.get(&n).cloned());
                let before = self.measured_auto_sizes(n, before.as_ref(), &rc).or(before);
                self.animations.update(n, before.as_ref(), rc, &ctx)
            };
            if pseudos {
                self.plan_pseudos(n, &rc, &new_styles, &mut pending);
            }
            new_styles.insert(n, rc);
        }
        let worst = self.apply_pseudos(pending, &mut new_styles, Some(prev), &mut Vec::new());
        self.warn_if_chrome_title_has_background(chrome_title, &new_styles);
        self.virtual_styles.clear();
        self.styles = new_styles;
        *self.hit_bounds.get_mut() = None;
        worst
    }

    /// Whether a restyle has `::before` / `::after` to compute: a rule
    /// names one, or a node made by an earlier rule may have to go
    /// (ADR-0180).
    fn pseudos_in_play(&self) -> bool {
        self.stylist.uses_pseudo("before")
            || self.stylist.uses_pseudo("after")
            || self.dom.has_pseudos()
    }

    /// What `n`'s `::before` and `::after` are now, into `pending`: a
    /// style and its text, or `None` for none (ADR-0180). An element that
    /// has none and gets none adds nothing.
    fn plan_pseudos(
        &self,
        n: NodeId,
        owner: &ComputedStyle,
        styles: &NodeMap<Rc<ComputedStyle>>,
        pending: &mut Vec<PseudoPlan>,
    ) {
        // most elements: no rule can give them one, and they have none
        if !self.stylist.may_have_pseudo(self.dom.cursor(n))
            && (!self.dom.has_pseudos()
                || (self.dom.pseudo(n, rwg_dom::Pseudo::Before).is_none()
                    && self.dom.pseudo(n, rwg_dom::Pseudo::After).is_none()))
        {
            return;
        }
        for which in [rwg_dom::Pseudo::Before, rwg_dom::Pseudo::After] {
            let plan = self.pseudo_style(n, which, owner, styles);
            if plan.is_some() || self.dom.pseudo(n, which).is_some() {
                pending.push((n, which, plan));
            }
        }
    }

    /// `n`'s `which` pseudo-element: its style and its text, `None` when it
    /// isn't generated - no rule selects it, `display: none`, or a
    /// `content` that generates nothing. A replaced element or a form
    /// control has none: it's laid out as one box, its content painted by
    /// its behavior.
    fn pseudo_style(
        &self,
        n: NodeId,
        which: rwg_dom::Pseudo,
        owner: &ComputedStyle,
        styles: &NodeMap<Rc<ComputedStyle>>,
    ) -> Option<(ComputedStyle, String)> {
        let name = &self.dom.node(n).as_element()?.name;
        if matches!(
            name.as_str(),
            ident::IMG
                | ident::INPUT
                | ident::TEXTAREA
                | ident::SELECT
                | ident::BR
                | ident::VIDEO
                | ident::IFRAME
        ) {
            return None;
        }
        let el = CursorWithContainers {
            cursor: self.dom.cursor(n),
            styles,
            container_boxes: &self.container_boxes,
        };
        let cs = self.stylist.compute_pseudo(el, which.name(), owner)?;
        if cs.display == rwg_css::properties::Display::None {
            return None;
        }
        let mut text = String::new();
        for item in rwg_css::content::parse_content(cs.raw_get(ident::CONTENT)?)? {
            use rwg_css::content::ContentItem;
            match item {
                ContentItem::Text(s) => text.push_str(&s),
                ContentItem::Attr(a) => {
                    text.push_str(self.dom.get_attribute(n, &a).unwrap_or(""));
                }
                ContentItem::OpenQuote => text.push_str(self.quote_marks(n).0),
                ContentItem::CloseQuote => text.push_str(self.quote_marks(n).1),
            }
        }
        Some((cs, text))
    }

    /// The quotation marks `n`'s `open-quote` / `close-quote` stand for
    /// (ADR-0266): its language's (the nearest `lang`), outer or inner by
    /// how many `<q>`s it is in.
    fn quote_marks(&self, n: NodeId) -> (&'static str, &'static str) {
        let lang = std::iter::successors(Some(n), |&a| self.dom.parent(a))
            .find_map(|a| self.dom.get_attribute(a, ident::LANG))
            .unwrap_or("");
        let primary = lang.split(['-', '_']).next().unwrap_or("");
        let pairs: [(&str, &str); 2] = match primary.to_ascii_lowercase().as_str() {
            "ru" | "uk" | "be" => [("\u{AB}", "\u{BB}"), ("\u{201E}", "\u{201C}")],
            "de" => [("\u{201E}", "\u{201C}"), ("\u{201A}", "\u{2018}")],
            "fr" => [("\u{AB}\u{A0}", "\u{A0}\u{BB}"), ("\u{201C}", "\u{201D}")],
            "es" | "it" | "pt" => [("\u{AB}", "\u{BB}"), ("\u{201C}", "\u{201D}")],
            "ja" | "zh" => [("\u{300C}", "\u{300D}"), ("\u{300E}", "\u{300F}")],
            _ => [("\u{201C}", "\u{201D}"), ("\u{2018}", "\u{2019}")],
        };
        let depth = std::iter::successors(self.dom.parent(n), |&a| self.dom.parent(a))
            .filter(|&a| {
                self.dom
                    .node(a)
                    .as_element()
                    .is_some_and(|e| &*e.name == ident::Q)
            })
            .count();
        pairs[depth % 2]
    }

    /// Make, update or drop the pseudo-element nodes `pending` plans, with
    /// their styles into `styles` (ADR-0180). A style compares against
    /// `prev` when given (a full restyle builds a fresh map), else against
    /// `styles`. Owners whose pseudo-element changed go into `changed`;
    /// returns the worst change. Done after the restyle walk, which can't
    /// change the tree it walks.
    fn apply_pseudos(
        &mut self,
        pending: Vec<PseudoPlan>,
        styles: &mut NodeMap<Rc<ComputedStyle>>,
        prev: Option<&NodeMap<Rc<ComputedStyle>>>,
        changed: &mut Vec<NodeId>,
    ) -> Option<rwg_css::ChangeKind> {
        use rwg_css::ChangeKind;
        let mut worst = None;
        for (owner, which, plan) in pending {
            let kind = match plan {
                None => {
                    let Some(p) = self.dom.pseudo(owner, which) else {
                        continue;
                    };
                    self.dom.remove_pseudo(owner, which);
                    styles.remove(&p);
                    Some(ChangeKind::Layout)
                }
                Some((cs, text)) => {
                    let p = self.dom.ensure_pseudo(owner, which);
                    let new_text = self.dom.set_pseudo_text(p, &text);
                    let rc = self.style_pool.intern(cs);
                    let old = prev.map_or_else(|| styles.get(&p), |m| m.get(&p));
                    let kind = match old {
                        _ if new_text => Some(ChangeKind::Layout),
                        Some(old) if Rc::ptr_eq(old, &rc) => None,
                        Some(old) => old.diff_kind(&rc),
                        None => Some(ChangeKind::Layout),
                    };
                    styles.insert(p, rc);
                    kind
                }
            };
            if kind.is_some() && !changed.contains(&owner) {
                changed.push(owner);
            }
            worst = worst.max(kind);
        }
        worst
    }

    /// `type=system`'s title content can set a `background` in its own CSS,
    /// but it's never actually shown - DWM always paints that whole strip
    /// itself (ADR-0058 point 10); a render-level fix forces it transparent
    /// every frame regardless of the computed style. An author who wrote a
    /// `background` there almost certainly expects it to render, so this is
    /// worth a diagnostic even though it isn't wrong enough to reject.
    pub(crate) fn warn_if_chrome_title_has_background(
        &self,
        chrome_title: Option<NodeId>,
        styles: &NodeMap<Rc<ComputedStyle>>,
    ) {
        let Some(t) = chrome_title else { return };
        if !matches!(
            parse_title_type(self.dom.get_attribute(t, ident::TYPE)),
            TitleChromeMode::System(_)
        ) {
            return;
        }
        let has_bg = std::iter::once(t)
            .chain(self.dom.descendants_iter(t))
            .filter(|n| self.dom.node(*n).is_element())
            .any(|n| styles.get(&n).is_some_and(|s| s.background_color.a != 0));
        if has_bg {
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Warn,
                "engine.chrome",
                "type=system title content sets a `background` - DWM always paints this \
                 whole strip itself, so it's never actually shown (ADR-0058 point 10)"
                    .to_string(),
            ));
        }
    }

    /// Minimal set of restyle-flagged subtree roots - a flagged node with no
    /// flagged ancestor - in document order (sibling style sharing reads the
    /// previous sibling's *stored* style, so an earlier root must be
    /// restyled first). Empty => nothing subtree-scoped.
    ///
    /// The usual frame dirties a few nodes (a `:hover` pair, an edited
    /// attribute): those come from [`Dom::dirty_nodes`], each checked for a
    /// flagged ancestor before ordering the roots (ADR-0069). Sparse
    /// edits to siblings can use their known key order (ADR-0350).
    /// Other mass mutations take one pre-order walk, skipping covered subtrees.
    pub(crate) fn restyle_roots(&self) -> Vec<NodeId> {
        let dirty = NodeFlags::RESTYLE_SELF | NodeFlags::RESTYLE_SUBTREE;
        let recorded = self.dom.dirty_nodes();
        // Check the entire dirty list. If all entries are live ordinary
        // siblings, no flagged ancestor can exist outside this list.
        // Keep dense changes on the linear walk even in an ordered list.
        if recorded.len() > 4
            && recorded.len() <= self.dom.len() / 8
            && let Some(parent) = self.dom.parent(recorded[0])
            && self
                .dom
                .node(parent)
                .flags
                .contains(NodeFlags::CHILDREN_IN_KEY_ORDER)
            && recorded.iter().all(|&id| {
                self.dom.get(id).is_some_and(|node| {
                    node.parent == Some(parent)
                        && node.flags.contains(NodeFlags::IN_DOCUMENT)
                        && !node.flags.contains(NodeFlags::PSEUDO)
                        && node.flags.intersects(dirty)
                })
            })
        {
            let mut roots = recorded.to_vec();
            roots.sort_unstable_by_key(|&n| rwg_dom::node_key(n));
            roots.dedup();
            return roots;
        }
        if recorded.len() <= RESTYLE_ROOTS_WALK_MAX {
            let flagged = |n: NodeId| {
                self.dom.get(n).is_some_and(|x| {
                    x.flags.contains(NodeFlags::IN_DOCUMENT) && x.flags.intersects(dirty)
                })
            };
            let mut roots: Vec<NodeId> = recorded
                .iter()
                .copied()
                .filter(|&n| flagged(n) && !self.dom.ancestors(n).any(flagged))
                .collect();
            // Sorting many scattered siblings by walking the links for
            // each comparison can cross the same long list repeatedly.
            if roots.len() > 4
                && let Some(parent) = self.dom.parent(roots[0])
                && roots
                    .iter()
                    .all(|&n| self.dom.parent(n) == Some(parent) && !self.dom.is_pseudo(n))
            {
                let count = roots.len();
                roots.clear();
                roots.extend(
                    self.dom
                        .children(parent)
                        .filter(|&n| flagged(n))
                        .take(count),
                );
            } else if roots.len() > 1 {
                roots.sort_by(|&a, &b| self.dom.cmp_document_order(a, b));
                // a node cleared with `clear_flags` and dirtied again is
                // recorded twice
                roots.dedup();
            }
            return roots;
        }
        let mut roots = Vec::new();
        // Follow sibling links instead of stacking a wide parent's entire
        // child list. A marked root covers every descendant (ADR-0349).
        let mut next = Some(self.root);
        while let Some(n) = next {
            let node = self.dom.node(n);
            if node.flags.intersects(dirty) {
                roots.push(n);
            } else if let Some(first) = node.first_child {
                next = Some(first);
                continue;
            }
            next = node
                .next_sibling
                .or_else(|| self.dom.ancestors(n).find_map(|p| self.dom.next_sibling(p)));
        }
        roots
    }

    /// Recompute styles for `root` + descendants in place, reusing the rest of
    /// `self.styles`. Returns the worst change vs. the previous values, and
    /// pushes onto `changed` every element whose style changed (ADR-0173).
    pub(crate) fn restyle_subtree(
        &mut self,
        root: NodeId,
        changed: &mut Vec<NodeId>,
    ) -> Option<rwg_css::ChangeKind> {
        use rwg_css::ChangeKind;
        let chrome_title = self.chrome_title;
        let mut worst: Option<ChangeKind> = None;
        // a change on `<html>` itself restyles it and then `<body>`'s
        // subtree - never `<head>`, which isn't styled (see `restyle`)
        let (first, sub) = match self.html_element() {
            Some(h) if h == root => (Some(h), self.body()),
            _ => (None, root),
        };
        let pseudos = self.pseudos_in_play();
        let mut pending: Vec<PseudoPlan> = Vec::new();
        let mut pair = None;
        for n in first
            .into_iter()
            .chain(std::iter::once(sub))
            .chain(self.dom.descendants_iter(sub))
        {
            let Some(el) = self.dom.node(n).as_element() else {
                continue;
            };
            if el.name == ident::IMG && !self.styles.contains_key(&n) {
                self.pending_images.insert(n, self.source_url(n));
            }
            if Some(n) == first {
                // `rem` in `<html>`'s own declarations: the initial size
                self.stylist.root_font_size = rwg_css::properties::INITIAL_FONT_SIZE;
            }
            let new_rc = match self.try_share_style(n, el, &self.styles, &mut pair) {
                Some(shared) => shared,
                None => {
                    // parent style is already up to date (ancestor of `root`, a
                    // sibling subtree not touched here, or `root`'s new value)
                    let parent_style: Option<Rc<ComputedStyle>> = self
                        .dom
                        .parent(n)
                        .and_then(|p| self.styles.get(&p))
                        .cloned();
                    let mut cs = self.cascade_element(n, parent_style.as_deref(), &self.styles);
                    if Some(n) == first {
                        cs.inh_mut().root_font_size = cs.font_size;
                    }
                    self.style_pool.intern(cs)
                }
            };
            if Some(n) == first {
                // `rem` below `<html>` is its font size (ADR-0159)
                self.stylist.root_font_size = new_rc.font_size;
            }
            // transitions (ADR-0094) - skipped outright while nothing in the
            // document transitions, or this element has nothing declared or
            // running (ADR-0106)
            let new_rc = if self.animations.idle(n, &new_rc) {
                new_rc
            } else {
                let old = self.styles.get(&n).cloned();
                let start = self.starting_style(n, old.as_ref(), &new_rc, &self.styles);
                let old = start.or(old);
                let old = self.measured_auto_sizes(n, old.as_ref(), &new_rc).or(old);
                let ctx = crate::animation::UpdateCtx {
                    stylist: &self.stylist,
                    parent_fs: self
                        .dom
                        .parent(n)
                        .and_then(|p| self.styles.get(&p))
                        .map_or(self.stylist.root_font_size, |s| s.font_size),
                };
                self.animations.update(n, old.as_ref(), new_rc, &ctx)
            };
            let kind = match self.styles.get(&n) {
                Some(old) if Rc::ptr_eq(old, &new_rc) => None,
                Some(old) => {
                    // a paint-only `transform` change moves where the box is
                    // hit without any relayout
                    let moved = transform_differs(old, &new_rc);
                    if moved {
                        *self.hit_bounds.get_mut() = None;
                    }
                    // ink the old style painted outside the border box (a
                    // focus ring / shadow this restyle may remove), or where
                    // its old transform put it: it must be repainted even if
                    // the new style doesn't reach it
                    let overflow = rwg_paint::ink_overflow(old);
                    if moved || overflow != rwg_geom::Edges::ZERO {
                        if let Some(b) = self.layout.get(n) {
                            self.stale_ink
                                .push((n, rwg_paint::ink_bounds(old, b.border_box)));
                        } else {
                            // an inline element: its boxes on its lines
                            // (ADR-0235)
                            for r in self.inline_box_rects(n) {
                                self.stale_ink.push((n, r.inflate(overflow)));
                            }
                        }
                    }
                    self.style_change(n, old, &new_rc)
                }
                None => Some(ChangeKind::Layout), // new element
            };
            if pseudos {
                self.plan_pseudos(n, &new_rc, &self.styles, &mut pending);
            }
            self.styles.insert(n, new_rc);
            if kind.is_some() {
                changed.push(n);
            }
            worst = worst.max(kind);
        }
        if !pending.is_empty() {
            let mut styles = std::mem::take(&mut self.styles);
            worst = worst.max(self.apply_pseudos(pending, &mut styles, None, changed));
            self.styles = styles;
        }
        self.warn_if_chrome_title_has_background(chrome_title, &self.styles);
        self.invalidate_virtual_styles(root);
        worst
    }

    /// Worst `ChangeKind` between the previous per-element styles and the ones
    /// [`restyle`](Self::restyle) just produced. A changed key set (elements
    /// added / removed) counts as `Layout`.
    /// `old.diff_kind(new)` for the element `n`, but a layout change when
    /// `n` starts or stops containing `position: fixed` boxes and has some
    /// below it (ADR-0177): they move between the page and the window. A
    /// `:hover { transform }` on a card with none stays paint-only; the
    /// subtree is looked at only when that changes.
    pub(crate) fn style_change(
        &self,
        n: NodeId,
        old: &ComputedStyle,
        new: &ComputedStyle,
    ) -> Option<rwg_css::ChangeKind> {
        let kind = old.diff_kind(new);
        #[cfg(feature = "table")]
        if kind == Some(rwg_css::ChangeKind::Layout) {
            self.invalidate_table_heights_for_style(n);
        }
        if kind == Some(rwg_css::ChangeKind::Paint)
            && old.contains_fixed() != new.contains_fixed()
            && self.dom.descendants_iter(n).any(|d| {
                self.styles
                    .get(&d)
                    .is_some_and(|s| s.position == rwg_css::properties::Position::Fixed)
            })
        {
            return Some(rwg_css::ChangeKind::Layout);
        }
        kind
    }

    pub(crate) fn max_style_change(
        &self,
        prev: &NodeMap<Rc<ComputedStyle>>,
    ) -> Option<rwg_css::ChangeKind> {
        use rwg_css::ChangeKind;
        if self.styles.len() != prev.len() {
            return Some(ChangeKind::Layout);
        }
        let mut worst: Option<ChangeKind> = None;
        for (id, new) in &self.styles {
            let Some(old) = prev.get(id) else {
                return Some(ChangeKind::Layout);
            };
            if Rc::ptr_eq(old, new) {
                continue;
            }
            if let Some(k) = self.style_change(*id, old, new) {
                worst = worst.max(Some(k));
                if worst == Some(ChangeKind::Layout) {
                    return worst;
                }
            }
        }
        worst
    }
}
