//! Building the taffy tree from the DOM: a node per box, a measured leaf
//! per inline formatting context or replaced element, and the inline
//! items a leaf lays out.

use super::*;
use rwg_css::ident;

/// What a taffy leaf stands for, so the measure callback can size it.
// Transient: one per inline-context / replaced element during a layout build.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Leaf {
    #[cfg(feature = "table")]
    Table(Box<tree::TablePlan>),
    /// an element establishing an inline formatting context - its styled inline
    /// content, laid out per available width by [`inline::layout_inline`]
    Inline {
        items: Vec<inline::InlineItem>,
        /// memoised `measure_inline` results within one `layout_subtree`, keyed
        /// by [`inline_cache_key`] of the available width. taffy probes each
        /// leaf several times (min-/max-content, flex resolution, the pass-2
        /// re-run); the intrinsic-size pre-probes in `build_node` seed it too.
        /// With each, the first line's baseline (ADR-0193).
        cache: Vec<(i32, Size, Option<f32>)>,
        /// the block's base direction: right to left; `None` = by its text
        /// (`unicode-bidi: plaintext`) - ADR-0202
        base: Option<bool>,
        /// the block's `text-align`: its lines' alignment, whatever the
        /// first item on a line (a `<button>` keeps its own for its label)
        align: rwg_css::properties::TextAlign,
    },
    /// replaced element with an intrinsic size (img, canvas, ...); `mid`: its
    /// baseline sits this far below its content box's middle (a checkbox /
    /// radio, a text field: [`input_baseline`]), else it has none (the
    /// bottom edge)
    Replaced { size: Size, mid: Option<f32> },
}

impl tree::LeafBaseline for Leaf {
    #[cfg(feature = "table")]
    fn table_plan(&self) -> Option<&tree::TablePlan> {
        if let Self::Table(plan) = self {
            Some(plan)
        } else {
            None
        }
    }
    fn first_baseline(&self, content: TafSize<f32>) -> Option<f32> {
        match self {
            #[cfg(feature = "table")]
            Leaf::Table(_) => None,
            Leaf::Replaced { mid, .. } => mid.map(|m| content.height / 2.0 + m),
            // the width it was laid out at; else any probe - the first
            // line's baseline rarely depends on where the line breaks
            Leaf::Inline { cache, .. } => {
                let key = inline_cache_key(Some(content.width));
                cache
                    .iter()
                    .find(|(k, ..)| *k == key)
                    .or(cache.first())
                    .and_then(|&(.., b)| b)
            }
        }
    }
}

/// How far below its middle a checkbox / radio `<input>` puts its baseline,
/// for its font's metrics `fm`: on a shared baseline its box centres on
/// the middle of the caption's capitals, where a native control's sits -
/// the middle of its line, for Windows' system font (ADR-0193) - 0.35em
/// for Segoe UI.
pub fn checkable_baseline(fm: &FontMetrics) -> f32 {
    fm.cap_height / 2.0
}

/// How far below its content box's middle an `<input>`'s baseline sits,
/// if it has one: a checkbox / radio's [`checkable_baseline`]; a text
/// field's is its text's, which it draws in a line box centred in its
/// content box (ADR-0269). Other replaced elements have none.
pub(crate) fn input_baseline(
    dom: &Dom,
    id: rwg_dom::NodeId,
    cs: &ComputedStyle,
    measure: &mut dyn crate::TextMeasure,
) -> Option<f32> {
    let kind = dom.input_kind(id)?;
    if kind.is_checkable() {
        Some(checkable_baseline(&measure.font_metrics(cs)))
    } else if kind.is_text_field() {
        Some(measure.font_metrics(cs).ascent - cs.line_height_px() / 2.0)
    } else {
        None
    }
}

/// Preserve fractional widths in the cache key. All `w <= 0` collapse to
/// one min-content key and `None` to one max-content key - matching
/// [`inline::measure_inline`]'s own width semantics. Whole-pixel buckets can
/// straddle a line-break threshold and reuse a different line count.
pub(crate) fn inline_cache_key(avail: Option<f32>) -> i32 {
    match avail {
        None => i32::MAX,
        Some(w) if w <= 0.0 => i32::MIN,
        Some(w) if w.is_finite() => w.to_bits() as i32,
        Some(_) => i32::MAX,
    }
}

pub(crate) fn inline_measure_cached(
    items: &[inline::InlineItem],
    cache: &mut Vec<(i32, Size, Option<f32>)>,
    avail_w: Option<f32>,
    shaper: &mut dyn TextShaper,
    base: Option<bool>,
) -> Size {
    let key = inline_cache_key(avail_w);
    if let Some(&(_, s, _)) = cache.iter().find(|(k, ..)| *k == key) {
        return s;
    }
    let (s, b) = inline::measure_inline_baseline(items, avail_w, shaper, base);
    // Keep intrinsic probes plus a few recent widths, not every width seen
    // during the lifetime of a retained page.
    if cache.len() >= 8 {
        cache.retain(|(k, ..)| *k == i32::MIN || *k == i32::MAX);
    }
    cache.push((key, s, b));
    s
}

pub(crate) fn measure_leaf(
    measure: &mut dyn TextMeasure,
    known: TafSize<Option<f32>>,
    avail: TafSize<AvailableSpace>,
    ctx: Option<&mut Leaf>,
) -> TafSize<f32> {
    let Some(ctx) = ctx else {
        return TafSize::ZERO;
    };
    match ctx {
        #[cfg(feature = "table")]
        Leaf::Table(_) => unreachable!("a table plan is always a container"),
        Leaf::Replaced { size, .. } => TafSize {
            width: size.w,
            height: size.h,
        },
        Leaf::Inline {
            items, cache, base, ..
        } => {
            // Text height always follows from the width, so we re-run the line
            // layout even when taffy also passes a known height (that's what the
            // old pass-2 height reflow was compensating for).
            //   known width          -> wrap at it
            //   Definite(v)          -> wrap at v
            //   MinContent           -> 0.0 (one word per line -> longest word)
            //   MaxContent / unknown -> None (no wrap; one line per <br>)
            let avail_w = known.width.or(match avail.width {
                AvailableSpace::Definite(v) => Some(v),
                AvailableSpace::MinContent => Some(0.0),
                AvailableSpace::MaxContent => None,
            });
            let s = inline_measure_cached(items, cache, avail_w, measure, *base);
            TafSize {
                width: known.width.unwrap_or(s.w),
                height: known.height.unwrap_or(s.h),
            }
        }
    }
}

pub(crate) fn is_inline_level(s: &ComputedStyle) -> bool {
    #[cfg(feature = "table")]
    if s.display == CssDisplay::InlineTable {
        return true;
    }
    matches!(
        s.display,
        CssDisplay::Inline
            | CssDisplay::InlineBlock
            | CssDisplay::InlineFlex
            | CssDisplay::InlineGrid
    )
}

/// Does `el` establish an inline formatting context - at least one non-blank
/// text descendant and *no* block-level element child (only inline elements and
/// `<br>`)? Such an element's inline content is laid out by [`inline`].
pub(crate) fn is_inline_context<'s, S>(dom: &Dom, el: DomId, style_of: S) -> bool
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    // a flex / grid container establishes its own formatting context, never an
    // inline one - even if it happens to contain only text.
    if matches!(
        style_of(el).display,
        CssDisplay::Flex | CssDisplay::InlineFlex | CssDisplay::Grid | CssDisplay::InlineGrid
    ) {
        return false;
    }
    #[cfg(feature = "table")]
    if style_of(el).display.is_table() {
        return false;
    }
    let mut saw_text = false;
    for c in dom.box_children(el) {
        match &dom.node(c).kind {
            NodeKind::Text(t) => {
                if !t.trim().is_empty() {
                    saw_text = true;
                }
            }
            NodeKind::Element(e) => {
                let cs = style_of(c);
                if cs.display == CssDisplay::None || is_out_of_flow(cs) {
                    continue;
                }
                if e.name != ident::BR && !is_inline_level(cs) {
                    return false;
                }
                // A replaced element (`<select>`, `<input>`, ...) is an atomic
                // box - its children (`<option>` labels, ...) are private data
                // for its own behavior to read, never real inline content of
                // *this* formatting context. Peeking through would (a) wrongly
                // force a lone `<select>` sibling into inline flow just
                // because its `<option>`s carry text, discarding its own
                // replaced-leaf box entirely, and (b) leak that text as loose
                // inline runs once here (`collect_inline_items` recurses into
                // any non-`br` element with no replaced-element check of its
                // own).
                if !is_replaced(&e.name) && has_text_descendant(dom, c) {
                    saw_text = true;
                }
            }
            _ => {}
        }
    }
    saw_text
}

pub(crate) fn has_text_descendant(dom: &Dom, el: DomId) -> bool {
    for c in dom.box_children(el) {
        match &dom.node(c).kind {
            NodeKind::Text(t) if !t.trim().is_empty() => return true,
            NodeKind::Element(e) if !is_replaced(&e.name) && has_text_descendant(dom, c) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// One layout pass's owned copies of the computed styles its inline runs
/// carry, keyed by the borrowed style's address (ADR-0087). The engine
/// interns styles (ADR-0027), so equal styles are one address: each distinct
/// style is cloned once per layout, not once per element with text.
///
/// It also remembers the last list item an `inside` marker numbered, and
/// its number: the next item counts on from it (ADR-0175); and where the
/// pass placed its out-of-flow boxes ([`OutOfFlow`]).
#[derive(Default)]
pub(crate) struct StyleRcs(
    pub(crate)  std::cell::RefCell<
        std::collections::HashMap<*const ComputedStyle, std::rc::Rc<ComputedStyle>>,
    >,
    pub(crate) std::cell::Cell<Option<(DomId, i64)>>,
    pub(crate) OutOfFlow,
    /// the element whose content widths this pass measures (ADR-0186): its
    /// own `fit-content` is `auto` here, or the measure would recurse
    pub(crate) std::cell::Cell<Option<DomId>>,
);

/// Where one layout pass put its out-of-flow boxes (ADR-0182): each is a
/// child of its containing block's taffy node, not of its parent's - the
/// nearest ancestor that is positioned (for `absolute`) or contains fixed
/// boxes (`ComputedStyle::contains_fixed`), else the pass's root.
#[derive(Default)]
pub(crate) struct OutOfFlow {
    #[cfg(feature = "tree")]
    pub tree_rows: std::cell::RefCell<NodeMap<crate::native_tree::RowBuild>>,
    #[cfg(feature = "tree")]
    pub tree_parents: std::cell::RefCell<NodeMap<(DomId, taffy::NodeId)>>,
    #[cfg(feature = "tree")]
    pub tree_building: std::cell::Cell<Option<DomId>>,
    /// Table cells/row envelopes have their table as their layout parent.
    #[cfg(feature = "table")]
    pub(crate) table_parents: std::cell::RefCell<NodeMap<DomId>>,
    #[cfg(feature = "table")]
    pub(crate) cells: std::cell::RefCell<Option<Box<table::CellText>>>,
    #[cfg(feature = "table")]
    pub(crate) cell_backend: std::cell::Cell<Option<u64>>,
    /// the pass's root: the containing block of last resort
    pub(crate) root: std::cell::Cell<Option<DomId>>,
    /// each containing block's out-of-flow boxes, in document order
    pub(crate) by_block: std::cell::RefCell<NodeMap<smallvec::SmallVec<[DomId; 2]>>>,
    /// every box placed so, skipped where it sits in the DOM
    pub(crate) placed: std::cell::RefCell<rwg_dom::NodeSet>,
    /// the page's own (ADR-0183): placed in the viewport-sized initial
    /// containing block, no ancestor taking them
    pub(crate) initial: std::cell::RefCell<Vec<DomId>>,
}

impl OutOfFlow {
    pub(crate) fn is_placed(&self, id: DomId) -> bool {
        let placed = self.placed.borrow();
        !placed.is_empty() && placed.contains(&id)
    }
}

impl StyleRcs {
    fn get(&self, s: &ComputedStyle) -> std::rc::Rc<ComputedStyle> {
        std::rc::Rc::clone(
            self.0
                .borrow_mut()
                .entry(std::ptr::from_ref(s))
                .or_insert_with(|| std::rc::Rc::new(s.clone())),
        )
    }
}

/// Inline items for `id`: its own inline content if it's an element, or a
/// single run if `id` is a bare text node (its parent's style). Each distinct
/// style is shared across its runs ([`StyleRcs`]).
pub(crate) fn inline_items_for<'s, S>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    rcs: &StyleRcs,
    lc: taffy_adapter::LenCtx<'_>,
) -> Vec<inline::InlineItem>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    // A single text item is the common context. Build it inline, then allocate
    // exactly one slot on conversion instead of growing a Vec to four slots
    // and reallocating it again when the tree is retained.
    let mut items = smallvec::SmallVec::<[inline::InlineItem; 4]>::new();
    match &dom.node(id).kind {
        NodeKind::Text(t) => {
            if let Some(p) = dom.parent(id) {
                let style = rcs.get(style_of(p));
                items.push(inline::InlineItem::Text {
                    text: shown_text(t, &style),
                    style,
                    node: Some(p),
                });
            }
        }
        _ => {
            let cur = rcs.get(style_of(id));
            collect_inline_items(dom, id, &cur, style_of, rcs, lc, &mut items);
        }
    }
    if items.spilled() {
        items.into_vec()
    } else {
        // SmallVec::into_vec collects inline storage into a Vec, whose
        // minimum growth capacity is four. Reserve explicitly to keep the
        // common one-item context to one allocation and one slot.
        let mut result = Vec::with_capacity(items.len());
        result.extend(items);
        result
    }
}

/// A block's base direction for its lines (ADR-0202): its `direction`,
/// or `None` - by its text - under `unicode-bidi: plaintext`.
pub(crate) fn base_direction(cs: &ComputedStyle) -> Option<bool> {
    (cs.rare().unicode_bidi != rwg_css::properties::UnicodeBidi::Plaintext)
        .then(|| cs.direction.is_rtl())
}

/// A text node's text as its style shows it: `text-transform` applied
/// (ADR-0122), before shaping.
pub(crate) fn shown_text(t: &str, style: &ComputedStyle) -> String {
    style.inh().text_transform.apply(t).into_owned()
}

/// Flatten an inline context into styled runs + `<br>` breaks. A text node's
/// style is its nearest element ancestor's (`cur`); an inline element's
/// content is between its edges (ADR-0235).
#[allow(clippy::only_used_in_recursion)] // style_of threaded to nested inlines
pub(crate) fn collect_inline_items<'s, S>(
    dom: &Dom,
    el: DomId,
    cur: &std::rc::Rc<ComputedStyle>,
    style_of: S,
    rcs: &StyleRcs,
    lc: taffy_adapter::LenCtx<'_>,
    out: &mut smallvec::SmallVec<[inline::InlineItem; 4]>,
) where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    for c in dom.box_children(el) {
        match &dom.node(c).kind {
            NodeKind::Text(t) => {
                if !t.is_empty() {
                    out.push(inline::InlineItem::Text {
                        text: shown_text(t, cur),
                        style: cur.clone(),
                        node: Some(el),
                    });
                }
            }
            NodeKind::Element(e) => {
                let cs = style_of(c);
                // an out-of-flow box is laid out beside the lines
                // (`inline_out_of_flow`)
                if cs.display == CssDisplay::None || is_out_of_flow(cs) {
                    continue;
                }
                if e.name == ident::BR {
                    out.push(inline::InlineItem::Break { style: cur.clone() });
                } else if e.name == ident::WBR {
                    out.push(inline::InlineItem::WordBreak);
                } else if is_atomic(&e.name, cs) {
                    // an atomic box (ADR-0139): laid out on its own by
                    // `build_node`, which fills in its size. Never recursed
                    // into - a replaced element's children (`<option>`
                    // labels, ...) are private data, an inline-block's are its
                    // own formatting context.
                    out.push(inline::InlineItem::Atomic {
                        size: Size::ZERO,
                        baseline: None,
                        style: rcs.get(cs),
                        node: Some(c),
                        key: 0,
                    });
                } else {
                    // `unicode-bidi` brackets the element's content with
                    // its controls (ADR-0202)
                    // `plaintext` (`dir=auto`, `<bdi>`): the direction of
                    // the first strong letter of its text, as HTML resolves
                    // `dir=auto`
                    let ub = cs.rare().unicode_bidi;
                    let rtl = if ub == rwg_css::properties::UnicodeBidi::Plaintext {
                        crate::bidi::first_strong(&dom.text_content(c)).unwrap_or(false)
                    } else {
                        cs.direction.is_rtl()
                    };
                    let (open, close) = crate::bidi::controls(ub, rtl);
                    if !open.is_empty() {
                        out.push(inline::InlineItem::Bidi { marks: open });
                    }
                    let child = rcs.get(cs);
                    // its edges, inside its bidi controls, at its content's
                    // level; `display: contents` has no box
                    let boxed = cs.display != CssDisplay::Contents;
                    let e = taffy_adapter::inline_edges(cs, lc);
                    let (start, end) = if cs.direction.is_rtl() {
                        (e.right, e.left)
                    } else {
                        (e.left, e.right)
                    };
                    if boxed {
                        out.push(inline::InlineItem::Edge {
                            node: c,
                            start: true,
                            width: start.0,
                            margin: start.1,
                            block: (e.top, e.bottom),
                            style: child.clone(),
                        });
                    }
                    collect_inline_items(dom, c, &child, style_of, rcs, lc, out);
                    if boxed {
                        out.push(inline::InlineItem::Edge {
                            node: c,
                            start: false,
                            width: end.0,
                            margin: end.1,
                            block: Default::default(),
                            style: child.clone(),
                        });
                    }
                    if !close.is_empty() {
                        out.push(inline::InlineItem::Bidi { marks: close });
                    }
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)] // recursive builder threading taffy + maps
pub(crate) fn build_node<'s, S, C>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    vp: Size,
    // Nearest ancestor query container's content-box size, as of the last
    // completed layout (ADR-0054) - `None` = no eligible container, so any
    // `cq*` unit this node uses computes to zero. Established fresh for
    // descendants when this node itself has `container-type` set (looked up
    // via `container_box_of`, never guessed from the tree being built now:
    // that size isn't known until *this* layout pass finishes).
    container: Option<(f32, f32)>,
    container_box_of: C,
    measure: &mut dyn crate::TextMeasure,
    taffy: &mut LayoutArena<Leaf>,
    calcs: &CalcTable,
    rcs: &StyleRcs,
    map: &mut NodeMap<taffy::NodeId>,
    text_boxes: &mut Vec<(taffy::NodeId, DomId)>,
    natural_size_of: Option<NaturalSizeOf<'_>>,
    atoms: &mut NodeMap<LayoutTree>,
) -> Option<taffy::NodeId>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    let lc = taffy_adapter::LenCtx {
        vp,
        container,
        calcs,
    };
    let node = dom.node(id);
    match &node.kind {
        NodeKind::Text(t) => {
            if t.trim().is_empty() {
                return None;
            }
            // an anonymous block box wrapping a bare text run (its element
            // parent also has block children) - a one-item inline context
            let parent = dom.parent(id)?;
            let style = rcs.get(style_of(parent));
            let items = vec![inline::InlineItem::Text {
                text: shown_text(t, &style),
                style,
                node: Some(parent),
            }];
            let leaf = taffy.new_leaf_with_context(
                Style::default(),
                Leaf::Inline {
                    base: base_direction(style_of(parent)),
                    align: style_of(parent).text_align,
                    items,
                    cache: Vec::new(),
                },
            );
            map.insert(id, leaf);
            text_boxes.push((leaf, id));
            Some(leaf)
        }
        NodeKind::Element(el) => {
            let cs = style_of(id);
            if cs.display == CssDisplay::None {
                return None;
            }
            let mut tstyle = taffy_adapter::to_taffy_style(cs, lc);
            #[cfg(feature = "tree")]
            if cs.tree.is_some() && rcs.2.tree_building.get() != Some(id) {
                return crate::native_tree::build(
                    dom,
                    id,
                    style_of,
                    vp,
                    container,
                    container_box_of,
                    measure,
                    taffy,
                    calcs,
                    rcs,
                    map,
                    text_boxes,
                    natural_size_of,
                    atoms,
                );
            }
            #[cfg(feature = "table")]
            if cs.display.is_table() {
                return crate::table::build(
                    dom,
                    id,
                    style_of,
                    vp,
                    container,
                    container_box_of,
                    measure,
                    taffy,
                    calcs,
                    rcs,
                    map,
                    text_boxes,
                    natural_size_of,
                    atoms,
                );
            }
            // a width from the content (ADR-0186): measured first
            if (cs.width.is_intrinsic()
                || cs.min_width.is_intrinsic()
                || cs.max_width.is_intrinsic())
                && !is_replaced(&el.name)
                && rcs.3.get() != Some(id)
                && let Some((min, max, edges)) = content_widths(
                    dom,
                    id,
                    style_of,
                    vp,
                    container,
                    container_box_of,
                    &mut *measure,
                    natural_size_of,
                )
            {
                taffy_adapter::intrinsic_width(&mut tstyle, cs, lc, min, max, edges);
            }
            // a frameset's pane takes its track as its flex size (ADR-0184)
            if let Some(track) = frameset::pane_track(dom, id) {
                use frameset::Track;
                let (basis, grow) = match track {
                    Track::Px(v) => (Dimension::length(v.max(0.0)), 0.0),
                    Track::Percent(p) => (Dimension::percent(p.max(0.0) / 100.0), 0.0),
                    Track::Flex(w) => (Dimension::length(0.0), w.max(0.0)),
                };
                tstyle.flex_basis = basis;
                tstyle.flex_grow = grow;
                tstyle.flex_shrink = 1.0;
            }

            // replaced elements: img/canvas/input etc. - intrinsic size from
            // width/height attrs or style, else a small default.
            if is_replaced(&el.name) {
                let mut w = taffy_adapter::resolve_px(cs.width, cs, lc)
                    .or_else(|| {
                        dom.get_attribute(id, ident::WIDTH)
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0.0);
                let mut h = taffy_adapter::resolve_px(cs.height, cs, lc)
                    .or_else(|| {
                        dom.get_attribute(id, ident::HEIGHT)
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0.0);

                // Form controls with no CSS/attr size still need a usable box -
                // an unstyled `<input>` must not collapse to its border+padding.
                // Text fields: `size` (or `cols`) columns wide, `rows` tall, at
                // ~0.5em/char; checkbox/radio: a small square. `img` asks its
                // decoded natural size, preserving aspect ratio when only one
                // of width/height was given (below). Everything else
                // (canvas/video/...) keeps the 0 default until it has real content.
                if (w <= 0.0 || h <= 0.0) && el.name == ident::IMG {
                    // `nw`/`nh` <= 0 means the image hasn't decoded yet (still
                    // loading, or no `natural_size_of` resolver at all - a
                    // caller that doesn't wire one, e.g. most `rwg-layout`
                    // unit tests): `w`/`h` stay 0 until a resource completion
                    // forces a relayout (`rwg-engine::poll_resources`).
                    let natural = dom
                        .get_attribute(id, ident::SRC)
                        .and_then(|src| natural_size_of.and_then(|f| f(src)))
                        .filter(|s| s.w > 0.0 && s.h > 0.0);
                    if let Some(Size { w: nw, h: nh }) = natural {
                        if w <= 0.0 && h <= 0.0 {
                            w = nw;
                            h = nh;
                        } else if w <= 0.0 {
                            w = h * nw / nh;
                        } else if h <= 0.0 {
                            h = w * nh / nw;
                        }
                    }
                } else if w <= 0.0 || h <= 0.0 {
                    let fs = cs.font_size.max(1.0);
                    let (dw, dh) = match (&*el.name, dom.input_kind(id)) {
                        (_, Some(k)) if k.is_checkable() => (13.0, 13.0),
                        // its label, which its behavior paints (ADR-0189)
                        (_, Some(k)) if k.is_button() => {
                            let label = input_button_label(dom, id).unwrap_or_default();
                            let m = measure.measure(&label, cs, None);
                            ((m.w + 1.0).ceil(), cs.line_height_px().ceil())
                        }
                        (
                            _,
                            Some(
                                InputKind::Image
                                | InputKind::Hidden
                                | InputKind::Range
                                | InputKind::Color
                                | InputKind::File,
                            ),
                        ) => (0.0, 0.0),
                        (_, Some(_)) => {
                            let cols = dom
                                .get_attribute(id, ident::SIZE)
                                .and_then(|s| s.trim().parse::<f32>().ok())
                                .filter(|v| *v > 0.0)
                                .unwrap_or(20.0);
                            // one line + ~2px breathing room top and bottom, so
                            // the text (and caret) actually centre in the box.
                            ((cols * 0.5 * fs).ceil(), (cs.line_height_px() + 4.0).ceil())
                        }
                        (ident::TEXTAREA, _) => {
                            let cols = dom
                                .get_attribute(id, ident::COLS)
                                .and_then(|s| s.trim().parse::<f32>().ok())
                                .filter(|v| *v > 0.0)
                                .unwrap_or(20.0);
                            let rows = dom
                                .get_attribute(id, ident::ROWS)
                                .and_then(|s| s.trim().parse::<f32>().ok())
                                .filter(|v| *v > 0.0)
                                .unwrap_or(2.0);
                            (
                                (cols * 0.5 * fs).ceil(),
                                (rows * cs.line_height_px() + 4.0).ceil(),
                            )
                        }
                        (ident::SELECT, _) => {
                            // its widest `<option>` label, measured (ADR-0224),
                            // and the room the `select` behavior paints its
                            // arrow in: the arrow, a 6px gap, a px of slack
                            let h = (cs.line_height_px() + 4.0).ceil();
                            let widest = dom
                                .select_options(id)
                                .map(|o| measure.label_width(&dom.option_label(o), cs))
                                .fold(1.5 * fs, f32::max);
                            let arrow = (h * 0.5).clamp(6.0, 12.0);
                            ((widest + 6.0 + arrow + 1.0).ceil(), h)
                        }
                        _ => (0.0, 0.0),
                    };
                    if w <= 0.0 {
                        w = dw;
                    }
                    if h <= 0.0 {
                        h = dh;
                    }
                }

                // A replaced box with no CSS size must take its intrinsic
                // (width/height attr) size, not stretch to its container the way
                // an `auto` block would.
                if matches!(cs.width, LengthValue::Auto) && w > 0.0 {
                    tstyle.size.width = Dimension::length(w);
                }
                // a textarea's `rows` height is only its natural one (the
                // measure returns it): a flex row still stretches it, as in
                // browsers (ADR-0141)
                // nor is a button `<input>`'s label height (ADR-0189)
                if matches!(cs.height, LengthValue::Auto)
                    && h > 0.0
                    && el.name != ident::TEXTAREA
                    && input_button_label(dom, id).is_none()
                {
                    tstyle.size.height = Dimension::length(h);
                }
                let leaf = taffy.new_leaf_with_context(
                    tstyle,
                    Leaf::Replaced {
                        size: Size::new(w.max(0.0), h.max(0.0)),
                        mid: input_baseline(dom, id, cs, &mut *measure),
                    },
                );
                map.insert(id, leaf);
                return Some(leaf);
            }

            if is_inline_context(dom, id, style_of) {
                let inline_level = is_inline_level(cs);
                let mut items = inline_items_for(dom, id, style_of, rcs, lc);
                // an `inside` list marker (ADR-0175): a spacer of its width
                // leads the first line, sitting on the baseline, 0 high
                if marker::has_inside_marker(cs)
                    && let Some(w) = marker::inside_width(dom, id, style_of, &mut *measure, &rcs.1)
                {
                    items.insert(
                        0,
                        inline::InlineItem::Atomic {
                            size: Size::new(w, 0.0),
                            baseline: Some(0.0),
                            style: rcs.get(cs),
                            node: None,
                            key: marker::INSIDE_MARKER,
                        },
                    );
                }
                // atomic boxes (ADR-0139): each laid out on its own now, its
                // size and baseline into the item, its subtree kept to be
                // moved into place once the line is laid out
                for item in &mut items {
                    if let inline::InlineItem::Atomic {
                        size,
                        baseline,
                        node: Some(n),
                        ..
                    } = item
                        && let Some(atom) = layout_atom(
                            dom,
                            *n,
                            style_of,
                            vp,
                            vp.w,
                            container,
                            container_box_of,
                            &mut *measure,
                            natural_size_of,
                        )
                    {
                        *size = atom.size;
                        *baseline = atom.baseline;
                        atoms.insert(*n, atom.tree);
                    }
                }
                // Seeds the leaf's measure cache: taffy will re-ask for the same
                // min-/max-content widths during layout.
                let mut cache: Vec<(i32, Size, Option<f32>)> = Vec::new();
                let base = base_direction(cs);
                #[cfg(feature = "table")]
                if cs.display == CssDisplay::TableCell
                    && let Some(key) = rcs.2.cell_backend.get()
                {
                    rcs.2
                        .cells
                        .borrow_mut()
                        .get_or_insert_with(|| table::CellText::new(key))
                        .seed(id, &items, &mut cache);
                }

                if !matches!(tstyle.display, Display::Flex) {
                    tstyle.display = Display::Block;
                }
                // Never shrink below the longest word: taffy 0.14's automatic
                // `min-width: auto` for a measure-fn *grandchild* (our synthetic
                // inline leaf sits under the element's block box) under-reports
                // by a few px, so a `width:1px` box would render mid-word breaks.
                // Pin the content-box min explicitly. Re-checked after real font
                // metrics landed (still needed - it's a width, not a metrics
                // issue); `text_leaf_min_width_is_the_longest_word` guards it.
                // (a width from the content set its own floor from the
                // measure, which had this pin: ADR-0186)
                let measured = cs.width.is_intrinsic() && rcs.3.get() != Some(id);
                // the shrink-wrap width below is the content's; under
                // `border-box` taffy reads a width as the border box's, so
                // the padding and border go on top (a `<button>` was its
                // label's width). The longest-word floor stays the content's: an
                // explicit border-box width keeps its size, as in CSS.
                let outer = if cs.box_sizing == rwg_css::properties::BoxSizing::BorderBox {
                    let e = taffy_adapter::inline_edges(cs, lc);
                    (e.left.0.px - e.left.1.px) + (e.right.0.px - e.right.1.px)
                } else {
                    0.0
                };
                // A clipped label can shrink below the longest word. Its
                // marker is fitted only after the actual width is known.
                if matches!(cs.min_width, LengthValue::Auto) && !measured && !cs.ellipsizes() {
                    let mc =
                        inline_measure_cached(&items, &mut cache, Some(0.0), &mut *measure, base).w;
                    tstyle.min_size.width = LengthPercentageAuto::length(mc.ceil() + 1.0);
                }
                // inline / inline-block with `width:auto` shrink-wrap to
                // max-content.
                if inline_level && matches!(cs.width, LengthValue::Auto) {
                    let mx = inline_measure_cached(&items, &mut cache, None, &mut *measure, base).w;
                    tstyle.size.width = Dimension::length(mx.ceil() + 1.0 + outer);
                }

                // The element keeps its own box (padding/border/flex behaviour);
                // its inline content is one synthetic measure-fn child that runs
                // `inline::layout_inline` at the element's final content width.
                // `items` moves into the child - no clone.
                let child_style = Style {
                    display: Display::Block,
                    flex_grow: 0.0,
                    flex_shrink: 1.0,
                    ..Default::default()
                };
                let child = taffy.new_leaf_with_context(
                    child_style,
                    Leaf::Inline {
                        items,
                        cache,
                        base,
                        align: cs.text_align,
                    },
                );
                // the out-of-flow boxes this is the containing block of
                let mut children: smallvec::SmallVec<[taffy::NodeId; 1]> =
                    smallvec::smallvec![child];
                for c in place_out_of_flow(dom, id, &el.name, cs, style_of, &rcs.2) {
                    if let Some(tn) = build_node(
                        dom,
                        c,
                        style_of,
                        vp,
                        container,
                        container_box_of,
                        measure,
                        taffy,
                        calcs,
                        rcs,
                        map,
                        text_boxes,
                        natural_size_of,
                        atoms,
                    ) {
                        children.push(tn);
                    }
                }
                let n = taffy.new_with_children(tstyle, &children);
                map.insert(id, n);
                // store the inline leaf (not `n`) so the post-collect fragment
                // pass can reuse its already-built `InlineItem`s.
                text_boxes.push((child, id));
                return Some(n);
            }

            // block/flex container: recurse element + non-empty text children.
            // Descendants see *this* node's own container box (from the last
            // completed layout) once it establishes one, not the inherited
            // one - a `container-type` element is the query container for
            // its own subtree.
            let child_container =
                if cs.rare().container_type == rwg_css::properties::ContainerType::Normal {
                    container
                } else {
                    container_box_of(id)
                };
            let mut children = smallvec::SmallVec::<[taffy::NodeId; 4]>::new();
            // in-flow children, then the out-of-flow boxes this is the
            // containing block of, wherever they sit below it (ADR-0182)
            let in_flow = dom
                .box_children(id)
                .filter(|&c| !dom.node(c).is_element() || !is_out_of_flow(style_of(c)));
            let placed = place_out_of_flow(dom, id, &el.name, cs, style_of, &rcs.2);
            for c in in_flow.chain(placed) {
                if let Some(tn) = build_node(
                    dom,
                    c,
                    style_of,
                    vp,
                    child_container,
                    container_box_of,
                    measure,
                    taffy,
                    calcs,
                    rcs,
                    map,
                    text_boxes,
                    natural_size_of,
                    atoms,
                ) {
                    children.push(tn);
                }
            }
            let n = taffy.new_with_children(tstyle, &children);
            map.insert(id, n);
            Some(n)
        }
        NodeKind::Document | NodeKind::Fragment => {
            let mut children = smallvec::SmallVec::<[taffy::NodeId; 4]>::new();
            for c in dom.children(id) {
                if let Some(tn) = build_node(
                    dom,
                    c,
                    style_of,
                    vp,
                    container,
                    container_box_of,
                    measure,
                    taffy,
                    calcs,
                    rcs,
                    map,
                    text_boxes,
                    natural_size_of,
                    atoms,
                ) {
                    children.push(tn);
                }
            }
            let n = taffy.new_with_children(
                Style {
                    display: Display::Block,
                    ..Default::default()
                },
                &children,
            );
            map.insert(id, n);
            Some(n)
        }
        _ => None,
    }
}

/// An element that takes part in a line as one box (ADR-0139): a replaced
/// element, or an inline-level box establishing its own formatting context.
pub(crate) fn is_atomic(name: &str, cs: &ComputedStyle) -> bool {
    #[cfg(feature = "table")]
    if cs.display == CssDisplay::InlineTable {
        return true;
    }
    is_replaced(name)
        || matches!(
            cs.display,
            CssDisplay::InlineBlock | CssDisplay::InlineFlex | CssDisplay::InlineGrid
        )
}

/// A button `<input>`'s label (ADR-0189): its `value`, else `Submit` /
/// `Reset` for those types; `None` for another element.
pub fn input_button_label(dom: &Dom, id: DomId) -> Option<String> {
    let kind = dom.input_kind(id).filter(|k| k.is_button())?;
    Some(match dom.get_attribute(id, ident::VALUE) {
        Some(v) => v.to_string(),
        None if kind == InputKind::Submit => "Submit".into(),
        None if kind == InputKind::Reset => "Reset".into(),
        None => String::new(),
    })
}

pub(crate) fn is_replaced(name: &str) -> bool {
    matches!(
        name,
        ident::IMG
            | ident::CANVAS
            | ident::VIDEO
            | ident::INPUT
            | ident::TEXTAREA
            | ident::SELECT
            | ident::OBJECT
            | ident::IFRAME
            | "svg"
            // a gauge draws its bar; its content is fallback (ADR-0265)
            | ident::PROGRESS
            | ident::METER
    )
}
