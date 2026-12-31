//! rwg-layout's own taffy tree (ADR-0080):
//! a flat `Vec` of nodes implementing taffy's low-level layout traits, in
//! place of `taffy::TaffyTree`.
//!
//! It dispatches exactly like `TaffyTree` (hidden / block / flex / grid /
//! leaf, cached per node, rounded at the end). Owning the traits gives
//! rwg the hooks `TaffyTree` keeps to itself: `resolve_calc_value`, which
//! `TaffyTree` answers with 0, resolves a mixed-percentage `calc()` here
//! ([`CalcTable`]).

use taffy::{
    AvailableSpace, BlockContext, Cache, CacheTree, Display, Layout, LayoutBlockContainer,
    LayoutFlexboxContainer, LayoutInput, LayoutOutput, LayoutPartialTree, NodeId, ResolveOrZero,
    RoundTree, RunMode, Size, Style, TraversePartialTree, TraverseTree, compute_block_layout,
    compute_cached_layout, compute_flexbox_layout, compute_hidden_layout, compute_leaf_layout,
    compute_root_layout, round_layout,
};
#[cfg(feature = "grid")]
use taffy::{LayoutGridContainer, compute_grid_layout};

mod styles;
#[cfg(feature = "table")]
mod table;
#[cfg(feature = "table")]
pub(crate) use table::Plan as TablePlan;

/// The `calc()` values of one layout pass - `px + percent%`
/// (`LengthValue::Calc`) or a `min()` / `max()` of such
/// (`LengthValue::Expr`, ADR-0079) - behind the opaque handles taffy's
/// lengths carry. A handle is an index, never dereferenced.
#[derive(Default)]
pub(crate) struct CalcTable(std::cell::RefCell<Vec<rwg_css::values::CalcExpr>>);

impl CalcTable {
    pub(crate) fn same_values(&self, other: &Self) -> bool {
        *self.0.borrow() == *other.0.borrow()
    }
    /// A handle for `expr` (taffy reserves the low 3 bits).
    pub(crate) fn handle(&self, expr: rwg_css::values::CalcExpr) -> *const () {
        let mut v = self.0.borrow_mut();
        v.push(expr);
        std::ptr::without_provenance(v.len() << 3)
    }

    /// The value behind `handle` against `basis` (what 100% is).
    pub(crate) fn resolve(&self, handle: *const (), basis: f32) -> f32 {
        self.0.borrow()[(handle.addr() >> 3) - 1].resolve(basis)
    }
}

/// A leaf's first baseline, from its content-box top, once its content
/// box is `content` - taffy's leaf layout reports none, so a flex row's
/// `align-items: baseline` would fall back to the bottom edge (ADR-0193).
pub(crate) trait LeafBaseline {
    #[cfg(feature = "table")]
    fn table_plan(&self) -> Option<&TablePlan> {
        None
    }
    fn first_baseline(&self, _content: Size<f32>) -> Option<f32> {
        None
    }
}

impl LeafBaseline for () {}

// A block page typically asks only for final geometry. Keep one exact
// result per node there. Flex/grid containers use the full Taffy cache
// from the start. Any unexpected size probe can promote the whole column
// once, preserving existing finals without keeping two caches per node.
type FinalSlot = Option<(LayoutInput, LayoutOutput)>;

// One cache column per arena. Keeping a block and its text leaf inline
// avoids one new heap allocation per badge/button in an atomic layout.
#[allow(clippy::large_enum_variant)]
enum Caches {
    Final(smallvec::SmallVec<[FinalSlot; 2]>),
    Full(Vec<Cache>),
}

impl Caches {
    fn prepare(&mut self, len: usize) {
        match self {
            Self::Final(v) => {
                v.reserve_exact(len.saturating_sub(v.len()));
                v.resize(len, None);
            }
            Self::Full(v) => v.resize_with(len, Cache::new),
        }
    }

    fn get(&mut self, i: usize, input: &LayoutInput) -> Option<LayoutOutput> {
        match self {
            Self::Final(v) => v[i]
                .as_ref()
                .filter(|(key, _)| key == input)
                .map(|(_, out)| *out),
            Self::Full(v) => v[i].get(input),
        }
    }

    fn store(&mut self, i: usize, input: &LayoutInput, out: LayoutOutput) {
        match self {
            Self::Full(v) => v[i].store(input, out),
            Self::Final(v) => match input.run_mode {
                RunMode::PerformLayout => v[i] = Some((*input, out)),
                RunMode::PerformHiddenLayout => {}
                RunMode::ComputeSize => {
                    let mut full: Vec<_> = v
                        .iter()
                        .map(|slot| {
                            let mut cache = Cache::new();
                            if let Some((key, result)) = slot {
                                cache.store(key, *result);
                            }
                            cache
                        })
                        .collect();
                    full[i].store(input, out);
                    *self = Self::Full(full);
                }
            },
        }
    }

    fn clear(&mut self, i: usize) {
        // A style can be replaced while building, before the first solve.
        match self {
            Self::Final(v) => {
                if let Some(slot) = v.get_mut(i) {
                    *slot = None;
                }
            }
            Self::Full(v) => {
                if let Some(slot) = v.get_mut(i) {
                    slot.clear();
                }
            }
        }
    }
}

struct Node<Ctx> {
    style: usize,
    children: std::ops::Range<usize>,
    parent: Option<NodeId>,
    /// what a leaf stands for, for the measure function
    context: Option<Ctx>,
    unrounded: Layout,
    layout: Layout,
}

/// Built fresh per `layout_subtree`, then solved (possibly several times,
/// e.g. after reserving a scrollbar). Retained pages compact this arena once;
/// the style column becomes interned while node IDs and Taffy caches survive.
pub(crate) struct LayoutArena<Ctx> {
    nodes: Vec<Node<Ctx>>,
    caches: Caches,
    // Builders finish children before their parent. Append each sibling
    // group once. Retained trees only permit same-parent permutations,
    // so no edit can change the length of a group (ADR-0324).
    children: Vec<NodeId>,
    styles: styles::Styles,
}

fn ix(id: NodeId) -> usize {
    usize::from(id)
}

/// Grow the two dense columns from one slot. Vec's default four-slot minimum
/// for the smaller column elements would inflate tiny independent sublayouts.
fn reserve_one<T>(values: &mut Vec<T>) {
    if values.len() == values.capacity() {
        values.reserve_exact(values.len().max(1));
    }
}

impl<Ctx> LayoutArena<Ctx> {
    // Keep the same power-of-two capacities as reserve_one. A lower
    // estimate falls back to normal growth as soon as these fill.
    pub(crate) fn reserve_blocks(&mut self, count: usize) {
        if count >= 64 {
            let capacity = count.next_power_of_two();
            self.nodes.reserve_exact(capacity);
            self.styles.reserve(capacity);
        }
    }

    pub(crate) fn new() -> Self {
        LayoutArena {
            nodes: Vec::new(),
            caches: Caches::Final(Default::default()),
            children: Vec::new(),
            styles: Default::default(),
        }
    }

    fn push(&mut self, style: Style, children: &[NodeId], context: Option<Ctx>) -> NodeId {
        reserve_one(&mut self.nodes);
        let id = NodeId::from(self.nodes.len());
        let start = self.children.len();
        self.children.extend_from_slice(children);
        for &c in children {
            self.nodes[ix(c)].parent = Some(id);
        }
        if !children.is_empty()
            && matches!(self.caches, Caches::Final(_))
            && !matches!(
                style.display,
                Display::Block | Display::FlowRoot | Display::None
            )
        {
            self.caches = Caches::Full(Vec::new());
        }
        self.nodes.push(Node {
            style: self.styles.insert(style),
            children: start..self.children.len(),
            parent: None,
            context,
            unrounded: Layout::new(),
            layout: Layout::new(),
        });
        id
    }

    #[cfg(test)]
    pub(crate) fn new_leaf(&mut self, style: Style) -> NodeId {
        self.push(style, &[], None)
    }

    pub(crate) fn new_leaf_with_context(&mut self, style: Style, context: Ctx) -> NodeId {
        self.push(style, &[], Some(context))
    }

    pub(crate) fn new_with_children(&mut self, style: Style, children: &[NodeId]) -> NodeId {
        self.push(style, children, None)
    }

    /// `id`'s layout before rounding to whole px: a measured size that
    /// must not lose its fraction for intrinsic sizing or line breaking
    /// (ADR-0186, ADR-0304).
    pub(crate) fn unrounded_layout(&self, id: NodeId) -> &Layout {
        &self.nodes[ix(id)].unrounded
    }

    /// The final (rounded) layout of the last solve.
    pub(crate) fn layout(&self, id: NodeId) -> &Layout {
        &self.nodes[ix(id)].layout
    }

    pub(crate) fn style(&self, id: NodeId) -> &Style {
        self.styles.get(self.nodes[ix(id)].style)
    }

    pub(crate) fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[ix(id)].parent
    }

    pub(crate) fn children(&self, id: NodeId) -> &[NodeId] {
        &self.children[self.nodes[ix(id)].children.clone()]
    }

    /// A single, unwrapped flex column in auto-height blocks must be at
    /// least as tall as its fixed gaps at *either* width. A guess based on
    /// the item count alone could create a scrollbar by wrapping text.
    pub(crate) fn column_gaps_overflow(&self, mut id: NodeId, height: f32) -> bool {
        use taffy::{CompactLength, FlexDirection, FlexWrap, Position};

        fn fixed_nonnegative(v: CompactLength) -> bool {
            v.tag() == CompactLength::LENGTH_TAG && v.value() >= 0.0
        }

        fn contributes(s: &Style) -> bool {
            s.position == Position::Relative
                && s.display != Display::None
                && fixed_nonnegative(s.margin.top.into_raw())
                && fixed_nonnegative(s.margin.bottom.into_raw())
                && fixed_nonnegative(s.padding.top.into_raw())
                && fixed_nonnegative(s.padding.bottom.into_raw())
                && s.max_size.height.is_auto()
        }

        loop {
            let s = self.style(id);
            if !contributes(s)
                || !s.size.height.is_auto()
                || s.aspect_ratio.is_some()
                || !s.inset.top.is_auto()
                || !s.inset.bottom.is_auto()
            {
                return false;
            }
            let children = self.children(id);
            if s.display == Display::Block
                && let [child] = children
            {
                id = *child;
                continue;
            }
            if s.display != Display::Flex
                || s.flex_wrap != FlexWrap::NoWrap
                || !matches!(
                    s.flex_direction,
                    FlexDirection::Column | FlexDirection::ColumnReverse
                )
            {
                return false;
            }
            // Check the bound before scanning items. Leave room for pixel
            // rounding and the half-pixel overflow tolerance (ADR-0086).
            let gap = s.gap.height.into_raw();
            return fixed_nonnegative(gap)
                && gap.value() * children.len().saturating_sub(1) as f32 > height + 2.0
                && children.iter().all(|&child| contributes(self.style(child)));
        }
    }

    pub(crate) fn reorder_children(&mut self, id: NodeId, children: &[NodeId]) {
        if self.children(id) == children {
            return;
        }
        self.children[self.nodes[ix(id)].children.clone()].copy_from_slice(children);
        self.invalidate(id);
    }

    fn invalidate(&mut self, id: NodeId) {
        let mut cur = Some(id);
        while let Some(n) = cur {
            let node = &mut self.nodes[ix(n)];
            self.caches.clear(ix(n));
            cur = node.parent;
        }
    }

    /// Replace a node's style; it and its ancestors are laid out afresh on
    /// the next solve.
    pub(crate) fn set_style(&mut self, id: NodeId, style: Style) {
        if self.style(id) == &style {
            return;
        }
        self.nodes[ix(id)].style = self.styles.replace(self.nodes[ix(id)].style, style);
        self.invalidate(id);
    }

    pub(crate) fn get_node_context(&self, id: NodeId) -> Option<&Ctx> {
        self.nodes[ix(id)].context.as_ref()
    }

    pub(crate) fn edit_context(&mut self, id: NodeId) -> Option<&mut Ctx> {
        self.invalidate(id);
        self.nodes[ix(id)].context.as_mut()
    }

    /// Compact once when a transient tree becomes retained. Node IDs remain
    /// indices into the same order; only style indices and capacities change.
    pub(crate) fn retain(&mut self, mut compact_context: impl FnMut(&mut Ctx)) {
        let Some(remap) = self.styles.compact() else {
            return;
        };
        for node in &mut self.nodes {
            node.style = remap[node.style];
            if let Some(context) = &mut node.context {
                compact_context(context);
            }
        }
        self.nodes.shrink_to_fit();
        self.children.shrink_to_fit();
    }

    /// Solve the tree under `root` for `available` space, sizing leaves
    /// with `measure` (known dimensions, available space, the leaf's
    /// context), then round it.
    pub(crate) fn compute_layout_with_measure<M>(
        &mut self,
        root: NodeId,
        available: Size<AvailableSpace>,
        calcs: &CalcTable,
        measure: M,
    ) where
        Ctx: LeafBaseline,
        M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
    {
        self.caches.prepare(self.nodes.len());
        let mut view = View {
            arena: self,
            calcs,
            measure,
        };
        compute_root_layout(&mut view, root, available);
        round_layout(&mut view, root);
    }
}

/// The arena plus the measure function, for the length of one solve.
struct View<'a, Ctx, M> {
    arena: &'a mut LayoutArena<Ctx>,
    /// what the styles' `calc()` handles stand for
    calcs: &'a CalcTable,
    measure: M,
}

impl<Ctx: LeafBaseline, M> View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    fn node(&self, id: NodeId) -> &Node<Ctx> {
        &self.arena.nodes[ix(id)]
    }

    /// `TaffyTree`'s dispatch: hidden -> the cache -> by `display`, a node
    /// without children being a leaf.
    fn layout_child(
        &mut self,
        id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return compute_hidden_layout(self, id);
        }
        compute_cached_layout(self, id, inputs, |tree, id, inputs| {
            let node = tree.node(id);
            match (tree.arena.style(id).display, !node.children.is_empty()) {
                (Display::None, _) => compute_hidden_layout(tree, id),
                (Display::Block, true) => compute_block_layout(tree, id, inputs, block_ctx),
                (Display::FlowRoot, true) => compute_block_layout(tree, id, inputs, None),
                (Display::Flex, true) => compute_flexbox_layout(tree, id, inputs),
                #[cfg(feature = "table")]
                (Display::Grid, true)
                    if node
                        .context
                        .as_ref()
                        .and_then(LeafBaseline::table_plan)
                        .is_some() =>
                {
                    tree.layout_table(id, inputs)
                }
                #[cfg(feature = "grid")]
                (Display::Grid, true) => compute_grid_layout(tree, id, inputs),
                _ => {
                    let node = &mut tree.arena.nodes[ix(id)];
                    let style = tree.arena.styles.get(node.style);
                    let measure = &mut tree.measure;
                    let calcs = tree.calcs;
                    let mut context = node.context.as_mut();
                    let resolve = |h, basis| calcs.resolve(h, basis);
                    let mut out = compute_leaf_layout(inputs, style, resolve, |k, a| {
                        measure(k, a, context.as_deref_mut())
                    });
                    // the baseline from the border-box top, as taffy wants it
                    let width = inputs.parent_size.width;
                    let inset = style.padding.resolve_or_zero(width, resolve)
                        + style.border.resolve_or_zero(width, resolve);
                    let content = Size {
                        width: out.size.width - inset.left - inset.right,
                        height: out.size.height - inset.top - inset.bottom,
                    };
                    out.baselines.first = context
                        .and_then(|c| c.first_baseline(content))
                        .map(|b| b + inset.top);
                    out
                }
            }
        })
    }
}

impl<Ctx, M> TraversePartialTree for View<'_, Ctx, M> {
    type ChildIter<'a>
        = std::iter::Copied<std::slice::Iter<'a, NodeId>>
    where
        Self: 'a;

    fn child_ids(&self, id: NodeId) -> Self::ChildIter<'_> {
        self.arena.children(id).iter().copied()
    }
    fn child_count(&self, id: NodeId) -> usize {
        self.arena.nodes[ix(id)].children.len()
    }
    fn get_child_id(&self, id: NodeId, index: usize) -> NodeId {
        self.arena.children(id)[index]
    }
}

impl<Ctx, M> TraverseTree for View<'_, Ctx, M> {}

impl<Ctx: LeafBaseline, M> LayoutPartialTree for View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type CustomIdent = String;

    fn get_core_container_style(&self, id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.arena.style(id)
    }
    fn set_unrounded_layout(&mut self, id: NodeId, layout: &Layout) {
        self.arena.nodes[ix(id)].unrounded = *layout;
    }
    fn resolve_calc_value(&self, handle: *const (), basis: f32) -> f32 {
        self.calcs.resolve(handle, basis)
    }
    fn compute_child_layout(&mut self, id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.layout_child(id, inputs, None)
    }
}

impl<Ctx, M> CacheTree for View<'_, Ctx, M> {
    fn cache_get(&mut self, id: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        self.arena.caches.get(ix(id), input)
    }
    fn cache_store(&mut self, id: NodeId, input: &LayoutInput, output: LayoutOutput) {
        self.arena.caches.store(ix(id), input, output)
    }
    fn cache_clear(&mut self, id: NodeId) {
        self.arena.caches.clear(ix(id));
    }
}

impl<Ctx: LeafBaseline, M> LayoutBlockContainer for View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.arena.style(id)
    }
    fn get_block_child_style(&self, id: NodeId) -> Self::BlockItemStyle<'_> {
        self.arena.style(id)
    }
    fn compute_block_child_layout(
        &mut self,
        id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.layout_child(id, inputs, block_ctx)
    }
}

impl<Ctx: LeafBaseline, M> LayoutFlexboxContainer for View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.arena.style(id)
    }
    fn get_flexbox_child_style(&self, id: NodeId) -> Self::FlexboxItemStyle<'_> {
        self.arena.style(id)
    }
}

#[cfg(feature = "grid")]
impl<Ctx: LeafBaseline, M> LayoutGridContainer for View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, id: NodeId) -> Self::GridContainerStyle<'_> {
        self.arena.style(id)
    }
    fn get_grid_child_style(&self, id: NodeId) -> Self::GridItemStyle<'_> {
        self.arena.style(id)
    }
}

impl<Ctx: LeafBaseline, M> RoundTree for View<'_, Ctx, M> {
    fn get_unrounded_layout(&self, id: NodeId) -> Layout {
        self.arena.nodes[ix(id)].unrounded
    }
    fn set_final_layout(&mut self, id: NodeId, layout: &Layout) {
        self.arena.nodes[ix(id)].layout = *layout;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_cache_promotes_once_and_clears_both_results() {
        assert!(std::mem::size_of::<FinalSlot>() < std::mem::size_of::<Cache>() / 2);
        let mut slot = Caches::Final(Default::default());
        slot.prepare(1);
        let mut input = LayoutInput {
            run_mode: RunMode::PerformLayout,
            ..LayoutInput::HIDDEN
        };
        let mut result = LayoutOutput::DEFAULT;
        result.size.width = 42.;
        slot.store(0, &input, result);
        assert!(matches!(slot, Caches::Final(_)));
        assert_eq!(slot.get(0, &input), Some(result));
        input.parent_size.width = Some(89.5);
        assert!(slot.get(0, &input).is_none());
        slot.clear(0);
        let probe = LayoutInput {
            run_mode: RunMode::ComputeSize,
            ..input
        };
        for _ in 0..10 {
            slot.store(0, &input, result);
            slot.store(0, &probe, result);
            assert!(matches!(&slot, Caches::Full(v) if v.len() == 1));
            assert_eq!(slot.get(0, &input), Some(result));
            assert_eq!(slot.get(0, &probe).unwrap().size, result.size);
            slot.clear(0);
            assert!(slot.get(0, &input).is_none());
            assert!(slot.get(0, &probe).is_none());
        }
    }

    #[test]
    fn sibling_ranges_survive_growth_compaction_and_reorder() {
        let mut tree = LayoutArena::<()>::new();
        let a = tree.new_leaf(Style::default());
        let b = tree.new_leaf(Style::default());
        let first = tree.new_with_children(Style::default(), &[a, b]);
        let many: Vec<_> = (0..100).map(|_| tree.new_leaf(Style::default())).collect();
        let second = tree.new_with_children(Style::default(), &many);
        let root = tree.new_with_children(Style::default(), &[first, second]);
        tree.retain(|_| {});
        tree.reorder_children(first, &[b, a]);
        tree.reorder_children(first, &[b, a]);

        assert!(tree.children(a).is_empty());
        assert_eq!(tree.children(first), &[b, a]);
        assert_eq!(tree.children(second), many);
        assert_eq!(tree.children(root), &[first, second]);
        assert_eq!(tree.parent(a), Some(first));
        assert_eq!(tree.parent(b), Some(first));
        assert_eq!(tree.parent(second), Some(root));
    }

    #[test]
    fn editing_a_shared_style_invalidates_layout_without_changing_its_sibling() {
        let mut tree = LayoutArena::<()>::new();
        let style = Style {
            size: Size {
                width: taffy::Dimension::length(50.0),
                height: taffy::Dimension::length(10.0),
            },
            ..Default::default()
        };
        let first = tree.new_leaf(style.clone());
        let second = tree.new_leaf(style.clone());
        let root = tree.new_with_children(
            Style {
                display: Display::Flex,
                ..Default::default()
            },
            &[first, second],
        );
        tree.retain(|_| {});
        let solve = |tree: &mut LayoutArena<()>| {
            tree.compute_layout_with_measure(
                root,
                Size {
                    width: AvailableSpace::MaxContent,
                    height: AvailableSpace::MaxContent,
                },
                &CalcTable::default(),
                |_, _, _| Size::ZERO,
            );
        };
        solve(&mut tree);
        assert_eq!(tree.layout(root).size.width, 100.0);
        let mut changed = style;
        changed.size.width = taffy::Dimension::length(70.0);
        tree.set_style(first, changed);
        solve(&mut tree);
        assert_eq!(tree.layout(first).size.width, 70.0);
        assert_eq!(tree.layout(second).size.width, 50.0);
        assert_eq!(tree.layout(root).size.width, 120.0);
    }
}
