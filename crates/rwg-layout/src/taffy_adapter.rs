//! Everything version-specific to **taffy** lives here, so a future taffy bump
//! is a one-file change. Pinned to **taffy 0.14** (see
//! `docs/adrs/ADR-0014.md`).
//!
//! ## taffy 0.14 unit conventions this crate relies on
//!
//! * [`taffy::Layout::size`] is the **border-box** size; `location` is the
//!   border-box top-left relative to the parent's border box.
//! * `border` / `padding` / `margin` are resolved edge widths (px).
//! * `scrollbar_size.{width,height}` is the gutter taffy reserved for a
//!   `Overflow::Scroll` axis - `width` steals horizontal space (vertical bar),
//!   `height` steals vertical space (horizontal bar).
//! * `scrollable_overflow_rect` is measured from the **scroll origin** (the
//!   padding-box start corner). `right`/`bottom` are `>= 0` and give the
//!   reachable content extent; for a *scroll container* taffy also folds the
//!   box's own end padding into that extent. [`content_scroll_extent`] strips
//!   both paddings to get an extent comparable to the content box.
//! * [`taffy::Layout::scroll_width`] / `scroll_height` are the max scroll
//!   offsets (reachable extent minus the padding box, floored at 0) - used to
//!   decide whether an `overflow: auto` axis actually overflows.

use crate::inline::EdgeLen;
use crate::tree::{CalcTable, LayoutArena};
use rwg_css::properties::{
    AlignKind, ComputedStyle, Display as CssDisplay, FlexDirection as CssFlexDir,
    FlexWrap as CssFlexWrap, Overflow as CssOverflow, ScrollbarGutter,
};
#[cfg(feature = "grid")]
use rwg_css::properties::{
    GridAutoFlow as CssGridAutoFlow, GridLine as CssGridLine, GridPlacement as CssGridPlacement,
    TrackSize,
};
use rwg_css::values::{LengthValue, ResolveCtx};
use rwg_geom::{Edges, Size};

use taffy::prelude::*;
use taffy::{
    AlignContent, AlignItems, AvailableSpace, LengthPercentage, LengthPercentageAuto,
    Overflow as TafOverflow, Point as TafPoint, Size as TafSize, Style,
};

pub(crate) use taffy::NodeId as TafNodeId;

/// Total reserved gutter for a scroll frame along one axis: the bar thickness
/// plus its logical inner/outer margins. This is what taffy's `scrollbar_width`
/// is set to, and what [`crate::BoxLayout::scrollbar`] carries.
pub fn gutter_total(cs: &ComputedStyle) -> f32 {
    (cs.inh().scrollbar_width + cs.rare().scrollbar_margin.inner + cs.rare().scrollbar_margin.outer)
        .max(0.0)
}

// ---------------------------------------------------------------------------
// ComputedStyle -> taffy::Style
// ---------------------------------------------------------------------------

/// Ambient context threaded through every length resolution while building
/// one node's `taffy::Style`: the viewport (`vw`/`vh`) and the nearest
/// ancestor query container's content-box size as of the last completed
/// layout (ADR-0054, `cq*` units) - `None` container means "no eligible
/// container", so every `cq*` unit computes to zero, per spec.
#[derive(Clone, Copy)]
pub(crate) struct LenCtx<'a> {
    pub vp: Size,
    pub container: Option<(f32, f32)>,
    /// where a mixed `calc()` (`LengthValue::Calc`) is registered for taffy
    pub calcs: &'a CalcTable,
}

#[cfg(test)]
impl<'a> LenCtx<'a> {
    pub(crate) fn viewport_only(vp: Size, calcs: &'a CalcTable) -> Self {
        LenCtx {
            vp,
            container: None,
            calcs,
        }
    }
}

fn resolve_ctx(cs: &ComputedStyle, lc: LenCtx<'_>) -> ResolveCtx {
    ResolveCtx {
        font_size: cs.font_size,
        // `rem`: the root element's font size, inherited (ADR-0159)
        root_font_size: cs.inh().root_font_size,
        viewport_w: lc.vp.w,
        viewport_h: lc.vp.h,
        percent_basis: f32::NAN, // percentages left for taffy to resolve
        container_size: lc.container,
    }
}

/// Resolve a length to absolute px, or `None` for `auto` / `%` (taffy resolves
/// those against the parent). Used for replaced-element intrinsic sizing.
pub(crate) fn resolve_px(lv: LengthValue, cs: &ComputedStyle, lc: LenCtx<'_>) -> Option<f32> {
    match lv {
        LengthValue::Auto => None,
        LengthValue::Percent(_) | LengthValue::Calc { .. } | LengthValue::Expr(_) => None,
        other => other.resolve(&resolve_ctx(cs, lc)),
    }
}

/// An inline element's edges (ADR-0235): on its left and right, its
/// margin + border + padding and, of that, the margin; above and below,
/// its border + padding. A percentage is kept apart, for the block's
/// lines to resolve against its width; `auto` and a `calc()` with a
/// percentage count as 0.
#[derive(PartialEq)]
pub(crate) struct InlineEdges {
    pub left: (EdgeLen, EdgeLen),
    pub right: (EdgeLen, EdgeLen),
    pub top: EdgeLen,
    pub bottom: EdgeLen,
}

pub(crate) fn inline_edges(cs: &ComputedStyle, lc: LenCtx<'_>) -> InlineEdges {
    use rwg_css::properties::BorderStyle;
    let px = |lv: LengthValue| match lv {
        LengthValue::Percent(p) => EdgeLen {
            px: 0.0,
            pct: p / 100.0,
        },
        _ => EdgeLen {
            px: resolve_px(lv, cs, lc).unwrap_or(0.0),
            pct: 0.0,
        },
    };
    let plus = |a: EdgeLen, b: EdgeLen| EdgeLen {
        px: a.px + b.px,
        pct: a.pct + b.pct,
    };
    let fixed = |px: f32| EdgeLen { px, pct: 0.0 };
    let border = |w: f32, s: BorderStyle| {
        if matches!(s, BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            w
        }
    };
    let side = |m: LengthValue, b: f32, p: LengthValue| {
        let m = px(m);
        (plus(plus(m, fixed(b)), px(p)), m)
    };
    let (w, s) = (&cs.border_width, &cs.border_style);
    InlineEdges {
        left: side(cs.margin.left, border(w.left, s.left), cs.padding.left),
        right: side(cs.margin.right, border(w.right, s.right), cs.padding.right),
        top: plus(fixed(border(w.top, s.top)), px(cs.padding.top)),
        bottom: plus(fixed(border(w.bottom, s.bottom)), px(cs.padding.bottom)),
    }
}

/// A `calc()` value as the expression layout resolves (ADR-0079).
fn calc_expr(lv: LengthValue, cs: &ComputedStyle) -> Option<rwg_css::values::CalcExpr> {
    match lv.calc_parts() {
        Some((px, percent)) => Some(rwg_css::values::CalcExpr::Linear { px, percent }),
        None => cs.calc_expr(lv).cloned(),
    }
}

fn dim(lv: LengthValue, cs: &ComputedStyle, lc: LenCtx<'_>) -> Dimension {
    match lv {
        // a content size is measured by layout, `auto` until then (ADR-0186)
        LengthValue::Auto
        | LengthValue::MinContent
        | LengthValue::MaxContent
        | LengthValue::FitContent => Dimension::auto(),
        LengthValue::Percent(p) => Dimension::percent(p / 100.0),
        LengthValue::Calc { .. } | LengthValue::Expr(_) => match calc_expr(lv, cs) {
            Some(e) => Dimension::calc(lc.calcs.handle(e)),
            None => Dimension::auto(),
        },
        other => Dimension::length(other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0)),
    }
}

fn lpa(lv: LengthValue, cs: &ComputedStyle, lc: LenCtx<'_>) -> LengthPercentageAuto {
    match lv {
        LengthValue::Auto
        | LengthValue::MinContent
        | LengthValue::MaxContent
        | LengthValue::FitContent => LengthPercentageAuto::auto(),
        LengthValue::Percent(p) => LengthPercentageAuto::percent(p / 100.0),
        LengthValue::Calc { .. } | LengthValue::Expr(_) => match calc_expr(lv, cs) {
            Some(e) => LengthPercentageAuto::calc(lc.calcs.handle(e)),
            None => LengthPercentageAuto::auto(),
        },
        other => LengthPercentageAuto::length(other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0)),
    }
}

fn lp(lv: LengthValue, cs: &ComputedStyle, lc: LenCtx<'_>) -> LengthPercentage {
    match lv {
        LengthValue::Auto
        | LengthValue::MinContent
        | LengthValue::MaxContent
        | LengthValue::FitContent => LengthPercentage::length(0.0),
        LengthValue::Percent(p) => LengthPercentage::percent(p / 100.0),
        LengthValue::Calc { .. } | LengthValue::Expr(_) => match calc_expr(lv, cs) {
            Some(e) => LengthPercentage::calc(lc.calcs.handle(e)),
            None => LengthPercentage::length(0.0),
        },
        other => LengthPercentage::length(other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0)),
    }
}

fn map_overflow(o: CssOverflow) -> TafOverflow {
    match o {
        CssOverflow::Visible => TafOverflow::Visible,
        // Only `scroll` reserves a gutter unconditionally; `auto` starts Hidden
        // and is promoted to Scroll in pass 2b iff it actually overflows.
        CssOverflow::Scroll => TafOverflow::Scroll,
        _ => TafOverflow::Hidden,
    }
}

fn align_items_from(a: AlignKind) -> Option<AlignItems> {
    // taffy 0.14: AlignItems is a struct with SCREAMING_SNAKE associated consts.
    Some(match a {
        AlignKind::Auto => return None,
        AlignKind::Start | AlignKind::FlexStart => AlignItems::FLEX_START,
        AlignKind::End | AlignKind::FlexEnd => AlignItems::FLEX_END,
        AlignKind::Center => AlignItems::CENTER,
        AlignKind::Baseline => AlignItems::BASELINE,
        _ => AlignItems::STRETCH,
    })
}

fn align_content_from(a: AlignKind) -> Option<AlignContent> {
    Some(match a {
        AlignKind::Auto => return None,
        AlignKind::Start | AlignKind::FlexStart => AlignContent::FLEX_START,
        AlignKind::End | AlignKind::FlexEnd => AlignContent::FLEX_END,
        AlignKind::Center => AlignContent::CENTER,
        AlignKind::Stretch => AlignContent::STRETCH,
        AlignKind::SpaceBetween => AlignContent::SPACE_BETWEEN,
        AlignKind::SpaceAround => AlignContent::SPACE_AROUND,
        AlignKind::SpaceEvenly => AlignContent::SPACE_EVENLY,
        AlignKind::Baseline => AlignContent::FLEX_START,
    })
}

/// `scrollbar-gutter: stable` on a scroll container (ADR-0088): its vertical
/// gutter is reserved whether or not it overflows. `overflow: visible` /
/// `clip` boxes have no scrollbar to make room for.
pub(crate) fn stable_gutter(cs: &ComputedStyle) -> bool {
    matches!(
        cs.rare().scrollbar_gutter,
        ScrollbarGutter::Stable | ScrollbarGutter::StableBothEdges
    ) && matches!(
        cs.overflow_y,
        CssOverflow::Auto | CssOverflow::Hidden | CssOverflow::Scroll
    )
}

/// Is this `scrollbar-gutter: stable both-edges` on a scroll container?
fn both_edges(cs: &ComputedStyle) -> bool {
    cs.rare().scrollbar_gutter == ScrollbarGutter::StableBothEdges && stable_gutter(cs)
}

/// Under `both-edges` with `box-sizing: content-box`, a definite width less
/// the left gutter: both gutters come out of the content, as the right one
/// does, instead of the left one (emulated as padding) widening the box.
/// `None` = use the width as is.
fn width_less_left_gutter(
    lv: LengthValue,
    cs: &ComputedStyle,
    lc: LenCtx<'_>,
) -> Option<LengthPercentage> {
    if !both_edges(cs) || cs.box_sizing != rwg_css::properties::BoxSizing::ContentBox {
        return None;
    }
    let g = gutter_total(cs);
    use rwg_css::values::CalcExpr;
    Some(match lv {
        LengthValue::Auto => return None,
        LengthValue::Percent(p) => {
            LengthPercentage::calc(lc.calcs.handle(CalcExpr::Linear { px: -g, percent: p }))
        }
        LengthValue::Calc { .. } | LengthValue::Expr(_) => {
            let e = calc_expr(lv, cs)?;
            LengthPercentage::calc(lc.calcs.handle(CalcExpr::Sum(vec![
                e,
                CalcExpr::Linear {
                    px: -g,
                    percent: 0.0,
                },
            ])))
        }
        other => LengthPercentage::length(
            (other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0) - g).max(0.0),
        ),
    })
}

/// The left padding - plus, under `scrollbar-gutter: stable both-edges`,
/// a gutter's width, mirroring the scrollbar's on the right (ADR-0088).
fn padding_left(cs: &ComputedStyle, lc: LenCtx<'_>) -> LengthPercentage {
    if !both_edges(cs) {
        return lp(cs.padding.left, cs, lc);
    }
    let g = gutter_total(cs);
    match cs.padding.left {
        LengthValue::Percent(p) => LengthPercentage::calc(
            lc.calcs
                .handle(rwg_css::values::CalcExpr::Linear { px: g, percent: p }),
        ),
        LengthValue::Calc { .. } | LengthValue::Expr(_) => match calc_expr(cs.padding.left, cs) {
            Some(e) => {
                LengthPercentage::calc(lc.calcs.handle(rwg_css::values::CalcExpr::Sum(vec![
                    e,
                    rwg_css::values::CalcExpr::Linear {
                        px: g,
                        percent: 0.0,
                    },
                ])))
            }
            None => LengthPercentage::length(g),
        },
        LengthValue::Auto => LengthPercentage::length(g),
        other => LengthPercentage::length(other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0) + g),
    }
}

/// `scrollbar-gutter: predict` on an `overflow-y: auto` box: start with the
/// gutter, as if it overflowed; layout drops it if not (ADR-0088).
pub(crate) fn predicted_gutter(cs: &ComputedStyle) -> bool {
    cs.rare().scrollbar_gutter == ScrollbarGutter::Predict && cs.overflow_y == CssOverflow::Auto
}

/// `scrollbar-gutter: overlay` on a scroll container: its bars take no room
/// (ADR-0088).
fn overlay_bars(cs: &ComputedStyle) -> bool {
    cs.rare().scrollbar_gutter == ScrollbarGutter::Overlay
        && (cs.overflow_x.is_scrollable() || cs.overflow_y.is_scrollable())
}

/// `Scroll` as `Hidden`: clipped, scrollable, but no gutter.
trait NoGutter {
    fn min_hidden(self) -> Self;
}

impl NoGutter for TafOverflow {
    fn min_hidden(self) -> Self {
        match self {
            TafOverflow::Scroll => TafOverflow::Hidden,
            o => o,
        }
    }
}

/// Map one [`ComputedStyle`] to a [`taffy::Style`] (block / flex / grid).
pub(crate) fn to_taffy_style(cs: &ComputedStyle, lc: LenCtx<'_>) -> Style {
    use rwg_css::properties::{BorderStyle, BoxSizing as CssBoxSizing, Position as CssPosition};

    let disp = match cs.display {
        CssDisplay::None => Display::None,
        CssDisplay::Flex | CssDisplay::InlineFlex => Display::Flex,
        #[cfg(feature = "grid")]
        CssDisplay::Grid | CssDisplay::InlineGrid => Display::Grid,
        #[cfg(feature = "table")]
        CssDisplay::Table | CssDisplay::InlineTable => Display::Grid,
        _ => Display::Block, // block / inline / inline-block / contents (grid too, feature off)
    };

    let eff_border = |w: f32, style: BorderStyle| {
        if matches!(style, BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            w
        }
    };

    Style {
        display: disp,
        // taffy mirrors block, flex and grid placement, the scroll origin
        // and the scrollbar gutter for a right-to-left box (ADR-0202)
        direction: match cs.direction {
            rwg_css::properties::Direction::Ltr => taffy::Direction::Ltr,
            rwg_css::properties::Direction::Rtl => taffy::Direction::Rtl,
        },
        position: match cs.position {
            CssPosition::Absolute | CssPosition::Fixed => Position::Absolute,
            _ => Position::Relative,
        },
        box_sizing: match cs.box_sizing {
            CssBoxSizing::BorderBox => BoxSizing::BorderBox,
            CssBoxSizing::ContentBox => BoxSizing::ContentBox,
        },
        overflow: if overlay_bars(cs) {
            // the bars are drawn over the content: no room on either axis
            TafPoint {
                x: map_overflow(cs.overflow_x).min_hidden(),
                y: map_overflow(cs.overflow_y).min_hidden(),
            }
        } else {
            TafPoint {
                x: map_overflow(cs.overflow_x),
                y: if stable_gutter(cs) || predicted_gutter(cs) {
                    TafOverflow::Scroll
                } else {
                    map_overflow(cs.overflow_y)
                },
            }
        },
        // taffy reserves this on any axis whose overflow is `Scroll`.
        scrollbar_width: if overlay_bars(cs) {
            0.0
        } else if cs.overflow_x == CssOverflow::Scroll
            || cs.overflow_y == CssOverflow::Scroll
            || stable_gutter(cs)
            || predicted_gutter(cs)
        {
            gutter_total(cs)
        } else {
            0.0
        },
        // a sticky box's insets are where it sticks, not an offset
        // (ADR-0174): laid out as an unshifted relative box
        inset: if cs.position == CssPosition::Sticky {
            taffy::Rect {
                left: LengthPercentageAuto::auto(),
                right: LengthPercentageAuto::auto(),
                top: LengthPercentageAuto::auto(),
                bottom: LengthPercentageAuto::auto(),
            }
        } else {
            taffy::Rect {
                left: lpa(cs.inset.left, cs, lc),
                right: lpa(cs.inset.right, cs, lc),
                top: lpa(cs.inset.top, cs, lc),
                bottom: lpa(cs.inset.bottom, cs, lc),
            }
        },
        size: TafSize {
            width: width_less_left_gutter(cs.width, cs, lc)
                .map_or_else(|| dim(cs.width, cs, lc), Dimension::from),
            height: dim(cs.height, cs, lc),
        },
        // taffy 0.14: min/max_size are `LengthPercentageAuto`, not `Dimension`.
        min_size: TafSize {
            width: width_less_left_gutter(cs.min_width, cs, lc)
                .map_or_else(|| lpa(cs.min_width, cs, lc), LengthPercentageAuto::from),
            height: lpa(cs.min_height, cs, lc),
        },
        max_size: TafSize {
            width: width_less_left_gutter(cs.max_width, cs, lc)
                .map_or_else(|| lpa(cs.max_width, cs, lc), LengthPercentageAuto::from),
            height: lpa(cs.max_height, cs, lc),
        },
        margin: taffy::Rect {
            left: lpa(cs.margin.left, cs, lc),
            right: lpa(cs.margin.right, cs, lc),
            top: lpa(cs.margin.top, cs, lc),
            bottom: lpa(cs.margin.bottom, cs, lc),
        },
        padding: taffy::Rect {
            left: padding_left(cs, lc),
            right: lp(cs.padding.right, cs, lc),
            top: lp(cs.padding.top, cs, lc),
            bottom: lp(cs.padding.bottom, cs, lc),
        },
        border: taffy::Rect {
            left: LengthPercentage::length(eff_border(cs.border_width.left, cs.border_style.left)),
            right: LengthPercentage::length(eff_border(
                cs.border_width.right,
                cs.border_style.right,
            )),
            top: LengthPercentage::length(eff_border(cs.border_width.top, cs.border_style.top)),
            bottom: LengthPercentage::length(eff_border(
                cs.border_width.bottom,
                cs.border_style.bottom,
            )),
        },
        gap: TafSize {
            width: lp(cs.column_gap, cs, lc),
            height: lp(cs.row_gap, cs, lc),
        },
        flex_direction: match cs.flex_direction {
            CssFlexDir::Row => FlexDirection::Row,
            CssFlexDir::RowReverse => FlexDirection::RowReverse,
            CssFlexDir::Column => FlexDirection::Column,
            CssFlexDir::ColumnReverse => FlexDirection::ColumnReverse,
        },
        flex_wrap: match cs.flex_wrap {
            CssFlexWrap::NoWrap => FlexWrap::NoWrap,
            CssFlexWrap::Wrap => FlexWrap::Wrap,
            CssFlexWrap::WrapReverse => FlexWrap::WrapReverse,
        },
        flex_grow: cs.flex_grow,
        flex_shrink: cs.flex_shrink,
        flex_basis: dim(cs.flex_basis, cs, lc),
        align_items: align_items_from(cs.align_items),
        align_self: align_items_from(cs.align_self),
        align_content: align_content_from(cs.align_content),
        justify_content: align_content_from(cs.justify_content),
        #[cfg(feature = "grid")]
        grid_template_columns: cs
            .grid()
            .template_columns
            .iter()
            .map(|&t| track(t, cs, lc))
            .collect(),
        #[cfg(feature = "grid")]
        grid_template_rows: cs
            .grid()
            .template_rows
            .iter()
            .map(|&t| track(t, cs, lc))
            .collect(),
        #[cfg(feature = "grid")]
        grid_auto_flow: match cs.grid().auto_flow {
            CssGridAutoFlow::Row => GridAutoFlow::Row,
            CssGridAutoFlow::Column => GridAutoFlow::Column,
            CssGridAutoFlow::RowDense => GridAutoFlow::RowDense,
            CssGridAutoFlow::ColumnDense => GridAutoFlow::ColumnDense,
        },
        #[cfg(feature = "grid")]
        grid_column: grid_line(cs.grid().column),
        #[cfg(feature = "grid")]
        grid_row: grid_line(cs.grid().row),
        ..Default::default()
    }
}

/// One `grid-template-*` track -> taffy `GridTemplateComponent`. `repeat()` was
/// already expanded at parse time, so every entry here is a single track.
#[cfg(feature = "grid")]
fn track(t: TrackSize, cs: &ComputedStyle, lc: LenCtx<'_>) -> GridTemplateComponent<String> {
    match t {
        TrackSize::Auto => auto(),
        TrackSize::Fr(f) => fr(f as f64),
        TrackSize::MinContent => min_content(),
        TrackSize::MaxContent => max_content(),
        TrackSize::Len(LengthValue::Percent(p)) => percent((p / 100.0) as f64),
        TrackSize::Len(lv @ (LengthValue::Calc { .. } | LengthValue::Expr(_))) => {
            let Some(e) = calc_expr(lv, cs) else {
                return auto();
            };
            let h = lc.calcs.handle(e);
            minmax(
                MinTrackSizingFunction::calc(h),
                MaxTrackSizingFunction::calc(h),
            )
        }
        TrackSize::Len(other) => length(other.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0) as f64),
    }
}

#[cfg(feature = "grid")]
fn grid_line(gl: CssGridLine) -> taffy::Line<GridPlacement<String>> {
    let place = |p: CssGridPlacement| match p {
        CssGridPlacement::Auto => GridPlacement::Auto,
        CssGridPlacement::Line(n) => line(n),
        CssGridPlacement::Span(n) => span(n),
    };
    taffy::Line {
        start: place(gl.start),
        end: place(gl.end),
    }
}

// ---------------------------------------------------------------------------
// running layout
// ---------------------------------------------------------------------------

/// A leaf's measure function as taffy's tree takes it: `dyn`, so there is
/// one tree type and one copy of taffy's algorithms (ADR-0196).
type DynMeasure<'a, Ctx> =
    dyn FnMut(TafSize<Option<f32>>, TafSize<AvailableSpace>, Option<&mut Ctx>) -> TafSize<f32> + 'a;

/// Run taffy's layout pass. `measure` is called for every leaf that has a
/// context: `(known_dimensions, available_space, ctx) -> size`.
///
/// Wraps the 0.14 measure-fn shape - `(LayoutInput, NodeId, Option<&mut Ctx>,
/// &Style) -> LayoutOutput` - and defers to `compute_leaf_layout` so
/// padding/border/size styles are applied around the measured content size.
pub(crate) fn compute_layout<Ctx: crate::tree::LeafBaseline, F>(
    tree: &mut LayoutArena<Ctx>,
    root: TafNodeId,
    avail: TafSize<AvailableSpace>,
    calcs: &CalcTable,
    measure: F,
) where
    F: FnMut(TafSize<Option<f32>>, TafSize<AvailableSpace>, Option<&mut Ctx>) -> TafSize<f32>,
{
    // taffy stretches only a *block* root to the available width (minus its
    // margins, `compute_root_layout`); a flex / grid root with `width: auto`
    // would shrink to its content instead. The root is the page's `<body>`
    // (or a subtree being laid out on its own), which is block-level in its
    // initial containing block whatever its inner `display` - so give a
    // non-block root the same stretch, for this pass only.
    let stretched = stretch_non_block_root(tree, root, avail);
    // through `dyn`: taffy's algorithms are generic over the tree, and so
    // over the measure function; a closure type per call site would compile
    // all of flexbox / grid / block once per caller (ADR-0196)
    let mut measure = measure;
    let measure: &mut DynMeasure<'_, Ctx> = &mut measure;
    tree.compute_layout_with_measure(root, avail, calcs, measure);
    if let Some(original) = stretched {
        tree.set_style(root, original);
    }
}

/// For a non-block root with an `auto` width and a definite available
/// width, set its border-box width to `available - horizontal margins`
/// (taffy's own rule for a block root). Returns the original style to
/// restore afterwards, or `None` when nothing changed.
fn stretch_non_block_root<Ctx>(
    tree: &mut LayoutArena<Ctx>,
    root: TafNodeId,
    avail: TafSize<AvailableSpace>,
) -> Option<Style> {
    let AvailableSpace::Definite(w) = avail.width else {
        return None;
    };
    let style = tree.style(root);
    if matches!(style.display, Display::Block | Display::None) || !style.size.width.is_auto() {
        return None;
    }
    let original = style.clone();
    use taffy::util::ResolveOrZero;
    let margin = |m: LengthPercentageAuto| -> f32 { m.resolve_or_zero(Some(w), |_, _| 0.0) };
    let width = (w - margin(original.margin.left) - margin(original.margin.right)).max(0.0);
    let mut stretched = original.clone();
    stretched.size.width = Dimension::length(width);
    stretched.box_sizing = taffy::BoxSizing::BorderBox;
    tree.set_style(root, stretched);
    Some(original)
}

// ---------------------------------------------------------------------------
// reading a computed taffy::Layout
// ---------------------------------------------------------------------------

/// The bits of a [`taffy::Layout`] this crate consumes, normalised to
/// `rwg-geom` types and with the 0.14 unit quirks resolved.
pub(crate) struct NodeGeom {
    /// border-box top-left relative to the parent's border box
    pub location: (f32, f32),
    /// border-box size
    pub size: Size,
    pub border: Edges,
    pub padding: Edges,
    pub margin: Edges,
    /// reserved scrollbar gutter (LTR: `right` = vertical bar, `bottom` = horizontal)
    pub scrollbar: Edges,
    pub order: u32,
}

fn edges(r: taffy::Rect<f32>) -> Edges {
    Edges {
        top: r.top,
        right: r.right,
        bottom: r.bottom,
        left: r.left,
    }
}

/// Give `style` the widths `cs` asks of its content (ADR-0186), from its
/// measured `min` / `max`-content border-box widths and `edges` (padding +
/// border across):
/// - `min-content` / `max-content`: that width;
/// - `fit-content`: `max-content`, no wider than the space there is (100%
///   of the containing block less the margins), no narrower than
///   `min-content` (unless `min-width` says otherwise); then the author's
///   `max-width`.
pub(crate) fn intrinsic_width(
    style: &mut Style,
    cs: &ComputedStyle,
    lc: LenCtx<'_>,
    min: f32,
    max: f32,
    edges: f32,
) {
    let content_box = cs.box_sizing == rwg_css::properties::BoxSizing::ContentBox;
    let w = |border_box: f32| {
        if content_box {
            (border_box - edges).max(0.0)
        } else {
            border_box
        }
    };
    let pick = |l: LengthValue| match l {
        LengthValue::MinContent => Some(w(min)),
        LengthValue::MaxContent | LengthValue::FitContent => Some(w(max)),
        _ => None,
    };
    if let Some(v) = pick(cs.min_width) {
        style.min_size.width = LengthPercentageAuto::length(v);
    }
    if let Some(v) = pick(cs.max_width) {
        style.max_size.width = LengthPercentageAuto::length(v);
    }
    match cs.width {
        LengthValue::FitContent => {
            style.size.width = Dimension::length(w(max));
            // the space there is: the containing block less the margins
            // (and the box's own edges, under `content-box`)
            let px = |l: LengthValue| l.resolve(&resolve_ctx(cs, lc)).unwrap_or(0.0);
            let less =
                px(cs.margin.left) + px(cs.margin.right) + if content_box { edges } else { 0.0 };
            let room = rwg_css::values::CalcExpr::Linear {
                px: -less,
                percent: 100.0,
            };
            let author = match cs.max_width {
                LengthValue::Auto => None,
                l if l.is_intrinsic() => None,
                LengthValue::Percent(p) => Some(rwg_css::values::CalcExpr::Linear {
                    px: 0.0,
                    percent: p,
                }),
                l @ (LengthValue::Calc { .. } | LengthValue::Expr(_)) => calc_expr(l, cs),
                l => l
                    .resolve(&resolve_ctx(cs, lc))
                    .map(|v| rwg_css::values::CalcExpr::Linear {
                        px: v,
                        percent: 0.0,
                    }),
            };
            // no narrower than min-content - but the author's max-width
            // still wins, as it applies after `fit-content` is worked out
            let floor = rwg_css::values::CalcExpr::Linear {
                px: w(min),
                percent: 0.0,
            };
            let (cap, floor) = match author {
                Some(a) => (
                    rwg_css::values::CalcExpr::Min(vec![room, a.clone()]),
                    rwg_css::values::CalcExpr::Min(vec![floor, a]),
                ),
                None => (room, floor),
            };
            style.max_size.width = LengthPercentageAuto::calc(lc.calcs.handle(cap));
            if matches!(cs.min_width, LengthValue::Auto) {
                style.min_size.width = LengthPercentageAuto::calc(lc.calcs.handle(floor));
            }
        }
        l => {
            if let Some(v) = pick(l) {
                style.size.width = Dimension::length(v);
            }
        }
    }
}

pub(crate) fn read(l: &taffy::Layout) -> NodeGeom {
    NodeGeom {
        location: (l.location.x, l.location.y),
        size: Size::new(l.size.width, l.size.height),
        border: edges(l.border),
        padding: edges(l.padding),
        margin: edges(l.margin),
        scrollbar: Edges {
            top: 0.0,
            right: l.scrollbar_size.width,
            bottom: l.scrollbar_size.height,
            left: 0.0,
        },
        order: l.order,
    }
}

/// The scrollable content extent relative to the node's **content box**
/// (directly comparable to `BoxLayout::content_box`). `scrollable_overflow_rect`
/// is padding-box-origin relative and, for scroll containers, folds in the
/// box's own end padding - strip both leading and trailing padding.
pub(crate) fn content_scroll_extent(l: &taffy::Layout) -> Size {
    Size::new(
        (l.scrollable_overflow_rect.right - l.padding.left - l.padding.right).max(0.0),
        (l.scrollable_overflow_rect.bottom - l.padding.top - l.padding.bottom).max(0.0),
    )
}

/// Whether the node's content overflows its content box on each axis, using
/// taffy's own max-scroll-offset accessors. Used to promote `overflow: auto`.
pub(crate) fn axis_overflows(l: &taffy::Layout) -> (bool, bool) {
    (l.scroll_width() > 1.0, l.scroll_height() > 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn len(v: f32) -> Dimension {
        Dimension::length(v)
    }
    fn rect(v: f32) -> taffy::Rect<LengthPercentage> {
        taffy::Rect {
            left: LengthPercentage::length(v),
            right: LengthPercentage::length(v),
            top: LengthPercentage::length(v),
            bottom: LengthPercentage::length(v),
        }
    }
    fn definite(w: f32, h: f32) -> TafSize<AvailableSpace> {
        TafSize {
            width: AvailableSpace::Definite(w),
            height: AvailableSpace::Definite(h),
        }
    }

    /// A block box with a taller-than-tall child: the parent's reachable content
    /// extent (via `content_scroll_extent`) is the child's height, *not* the
    /// clamped parent height, and `axis_overflows` reports the y overflow.
    #[test]
    fn scroll_extent_and_overflow_semantics() {
        let mut t: LayoutArena<()> = LayoutArena::new();
        let child = t.new_leaf(Style {
            size: TafSize {
                width: Dimension::percent(1.0),
                height: len(400.0),
            },
            ..Default::default()
        });
        let parent = t.new_with_children(
            Style {
                size: TafSize {
                    width: len(100.0),
                    height: len(80.0),
                },
                padding: rect(4.0),
                overflow: TafPoint {
                    x: TafOverflow::Visible,
                    y: TafOverflow::Scroll,
                },
                scrollbar_width: 0.0,
                ..Default::default()
            },
            &[child],
        );
        compute_layout(
            &mut t,
            parent,
            definite(100.0, 80.0),
            &CalcTable::default(),
            |_, _, _| TafSize::ZERO,
        );

        let l = t.layout(parent);
        let ext = content_scroll_extent(l);
        // content box height = 80 - 4 - 4 = 72; child is 400 -> extent ~400.
        assert!(ext.h >= 399.0 && ext.h <= 401.0, "extent.h = {}", ext.h);
        // width: child fills the content box, extent must not exceed it (no
        // phantom horizontal overflow from padding).
        assert!(ext.w <= 92.0 + 0.5, "extent.w = {}", ext.w);

        let (ox, oy) = axis_overflows(l);
        assert!(oy && !ox, "expected y-only overflow, got ({ox}, {oy})");
    }

    /// `scrollbar_width` on a `Scroll` axis comes back as `scrollbar_size` and
    /// shrinks the space children get.
    #[test]
    fn reserved_gutter_shrinks_child_area() {
        let mut t: LayoutArena<()> = LayoutArena::new();
        let child = t.new_leaf(Style {
            size: TafSize {
                width: Dimension::percent(1.0),
                height: len(10.0),
            },
            ..Default::default()
        });
        let parent = t.new_with_children(
            Style {
                size: TafSize {
                    width: len(100.0),
                    height: len(50.0),
                },
                overflow: TafPoint {
                    x: TafOverflow::Scroll,
                    y: TafOverflow::Scroll,
                },
                scrollbar_width: 14.0,
                ..Default::default()
            },
            &[child],
        );
        compute_layout(
            &mut t,
            parent,
            definite(100.0, 50.0),
            &CalcTable::default(),
            |_, _, _| TafSize::ZERO,
        );

        let pg = read(t.layout(parent));
        assert_eq!(pg.scrollbar.right, 14.0);
        assert_eq!(pg.scrollbar.bottom, 14.0);
        let cg = read(t.layout(child));
        assert!(
            (cg.size.w - 86.0).abs() < 0.5,
            "child width = {}",
            cg.size.w
        );
    }

    /// `to_taffy_style` maps our align vocabulary onto taffy 0.14's struct consts.
    #[test]
    fn align_mapping() {
        let mut cs = ComputedStyle::initial();
        cs.display = CssDisplay::Flex;
        cs.align_items = AlignKind::Center;
        cs.justify_content = AlignKind::SpaceBetween;
        cs.align_content = AlignKind::Auto;
        let calcs = CalcTable::default();
        let st = to_taffy_style(&cs, LenCtx::viewport_only(Size::new(100.0, 100.0), &calcs));
        assert_eq!(st.align_items, Some(AlignItems::CENTER));
        assert_eq!(st.justify_content, Some(AlignContent::SPACE_BETWEEN));
        assert_eq!(st.align_content, None);
    }
}
