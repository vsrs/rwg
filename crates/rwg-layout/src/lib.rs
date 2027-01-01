//! `rwg-layout` - turn a styled DOM subtree into positioned boxes.
//!
//! v1 uses **taffy** for block + flex + grid. Design notes / roadmap for adding
//! non-standard flow modes: `../../docs/architecture.md` section 7,
//! `../../docs/adrs/ADR-0004.md`.
//!
//! [`layout_subtree`] builds a fresh tree, solves it with taffy's algorithms,
//! and collects absolute [`BoxLayout`]s. The tree is rwg's own (`tree`, a
//! flat `Vec` implementing taffy's layout traits, ADR-0080), not
//! `taffy::TaffyTree`. All taffy-version glue is isolated in
//! `taffy_adapter` (pinned to taffy 0.14, ADR-0014). `style_of` supplies
//! borrowed `&ComputedStyle` values. Inline runs and output fragments need
//! owned styles: `StyleRcs` clones each required style once per borrowed
//! address within a layout call, then shares that copy through `Rc`s
//! (ADR-0087). The engine's intern pool lets equal styles reuse the same
//! address (ADR-0027).
//!
//! An element whose children are all inline-level establishes an inline
//! formatting context: its content is line-broken by [`inline::layout_inline`]
//! (styled runs, `<br>`, `white-space`, `text-align`, mixed font sizes) and the
//! positioned fragments are read with [`LayoutTree::inline_of`] for paint. Line
//! breaking is memoised per leaf within a pass, and the page-scrollbar gutter
//! re-solve reuses the same taffy tree - see ADR-0026 and the P1.4-rest notes
//! in ADR-0025 / `../../docs/benchmarks.md`.
//!
//! An `inline-block` / `inline-flex` / `inline-grid` or replaced element in
//! an inline formatting context is an **atomic inline box** (ADR-0139): laid
//! out on its own first (shrink-to-fit), it enters the line as one unit, and
//! its subtree is moved to where the line put it.
//!
//! v1 slice limitations (see `../../docs/progress.md`):
//! * an atomic box's shrink-to-fit width is capped by the viewport, not by
//!   its containing block, and its percentages resolve against the viewport.
//! * `display: grid` maps to taffy grid - `grid-template-columns/rows`
//!   (`<len>` / `%` / `fr` / `auto` / `min|max-content`, `repeat()`),
//!   `grid-auto-flow`, `grid-column/row` (line + `span`), `gap`. Not modelled:
//!   `minmax()`, `fit-content()`, named lines / areas, `auto-fill/fit`,
//!   subgrid, `grid-auto-columns/rows`.
//! * relative lengths (`em`, `vw`, ...) are pre-resolved to px here.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

#[cfg(feature = "tree")]
use rwg_css::ident;
pub mod bidi;
mod build;
pub mod frameset;
pub mod inline;
pub mod marker;
#[cfg(feature = "tree")]
mod native_tree;
mod retained;
#[cfg(feature = "table")]
pub mod table;
mod taffy_adapter;
mod text;
mod tree;

use build::*;
pub use build::{checkable_baseline, input_button_label};
pub use retained::LayoutCache;
use retained::Prepared;
pub use text::*;

use rwg_css::properties::{ComputedStyle, Display as CssDisplay, Overflow as CssOverflow};
use rwg_css::values::LengthValue;
use rwg_dom::{Dom, InputKind, NodeId as DomId, NodeKind, NodeMap};
use rwg_geom::{Edges, Rect, Size};

use taffy::prelude::*;
use taffy::{Overflow as TafOverflow, Point as TafPoint, Style};
use tree::{CalcTable, LayoutArena};

/// All taffy-version-specific glue is in `taffy_adapter`; re-export the pieces
/// callers need.
pub use taffy_adapter::gutter_total;

/// Resolve a replaced element's natural (intrinsic) size from the URL it
/// loads, given exactly as authored (an `<img src>`). `None` while still
/// loading (or after a failed load/decode) - same contract as
/// `rwg_paint::ImageOf`, and wired to the same per-URL decode cache
/// (`Document::resource`, ADR-0042): an `<img>` with no explicit
/// width/height stays 0x0 until the resource resolves, then a forced
/// relayout (any resource completion dirties layout, not just paint - see
/// `rwg-engine::poll_resources`) picks up its real size.
pub type NaturalSizeOf<'a> = &'a dyn Fn(&str) -> Option<Size>;

/// Final geometry of one box, in **absolute** engine pixels.
#[derive(Clone, Copy, Debug, Default)]
pub struct BoxLayout {
    /// border-box rectangle
    pub border_box: Rect,
    /// content-box rectangle: border-box deflated by border + padding **and by
    /// the reserved scrollbar gutter** (so it's the true visible content area).
    pub content_box: Rect,
    pub border: Edges,
    pub padding: Edges,
    pub margin: Edges,
    /// reserved scrollbar gutter (`right` / `bottom`; `left` / `bottom` in a
    /// right-to-left box, ADR-0202), in px
    pub scrollbar: Edges,
    /// size of the scrollable content (>= content_box size for overflowing boxes)
    pub scroll_size: Size,
    /// paint / hit-test order within the tree (higher = on top)
    pub order: u32,
}

#[cfg(feature = "frame-probe")]
#[derive(Clone, Debug, Default)]
#[doc(hidden)]
pub struct LayoutProbe {
    pub prepare: std::time::Duration,
    pub solve: std::time::Duration,
    pub finish: std::time::Duration,
    pub mapped: usize,
    pub solves: usize,
    pub cached_path: bool,
    pub reused: bool,
}

/// Result of a layout pass: absolute geometry for every laid-out DOM node.
/// The maps are private: read through [`get`](Self::get),
/// [`inline_of`](Self::inline_of) and [`iter`](Self::iter); combine trees
/// with [`absorb`](Self::absorb) / [`remove_all_of`](Self::remove_all_of).
#[derive(Clone, Debug, Default)]
pub struct LayoutTree {
    /// Temporary opt-branch counters for this tree's own layout pass.
    /// Absorbing another tree leaves the primary page sample intact.
    #[cfg(feature = "frame-probe")]
    #[doc(hidden)]
    pub probe: LayoutProbe,
    #[cfg(feature = "tree")]
    pub native_rows: NodeMap<NativeRow>,
    boxes: NodeMap<BoxLayout>,
    /// positioned text fragments for elements that establish an inline
    /// formatting context (see [`inline`]); keyed by the element id.
    inline: retained::Inlines,
    /// list items' markers (ADR-0172), keyed by the item
    markers: NodeMap<marker::Marker>,
    /// how far each stuck `position: sticky` box is moved right now
    /// (ADR-0174) - set by the engine from the scroll state, not by layout
    sticky: NodeMap<rwg_geom::Point>,
    pub root: Option<DomId>,
    /// total content size of the root (useful as document size)
    pub root_size: Size,
    /// width reserved off the viewport for the page scrollbar (0 if none); the
    /// laid-out content already reflowed around it.
    pub page_gutter: f32,
    /// height reserved off the viewport's bottom for the page's horizontal
    /// scrollbar (0 if none; ADR-0218)
    pub page_gutter_h: f32,
    /// The styles the lines copied (`TextFragment::style`) are still their
    /// elements' styles (ADR-0176). Set by layout; the engine clears it
    /// once a style may have changed without rebuilding the lines, including
    /// lines retained across resize, and paint then looks each style up.
    pub styles_fresh: bool,
}

/// A native item's own caption, independent of its expanded child group.
#[cfg(feature = "tree")]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeRow {
    pub row: Rect,
    pub content: Rect,
    pub inner: Rect,
    pub expander: Rect,
}

impl LayoutTree {
    pub fn get(&self, id: DomId) -> Option<&BoxLayout> {
        self.boxes.get(&id)
    }

    /// Fit an independently measured view's visual frame to its final surface.
    /// Preserve descendant positions and inline fragments: measurement slack
    /// belongs inside the frame, not outside its border. This does not reflow
    /// content; the caller must first lay it out at the surface's viewport.
    pub fn fit_surface_frame(&mut self, id: DomId, size: Size) {
        let Some(b) = self.boxes.get_mut(&id) else {
            return;
        };
        let dw = size.w - b.border_box.right();
        let dh = size.h - b.border_box.bottom();
        b.border_box.w = (b.border_box.w + dw).max(0.0);
        b.border_box.h = (b.border_box.h + dh).max(0.0);
        b.content_box.w = (b.content_box.w + dw).max(0.0);
        b.content_box.h = (b.content_box.h + dh).max(0.0);
        b.scroll_size.w = b.scroll_size.w.max(b.content_box.w);
        b.scroll_size.h = b.scroll_size.h.max(b.content_box.h);
    }
    pub fn inline_of(&self, id: DomId) -> Option<&inline::InlineLayout> {
        self.inline.get(&id)
    }

    /// The first line's baseline in `id`'s subtree, in the boxes'
    /// coordinates: its own first line's, else that of the first box under
    /// it, in document order, that holds lines (ADR-0193).
    pub fn first_baseline(&self, dom: &Dom, id: DomId) -> Option<f32> {
        std::iter::once(id)
            .chain(dom.descendants_iter(id))
            .find_map(|n| {
                Some(self.boxes.get(&n)?.content_box.y + self.inline.get(&n)?.first_baseline?)
            })
    }

    /// Shift every box by `(dx, dy)`. Inline fragments are stored relative to
    /// their block's content box, so they move with it for free. Used to lay a
    /// subtree out in its own viewport and then place it (ADR-0059).
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let d = rwg_geom::Point::new(dx, dy);
        #[cfg(feature = "tree")]
        for r in self.native_rows.values_mut() {
            r.row = r.row.translate(d);
            r.content = r.content.translate(d);
            r.inner = r.inner.translate(d);
            r.expander = r.expander.translate(d);
        }
        for b in self.boxes.values_mut() {
            b.border_box = b.border_box.translate(d);
            b.content_box = b.content_box.translate(d);
        }
        for m in self.markers.values_mut() {
            m.rect = m.rect.translate(d);
        }
    }

    /// Move `other`'s boxes and inline layouts into `self` (a separately laid
    /// out, disjoint subtree - ADR-0059). `root`, `root_size` and
    /// `page_gutter` stay `self`'s.
    pub fn absorb(&mut self, other: LayoutTree) {
        #[cfg(feature = "tree")]
        self.native_rows.extend(other.native_rows);
        self.boxes.extend(other.boxes);
        self.inline.extend(other.inline);
        self.markers.extend(other.markers);
    }

    /// The marker of the list item `id` (ADR-0172).
    pub fn marker_of(&self, id: DomId) -> Option<&marker::Marker> {
        self.markers.get(&id)
    }

    /// How far the `position: sticky` box `id` is moved from where layout
    /// put it (ADR-0174); zero when it isn't stuck.
    pub fn sticky_offset(&self, id: DomId) -> rwg_geom::Point {
        if self.sticky.is_empty() {
            return rwg_geom::Point::ZERO; // no lookup on the hit-test path
        }
        self.sticky
            .get(&id)
            .copied()
            .unwrap_or(rwg_geom::Point::ZERO)
    }

    /// Whether any box is stuck right now (ADR-0174).
    pub fn has_sticky(&self) -> bool {
        !self.sticky.is_empty()
    }

    /// Set `id`'s sticky offset (zero removes it); whether it changed.
    pub fn set_sticky_offset(&mut self, id: DomId, d: rwg_geom::Point) -> bool {
        let old = self.sticky_offset(id);
        if d == rwg_geom::Point::ZERO {
            self.sticky.remove(&id);
        } else {
            self.sticky.insert(id, d);
        }
        old != d
    }

    /// Forget a separately laid out subtree before replacing its geometry.
    /// A box that no longer participates must not retain its previous size.
    pub fn remove_nodes(&mut self, nodes: impl Iterator<Item = DomId>) {
        for id in nodes {
            #[cfg(feature = "tree")]
            self.native_rows.remove(&id);
            self.boxes.remove(&id);
            self.inline.remove(&id);
            self.markers.remove(&id);
            self.sticky.remove(&id);
        }
    }

    /// Take out every box and inline layout `other` has: what an
    /// [`absorb`](Self::absorb) of it put in.
    pub fn remove_all_of(&mut self, other: &LayoutTree) {
        #[cfg(feature = "tree")]
        for k in other.native_rows.keys() {
            self.native_rows.remove(k);
        }
        for k in other.boxes.keys() {
            self.boxes.remove(k);
        }
        for k in other.inline.keys() {
            self.inline.remove(k);
        }
        for k in other.markers.keys() {
            self.markers.remove(k);
        }
    }

    /// Every laid-out node and its box, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (DomId, &BoxLayout)> {
        self.boxes.iter().map(|(&id, b)| (id, b))
    }
}

/// The page scrollbar a layout may reserve room for (ADR-0086).
#[derive(Clone, Copy)]
pub struct PageGutter<'a> {
    /// its `scrollbar-*` style (`gutter_total`)
    pub style: &'a ComputedStyle,
    /// the last layout of this page reserved it: start with it
    pub reserved_last_time: bool,
    /// the same for the horizontal bar's (ADR-0218)
    pub reserved_h_last_time: bool,
    /// the page's `scrollbar-gutter` (ADR-0088)
    pub mode: rwg_css::properties::ScrollbarGutter,
    /// a right-to-left page: its vertical bar's room is on the left
    /// (ADR-0202)
    pub rtl: bool,
}

impl<'a> PageGutter<'a> {
    /// A first layout: no history, `scrollbar-gutter: auto`.
    pub fn new(style: &'a ComputedStyle) -> Self {
        PageGutter {
            style,
            reserved_last_time: false,
            reserved_h_last_time: false,
            mode: rwg_css::properties::ScrollbarGutter::Auto,
            rtl: false,
        }
    }
}

/// Compute layout of the subtree rooted at `root` (a DOM element) into a
/// `width x height` viewport. `style_of` must return the computed style for
/// every element in the subtree.
///
/// When `page_gutter` is `Some` and the laid-out root overflows the viewport
/// vertically, `gutter_total(style)` px are reserved off the width and the
/// **same taffy tree is re-solved** (no rebuild) so content reflows around the
/// page scrollbar; the reserved amount is reported as [`LayoutTree::page_gutter`].
/// [`PageGutter::reserved_last_time`] lets a relayout start with the gutter
/// and skip that second solve while the page still overflows (ADR-0086).
/// An auto-height column whose gaps alone overflow can do this on first layout too.
/// Overflowing the width, the page reserves as much off the viewport's
/// bottom for a horizontal bar, the same way ([`LayoutTree::page_gutter_h`],
/// ADR-0218).
pub fn layout_subtree<'s, S, M>(
    dom: &Dom,
    root: DomId,
    viewport: Size,
    style_of: S,
    measure: M,
    page_gutter_spec: Option<PageGutter<'_>>,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> LayoutTree
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
{
    layout_subtree_with_containers(
        dom,
        root,
        viewport,
        style_of,
        measure,
        page_gutter_spec,
        natural_size_of,
        |_| None,
    )
}

/// [`layout_subtree`] with prepared-tree reuse between viewport changes.
/// The caller must invalidate `cache` as described by [`LayoutCache`].
#[allow(clippy::too_many_arguments)]
pub fn layout_subtree_cached<'s, S, M>(
    dom: &Dom,
    root: DomId,
    viewport: Size,
    style_of: S,
    measure: M,
    page_gutter_spec: Option<PageGutter<'_>>,
    natural_size_of: Option<NaturalSizeOf<'_>>,
    cache: &mut LayoutCache,
) -> LayoutTree
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
{
    layout_impl(
        dom,
        root,
        viewport,
        style_of,
        measure,
        page_gutter_spec,
        natural_size_of,
        |_| None,
        false,
        Some(cache),
    )
}

/// Same as [`layout_subtree`], but `container_box_of(id)` supplies `id`'s
/// content-box size from the *last completed* layout pass (ADR-0054) - used
/// to resolve `cq*` length units and `@container` queries in `id`'s subtree
/// when `id` itself has `container-type` set. `layout_subtree` is a thin
/// wrapper passing `|_| None` (no container-query support), so a caller that
/// never uses the feature pays nothing extra.
#[allow(clippy::too_many_arguments)]
pub fn layout_subtree_with_containers<'s, S, M, C>(
    dom: &Dom,
    root: DomId,
    viewport: Size,
    style_of: S,
    measure: M,
    page_gutter_spec: Option<PageGutter<'_>>,
    natural_size_of: Option<NaturalSizeOf<'_>>,
    container_box_of: C,
) -> LayoutTree
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    layout_impl(
        dom,
        root,
        viewport,
        style_of,
        measure,
        page_gutter_spec,
        natural_size_of,
        container_box_of,
        false,
        None,
    )
}

/// Lay out the `position: fixed` box `root` against a `viewport`-sized
/// containing block at the origin (ADR-0177): its insets, its percentages
/// and a shrink-to-fit `width: auto` resolve as an absolutely positioned
/// box's would. `container_box_of` as in [`layout_subtree_with_containers`].
pub fn layout_positioned<'s, S, M, C>(
    dom: &Dom,
    root: DomId,
    viewport: Size,
    style_of: S,
    measure: M,
    natural_size_of: Option<NaturalSizeOf<'_>>,
    container_box_of: C,
) -> LayoutTree
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    layout_impl(
        dom,
        root,
        viewport,
        style_of,
        measure,
        None,
        natural_size_of,
        container_box_of,
        true,
        None,
    )
}

/// The page's initial containing block: as wide as the page is laid out
/// (the gutter comes off), `h` high - the viewport's height, less a
/// horizontal bar's (ADR-0218).
fn icb_style(h: f32) -> Style {
    Style {
        display: Display::Block,
        size: TafSize {
            width: Dimension::auto(),
            height: Dimension::length(h),
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_impl<'s, S, M, C>(
    dom: &Dom,
    root: DomId,
    viewport: Size,
    style_of: S,
    mut measure: M,
    page_gutter_spec: Option<PageGutter<'_>>,
    natural_size_of: Option<NaturalSizeOf<'_>>,
    container_box_of: C,
    positioned: bool,
    mut cache: Option<&mut LayoutCache>,
) -> LayoutTree
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    // A provider that opts out has no pass-local shapes. Let it handle
    // measurements directly instead of probing both caches per text item.
    let mut pass;
    let measure: &mut dyn TextMeasure = if measure.cache_shaping() {
        pass = text::PassText::new(&mut measure);
        &mut pass
    } else {
        &mut measure
    };
    #[cfg(feature = "frame-probe")]
    let started = std::time::Instant::now();
    let page = page_gutter_spec.is_some() && !positioned;
    let text_key = measure.layout_cache_key();
    let retain_requested = cache.as_deref().is_some_and(|c| c.wants_cache(viewport));
    let previous = cache.as_deref_mut().and_then(|c| {
        let text_edit = c.is_text_edit(dom);
        let mut p = c.prepared.take()?;
        let eligible = c.valid
            && page
            && if text_edit {
                // Only the recorded writes separate the two revisions. Use
                // the same viewport, backend and containment proof as moves.
                p.inputs_epoch = dom.layout_inputs_epoch();
                p.reorder(dom, root, viewport, style_of, text_key, &c.reorders)
                    && c.labels
                        .iter()
                        .all(|&id| p.edit_label(dom, id, style_of, measure).is_some())
            } else if c.reorders.is_empty() {
                p.can_resize(dom, root, viewport, style_of, text_key)
            } else {
                p.reorder(dom, root, viewport, style_of, text_key, &c.reorders)
            };
        eligible.then_some(p)
    });
    let reused = previous.is_some();
    let mut prepared = match previous {
        Some(p) => *p,
        None => {
            let mut build = || -> Option<Prepared> {
                let mut taffy: LayoutArena<Leaf> = LayoutArena::new();
                // the pass's `calc()` values, behind the handles in taffy styles
                let calcs = CalcTable::default();
                // owned style copies for inline runs, one per distinct style
                let rcs = StyleRcs::default();
                #[cfg(feature = "table")]
                if page
                    && !retain_requested
                    && let Some(key) = text_key
                    && let Some(c) = cache.as_deref_mut()
                    && c.last_viewport.is_some()
                {
                    rcs.2.cell_backend.set(Some(key));
                    rcs.2
                        .cells
                        .replace(c.cells.take().filter(|v| v.backend == key));
                }
                // The page sits in a viewport-sized initial containing block (ADR-0183):
                // it places the root's margins, and the out-of-flow boxes no ancestor
                // takes. Any other pass's root is their containing block itself.
                let page = page_gutter_spec.is_some() && !positioned;
                if page {
                    if let Some(e) = dom.node(root).as_element() {
                        let own = contains_out_of_flow(root, style_of(root), &e.name, None);
                        let mut initial = Vec::new();
                        if !own.0 || !own.1 {
                            let blocks =
                                out_of_flow_of(dom, root, style_of, (!own.0, !own.1), &mut initial);
                            taffy.reserve_blocks(blocks);
                        }
                        rcs.2.placed.borrow_mut().extend(initial.iter().copied());
                        *rcs.2.initial.borrow_mut() = initial;
                    }
                } else {
                    rcs.2.root.set(Some(root));
                }
                let mut map: NodeMap<taffy::NodeId> = Default::default();
                // (container taffy node, dom id) for elements collapsed to a single text run
                let mut text_boxes: Vec<(taffy::NodeId, DomId)> = Vec::new();
                // (taffy node, dom id) for `overflow: auto` containers - candidates for
                // conditional gutter reservation in pass 2.
                let mut auto_scroll: Vec<(taffy::NodeId, DomId)> = Vec::new();
                // atomic inline boxes' own layouts, by element (ADR-0139)
                let mut atoms: NodeMap<LayoutTree> = Default::default();

                let vp = viewport;
                let root_node = build_node(
                    dom,
                    root,
                    style_of,
                    vp,
                    None,
                    container_box_of,
                    measure,
                    &mut taffy,
                    &calcs,
                    &rcs,
                    &mut map,
                    &mut text_boxes,
                    natural_size_of,
                    &mut atoms,
                )?;
                // the containing block a positioned root is placed in; `collect` starts
                // at the root, so its offset in this box is where it lands
                let taffy_root = if positioned {
                    let cb = Style {
                        display: Display::Block,
                        size: TafSize {
                            width: Dimension::length(viewport.w),
                            height: Dimension::length(viewport.h),
                        },
                        ..Default::default()
                    };
                    taffy.new_with_children(cb, &[root_node])
                } else if page {
                    // as wide as the page is laid out (the gutter comes off), as high as
                    // the viewport
                    let initial = rcs.2.initial.borrow().clone();
                    let mut children: smallvec::SmallVec<[taffy::NodeId; 4]> =
                        smallvec::smallvec![root_node];
                    for c in initial {
                        if let Some(tn) = build_node(
                            dom,
                            c,
                            style_of,
                            vp,
                            None,
                            container_box_of,
                            measure,
                            &mut taffy,
                            &calcs,
                            &rcs,
                            &mut map,
                            &mut text_boxes,
                            natural_size_of,
                            &mut atoms,
                        ) {
                            children.push(tn);
                        }
                    }
                    taffy.new_with_children(icb_style(viewport.h), &children)
                } else {
                    root_node
                };
                for (&id, &tn) in &map {
                    if dom.node(id).is_element() {
                        let cs = style_of(id);
                        // an `overlay` bar never takes room, so it's never promoted
                        // (ADR-0088)
                        if (cs.overflow_x == CssOverflow::Auto
                            || cs.overflow_y == CssOverflow::Auto)
                            && cs.rare().scrollbar_gutter
                                != rwg_css::properties::ScrollbarGutter::Overlay
                        {
                            auto_scroll.push((tn, id));
                        }
                    }
                }

                let auto_styles = auto_scroll
                    .iter()
                    .filter(|_| retain_requested)
                    .map(|&(n, _)| (n, taffy.style(n).clone()))
                    .collect();
                let reusable = atoms.is_empty();
                let containing = if retain_requested {
                    retained::page_elements(dom, root, &map)
                        .filter(|&n| style_of(n).contains_fixed())
                        .collect()
                } else {
                    Default::default()
                };
                Some(Prepared {
                    taffy,
                    calcs,
                    rcs,
                    map,
                    text_boxes,
                    auto_scroll,
                    auto_styles,
                    atoms,
                    root_node,
                    taffy_root,
                    viewport,
                    text_key,
                    root,
                    reusable,
                    containing,
                    lines: Default::default(),
                    inputs_epoch: dom.layout_inputs_epoch(),
                })
            };
            let Some(p) = build() else {
                return LayoutTree::default();
            };
            p
        }
    };
    let retain_lines = retain_requested
        && text_key.is_some()
        && prepared.reusable
        && (reused
            || cache.as_deref().is_none_or(|c| {
                c.reorders.is_empty()
                    || prepared.reorder(dom, root, viewport, style_of, text_key, &c.reorders)
            }));
    if let Some(c) = cache.as_deref_mut() {
        c.reorders.clear();
        c.labels.clear();
    }
    if retain_lines && page {
        prepared.taffy.retain(|leaf| {
            if let Leaf::Inline { items, .. } = leaf {
                items.shrink_to_fit();
            }
        });
    }
    let Prepared {
        taffy,
        calcs,
        rcs,
        map,
        text_boxes,
        auto_scroll,
        auto_styles,
        atoms,
        root_node,
        taffy_root,
        lines,
        ..
    } = &mut prepared;
    for (n, style) in auto_styles.iter() {
        taffy.set_style(*n, style.clone());
    }
    let (root_node, taffy_root) = (*root_node, *taffy_root);
    let vp = viewport;
    // The initial containing block follows the viewport; its children keep
    // their taffy caches unless their actual available space changes.
    if page {
        taffy.set_style(taffy_root, icb_style(vp.h));
    }

    // the page's height: the viewport's, less a horizontal bar's (ADR-0218)
    let mut cur_h = vp.h;
    let avail_of = |w: f32, h: f32| TafSize {
        width: AvailableSpace::Definite(w),
        height: AvailableSpace::Definite(h),
    };
    #[cfg(feature = "frame-probe")]
    let solving = std::time::Instant::now();
    #[cfg(feature = "frame-probe")]
    let solves = std::cell::Cell::new(0);
    let run_layout = |taffy: &mut LayoutArena<Leaf>,
                      measure: &mut dyn TextMeasure,
                      avail: TafSize<AvailableSpace>| {
        #[cfg(feature = "frame-probe")]
        solves.set(solves.get() + 1);
        #[cfg(test)]
        if page {
            tests::PAGE_SOLVES.set(tests::PAGE_SOLVES.get() + 1);
        }
        taffy_adapter::compute_layout(taffy, taffy_root, avail, calcs, |known, available, ctx| {
            measure_leaf(&mut *measure, known, available, ctx)
        });
    };

    // Page scrollbar: if the root overflows the viewport height, reserve the
    // page gutter off the width and re-solve on the same tree. The root's
    // whole extent (its box plus whatever overflows it) must exceed the
    // viewport - internal overflow that still fits (a line box taller than
    // its fixed-height parent, say) needs no page bar.
    let overflows = |taffy: &LayoutArena<Leaf>, h: f32| {
        // the root's whole extent, its margins included (ADR-0183)
        let l = taffy.layout(root_node);
        l.location.y + l.size.height + l.scroll_height() + l.margin.bottom > h + 0.5
    };
    // and across: wider than the width it was laid out at (ADR-0218)
    let overflows_x = |taffy: &LayoutArena<Leaf>, w: f32| {
        let l = taffy.layout(root_node);
        l.location.x + l.size.width + l.scroll_width() + l.margin.right > w + 0.5
    };
    use rwg_css::properties::ScrollbarGutter as Mode;
    let gutter = page_gutter_spec
        .map(|pg| (gutter_total(pg.style), pg.reserved_last_time, pg.mode))
        .filter(|&(g, _, _)| g > 0.5 && vp.w > g);
    // the horizontal bar's room: as the vertical's, never with `overlay`;
    // the last layout's starts this one
    let gutter_h = gutter
        .filter(|&(g, _, mode)| mode != Mode::Overlay && vp.h > g)
        .map(|(g, _, _)| g);
    let mut page_gutter_h = 0.0f32;
    if let Some(g) = gutter_h
        && page_gutter_spec.is_some_and(|pg| pg.reserved_h_last_time)
    {
        page_gutter_h = g;
        cur_h = vp.h - g;
        taffy.set_style(taffy_root, icb_style(cur_h));
    }
    let mut page_gutter = 0.0f32;
    let mut cur_w = vp.w;
    // `stable both-edges`: the content moves right by a gutter (ADR-0088)
    let mut shift = 0.0f32;
    match gutter {
        // `overlay` (ADR-0088): the bar never takes room - one solve at the
        // full width, the bar drawn over the content
        None | Some((_, _, Mode::Overlay)) => {
            run_layout(taffy, measure, avail_of(vp.w, cur_h));
        }
        // `stable`: the room is always there - one solve, and no reflow
        // when the page starts or stops overflowing
        Some((g, _, mode @ (Mode::Stable | Mode::StableBothEdges))) => {
            let both = mode == Mode::StableBothEdges && vp.w > 2.0 * g;
            if both {
                shift = g;
            }
            page_gutter = g;
            cur_w = vp.w - if both { 2.0 * g } else { g };
            run_layout(taffy, measure, avail_of(cur_w, cur_h));
        }
        // the last layout reserved it, or `predict` guesses it will be
        // needed: start there, as browsers do - one solve while the page
        // still overflows (ADR-0086)
        // Only skip full-width measurement for deterministic text backends.
        Some((g, last, mode))
            if last
                || mode == Mode::Predict
                || (page && text_key.is_some() && taffy.column_gaps_overflow(root_node, cur_h)) =>
        {
            run_layout(taffy, measure, avail_of(vp.w - g, cur_h));
            if overflows(taffy, cur_h) {
                page_gutter = g;
                cur_w = vp.w - g;
            } else {
                // it fits now: without the gutter - unless the full width
                // overflows after all (a width-dependent height), which is
                // what the full-first order below would end with too
                run_layout(taffy, measure, avail_of(vp.w, cur_h));
                if overflows(taffy, cur_h) {
                    page_gutter = g;
                    cur_w = vp.w - g;
                    run_layout(taffy, measure, avail_of(cur_w, cur_h));
                }
            }
        }
        Some((g, _, _)) => {
            run_layout(taffy, measure, avail_of(vp.w, cur_h));
            if overflows(taffy, cur_h) {
                page_gutter = g;
                cur_w = vp.w - g;
                run_layout(taffy, measure, avail_of(cur_w, cur_h));
            }
        }
    }

    // The horizontal bar (ADR-0218): a page wider than its width takes the
    // bar's height off the bottom and is solved again - and if it now
    // overflows that lower height, with the vertical bar too. Started with
    // it and no longer wide: solved again without. Only ever one way per
    // layout, so the bars can't flip back and forth.
    if let Some(g) = gutter_h {
        let wide = overflows_x(taffy, cur_w);
        if wide && page_gutter_h == 0.0 {
            page_gutter_h = g;
            cur_h = vp.h - g;
            taffy.set_style(taffy_root, icb_style(cur_h));
            run_layout(taffy, measure, avail_of(cur_w, cur_h));
            if let Some((gv, _, _)) = gutter
                && page_gutter == 0.0
                && overflows(taffy, cur_h)
            {
                page_gutter = gv;
                cur_w = vp.w - gv;
                run_layout(taffy, measure, avail_of(cur_w, cur_h));
            }
        } else if !wide && page_gutter_h > 0.0 {
            page_gutter_h = 0.0;
            cur_h = vp.h;
            taffy.set_style(taffy_root, icb_style(cur_h));
            run_layout(taffy, measure, avail_of(cur_w, cur_h));
        }
    }

    // Pass 2b: promote `overflow: auto` axes that actually overflow to
    // `Overflow::Scroll` so taffy reserves the scrollbar gutter (the classic
    // reserved-space model desktop browsers use).
    // A bar on one axis can make the other axis overflow. Two bounded
    // promotion rounds cover both directions without an unbounded fixed
    // point: each round can add the next axis, then re-solve.
    for _ in 0..2 {
        let mut changed_any = false;
        for &(tn, id) in auto_scroll.iter() {
            let l = taffy.layout(tn);
            let (over_x, over_y) = taffy_adapter::axis_overflows(l);
            let css = style_of(id);
            let mut st = taffy.style(tn).clone();
            let mut changed = false;
            if css.overflow_y == CssOverflow::Auto && st.overflow.y == TafOverflow::Hidden && over_y
            {
                st.overflow.y = TafOverflow::Scroll;
                changed = true;
            }
            // `predict` started with the gutter (ADR-0088): drop it if the
            // content fits after all
            // (a gutter width left on an axis that isn't `Scroll` takes no room)
            if taffy_adapter::predicted_gutter(css)
                && st.overflow.y == TafOverflow::Scroll
                && !over_y
            {
                st.overflow.y = TafOverflow::Hidden;
                changed = true;
            }
            if css.overflow_x == CssOverflow::Auto && st.overflow.x == TafOverflow::Hidden && over_x
            {
                st.overflow.x = TafOverflow::Scroll;
                changed = true;
            }
            if changed {
                st.scrollbar_width = gutter_total(css);
                taffy.set_style(tn, st);
                changed_any = true;
            }
        }
        if !changed_any {
            break;
        }
        run_layout(taffy, measure, avail_of(cur_w, cur_h));
    }

    #[cfg(feature = "frame-probe")]
    let finishing = std::time::Instant::now();
    let mut out = LayoutTree {
        root: Some(root),
        page_gutter,
        page_gutter_h,
        styles_fresh: !reused,
        ..Default::default()
    };
    finish(
        taffy,
        map,
        text_boxes,
        std::mem::take(atoms),
        root,
        dom,
        style_of,
        measure,
        &rcs.2,
        &mut out,
        retain_lines.then_some(lines),
    );

    // a right-to-left page's vertical bar is on the left: the content
    // moves over by its room (`both-edges` has moved it already)
    if page_gutter_spec.is_some_and(|pg| pg.rtl) && shift == 0.0 {
        shift = page_gutter;
    }
    if shift > 0.0 {
        out.translate(shift, 0.0);
    }
    if let Some(b) = out.boxes.get(&root) {
        out.root_size = b.border_box.size();
        if b.scroll_size.w > out.root_size.w || b.scroll_size.h > out.root_size.h {
            out.root_size = out.root_size.max(b.scroll_size);
        }
        // the page: from the origin, the root's margins included (ADR-0183)
        if page {
            out.root_size = Size::new(
                b.border_box.x + out.root_size.w + b.margin.right,
                b.border_box.y + out.root_size.h + b.margin.bottom,
            );
        }
    }
    #[cfg(feature = "frame-probe")]
    {
        out.probe = LayoutProbe {
            prepare: solving - started,
            solve: finishing - solving,
            finish: finishing.elapsed(),
            mapped: map.len(),
            solves: solves.get(),
            cached_path: cache.is_some(),
            reused,
        };
    }
    prepared.viewport = viewport;
    if let Some(cache) = cache {
        #[cfg(feature = "table")]
        {
            cache.cells = prepared.rcs.2.cells.take();
            if let Some(cells) = cache.cells.as_mut() {
                cells.finish();
            }
        }
        cache.last_viewport = Some(viewport);
        if retain_lines && page {
            cache.prepared = Some(Box::new(prepared));
            cache.valid = true;
        } else {
            cache.clear();
        }
    }
    out
}

type TafSize<T = f32> = taffy::Size<T>;

/// `id`'s min-content and max-content border-box widths and its padding +
/// border across, laid out in a `viewport` (ADR-0186) - what a host asks to
/// size a window from its content (ADR-0187).
pub fn content_widths_of<'s, S, M>(
    dom: &Dom,
    id: DomId,
    viewport: Size,
    style_of: S,
    mut measure: M,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> Option<(f32, f32, f32)>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    M: TextMeasure,
{
    content_widths(
        dom,
        id,
        style_of,
        viewport,
        None,
        |_| None,
        &mut measure,
        natural_size_of,
    )
}

/// `id`'s min-content and max-content border-box widths, and its padding +
/// border across (ADR-0186): its subtree laid out on its own, with no room
/// and with all the room it wants. `id`'s own content width is `auto` in
/// it (`StyleRcs`'s measuring mark).
#[allow(clippy::too_many_arguments)]
fn content_widths<'s, S, C>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    vp: Size,
    container: Option<(f32, f32)>,
    container_box_of: C,
    measure: &mut dyn TextMeasure,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> Option<(f32, f32, f32)>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    let mut taffy: LayoutArena<Leaf> = LayoutArena::new();
    let calcs = CalcTable::default();
    let rcs = StyleRcs::default();
    rcs.2.root.set(Some(id));
    rcs.3.set(Some(id));
    let mut map: NodeMap<taffy::NodeId> = Default::default();
    let mut text_boxes: Vec<(taffy::NodeId, DomId)> = Vec::new();
    let mut atoms: NodeMap<LayoutTree> = Default::default();
    let root = build_node(
        dom,
        id,
        style_of,
        vp,
        container,
        container_box_of,
        &mut *measure,
        &mut taffy,
        &calcs,
        &rcs,
        &mut map,
        &mut text_boxes,
        natural_size_of,
        &mut atoms,
    )?;
    let mut solve = |width: AvailableSpace| {
        let avail = TafSize {
            width,
            height: AvailableSpace::MaxContent,
        };
        taffy_adapter::compute_layout(&mut taffy, root, avail, &calcs, |known, available, ctx| {
            measure_leaf(&mut *measure, known, available, ctx)
        });
        let g = taffy_adapter::read(taffy.unrounded_layout(root));
        (
            g.size.w,
            g.padding.left + g.padding.right + g.border.left + g.border.right,
        )
    };
    let (min, _) = solve(AvailableSpace::MinContent);
    let (max, edges) = solve(AvailableSpace::MaxContent);
    // max-content rounded up with a px to spare, as an inline-block's
    // shrink-to-fit: the line laid out again at exactly its measured width
    // mustn't wrap; min-content has that already (a text box's minimum is
    // pinned at its longest word + 1px)
    let (min, max) = (min.ceil(), max.ceil() + 1.0);
    Some((min, max.max(min), edges))
}

/// Collect a solved tree's boxes into `out`, lay out each inline context's
/// lines at its final width, and move the atomic boxes they hold into
/// place (ADR-0139).
#[allow(clippy::too_many_arguments)]
fn finish<'s, S>(
    taffy: &LayoutArena<Leaf>,
    map: &NodeMap<taffy::NodeId>,
    text_boxes: &[(taffy::NodeId, DomId)],
    mut atoms: NodeMap<LayoutTree>,
    root: DomId,
    dom: &Dom,
    style_of: S,
    measure: &mut dyn TextMeasure,
    oof: &OutOfFlow,
    out: &mut LayoutTree,
    mut lines: Option<&mut retained::Lines>,
) where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    // The builder has already counted the mapped boxes. Avoid repeatedly
    // growing and rehashing their geometry during collection.
    out.boxes.reserve(map.len());
    let mut origin = TafPoint { x: 0.0, y: 0.0 };
    collect(taffy, map, root, dom, style_of, oof, &mut origin, out);
    // the page's initial containing block is at the origin (ADR-0183)
    let initial = oof.initial.borrow().clone();
    for c in initial {
        let mut origin = TafPoint { x: 0.0, y: 0.0 };
        collect(taffy, map, c, dom, style_of, oof, &mut origin, out);
    }

    // Inline fragments: re-run the line layout at each inline context's final
    // content width, for paint. (Structure is fixed now; this is O(text).)
    #[cfg(feature = "table")]
    let mut cells = oof.cells.borrow_mut();
    // Retained pages share every line. A transient page with a table
    // cache can mix shared and owned lines, so avoid guessing that split.
    if let Some(cache) = lines.as_deref_mut() {
        cache.reserve(text_boxes.len().saturating_sub(cache.len()));
        out.inline.reserve_shared(text_boxes.len());
    } else {
        #[cfg(feature = "table")]
        let mixed = cells.is_some();
        #[cfg(not(feature = "table"))]
        let mixed = false;
        if !mixed {
            out.inline.reserve_owned(text_boxes.len());
        }
    }
    for &(leaf, id) in text_boxes {
        let Some(cb) = out.boxes.get(&id).map(|b| b.content_box) else {
            continue;
        };
        #[cfg(feature = "tree")]
        let cb = out.native_rows.get(&id).map_or(cb, |r| r.inner);
        // Reuse the `InlineItem`s already built into the leaf's context - a
        // rebuild here would re-clone every run's computed style.
        let Some(Leaf::Inline {
            items,
            base,
            align,
            #[cfg(feature = "table")]
            cache,
            ..
        }) = taffy.get_node_context(leaf)
        else {
            continue;
        };
        // Break at the same width used to measure this leaf's height. Taffy
        // rounds both absolute edges, so the final width may lose almost a
        // pixel; rounded border/padding edges can change it further. Keep
        // alignment in the final content box (ADR-0304).
        let wrap_width = taffy.unrounded_layout(leaf).size.width;
        // A single, left-aligned nowrap run has no width-dependent edges
        // or line breaks. Keep the height for block alignment. Never share
        // this key with min-content, ellipsis, or a width-dependent run.
        use rwg_css::properties::{TextAlign, WhiteSpace};
        let line_key = if lines.is_some()
            && wrap_width > 0.
            && (*align == TextAlign::Left || (*align == TextAlign::Start && *base == Some(false)))
            && let [
                inline::InlineItem::Text {
                    style,
                    node: Some(owner),
                    ..
                },
            ] = items.as_slice()
            && *owner == id
            && style.white_space == WhiteSpace::Nowrap
            && !style_of(id).ellipsizes()
        {
            (f32::NAN.to_bits(), 0, cb.h.to_bits())
        } else {
            (wrap_width.to_bits(), cb.w.to_bits(), cb.h.to_bits())
        };
        if let Some((w, x, h, il)) = lines.as_deref().and_then(|c| c.get(&id))
            && (*w, *x, *h) == line_key
        {
            out.inline.insert_shared(id, il.clone());
            continue;
        }
        let mut make_lines = || {
            let mut il = inline::layout_inline_in_measured_box(
                items,
                wrap_width,
                cb.w,
                measure,
                *base,
                Some(*align),
            );
            let style = style_of(id);
            if il.size.w > cb.w && style.ellipsizes() {
                il.ellipsize(id, style, cb.w, measure);
            }
            // Block alignment also depends on the final height (ADR-0156).
            let dy = block_align_shift(style, cb.h - il.size.h);
            if dy > 0.0 {
                il.shift_y(dy);
            }
            il
        };
        #[cfg(feature = "table")]
        if let Some(cells) = cells.as_mut()
            && let Some(il) = cells.lines(id, line_key, cache, &mut make_lines)
        {
            out.inline.insert_shared(id, il);
            continue;
        }
        let il = make_lines();
        for a in &il.atoms {
            let Some(n) = a.node else { continue };
            let Some(mut sub) = atoms.remove(&n) else {
                continue;
            };
            if let Some(b) = sub.boxes.get(&n).copied() {
                // the margin box where the line put it -> the border box
                sub.translate(
                    cb.x + a.rect.x + b.margin.left - b.border_box.x,
                    cb.y + a.rect.y + b.margin.top - b.border_box.y,
                );
            }
            out.absorb(sub);
        }
        if let Some(lines) = lines.as_deref_mut() {
            let il = std::rc::Rc::new(il);
            lines.insert(id, (line_key.0, line_key.1, line_key.2, il.clone()));
            out.inline.insert_shared(id, il);
        } else {
            out.inline.insert_owned(id, il);
        }
    }
    // list markers, now that lines are in place (ADR-0172)
    marker::lay_out(dom, style_of, measure, out);
}

/// A box laid out on its own - an atomic inline box (ADR-0139) or a child
/// a control places (ADR-0140) - its border box at the origin's margin
/// offset, to be moved into place.
pub struct DetachedLayout {
    pub tree: LayoutTree,
    /// margin-box size
    pub size: Size,
    /// margin-box top to the box's baseline (`None`: its bottom edge)
    pub baseline: Option<f32>,
}

/// Lay `id`'s subtree out on its own, shrink-to-fit up to `max_width`
/// (ADR-0140): a child a control places where it likes. Its border box
/// sits at its margin offset from the origin.
pub fn layout_detached<'s, S>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    viewport: Size,
    max_width: f32,
    measure: &mut dyn TextMeasure,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> Option<DetachedLayout>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    layout_atom(
        dom,
        id,
        style_of,
        viewport,
        max_width,
        None,
        |_| None,
        measure,
        natural_size_of,
    )
}

/// Lay `id` out on its own as an atomic inline box: shrink-to-fit (its
/// max-content width, capped by the viewport - the containing block's width
/// isn't known while the line is built), its own height.
#[allow(clippy::too_many_arguments)]
fn layout_atom<'s, S, C>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    vp: Size,
    max_w: f32,
    container: Option<(f32, f32)>,
    container_box_of: C,
    measure: &mut dyn TextMeasure,
    natural_size_of: Option<NaturalSizeOf<'_>>,
) -> Option<DetachedLayout>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    let mut taffy: LayoutArena<Leaf> = LayoutArena::new();
    let calcs = CalcTable::default();
    let rcs = StyleRcs::default();
    rcs.2.root.set(Some(id));
    let mut map: NodeMap<taffy::NodeId> = Default::default();
    let mut text_boxes: Vec<(taffy::NodeId, DomId)> = Vec::new();
    let mut atoms: NodeMap<LayoutTree> = Default::default();
    let root = build_node(
        dom,
        id,
        style_of,
        vp,
        container,
        container_box_of,
        &mut *measure,
        &mut taffy,
        &calcs,
        &rcs,
        &mut map,
        &mut text_boxes,
        natural_size_of,
        &mut atoms,
    )?;
    let mut solve = |taffy: &mut LayoutArena<Leaf>, width: AvailableSpace| {
        let avail = TafSize {
            width,
            height: AvailableSpace::MaxContent,
        };
        taffy_adapter::compute_layout(taffy, root, avail, &calcs, |known, available, ctx| {
            measure_leaf(&mut *measure, known, available, ctx)
        });
    };
    let cs = style_of(id);
    if matches!(cs.width, LengthValue::Auto) && !is_replaced_node(dom, id) {
        // shrink-to-fit: the max-content width, unless the viewport is
        // narrower (then wrap at it)
        solve(&mut taffy, AvailableSpace::MaxContent);
        let w = taffy.layout(root).size.width;
        let mut st = taffy.style(root).clone();
        st.size.width = Dimension::length(w.min(max_w).ceil());
        // that's the border box: under `content-box` the padding and
        // border would be added a second time
        st.box_sizing = taffy::BoxSizing::BorderBox;
        taffy.set_style(root, st);
    }
    solve(&mut taffy, AvailableSpace::MaxContent);

    let mut tree = LayoutTree::default();
    finish(
        &taffy,
        &map,
        &text_boxes,
        atoms,
        id,
        dom,
        style_of,
        &mut *measure,
        &rcs.2,
        &mut tree,
        None,
    );
    let b = *tree.boxes.get(&id)?;
    let top = b.border_box.y - b.margin.top;
    let size = Size::new(
        b.border_box.w + b.margin.left + b.margin.right,
        b.border_box.h + b.margin.top + b.margin.bottom,
    );
    // its last line's baseline - none for a replaced element or a box that
    // clips its content (CSS: the bottom margin edge then)
    let baseline = if let Some(mid) = build::input_baseline(dom, id, cs, &mut *measure) {
        let c = b.content_box;
        Some(c.y + c.h / 2.0 + mid - top)
    } else if is_replaced_node(dom, id)
        || cs.overflow_x != CssOverflow::Visible
        || cs.overflow_y != CssOverflow::Visible
    {
        None
    } else {
        tree.inline
            .iter()
            .filter_map(|(n, il)| Some(tree.boxes.get(n)?.content_box.y + il.last_baseline?))
            .max_by(f32::total_cmp)
            .map(|y| y - top)
    };
    Some(DetachedLayout {
        tree,
        size,
        baseline,
    })
}

fn is_replaced_node(dom: &Dom, id: DomId) -> bool {
    dom.node(id)
        .as_element()
        .is_some_and(|e| is_replaced(&e.name))
}

/// An absolutely positioned box: out of the flow, so never part of an
/// inline formatting context's lines, whatever its `display`.
fn is_out_of_flow(s: &ComputedStyle) -> bool {
    matches!(
        s.position,
        rwg_css::properties::Position::Absolute | rwg_css::properties::Position::Fixed
    )
}

/// The out-of-flow boxes `x` (an element named `name`, styled `cs`) is
/// the containing block of, recorded in `oof` so `collect` places them
/// from `x` and skips them where they sit (ADR-0182).
fn place_out_of_flow<'s, S>(
    dom: &Dom,
    x: DomId,
    name: &str,
    cs: &ComputedStyle,
    style_of: S,
    oof: &OutOfFlow,
) -> Vec<DomId>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    let kinds = contains_out_of_flow(x, cs, name, oof.root.get());
    let mut out = Vec::new();
    if kinds.0 || kinds.1 {
        out_of_flow_of(dom, x, style_of, kinds, &mut out);
    }
    if !out.is_empty() {
        oof.placed.borrow_mut().extend(out.iter().copied());
        oof.by_block
            .borrow_mut()
            .insert(x, out.iter().copied().collect());
    }
    out
}

/// Which out-of-flow boxes `x` is the containing block of (ADR-0182):
/// `(absolute, fixed)`. The pass's root takes whatever has no nearer one;
/// an atomic box is laid out on its own, so it takes everything in it.
fn contains_out_of_flow(
    x: DomId,
    cs: &ComputedStyle,
    name: &str,
    root: Option<DomId>,
) -> (bool, bool) {
    let own = Some(x) == root || cs.contains_fixed() || is_atomic(name, cs);
    (
        own || cs.position != rwg_css::properties::Position::Static,
        own,
    )
}

/// The out-of-flow boxes whose containing block is `x` (ADR-0182), into
/// `out` in document order: through every descendant that isn't a
/// containing block for that kind, not into an atomic box.
/// Count block containers and single text leaves along the way for the
/// page builder's capacity estimate. Hidden subtrees contribute nothing.
fn out_of_flow_of<'s, S>(
    dom: &Dom,
    n: DomId,
    style_of: S,
    (abs, fixed): (bool, bool),
    out: &mut Vec<DomId>,
) -> usize
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    let mut blocks = 0;
    for c in dom.box_children(n) {
        let node = dom.node(c);
        let Some(e) = node.as_element() else {
            continue;
        };
        let cs = style_of(c);
        if cs.display == CssDisplay::None {
            continue;
        }
        if matches!(
            cs.display,
            CssDisplay::Block | CssDisplay::Flex | CssDisplay::Grid
        ) {
            blocks += 1;
            // A plain label usually adds an anonymous inline leaf under
            // the enclosing block. Inline spans do not each get a leaf.
            if cs.display == CssDisplay::Block
                && let Some(child) = node.first_child
                && node.last_child == Some(child)
                && matches!(&dom.node(child).kind, rwg_dom::NodeKind::Text(_))
            {
                blocks += 1;
            }
        }
        use rwg_css::properties::Position;
        if (abs && cs.position == Position::Absolute) || (fixed && cs.position == Position::Fixed) {
            out.push(c);
        }
        let (c_abs, c_fixed) = contains_out_of_flow(c, cs, &e.name, None);
        let inner = (abs && !c_abs, fixed && !c_fixed);
        if inner.0 || inner.1 {
            blocks += out_of_flow_of(dom, c, style_of, inner, out);
        }
    }
    blocks
}

/// How far `align-content` moves a block container's *lines* down within
/// `free` px of spare height (CSS Box Alignment, ADR-0156): center (and
/// the distributed values that fall back to it) half of it, end all of it;
/// overflowing lines aren't moved up (safe alignment). taffy already
/// aligns a block container's block children, and flex / grid lines; an
/// inline formatting context is a measured leaf to it, so its lines are
/// moved here.
fn block_align_shift(cs: &ComputedStyle, free: f32) -> f32 {
    use rwg_css::properties::AlignKind as A;
    #[cfg(feature = "table")]
    if cs.display == CssDisplay::TableCell && free > 0.0 {
        return match cs.rare().vertical_align {
            rwg_css::properties::VerticalAlign::Middle => free * 0.5,
            rwg_css::properties::VerticalAlign::Bottom => free,
            _ => 0.0,
        };
    }
    if !matches!(cs.display, CssDisplay::Block | CssDisplay::InlineBlock) || free <= 0.0 {
        return 0.0;
    }
    match cs.align_content {
        A::Center | A::SpaceAround | A::SpaceEvenly => free * 0.5,
        A::End | A::FlexEnd => free,
        _ => 0.0,
    }
}

#[allow(clippy::only_used_in_recursion)] // style_of / map threaded to children
#[allow(clippy::too_many_arguments)]
fn collect<'s, S>(
    taffy: &LayoutArena<Leaf>,
    map: &NodeMap<taffy::NodeId>,
    id: DomId,
    dom: &Dom,
    style_of: S,
    oof: &OutOfFlow,
    parent_abs: &mut TafPoint<f32>,
    out: &mut LayoutTree,
) where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    let Some(&tn) = map.get(&id) else {
        // element skipped (display:none); still recurse for safety (no-op)
        return;
    };
    let l = taffy.layout(tn);
    let mut g = taffy_adapter::read(l);
    // a right-to-left box's vertical bar is on its left (taffy reserves
    // the gutter there, ADR-0202)
    if dom.node(id).is_element() && style_of(id).direction.is_rtl() {
        g.scrollbar.left = g.scrollbar.right;
        g.scrollbar.right = 0.0;
    }

    #[cfg(feature = "table")]
    let table_origin = oof.table_parents.borrow().get(&id).and_then(|table| {
        out.boxes.get(table).map(|b| TafPoint {
            x: b.border_box.x,
            y: b.border_box.y,
        })
    });
    #[cfg(feature = "table")]
    let parent_abs = table_origin.as_ref().unwrap_or(parent_abs);
    #[cfg(feature = "tree")]
    let tree_origin = native_tree::parent_origin(taffy, map, oof, out, id);
    #[cfg(feature = "tree")]
    let parent_abs = tree_origin.as_ref().unwrap_or(parent_abs);
    let abs_x = parent_abs.x + g.location.0;
    let abs_y = parent_abs.y + g.location.1;
    let border_box = Rect::new(abs_x, abs_y, g.size.w, g.size.h);
    // content box excludes border, padding AND the reserved gutter - this is the
    // true visible content area (hover / clip / hit-test stop here).
    let content_box = border_box
        .deflate(g.border)
        .deflate(g.padding)
        .deflate(g.scrollbar);

    // scrollable content extent, relative to the content box (>= it).
    let ext = taffy_adapter::content_scroll_extent(l);
    let scroll_size = Size::new(ext.w.max(content_box.w), ext.h.max(content_box.h));

    out.boxes.insert(
        id,
        BoxLayout {
            border_box,
            content_box,
            border: g.border,
            padding: g.padding,
            margin: g.margin,
            scrollbar: g.scrollbar,
            scroll_size,
            order: g.order,
        },
    );

    #[cfg(feature = "tree")]
    native_tree::collect_row(taffy, oof, out, id, border_box);
    let mut child_origin = TafPoint { x: abs_x, y: abs_y };
    #[cfg(feature = "tree")]
    let native_expander = out
        .native_rows
        .contains_key(&id)
        .then(|| {
            dom.tree_role_with(id, ident::EXPANDER, |n| {
                style_of(n).rare().behavior.is_empty()
            })
        })
        .flatten();
    #[cfg(feature = "tree")]
    if let Some(expander) = native_expander {
        // An inline composition wrapper has no box to visit, but the projected
        // disclosure still owns its independent row slot.
        collect(
            taffy,
            map,
            expander,
            dom,
            style_of,
            oof,
            &mut child_origin,
            out,
        );
    }
    if dom.node(id).is_element()
        || matches!(dom.node(id).kind, NodeKind::Document | NodeKind::Fragment)
    {
        // an out-of-flow box is placed from its containing block
        // (ADR-0182), not where it sits
        for c in dom.box_children(id) {
            #[cfg(feature = "tree")]
            if Some(c) == native_expander {
                continue;
            }
            if map.contains_key(&c) && !oof.is_placed(c) {
                collect(taffy, map, c, dom, style_of, oof, &mut child_origin, out);
            }
        }
        let placed = oof.by_block.borrow().get(&id).cloned();
        for c in placed.into_iter().flatten() {
            collect(taffy, map, c, dom, style_of, oof, &mut child_origin, out);
        }
    }
}

#[cfg(test)]
mod shaper_tests;

#[cfg(test)]
mod tests;
