//! `rwg-paint` - walk the styled + laid-out box tree and emit [`rwg_gfx::Canvas`]
//! calls.
//!
//! Paint order (simplified CSS 2.1 appendix E): for each box -
//! box-shadow -> background -> border -> clip -> children (in-flow first, then
//! positioned / z-ordered) -> text. `opacity` and `overflow` push a
//! layer / clip around the subtree. Reordering (positioned / `z-index`) happens
//! only among direct siblings, so every box's emitted commands stay contiguous -
//! which is what makes the display-list spans splice-able (ADR-0028).
//!
//! * **Inline content** - an element establishing an inline formatting context
//!   is painted from the positioned [`rwg_layout::inline::TextFragment`]s
//!   (`emit_inline` / `emit_inline_current`, ADR-0026). Pre-shaped glyph runs
//!   use `draw_glyphs` without reshaping (ADR-0040); fragments without glyph
//!   runs use the `TextRun` string-draw path. A single wrapped string run
//!   remains the fallback when no inline layout is available.
//! * **Node spans** - `paint_box` brackets each box in
//!   `canvas.enter_node` / `leave_node` so the recorder can note the command
//!   range it owns, for incremental repaint (ADR-0028).
//! * **Scrollbars** - drawn here from the style-resolved [`ScrollbarStyle`],
//!   sharing geometry with `rwg-engine` hit-testing (ADR-0023).
//!
//! v1 gaps: no stacking-context isolation beyond opacity, `background-image`
//! is `url()` only - no gradients (still raw), no `-position` / `-size` /
//! `-repeat` (native size, tiled from the box's top-left; ADR-0041) - single
//! `box-shadow` only, no `::before` / `::after`.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]
// The paint walk threads the same handful of read-only lookups (style,
// scroll, overlay, image) through every recursive call - a context struct
// would just move the same count into field accesses. Matches rwg-gfx /
// rwg-win's own allow for the same shape of problem.
#![allow(clippy::too_many_arguments)]

use rwg_css::properties::{BorderStyle, ComputedStyle, Overflow, Position, Visibility};
use rwg_css::values::{ResolveCtx, ValueParser};
use rwg_dom::{Dom, NodeId, NodeKind};
use rwg_geom::{Affine, Edges, Point, Rect};
use rwg_gfx::{
    BorderSpec, BoxLength, Canvas, Corners, DecorationLine, Gradient, GradientStop, LineStyle,
    Radial, RadialSize, TextRun, ToCorner,
};
use rwg_layout::LayoutTree;
use rwg_value::Color;
use rwg_value::names::ident;

/// A hook the walk calls once per element, right after the element's own
/// content is emitted and still inside its `enter_node` / `leave_node` span
/// (so the commands are part of that node's retained-list span, ADR-0028) and
/// inside any scroll transform / clip. Given the element's `content_box` in
/// document coordinates. The engine wires this to
/// [`Behavior::paint`](../rwg_engine) so a native control (a text `<input>`,
/// ADR-0038) draws itself.
pub type PaintOverlay<'a> = &'a dyn Fn(&mut dyn Canvas, NodeId, Rect);

/// Native content hooks. The optional underlay paints after the box background
/// and before its text/children, inside the same retained span and transforms.
#[derive(Clone, Copy)]
pub struct PaintHooks<'a> {
    #[cfg(any(feature = "table", feature = "vtree"))]
    thumb: Option<(NodeId, f32)>,
    overlay: Option<PaintOverlay<'a>>,
    #[cfg(feature = "tree")]
    underlay: Option<PaintOverlay<'a>>,
}
impl<'a> PaintHooks<'a> {
    #[cfg(any(feature = "table", feature = "vtree"))]
    /// Override only the vertical thumb during deferred virtual scrolling.
    pub fn with_thumb(mut self, thumb: Option<(NodeId, f32)>) -> Self {
        self.thumb = thumb;
        self
    }
    pub fn new(overlay: Option<PaintOverlay<'a>>) -> Self {
        Self {
            overlay,
            #[cfg(feature = "tree")]
            underlay: None,
            #[cfg(any(feature = "table", feature = "vtree"))]
            thumb: None,
        }
    }
    #[cfg(feature = "tree")]
    pub fn with_underlay(mut self, underlay: Option<PaintOverlay<'a>>) -> Self {
        self.underlay = underlay;
        self
    }
}

/// Resolve a `background-image: url(...)` raw value to a ready, decoded
/// image, given the URL exactly as written in the CSS. `None` means "nothing
/// to paint yet" - still loading, or the load/decode failed - not an error:
/// the engine wires this to its per-URL resource cache (`Document::resource`,
/// ADR-0041), which kicks off the load on first ask and repaints once it
/// resolves, so a later call with the same URL naturally returns `Some`.
pub type ImageOf<'a> = &'a dyn Fn(&str) -> Option<rwg_gfx::ImageHandle>;

/// Paint the subtree rooted at `root` into `canvas`. `style_of` returns the
/// computed style of any element; `layout` holds absolute geometry;
/// `scroll_of` returns a scrollable element's current scroll offset (px);
/// `overlay`, if given, is called per element to let a native control paint
/// itself (see [`PaintOverlay`]); `image_of`, if given, resolves
/// `background-image: url(...)` (see [`ImageOf`]).
pub fn paint_subtree<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    root: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: Option<PaintOverlay<'_>>,
    image_of: Option<ImageOf<'_>>,
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    paint_subtree_skipping(
        canvas,
        dom,
        layout,
        root,
        style_of,
        scroll_of,
        overlay,
        image_of,
        &[],
    );
}

/// [`paint_subtree`], but each descendant in `skip` (and its whole subtree)
/// is left out entirely - no commands and no `NodeSpan`, so the caller can
/// paint it in a separate pass under a different transform/clip and its span
/// stays unique in the list. The engine uses this for the pinned
/// custom-chrome `<title>` strip (ADR-0059) and `position: fixed` boxes
/// (ADR-0177), which live inside `<body>`'s DOM subtree but never scroll
/// with the page. `root` itself is never skipped (only descendants are
/// filtered).
pub fn paint_subtree_skipping<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    root: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: Option<PaintOverlay<'_>>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    paint_subtree_skipping_with_hooks(
        canvas,
        dom,
        layout,
        root,
        style_of,
        scroll_of,
        PaintHooks::new(overlay),
        image_of,
        skip,
    );
}

/// [`paint_subtree`] with ordered native content hooks.
pub fn paint_subtree_with_hooks<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    root: NodeId,
    style_of: S,
    scroll_of: SC,
    hooks: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> Point + Copy,
{
    paint_subtree_skipping_with_hooks(
        canvas,
        dom,
        layout,
        root,
        style_of,
        scroll_of,
        hooks,
        image_of,
        &[],
    );
}

/// [`paint_subtree_skipping`] with ordered native content hooks.
pub fn paint_subtree_skipping_with_hooks<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    root: NodeId,
    style_of: S,
    scroll_of: SC,
    hooks: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> Point + Copy,
{
    paint_box(
        canvas, dom, layout, root, style_of, scroll_of, hooks, image_of, skip,
    );
}

/// Reserved scrollbar gutter is now style-driven: see [`ScrollbarStyle`] and
/// `rwg_layout::gutter_total`.
///
/// Thin overlay-indicator gutter (`overflow: scroll-indicator`).
pub const INDICATOR_W: f32 = 8.0;

/// Style-resolved scrollbar metrics for a scroll frame, in px. Built from
/// `ComputedStyle` via [`ScrollbarStyle::of`]. Shared by paint and hit-testing
/// so they agree on where the bar sits.
///
/// `inner` (toward the content) / `outer` (toward the container border) are
/// **logical**. Today they map to physical left/right assuming LTR. RTL (bar on
/// the left, `inner`/`outer` swapped) is not implemented - see
/// `docs/adrs/ADR-0024.md`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarStyle {
    /// thickness of the drawn bar (the reserved gutter also adds `inner` + `outer`)
    pub thickness: f32,
    /// end padding of the track; `None` = match the frame's border-radius
    pub ends: Option<f32>,
    /// gap between the bar and the content side (default 0 - the content's own
    /// margin/padding is the only separation)
    pub inner: f32,
    /// gap between the bar and the container's border side
    pub outer: f32,
    /// thumb inset along the track (both ends)
    pub thumb_block: f32,
    /// thumb inset across the track (both sides)
    pub thumb_inline: f32,
    pub thumb_color: Color,
    pub track_color: Color,
    /// a right-to-left box's (ADR-0202): the vertical bar on the left, and
    /// the horizontal thumb's rest on the right, where its scroll starts
    pub rtl: bool,
}

impl ScrollbarStyle {
    /// Metrics for an overlay bar with no style input (the page scroller).
    pub const OVERLAY: ScrollbarStyle = ScrollbarStyle {
        thickness: INDICATOR_W,
        ends: None,
        inner: 0.0,
        outer: 0.0,
        thumb_block: 0.0,
        thumb_inline: 0.0,
        thumb_color: Color::rgba(0, 0, 0, 110),
        track_color: Color::TRANSPARENT,
        rtl: false,
    };

    /// Resolve from an element's computed style.
    pub fn of(cs: &ComputedStyle) -> ScrollbarStyle {
        ScrollbarStyle {
            thickness: cs.inh().scrollbar_width.max(0.0),
            ends: cs.rare().scrollbar_margin.ends.map(|v| v.max(0.0)),
            inner: cs.rare().scrollbar_margin.inner.max(0.0),
            outer: cs.rare().scrollbar_margin.outer.max(0.0),
            thumb_block: cs.rare().scrollbar_thumb_margin.0.max(0.0),
            thumb_inline: cs.rare().scrollbar_thumb_margin.1.max(0.0),
            thumb_color: cs.inh().scrollbar_color.0,
            track_color: cs.inh().scrollbar_color.1,
            rtl: cs.direction.is_rtl(),
        }
    }
}

/// How a scroll frame's bars behave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollbarKind {
    /// no bar drawn (`overflow: hidden-scroll`, or not overflowing)
    None,
    /// bar drawn in the reserved gutter (`overflow: scroll | auto`)
    Reserved,
    /// thin translucent bar over the content (`overflow: scroll-indicator`)
    Overlay,
}

/// How far a box's painted ink can spill past its **border box**: an outset
/// `box-shadow`'s reach (`blur + spread`, biased by the offset) and the
/// `outline` ring (`outline-offset + outline-width`, ADR-0056). The engine
/// adds this to the incremental-repaint damage rect, for the new style *and*
/// the old one, so a shadow or focus ring that changes or disappears with the
/// box doesn't leave a ghost outside the invalidated region.
pub fn ink_overflow(cs: &ComputedStyle) -> Edges {
    let mut ink = Edges::ZERO;
    if let Some(sh) = cs.raw_get(ident::BOX_SHADOW).and_then(parse_first_shadow)
        && !sh.inset
    {
        // the D2D fallback stacks rings out to ~blur; round up generously so
        // the faint outer ring is never left at the damage-rect edge.
        let reach = sh.blur.max(0.0) * 1.5 + sh.spread.max(0.0) + 2.0;
        ink = Edges {
            top: (reach - sh.offset.y).max(0.0),
            bottom: (reach + sh.offset.y).max(0.0),
            left: (reach - sh.offset.x).max(0.0),
            right: (reach + sh.offset.x).max(0.0),
        };
    }
    if paints_outline(cs) {
        // + 1px for the antialiased edge of the ring
        let o = (cs.rare().outline_offset + cs.rare().outline_width).max(0.0) + 1.0;
        ink = Edges {
            top: ink.top.max(o),
            right: ink.right.max(o),
            bottom: ink.bottom.max(o),
            left: ink.left.max(o),
        };
    }
    ink
}

/// Whether `outline` draws anything (ADR-0056).
fn paints_outline(cs: &ComputedStyle) -> bool {
    cs.rare().outline_width > 0.0
        && !matches!(
            cs.rare().outline_style,
            BorderStyle::None | BorderStyle::Hidden
        )
}

/// Per-axis: is content scrollable, and how are bars shown.
pub fn scroll_axes(cs: &ComputedStyle, bl: &rwg_layout::BoxLayout) -> (bool, bool, ScrollbarKind) {
    // client = visible content area; `content_box` already excludes the reserved
    // gutter, so compare against it directly.
    let client = bl.content_box.size();
    let over_x = cs.overflow_x.is_scrollable() && bl.scroll_size.w > client.w + 1.0;
    let over_y = cs.overflow_y.is_scrollable() && bl.scroll_size.h > client.h + 1.0;

    let hidden_scroll =
        cs.overflow_x == Overflow::HiddenScroll || cs.overflow_y == Overflow::HiddenScroll;
    let kind = if (!over_x && !over_y) || hidden_scroll {
        ScrollbarKind::None
    } else if cs.overflow_x == Overflow::ScrollIndicator
        || cs.overflow_y == Overflow::ScrollIndicator
        || cs.rare().scrollbar_gutter == rwg_css::properties::ScrollbarGutter::Overlay
    {
        // drawn over the content: no gutter was reserved (ADR-0088)
        ScrollbarKind::Overlay
    } else {
        ScrollbarKind::Reserved
    };
    (over_x, over_y, kind)
}

/// `cs`'s corner radii for a box `rc`, clamped to it.
pub fn corners_of(cs: &ComputedStyle, rc: Rect) -> Corners {
    let r = cs.corner_radii(rc.w, rc.h);
    Corners {
        tl: r.tl,
        tr: r.tr,
        br: r.br,
        bl: r.bl,
    }
    .clamped_to(rc)
}

fn is_positioned(cs: &ComputedStyle) -> bool {
    !matches!(cs.position, Position::Static)
}

/// Whether a box paints in its parent's *layered* pass (positioned, or with a
/// `z-index`) rather than in document order with the in-flow children -
/// see `paint_children`. Hit-testing walks siblings in the reverse of this
/// order, so a box drawn on top is also the one hit.
pub fn paints_layered(cs: &ComputedStyle) -> bool {
    is_positioned(cs) || cs.rare().z_index.is_some()
}

/// The full matrix `transform` applies to a box with `border_box` (ADR-0046):
/// the parsed `transform` pivoted around `transform-origin` (default 50% 50%
/// of the border box). `None` for no / identity / unparseable transforms.
/// Paint pushes exactly this; hit-testing maps points through its inverse.
/// Everything that moves `id`'s box from where layout put it (ADR-0174):
/// its sticky offset, then its `transform` (pivoted on the moved box).
/// `None` when nothing does. Paint pushes this; hit-testing maps points
/// through its inverse.
pub fn box_matrix(
    cs: &ComputedStyle,
    layout: &LayoutTree,
    id: NodeId,
    border_box: Rect,
) -> Option<Affine> {
    let d = layout.sticky_offset(id);
    let t = transform_matrix(cs, border_box);
    if d == Point::ZERO {
        return t;
    }
    let shift = Affine::translate(d.x, d.y);
    Some(t.map_or(shift, |m| m.then(shift)))
}

/// Where a box paints: its border box grown by its ink overflow
/// ([`ink_overflow`]) and moved by its `transform` (the bounds of the
/// transformed rectangle). What a damage rect must cover for the box,
/// before or after a change (ADR-0095). Descendants' own transforms aren't
/// followed.
pub fn ink_bounds(cs: &ComputedStyle, border_box: Rect) -> Rect {
    let r = border_box.inflate(ink_overflow(cs));
    match transform_matrix(cs, border_box) {
        Some(m) => transformed_bounds(m, r),
        None => r,
    }
}

/// The axis-aligned bounds of `r` under `m`.
pub fn transformed_bounds(m: Affine, r: Rect) -> Rect {
    let pts = [
        m.transform_point(Point::new(r.x, r.y)),
        m.transform_point(Point::new(r.right(), r.y)),
        m.transform_point(Point::new(r.x, r.bottom())),
        m.transform_point(Point::new(r.right(), r.bottom())),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

pub fn transform_matrix(cs: &ComputedStyle, border_box: Rect) -> Option<Affine> {
    let m = cs
        .raw_get(ident::TRANSFORM)
        .and_then(parse_transform)
        .filter(|m| !m.is_identity())?;
    let (ox, oy) = parse_transform_origin(cs.raw_get(ident::TRANSFORM_ORIGIN));
    let origin = Point::new(
        border_box.x + ox * border_box.w,
        border_box.y + oy * border_box.h,
    );
    // pivot at `origin`: move it to (0,0), apply the transform, move back -
    // `then`'s "self happens first" order matters here (see its own doc).
    Some(
        Affine::translate(-origin.x, -origin.y)
            .then(m)
            .then(Affine::translate(origin.x, origin.y)),
    )
}

/// Paint one box (and, recursively, its subtree), bracketed by
/// `enter_node`/`leave_node` so the recorder can note the command range this box
/// owns.
///
/// **Why the bracketing:** it turns the flat command list into something a
/// caller can patch. A `:hover`, a class toggle, a focus ring - anything that
/// changes only *painting* - otherwise forces the engine to re-walk the entire
/// box tree and rebuild every `DrawCmd` on the frame. Those events fire
/// continuously as the pointer moves over a list; on a laptop that is
/// milliseconds of CPU and megabytes of transient allocation per frame, i.e.
/// battery. With per-box spans the engine re-emits just the box that changed
/// and splices it in. See
/// `docs/adrs/ADR-0028.md`.
fn paint_box<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    id: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    canvas.enter_node(rwg_dom::node_key(id));
    paint_box_inner(
        canvas, dom, layout, id, style_of, scroll_of, overlay, image_of, skip,
    );
    canvas.leave_node();
}

fn paint_box_inner<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    id: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    let node = dom.node(id);

    // Standalone text node with its own layout box (anonymous block wrapping a
    // bare text run). `rwg-layout` always builds an inline formatting context
    // for it, so there is an `inline_of` entry to paint.
    if let NodeKind::Text(_) = &node.kind {
        if let (Some(bl), Some(il)) = (layout.get(id), layout.inline_of(id)) {
            #[cfg(feature = "tree")]
            let text_box = layout
                .native_rows
                .get(&id)
                .map_or(bl.content_box, |r| r.inner);
            #[cfg(not(feature = "tree"))]
            let text_box = bl.content_box;
            #[cfg(feature = "tree")]
            let text_style = |n| {
                let s = style_of(n);
                s.tree.as_ref().map_or(s, |t| &t.content)
            };
            #[cfg(not(feature = "tree"))]
            let text_style = style_of;
            emit_inline_current(canvas, layout, il, text_box, text_style, image_of);
        }
        return;
    }

    let is_doc_like = matches!(node.kind, NodeKind::Document | NodeKind::Fragment);
    if !node.is_element() && !is_doc_like {
        return;
    }

    let cs = if is_doc_like {
        None
    } else {
        Some(style_of(id))
    };
    let bl = layout.get(id).copied();

    if let (Some(cs), Some(bl)) = (cs, bl) {
        if cs.visibility != Visibility::Visible || cs.display == rwg_css::properties::Display::None
        {
            // still may need to paint visible descendants for `visibility:hidden`,
            // but v1 keeps it simple and prunes the subtree.
            return;
        }

        let border_box = bl.border_box;
        // a `<fieldset>`'s frame starts at its legend's middle (ADR-0263):
        // its background and border, with a gap in the top for the legend
        let (frame, legend_gap) = fieldset_frame(dom, layout, id, style_of, cs, border_box)
            .map_or((border_box, None), |(f, g)| (f, Some(g)));
        let corners = corners_of(cs, frame);

        // `transform` (ADR-0046): pushed outermost, around the pivot point
        // `transform-origin` names (default 50% 50% of the border box) -
        // everything about this box, background through children, moves
        // with it. Identity (no `transform`, or one that fails to parse -
        // e.g. `none`, or a function this module doesn't model) pushes
        // nothing at all, matching how `opacity_layer` skips the no-op case.
        let transform_layer = box_matrix(cs, layout, id, border_box);
        let transform_pushed = transform_layer.is_some();
        if let Some(m) = transform_layer {
            canvas.push_transform(m);
        }

        let opacity_layer = cs.opacity < 0.999;
        if opacity_layer {
            canvas.push_opacity(cs.opacity.clamp(0.0, 1.0));
        }

        canvas.begin_background();
        // box-shadow (outset only in v1)
        if let Some(sh) = cs.raw_get(ident::BOX_SHADOW).and_then(parse_first_shadow)
            && !sh.inset
        {
            canvas.box_shadow(
                frame, corners, sh.color, sh.offset, sh.blur, sh.spread, false,
            );
        }

        // `material` (ADR-0271): what's under the box is cleared for the
        // system's material; its background, if any, tints it
        if let Some(names) = &cs.rare().material {
            canvas.material(frame, corners, names);
        }

        // background
        if cs.background_color.a > 0 {
            if corners.is_zero() {
                canvas.fill_rect(frame, cs.background_color);
            } else {
                canvas.fill_round_rect(frame, corners, cs.background_color);
            }
        }
        // `background-image: linear-gradient()` / `radial-gradient()`
        // (ADR-0045). Checked before `url()` - a raw value can't be both,
        // and painting is a single `fill_gradient` call (unlike the image
        // path below, no separate clip needed: it takes `corners` directly,
        // same as `fill_round_rect`).
        if let Some(gradient) = parse_background_gradient(cs) {
            canvas.fill_gradient(frame, corners, &gradient);
        }
        // `background-image: url(...)` (ADR-0041 follow-up). v1: only `url()`
        // (painted over the whole border box with no `background-position` /
        // `-size` / `-repeat` - the backend tiles at the image's native size
        // from the box's top-left, CSS's own default - see
        // `rwg-win::render`). Rounded corners clip it the same way
        // `fill_round_rect` does for `background-color` above - otherwise a
        // tiled image's square edge pokes out past a rounded border
        // (ADR-0042 follow-up).
        if let Some(image_of) = image_of
            && let Some(url) = parse_background_image_url(cs)
            && let Some(handle) = image_of(&url)
        {
            let rounded = !corners.is_zero();
            if rounded {
                canvas.push_clip_rect(frame, corners);
            }
            canvas.draw_image(frame, handle, 1.0, true);
            if rounded {
                canvas.pop_clip();
            }
        }

        canvas.end_background();

        // clip children?
        let clips = cs.overflow_x.is_scroll_frame() || cs.overflow_y.is_scroll_frame();

        // A scroll frame strokes its border *after* the children and scrollbar
        // (below) so a reserved-space bar flush against the padding box can't
        // erode it; every other box keeps the normal order (border under content).
        let bspec = border_spec(cs);
        if !clips && !bspec.is_empty() {
            stroke_frame(canvas, frame, corners, &bspec, legend_gap);
        }
        // a list item's marker, outside its box (ADR-0172)
        if let Some(m) = layout.marker_of(id) {
            paint_marker(canvas, cs, m);
        }
        let (over_x, over_y, sb_kind) = scroll_axes(cs, &bl);
        let scroll = if over_x || over_y {
            scroll_of(id)
        } else {
            Point::ZERO
        };

        if clips {
            // clip at the padding box minus the reserved scrollbar gutter, so
            // scrolled content never paints under a reserved-space bar.
            let clip_rect = border_box.deflate(bspec.widths).deflate(bl.scrollbar);
            canvas.push_clip_rect(clip_rect, corners);
        }
        // Keep the content transform slot even at the origin: the engine can
        // patch a retained scroll frame without recording its children again.
        let scrolled = over_x || over_y;
        if scrolled {
            canvas.push_transform(rwg_geom::Affine::translate(-scroll.x, -scroll.y));
        }

        #[cfg(feature = "tree")]
        if let Some(before) = overlay.underlay {
            before(canvas, id, bl.content_box);
        }

        #[cfg(feature = "tree")]
        let native_expander = layout
            .native_rows
            .contains_key(&id)
            .then(|| {
                dom.tree_role_with(id, ident::EXPANDER, |n| {
                    style_of(n).rare().behavior.is_empty()
                })
            })
            .flatten();
        #[cfg(feature = "tree")]
        let content_skip = native_expander.map(|n| {
            skip.iter()
                .copied()
                .chain(std::iter::once(n))
                .collect::<Vec<_>>()
        });
        #[cfg(feature = "tree")]
        let child_skip = content_skip.as_deref().unwrap_or(skip);
        #[cfg(not(feature = "tree"))]
        let child_skip = skip;

        if let Some(il) = layout.inline_of(id) {
            // an inline formatting context: its lines, then the atomic boxes
            // in them (ADR-0139) - wherever they sit in the subtree (inside a
            // `<span>`, say) - and the out-of-flow boxes beside them
            // (ADR-0180): its only descendants with boxes
            #[cfg(feature = "tree")]
            let text_box = layout
                .native_rows
                .get(&id)
                .map_or(bl.content_box, |r| r.inner);
            #[cfg(not(feature = "tree"))]
            let text_box = bl.content_box;
            #[cfg(feature = "tree")]
            let text_style = |n| {
                let s = style_of(n);
                s.tree.as_ref().map_or(s, |t| &t.content)
            };
            #[cfg(not(feature = "tree"))]
            let text_style = style_of;
            emit_inline_current(canvas, layout, il, text_box, text_style, image_of);
            for a in &il.atoms {
                if let Some(n) = a.node
                    && !child_skip.contains(&n)
                    && layout.get(n).is_some()
                {
                    paint_box(
                        canvas, dom, layout, n, style_of, scroll_of, overlay, image_of, child_skip,
                    );
                }
            }
            paint_inline_out_of_flow(
                canvas, dom, layout, id, style_of, scroll_of, overlay, image_of, child_skip,
            );
            #[cfg(feature = "tree")]
            if layout.native_rows.contains_key(&id)
                && let Some(group) = dom.tree_group(id)
                && !skip.contains(&group)
            {
                paint_box(
                    canvas, dom, layout, group, style_of, scroll_of, overlay, image_of, skip,
                );
            }
        } else {
            paint_children(
                canvas, dom, layout, id, style_of, scroll_of, overlay, image_of, child_skip,
            );
        }
        #[cfg(feature = "tree")]
        if let Some(n) = native_expander.filter(|n| !skip.contains(n)) {
            paint_box(
                canvas, dom, layout, n, style_of, scroll_of, overlay, image_of, skip,
            );
        }

        // `<img src>` (ADR-0042 follow-up): stretch the resolved image to
        // fill the content box (`object-fit: fill`, CSS's default) - `<img>`
        // is a void element, so it has neither child boxes nor inline
        // content to paint instead. `None` back (still loading, failed, or
        // no `src`) paints nothing for this frame; a later paint naturally
        // retries once the resource resolves (`rwg-engine::poll_resources`).
        // Clipped to the (border-box) corner radii for a rounded `<img>` -
        // same simplification the scroll-frame clip above already makes
        // (not inset for the border width), not exact but visually right.
        if let (Some(image_of), Some(el)) = (image_of, node.as_element())
            && el.name == ident::IMG
            && let Some(src) = dom.get_attribute(id, ident::SRC)
            && let Some(handle) = image_of(src)
        {
            let rounded = !corners.is_zero();
            if rounded {
                canvas.push_clip_rect(bl.content_box, corners);
            }
            canvas.draw_image(bl.content_box, handle, 1.0, false);
            if rounded {
                canvas.pop_clip();
            }
        }

        // let a native control (a text `<input>`, ADR-0038) paint itself, on
        // top of its own content and inside its span / scroll transform.
        if let Some(ov) = overlay.overlay {
            ov(canvas, id, bl.content_box);
        }

        if scrolled {
            canvas.pop_transform();
        }
        // Pop the content clip *before* the scrollbars: reserved-space bars live
        // in the gutter, which is outside `content_box` (the clip). Overlay bars
        // are drawn inside the border box either way.
        if clips {
            canvas.pop_clip();
        }
        if over_x || over_y {
            #[cfg(any(feature = "table", feature = "vtree"))]
            let scroll = match overlay.thumb {
                Some((node, y)) if node == id => Point::new(scroll.x, y),
                _ => scroll,
            };
            paint_scrollbars(canvas, &bl, cs, corners, scroll, (over_x, over_y, sb_kind));
        }
        // scroll frame: border goes on top of the bar so it stays crisp.
        if clips && !bspec.is_empty() {
            stroke_frame(canvas, frame, corners, &bspec, legend_gap);
        }
        // `outline` (ADR-0056): a single uniform ring *outside* the border
        // box, offset by `outline-offset` - never affects layout, drawn last
        // (on top of this box's own content/children/scrollbar, inside its
        // own transform/opacity layer) so a focus ring is always visible.
        if paints_outline(cs) {
            let grow = cs.rare().outline_offset + cs.rare().outline_width;
            let outer = border_box.inflate(Edges::all(grow));
            let r = cs.corner_radii(border_box.w, border_box.h);
            let ocorners = Corners {
                tl: r.tl + grow,
                tr: r.tr + grow,
                br: r.br + grow,
                bl: r.bl + grow,
            }
            .clamped_to(outer);
            let ospec = BorderSpec {
                widths: Edges::all(cs.rare().outline_width),
                color_top: cs.outline_color(),
                color_right: cs.outline_color(),
                color_bottom: cs.outline_color(),
                color_left: cs.outline_color(),
                styles: [border_paint_style(cs.rare().outline_style); 4],
            };
            canvas.stroke_border(outer, ocorners, &ospec);
        }
        if opacity_layer {
            canvas.pop_opacity();
        }
        if transform_pushed {
            canvas.pop_transform();
        }
    } else {
        // document / fragment: just recurse
        paint_children(
            canvas, dom, layout, id, style_of, scroll_of, overlay, image_of, skip,
        );
    }
}

/// A `<fieldset>`'s frame (ADR-0263) when its legend is shown: its
/// border box from the legend's middle down, and the legend's span across
/// the top border, left to right. The cascade has pulled the legend up
/// into the border and padding (`rwg-engine`'s `place_legend`).
fn fieldset_frame<'s, S>(
    dom: &Dom,
    layout: &LayoutTree,
    id: NodeId,
    style_of: S,
    cs: &ComputedStyle,
    border_box: Rect,
) -> Option<(Rect, (f32, f32))>
where
    S: Fn(NodeId) -> &'s ComputedStyle,
{
    let legend = dom.fieldset_legend(id)?;
    let lb = layout.get(legend)?.border_box;
    let ls = style_of(legend);
    if ls.display == rwg_css::properties::Display::None
        || matches!(ls.position, Position::Absolute | Position::Fixed)
    {
        return None;
    }
    let top = (lb.y + lb.h / 2.0 - cs.border_width.top / 2.0).max(border_box.y);
    let frame = Rect {
        y: top,
        h: (border_box.bottom() - top).max(0.0),
        ..border_box
    };
    Some((frame, (lb.x, lb.right())))
}

/// `stroke_border`, with the top border cut where a fieldset's legend
/// sits (`gap`, left to right): the border stroked three times, clipped
/// left of the gap, right of it, and under the top border.
fn stroke_frame(
    canvas: &mut dyn Canvas,
    frame: Rect,
    corners: Corners,
    spec: &BorderSpec,
    gap: Option<(f32, f32)>,
) {
    let Some((x0, x1)) = gap else {
        canvas.stroke_border(frame, corners, spec);
        return;
    };
    let top = spec.widths.top;
    let parts = [
        Rect {
            w: x0 - frame.x,
            ..frame
        },
        Rect {
            x: x1,
            w: frame.right() - x1,
            ..frame
        },
        Rect {
            x: x0,
            y: frame.y + top,
            w: x1 - x0,
            h: frame.h - top,
        },
    ];
    for r in parts {
        if r.w > 0.0 && r.h > 0.0 {
            canvas.push_clip_rect(r, Corners::ZERO);
            canvas.stroke_border(frame, corners, spec);
            canvas.pop_clip();
        }
    }
}

/// Track + thumb rects for a scroll frame (absolute px). Any axis with no
/// scrollbar has zero-size rects. Shared by paint and hit-testing so they agree.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollbarGeom {
    pub v_track: Rect,
    pub v_thumb: Rect,
    pub h_track: Rect,
    pub h_thumb: Rect,
}

impl ScrollbarGeom {
    /// Start and available travel of a thumb's leading edge, in document DIPs.
    /// Shared with dragging, including the track's thumb-block margins.
    pub fn thumb_travel(&self, vertical: bool, block_margin: f32) -> (f32, f32) {
        let (track, thumb) = if vertical {
            (self.v_track, self.v_thumb)
        } else {
            (self.h_track, self.h_thumb)
        };
        if vertical {
            thumb_travel(track.y, track.h, thumb.h, block_margin)
        } else {
            thumb_travel(track.x, track.w, thumb.w, block_margin)
        }
    }
}

fn thumb_travel(start: f32, length: f32, thumb: f32, margin: f32) -> (f32, f32) {
    let inset = margin.max(0.0).min(length * 0.4);
    (start + inset, (length - 2.0 * inset - thumb).max(0.0))
}

/// Element scrollbar geometry: tracks use the padding box, but the thumb's
/// visible/total sizes use layout's content coordinates (ADR-0298).
pub fn scroll_frame_geom(
    bl: &rwg_layout::BoxLayout,
    cs: &ComputedStyle,
    corners: Corners,
    scroll: Point,
) -> ScrollbarGeom {
    let (ox, oy, kind) = scroll_axes(cs, bl);
    let sb = ScrollbarStyle::of(cs);
    let inner = bl.border_box.deflate(bl.border);
    let radius = corners.tl.max(corners.tr).max(corners.br).max(corners.bl);
    let (v, h, _) = frame_tracks(inner, &sb, radius, ox, oy, kind, bl.scrollbar);
    scrollbar_geom(v, h, bl.scroll_size, bl.content_box.size(), scroll, &sb)
}

/// Where scrollbars sit in a padding box. The returned size excludes reserved
/// gutters but still includes authored padding; it is NOT a content-box size.
/// Element thumb metrics use [`scroll_frame_geom`] instead. `inner` is the
/// padding box (border-box minus border); `sb` carries
/// the style-resolved metrics (thickness, logical inner/outer margins, end
/// padding); `radius` is the frame's max border-radius, used as the default end
/// padding when `sb.ends` is `None`; `kind` picks reserved vs overlay.
///
/// Reserved layout (LTR): the gutter each axis owns is `outer | bar | inner`,
/// border on the far side, content on the near side. `inner` defaults to 0 so
/// only the content's own margin/padding separates it from the bar.
pub fn scroll_frame_tracks(
    inner: Rect,
    sb: &ScrollbarStyle,
    radius: f32,
    over_x: bool,
    over_y: bool,
    kind: ScrollbarKind,
) -> (Rect, Rect, rwg_geom::Size) {
    let gutter = (sb.thickness.max(2.0) + sb.inner + sb.outer).max(0.0);
    let reserved = Edges {
        left: if over_y && sb.rtl { gutter } else { 0.0 },
        right: if over_y && !sb.rtl { gutter } else { 0.0 },
        bottom: if over_x { gutter } else { 0.0 },
        top: 0.0,
    };
    frame_tracks(inner, sb, radius, over_x, over_y, kind, reserved)
}

fn frame_tracks(
    inner: Rect,
    sb: &ScrollbarStyle,
    radius: f32,
    over_x: bool,
    over_y: bool,
    kind: ScrollbarKind,
    reserved: Edges,
) -> (Rect, Rect, rwg_geom::Size) {
    if kind == ScrollbarKind::None {
        return (Rect::ZERO, Rect::ZERO, inner.size());
    }
    // drawn bar thickness, and the full space the axis takes off the content
    let (bt_y, bt_x) = match kind {
        ScrollbarKind::Reserved => {
            let t = sb.thickness.max(2.0);
            (t, t)
        }
        _ => (INDICATOR_W, INDICATOR_W),
    };
    let occupied = if kind == ScrollbarKind::Reserved {
        // Placement must also clear the opposite drawn bar when its
        // established 2-DIP minimum is wider than the reserved gutter.
        // This does not shrink the content viewport or change scroll bounds.
        let vertical = bt_y + sb.inner + sb.outer;
        let horizontal = bt_x + sb.inner + sb.outer;
        Edges {
            left: reserved
                .left
                .max(if over_y && sb.rtl { vertical } else { 0.0 }),
            right: reserved
                .right
                .max(if over_y && !sb.rtl { vertical } else { 0.0 }),
            top: reserved.top,
            bottom: reserved.bottom.max(if over_x { horizontal } else { 0.0 }),
        }
    } else {
        Edges {
            top: 0.0,
            bottom: if over_x { INDICATOR_W } else { 0.0 },
            left: if over_y && sb.rtl { INDICATOR_W } else { 0.0 },
            right: if over_y && !sb.rtl { INDICATOR_W } else { 0.0 },
        }
    };
    // end padding of the track: explicit `sb.ends`, else `max(border-radius,
    // outer)` - clear the corner arcs on a rounded frame, keep the same small
    // gap as the border side on a square one. Never more than half the short side.
    let end_inset = sb
        .ends
        .unwrap_or_else(|| radius.max(sb.outer))
        .max(0.0)
        .min(inner.w.min(inner.h) * 0.5);

    // Padding-space client for standalone callers. Element thumb metrics
    // instead use layout's content box, which already excludes all gutters.
    let client = match kind {
        ScrollbarKind::Reserved => rwg_geom::Size::new(
            (inner.w - reserved.left - reserved.right).max(0.0),
            (inner.h - reserved.top - reserved.bottom).max(0.0),
        ),
        _ => inner.size(),
    };

    let mut v_track = Rect::ZERO;
    let mut h_track = Rect::ZERO;
    if over_y {
        // bar's outer edge sits `outer` in from the border; then the bar; then
        // `inner` to the content. Overlay: flush to the padding-box edge.
        let x = match (kind, sb.rtl) {
            (ScrollbarKind::Reserved, false) => inner.right() - sb.outer - bt_y,
            (_, false) => inner.right() - INDICATOR_W,
            (ScrollbarKind::Reserved, true) => inner.x + sb.outer,
            (_, true) => inner.x,
        };
        let top = inner.y + end_inset + occupied.top;
        let bot = inner.bottom() - end_inset - occupied.bottom;
        if bot - top > 8.0 {
            v_track = Rect::new(x, top, bt_y, bot - top);
        }
    }
    if over_x {
        let y = match kind {
            ScrollbarKind::Reserved => inner.bottom() - sb.outer - bt_x,
            _ => inner.bottom() - INDICATOR_W,
        };
        // the vertical bar's gutter is at the end it's on
        let (left, right) = (
            inner.x + end_inset + occupied.left,
            inner.right() - end_inset - occupied.right,
        );
        if right - left > 8.0 {
            h_track = Rect::new(left, y, right - left, bt_x);
        }
    }
    (v_track, h_track, client)
}

/// Thumb rects given track rects + the scroll geometry. The thumb is inset
/// inside the track by `sb.thumb_block` (along the track, both ends) and
/// `sb.thumb_inline` (across it, both sides); both are pills.
/// `content` and `client` must use the same scroll coordinates. Track length
/// only places the thumb; it does not determine the visible content size.
pub fn scrollbar_geom(
    v_track: Rect,
    h_track: Rect,
    content: rwg_geom::Size,
    client: rwg_geom::Size,
    scroll: Point,
    sb: &ScrollbarStyle,
) -> ScrollbarGeom {
    let mut g = ScrollbarGeom {
        v_track,
        h_track,
        ..Default::default()
    };
    if !v_track.is_empty() && content.h > client.h {
        let tb = sb.thumb_block.max(0.0).min(v_track.h * 0.4);
        let ti = sb.thumb_inline.max(0.0).min(v_track.w * 0.4);
        let run_h = (v_track.h - 2.0 * tb).max(1.0);
        let bar_w = (v_track.w - 2.0 * ti).max(1.0);
        let ratio = (client.h / content.h).clamp(0.08, 1.0);
        let min_len = (bar_w * 2.0).min(run_h);
        let thumb_h = (run_h * ratio).clamp(min_len, run_h);
        let t = (scroll.y / (content.h - client.h)).clamp(0.0, 1.0);
        let (start, travel) = thumb_travel(v_track.y, v_track.h, thumb_h, sb.thumb_block);
        let thumb_y = start + t * travel;
        g.v_thumb = Rect::new(v_track.x + ti, thumb_y, bar_w, thumb_h);
    }
    if !h_track.is_empty() && content.w > client.w {
        let tb = sb.thumb_block.max(0.0).min(h_track.w * 0.4);
        let ti = sb.thumb_inline.max(0.0).min(h_track.h * 0.4);
        let run_w = (h_track.w - 2.0 * tb).max(1.0);
        let bar_h = (h_track.h - 2.0 * ti).max(1.0);
        let ratio = (client.w / content.w).clamp(0.08, 1.0);
        let min_len = (bar_h * 2.0).min(run_w);
        let thumb_w = (run_w * ratio).clamp(min_len, run_w);
        // a right-to-left box scrolls from 0 down to -range (ADR-0202)
        let range = content.w - client.w;
        let x = if sb.rtl { scroll.x + range } else { scroll.x };
        let t = (x / range).clamp(0.0, 1.0);
        let (start, travel) = thumb_travel(h_track.x, h_track.w, thumb_w, sb.thumb_block);
        let thumb_x = start + t * travel;
        g.h_thumb = Rect::new(thumb_x, h_track.y + ti, thumb_w, bar_h);
    }
    g
}

fn paint_scrollbars(
    canvas: &mut dyn Canvas,
    bl: &rwg_layout::BoxLayout,
    cs: &ComputedStyle,
    corners: Corners,
    scroll: Point,
    axes: (bool, bool, ScrollbarKind),
) {
    let (_, _, kind) = axes;
    if kind == ScrollbarKind::None {
        return;
    }
    let sb = ScrollbarStyle::of(cs);
    let g = scroll_frame_geom(bl, cs, corners, scroll);

    // Overlay uses its own fixed translucent pill; a reserved bar honours
    // `scrollbar-color` and renders like the Windows system scrollbar - a square
    // track with a barely-rounded thumb (corners capped at `SB_CORNER`).
    let (track_col, thumb_col, corner_cap) = match kind {
        // shown after a scroll and faded out by the engine (ADR-0100),
        // unless `scrollbar-reveal: always` (ADR-0105)
        ScrollbarKind::Overlay => {
            let a = if cs.inh().scrollbar_reveal == rwg_css::properties::ScrollbarReveal::Always {
                1.0
            } else {
                cs.rare().overlay_bar_alpha.clamp(0.0, 1.0)
            };
            if a <= 0.0 {
                return;
            }
            let thumb = Color::rgba(0, 0, 0, (110.0 * a).round() as u8);
            (Color::TRANSPARENT, thumb, f32::INFINITY)
        }
        _ => (sb.track_color, sb.thumb_color, SB_CORNER),
    };
    for (t, th, vertical) in [(g.v_track, g.v_thumb, true), (g.h_track, g.h_thumb, false)] {
        if t.is_empty() {
            continue;
        }
        let th = if kind == ScrollbarKind::Overlay {
            overlay_thumb(th, vertical, cs.rare().overlay_bar_wide)
        } else {
            th
        };
        if track_col.a > 0 {
            let r = (t.w.min(t.h) * 0.5).min(corner_cap);
            canvas.fill_round_rect(t, Corners::uniform(r), track_col);
        }
        if !th.is_empty() {
            let r = (th.w.min(th.h) * 0.5).min(corner_cap);
            canvas.fill_round_rect(th, Corners::uniform(r), thumb_col);
        }
    }
}

/// An overlay scrollbar's thumb `wide` of the way from thin to its full
/// thickness (ADR-0112): thin is a third of it, at least 2px, against the
/// outer edge (right for a vertical bar, bottom for a horizontal one).
pub fn overlay_thumb(th: Rect, vertical: bool, wide: f32) -> Rect {
    if th.is_empty() {
        return th;
    }
    let full = if vertical { th.w } else { th.h };
    let thin = (full / 3.0).max(2.0).min(full);
    let size = thin + (full - thin) * wide.clamp(0.0, 1.0);
    if vertical {
        Rect::new(th.x + th.w - size, th.y, size, th.h)
    } else {
        Rect::new(th.x, th.y + th.h - size, th.w, size)
    }
}

/// Max corner radius for a reserved-space bar's track / thumb (px). Keeps the
/// default 16px system bar squared off rather than a full pill.
const SB_CORNER: f32 = 2.0;

fn paint_children<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    id: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    // gather children that have a layout box, order them: in-flow (by doc order)
    // then positioned / z-indexed (by z-index then doc order).
    let mut normal: Vec<NodeId> = Vec::new();
    let mut layered: Vec<(i32, u32, NodeId)> = Vec::new();
    let mut order_counter = 0u32;
    for c in dom.box_children(id) {
        order_counter += 1;
        let has_box = layout.get(c).is_some();
        if !has_box || skip.contains(&c) {
            continue;
        }
        if let Some(cs) = element_style(dom, c, style_of)
            && paints_layered(cs)
        {
            layered.push((cs.rare().z_index.unwrap_or(0), order_counter, c));
            continue;
        }
        normal.push(c);
    }
    layered.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    #[cfg(feature = "table")]
    let postponed: Vec<_> = if dom.node(id).is_element()
        && matches!(
            style_of(id).display,
            rwg_css::properties::Display::Table
                | rwg_css::properties::Display::InlineTable
                | rwg_css::properties::Display::TableRowGroup
                | rwg_css::properties::Display::TableHeaderGroup
                | rwg_css::properties::Display::TableFooterGroup
        ) {
        dom.child_elements(id)
            .filter(|&r| {
                !skip.contains(&r)
                    && style_of(r).display == rwg_css::properties::Display::TableRow
                    && style_of(r).visibility == Visibility::Visible
            })
            .flat_map(|r| {
                dom.child_elements(r)
                    .filter(|&c| table_rowspan(dom, c) && !skip.contains(&c))
                    .map(move |c| (r, c))
            })
            .collect()
    } else {
        Vec::new()
    };
    #[cfg(feature = "table")]
    let row_skip: Vec<_> = if postponed.is_empty() {
        Vec::new()
    } else {
        skip.iter()
            .copied()
            .chain(postponed.iter().map(|&(_, c)| c))
            .collect()
    };
    #[cfg(feature = "table")]
    let regular_skip = if row_skip.is_empty() { skip } else { &row_skip };
    #[cfg(not(feature = "table"))]
    let regular_skip = skip;

    for c in normal {
        paint_box(
            canvas,
            dom,
            layout,
            c,
            style_of,
            scroll_of,
            overlay,
            image_of,
            regular_skip,
        );
    }
    for (_, _, c) in layered {
        paint_box(
            canvas,
            dom,
            layout,
            c,
            style_of,
            scroll_of,
            overlay,
            image_of,
            regular_skip,
        );
    }
    #[cfg(feature = "table")]
    for (row, cell) in postponed {
        let Some(row_box) = layout.get(row) else {
            continue;
        };
        let cs = style_of(row);
        let transform = box_matrix(cs, layout, row, row_box.border_box);
        if let Some(m) = transform {
            canvas.push_transform(m);
        }
        if cs.opacity < 0.999 {
            canvas.push_opacity(cs.opacity.clamp(0.0, 1.0));
        }
        let clips = cs.overflow_x.is_scroll_frame() || cs.overflow_y.is_scroll_frame();
        if clips {
            canvas.push_clip_rect(
                row_box
                    .border_box
                    .deflate(border_spec(cs).widths)
                    .deflate(row_box.scrollbar),
                corners_of(cs, row_box.border_box),
            );
        }
        let (over_x, over_y, _) = scroll_axes(cs, row_box);
        let scrolled = over_x || over_y;
        if scrolled {
            let scroll = scroll_of(row);
            canvas.push_transform(Affine::translate(-scroll.x, -scroll.y));
        }
        paint_box(
            canvas, dom, layout, cell, style_of, scroll_of, overlay, image_of, skip,
        );
        if scrolled {
            canvas.pop_transform();
        }
        if clips {
            canvas.pop_clip();
        }
        if cs.opacity < 0.999 {
            canvas.pop_opacity();
        }
        if transform.is_some() {
            canvas.pop_transform();
        }
    }
}

/// A cell whose painting/hit area can cross subsequent row boxes.
#[cfg(feature = "table")]
pub fn table_rowspan(dom: &Dom, node: NodeId) -> bool {
    dom.node(node)
        .as_element()
        .is_some_and(|e| matches!(&*e.name, ident::TD | ident::TH))
        && dom
            .get_attribute(node, ident::ROWSPAN)
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|n| n != 1)
}

/// The absolutely positioned boxes in an inline formatting context's
/// content (ADR-0180): through its inline elements, which have no boxes of
/// their own; never into a box (an atomic one paints its own).
#[allow(clippy::too_many_arguments)]
fn paint_inline_out_of_flow<'s, S, SC>(
    canvas: &mut dyn Canvas,
    dom: &Dom,
    layout: &LayoutTree,
    id: NodeId,
    style_of: S,
    scroll_of: SC,
    overlay: PaintHooks<'_>,
    image_of: Option<ImageOf<'_>>,
    skip: &[NodeId],
) where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
    SC: Fn(NodeId) -> rwg_geom::Point + Copy,
{
    for c in dom.box_children(id) {
        if !dom.node(c).is_element() || skip.contains(&c) {
            continue;
        }
        if layout.get(c).is_none() {
            paint_inline_out_of_flow(
                canvas, dom, layout, c, style_of, scroll_of, overlay, image_of, skip,
            );
        } else if matches!(style_of(c).position, Position::Absolute | Position::Fixed) {
            paint_box(
                canvas, dom, layout, c, style_of, scroll_of, overlay, image_of, skip,
            );
        }
    }
}

fn element_style<'s, S>(dom: &Dom, id: NodeId, style_of: S) -> Option<&'s ComputedStyle>
where
    S: Fn(NodeId) -> &'s ComputedStyle + Copy,
{
    if dom.node(id).is_element() {
        Some(style_of(id))
    } else {
        None
    }
}

fn border_paint_style(style: BorderStyle) -> rwg_gfx::BorderStyle {
    use rwg_gfx::BorderStyle as Paint;
    match style {
        BorderStyle::None => Paint::None,
        BorderStyle::Hidden => Paint::Hidden,
        BorderStyle::Solid => Paint::Solid,
        BorderStyle::Dashed => Paint::Dashed,
        BorderStyle::Dotted => Paint::Dotted,
        BorderStyle::Double => Paint::Double,
        BorderStyle::Groove => Paint::Groove,
        BorderStyle::Ridge => Paint::Ridge,
        BorderStyle::Inset => Paint::Inset,
        BorderStyle::Outset => Paint::Outset,
    }
}

/// The `BorderSpec` `cs`'s border paints with (widths zeroed for
/// `none` / `hidden` sides). Shared with native controls drawing a styled
/// part of themselves (a container checkbox's indicator, ADR-0072).
pub fn border_spec(cs: &ComputedStyle) -> BorderSpec {
    let w = &cs.border_width;
    let st = &cs.border_style;
    let eff = |width: f32, style: BorderStyle| {
        if matches!(style, BorderStyle::None | BorderStyle::Hidden) {
            0.0
        } else {
            width
        }
    };
    BorderSpec {
        widths: Edges {
            top: eff(w.top, st.top),
            right: eff(w.right, st.right),
            bottom: eff(w.bottom, st.bottom),
            left: eff(w.left, st.left),
        },
        color_top: cs.border_color.top,
        color_right: cs.border_color.right,
        color_bottom: cs.border_color.bottom,
        color_left: cs.border_color.left,
        styles: [st.top, st.right, st.bottom, st.left].map(border_paint_style),
    }
}

/// Paint a native part with the same background/border primitives as a box.
#[cfg(feature = "tree")]
pub fn paint_native_part(
    canvas: &mut dyn Canvas,
    cs: &ComputedStyle,
    rect: Rect,
    image_of: Option<ImageOf<'_>>,
) {
    if cs.display == rwg_css::properties::Display::None
        || cs.visibility != rwg_css::properties::Visibility::Visible
    {
        return;
    }
    let transform = transform_matrix(cs, rect);
    if let Some(t) = transform {
        canvas.push_transform(t);
    }
    let opacity = cs.opacity < 0.999;
    if opacity {
        canvas.push_opacity(cs.opacity.clamp(0.0, 1.0));
    }
    let corners = corners_of(cs, rect);
    if cs.background_color.a > 0 {
        if corners.is_zero() {
            canvas.fill_rect(rect, cs.background_color);
        } else {
            canvas.fill_round_rect(rect, corners, cs.background_color);
        }
    }
    if let Some(g) = parse_background_gradient(cs) {
        canvas.fill_gradient(rect, corners, &g);
    }
    if let Some(image_of) = image_of
        && let Some(url) = parse_background_image_url(cs)
        && let Some(h) = image_of(&url)
    {
        canvas.push_clip_rect(rect, corners);
        canvas.draw_image(rect, h, 1.0, true);
        canvas.pop_clip();
    }
    let border = border_spec(cs);
    if !border.is_empty() {
        canvas.stroke_border(rect, corners, &border);
    }
    if opacity {
        canvas.pop_opacity();
    }
    if transform.is_some() {
        canvas.pop_transform();
    }
}

/// Build a paint `TextRun` for an already-positioned single line of text.
/// `pub` so a native control ([`Behavior::paint`](../rwg_engine)) can draw
/// text the same way the box walk does.
pub fn text_run(cs: &ComputedStyle, text: &str, wrap_width: Option<f32>, align: u8) -> TextRun {
    let lines = decoration_line_flags(cs);
    TextRun {
        text: text.into(),
        font_family: cs.font_family.as_str().into(),
        font_size: cs.font_size,
        font_weight: cs.font_weight,
        italic: matches!(
            cs.font_style,
            rwg_css::properties::FontStyle::Italic | rwg_css::properties::FontStyle::Oblique
        ),
        color: cs.color,
        letter_spacing: cs.inh().letter_spacing,
        wrap_width,
        align,
        line_height: cs.line_height_px(),
        underline: lines.0,
        line_through: lines.2,
    }
}

/// Paint the positioned fragments of an inline formatting context (each already
/// on one line, with its own style). `content_box` is the block's content box.
///
/// A fragment carrying pre-shaped glyph runs (ADR-0040 - the real text backend)
/// is drawn with `draw_glyphs` at its baseline, with `text-decoration` added as
/// real stroked lines (ADR-0048) so a decorated run still gets the glyph
/// path's colour-emoji / subpixel-position fidelity instead of dropping to
/// `DrawTextLayout`. Only CrudeText / no-backend fragments (`f.runs` empty)
/// fall back to `draw_text`, whose `TextRun::{underline,line_through}` flags
/// the string-paint path still honours natively (plain on/off - no style/
/// colour/thickness control on that fallback path).
/// Paint an inline layout's text fragments, offset by `content_box`'s
/// origin - what a control laying out its own text reuses (ADR-0141).
/// A list marker (ADR-0172) in its item's colour: a bullet's shape, or a
/// number's glyphs (its text shaped here without a shaping backend).
fn paint_marker(canvas: &mut dyn Canvas, cs: &ComputedStyle, m: &rwg_layout::marker::Marker) {
    use rwg_layout::marker::MarkerShape;
    let r = m.rect;
    match m.shape {
        MarkerShape::Disc => canvas.fill_round_rect(r, Corners::uniform(r.w / 2.0), cs.color),
        MarkerShape::Circle => canvas.stroke_border(
            r,
            Corners::uniform(r.w / 2.0),
            &BorderSpec {
                widths: Edges::all(1.0),
                color_top: cs.color,
                color_right: cs.color,
                color_bottom: cs.color,
                color_left: cs.color,
                styles: Default::default(),
            },
        ),
        MarkerShape::Square => canvas.fill_rect(r, cs.color),
        MarkerShape::Text if m.runs.is_empty() => {
            canvas.draw_text(Point::new(r.x, r.y), &text_run(cs, &m.text, None, 0));
        }
        MarkerShape::Text => {
            canvas.draw_glyphs(Point::new(r.x, r.y + m.ascent), &m.runs, cs.color);
        }
    }
}

/// Paint `il`'s lines, each fragment in the style it took at layout.
pub fn emit_inline(
    canvas: &mut dyn Canvas,
    il: &rwg_layout::inline::InlineLayout,
    content_box: Rect,
) {
    emit_lines(canvas, il, content_box, |_| None, None);
}

/// Paint `il`'s lines, each fragment in its element's style as it is now
/// (ADR-0176). A fragment's own style is a copy taken at layout; a change
/// that doesn't relay out (a `:hover` colour, a decoration, a transition)
/// is in `style_of` only. Everything layout reads is the same in both, or
/// the change would have relaid the lines out.
///
/// Right after a layout the copies *are* the current styles
/// ([`LayoutTree::styles_fresh`]): then each fragment paints in its own,
/// with no lookup.
pub fn emit_inline_current<'s>(
    canvas: &mut dyn Canvas,
    layout: &LayoutTree,
    il: &rwg_layout::inline::InlineLayout,
    content_box: Rect,
    style_of: impl Fn(NodeId) -> &'s ComputedStyle,
    image_of: Option<ImageOf<'_>>,
) {
    if layout.styles_fresh {
        emit_lines(canvas, il, content_box, |_| None, image_of);
    } else {
        emit_lines(canvas, il, content_box, |n| n.map(&style_of), image_of);
    }
}

fn emit_lines<'s>(
    canvas: &mut dyn Canvas,
    il: &rwg_layout::inline::InlineLayout,
    content_box: Rect,
    style_of: impl Fn(Option<NodeId>) -> Option<&'s ComputedStyle>,
    image_of: Option<ImageOf<'_>>,
) {
    // the inline elements' boxes under the text, outer first (ADR-0235)
    for b in &il.boxes {
        let style = style_of(Some(b.node)).unwrap_or(&b.style);
        paint_inline_box(canvas, b, style, content_box, image_of);
    }
    for f in &il.fragments {
        if f.text.trim().is_empty() {
            continue;
        }
        let style = style_of(f.node).unwrap_or(&f.style);
        let top_left = Point::new(content_box.x + f.rect.x, content_box.y + f.rect.y);
        if f.runs.is_empty() {
            let run = text_run(style, &f.text, None, 0);
            canvas.draw_text(top_left, &run);
            continue;
        }
        let baseline = Point::new(top_left.x, top_left.y + f.ascent);
        canvas.draw_glyphs(baseline, &f.runs, style.color);
        for line in decoration_geometry(style, &f.runs, baseline) {
            canvas.draw_decoration_line(line);
        }
    }
}

/// An inline element's box on one line (ADR-0235): its shadow, background
/// colour, gradient and image, and its border, as a block's. Where a line
/// break cuts it, the side has no border and no rounded corners
/// (`box-decoration-break: slice`); each piece has its own shadow.
fn paint_inline_box(
    canvas: &mut dyn Canvas,
    b: &rwg_layout::inline::InlineBox,
    cs: &ComputedStyle,
    content_box: Rect,
    image_of: Option<ImageOf<'_>>,
) {
    if cs.visibility != Visibility::Visible {
        return;
    }
    let gradient = parse_background_gradient(cs);
    let shadow = cs
        .raw_get(ident::BOX_SHADOW)
        .and_then(parse_first_shadow)
        .filter(|s| !s.inset);
    let image = image_of
        .and_then(|of| Some(of(&parse_background_image_url(cs)?)))
        .flatten();
    let mut bspec = border_spec(cs);
    if !b.left {
        bspec.widths.left = 0.0;
    }
    if !b.right {
        bspec.widths.right = 0.0;
    }
    if cs.background_color.a == 0
        && gradient.is_none()
        && shadow.is_none()
        && image.is_none()
        && bspec.is_empty()
    {
        return;
    }
    let rect = Rect::new(
        content_box.x + b.rect.x,
        content_box.y + b.rect.y,
        b.rect.w,
        b.rect.h,
    );
    let mut corners = corners_of(cs, rect);
    if !b.left {
        (corners.tl, corners.bl) = (0.0, 0.0);
    }
    if !b.right {
        (corners.tr, corners.br) = (0.0, 0.0);
    }
    canvas.begin_background();
    if let Some(sh) = shadow {
        canvas.box_shadow(
            rect, corners, sh.color, sh.offset, sh.blur, sh.spread, false,
        );
    }
    if cs.background_color.a > 0 {
        if corners.is_zero() {
            canvas.fill_rect(rect, cs.background_color);
        } else {
            canvas.fill_round_rect(rect, corners, cs.background_color);
        }
    }
    if let Some(g) = gradient {
        canvas.fill_gradient(rect, corners, &g);
    }
    if let Some(handle) = image {
        let rounded = !corners.is_zero();
        if rounded {
            canvas.push_clip_rect(rect, corners);
        }
        canvas.draw_image(rect, handle, 1.0, true);
        if rounded {
            canvas.pop_clip();
        }
    }
    canvas.end_background();
    if !bspec.is_empty() {
        canvas.stroke_border(rect, corners, &bspec);
    }
}

/// [`emit_inline`]'s text alone, each fragment's colour passed through
/// `color` - the characters under a block caret, drawn again inside its
/// clip in the caret's foreground (ADR-0146). No decorations.
pub fn emit_inline_text(
    canvas: &mut dyn Canvas,
    il: &rwg_layout::inline::InlineLayout,
    content_box: Rect,
    color: impl Fn(Color) -> Color,
) {
    for f in &il.fragments {
        if f.text.trim().is_empty() {
            continue;
        }
        let top_left = Point::new(content_box.x + f.rect.x, content_box.y + f.rect.y);
        if f.runs.is_empty() {
            let mut run = text_run(&f.style, &f.text, None, 0);
            run.color = color(run.color);
            canvas.draw_text(top_left, &run);
            continue;
        }
        let baseline = Point::new(top_left.x, top_left.y + f.ascent);
        canvas.draw_glyphs(baseline, &f.runs, color(f.style.color));
    }
}

/// Which of `underline` / `overline` / `line-through` are active - read from
/// `text-decoration-line` if set, else parsed out of the `text-decoration`
/// shorthand's raw text (same longhand-first-else-shorthand pattern as
/// [`parse_background_image_url`]). Scans every ident token rather than
/// requiring them in a fixed position, since the shorthand mixes line/style/
/// colour tokens together in one string (`blink` is legacy and ignored, like
/// every browser).
fn decoration_line_flags(cs: &ComputedStyle) -> (bool, bool, bool) {
    let raw = cs
        .raw_get(ident::TEXT_DECORATION_LINE)
        .or_else(|| cs.raw_get(ident::TEXT_DECORATION))
        .unwrap_or("");
    let (mut underline, mut overline, mut line_through) = (false, false, false);
    for tok in rwg_css::tokenizer::tokenize(raw) {
        if let rwg_css::tokenizer::Token::Ident(s) = tok {
            match s.to_ascii_lowercase().as_str() {
                "underline" => underline = true,
                "overline" => overline = true,
                "line-through" => line_through = true,
                _ => {}
            }
        }
    }
    (underline, overline, line_through)
}

/// `text-decoration-style` - longhand if set, else scanned out of the
/// `text-decoration` shorthand; `solid` (CSS's own initial value) if neither
/// names a recognised style keyword.
fn decoration_style(cs: &ComputedStyle) -> LineStyle {
    let raw = cs
        .raw_get(ident::TEXT_DECORATION_STYLE)
        .or_else(|| cs.raw_get(ident::TEXT_DECORATION))
        .unwrap_or("");
    for tok in rwg_css::tokenizer::tokenize(raw) {
        if let rwg_css::tokenizer::Token::Ident(s) = tok {
            match s.to_ascii_lowercase().as_str() {
                "solid" => return LineStyle::Solid,
                "double" => return LineStyle::Double,
                "dotted" => return LineStyle::Dotted,
                "dashed" => return LineStyle::Dashed,
                "wavy" => return LineStyle::Wavy,
                _ => {}
            }
        }
    }
    LineStyle::Solid
}

/// `text-decoration-color` - longhand if set, else a `<color>` scanned out of
/// the `text-decoration` shorthand; `cs.color` (CSS's `currentColor`, the
/// property's own initial value) if neither carries a parseable colour. A
/// `<color>` token (including an `rgb()`/`hsl()` function) is tried at every
/// token position rather than assumed to be first, but always fully consumed
/// in one `try_color` call when found - so a colour *function*'s own
/// argument tokens are never mistaken for something else while scanning past
/// it (unlike a bare length scan would risk, which is why thickness/offset
/// below are deliberately longhand-only).
fn decoration_color(cs: &ComputedStyle) -> Color {
    let Some(raw) = cs
        .raw_get(ident::TEXT_DECORATION_COLOR)
        .or_else(|| cs.raw_get(ident::TEXT_DECORATION))
    else {
        return cs.color;
    };
    let toks = rwg_css::tokenizer::tokenize(raw);
    let mut p = ValueParser::new(&toks);
    loop {
        if let Some(c) = p.try_color() {
            return c;
        }
        if p.at_end() {
            return cs.color;
        }
        p.next();
    }
}

/// A `<length-percentage>` decoration sub-property, read from its own
/// longhand only (`text-decoration-thickness`, `text-underline-offset`, and
/// the rwg extensions `text-underline-relative-offset` /
/// `text-decoration-wavy-amplitude` / `text-decoration-wavy-wavelength`) -
/// **never** out of the combined `text-decoration` shorthand (v1 gap,
/// ADR-0048): reliably picking a bare number out of the shorthand's raw text
/// would need to skip over an embedded colour *function*'s own numeric args
/// without misreading one as the length - `decoration_color` above can do
/// that for a single `<color>` because `try_color` consumes a whole function
/// atomically, but a bare numeric scan has no such anchor. Percentages
/// resolve against `1em`. `auto` (the initial value) and anything
/// unparseable both come back `None`; a negative length (meaningful for
/// `text-underline-relative-offset`) is passed through unchanged -
/// `ValueParser`/`LengthValue` don't special-case sign.
fn decoration_length(cs: &ComputedStyle, prop: &str) -> Option<f32> {
    let raw = cs.raw_get(prop)?;
    let toks = rwg_css::tokenizer::tokenize(raw);
    let mut p = ValueParser::new(&toks);
    let lv = p.try_length()?;
    let cx = ResolveCtx {
        font_size: cs.font_size,
        root_font_size: cs.font_size,
        viewport_w: 0.0,
        viewport_h: 0.0,
        percent_basis: cs.font_size, // both properties: % is relative to 1em
        // rwg extensions (ADR-0049); `cq*` here has no element to walk
        // ancestors from and computes to zero, same as `resolve_ctx_px`
        // (ADR-0054 v1 gap).
        container_size: None,
    };
    lv.resolve(&cx)
}

/// A fragment's active `text-decoration` lines, resolved to real geometry
/// (ADR-0048) - one [`DecorationLine`] per active line-type, in
/// `text-decoration-color` (default `currentColor`, i.e. the run's own
/// colour). `text-decoration-thickness` / `text-underline-offset` are used
/// when set; otherwise, since neither `rwg-layout::FontMetrics` nor
/// `GlyphRun` carries a font's real underline/strikethrough/overline
/// metrics, this falls back to the same kind of em-ratio approximation
/// `crude_font_metrics` already uses for vertical metrics generally:
/// underline ~0.08em below the baseline, overline ~0.9em above it (roughly
/// the cap height), strikethrough ~0.3em above it (through typical
/// x-height), all ~0.06em thick (min 1px so it never disappears at small
/// sizes). Close enough for a checkbox-style decoration; not pixel-identical
/// to a native underline. `text-underline-position` (vertical/CJK text) and
/// `text-decoration-skip-ink` (skipping glyph descenders) aren't modelled.
///
/// Two rwg extensions (not CSS, ADR-0049) ride along: `text-underline-
/// relative-offset` nudges the underline by a signed delta *on top of*
/// whatever base offset applies (explicit `text-underline-offset` or the
/// auto default) - useful for a small per-design tweak without having to
/// know or restate the auto default's exact value; `text-decoration-wavy-
/// amplitude` / `-wavelength` override `wavy`'s auto thickness-derived wave
/// shape (`rwg-win::Renderer::wavy_path`). Both are read once here
/// regardless of which lines end up active and threaded through unused on
/// every non-`wavy` line - cheap, and keeps `DecorationLine` a plain data
/// struct instead of needing a style-dependent variant.
/// The `text-decoration` lines (underline / overline / line-through, in the
/// style's colour, thickness, offset and line style) for glyph `runs` drawn
/// with their baseline at `baseline` - exactly what ordinary inline text
/// gets. Public so a native control that draws its own text (a log line's
/// styled run, ADR-0063) decorates it identically. Empty when the style has
/// no decoration or `runs` is empty.
pub fn decoration_geometry(
    style: &ComputedStyle,
    runs: &[rwg_gfx::GlyphRun],
    baseline: Point,
) -> Vec<DecorationLine> {
    let (underline, overline, line_through) = decoration_line_flags(style);
    if !underline && !overline && !line_through {
        return Vec::new();
    }
    let em = style.font_size.max(1.0);
    let width: f32 = runs.iter().map(|r| r.width()).sum();
    let thickness = decoration_length(style, "text-decoration-thickness")
        .unwrap_or_else(|| (em * 0.06).max(1.0));
    let color = decoration_color(style);
    let line_style = decoration_style(style);
    // rwg extensions (not CSS): only meaningful for `wavy`, ignored otherwise.
    let wave_amplitude = decoration_length(style, "text-decoration-wavy-amplitude");
    let wave_wavelength = decoration_length(style, "text-decoration-wavy-wavelength");
    let p1x = baseline.x + width;
    let line = |y: f32| DecorationLine {
        p0: Point::new(baseline.x, y),
        p1: Point::new(p1x, y),
        thickness,
        color,
        style: line_style,
        wave_amplitude,
        wave_wavelength,
    };
    let mut lines = Vec::with_capacity(3);
    if underline {
        // rwg extension (not CSS): `text-underline-relative-offset` adds to
        // whichever base offset applies -- an explicit `text-underline-offset`
        // if set, else the auto em-ratio default -- and may be negative,
        // unlike `text-underline-offset` itself (an *absolute* position, so
        // there'd be nothing to "add to" without a base already in scope).
        let base = decoration_length(style, "text-underline-offset").unwrap_or(em * 0.08);
        let rel = decoration_length(style, "text-underline-relative-offset").unwrap_or(0.0);
        lines.push(line(baseline.y + base + rel));
    }
    if overline {
        lines.push(line(baseline.y - em * 0.9));
    }
    if line_through {
        lines.push(line(baseline.y - em * 0.3));
    }
    lines
}

struct Shadow {
    offset: Point,
    blur: f32,
    spread: f32,
    color: Color,
    inset: bool,
}

/// The URL from a `background-image: url(...)` raw value - checked first as
/// its own longhand, then (if unset) inside the `background` shorthand's
/// stashed raw text, which is where it lands when authored as `background:
/// #fff url(x) no-repeat` (the shorthand's fast path only pulls the colour
/// out, ADR-0041 doesn't yet parse the rest). `none` / a gradient / anything
/// else `extract_url` doesn't recognise -> `None`, same as an unset property.
fn parse_background_image_url(cs: &ComputedStyle) -> Option<String> {
    cs.raw_get(ident::BACKGROUND_IMAGE)
        .and_then(extract_url)
        .or_else(|| cs.raw_get(ident::BACKGROUND).and_then(extract_url))
}

/// `url(x.png)` (the tokenizer's own `Url` token) or `url("x.png")` /
/// `url('x.png')` (tokenizes as a `url` function call wrapping a quoted
/// string) -> the URL text, wherever it appears in `src` (the `background`
/// shorthand's raw text has other components alongside it, e.g. `#fff
/// url(x.png) no-repeat`). Anything else (a gradient function, `none`,
/// garbage, no `url(...)` at all) -> `None`; lenient like the rest of this
/// module's raw-bag parsing.
fn extract_url(src: &str) -> Option<String> {
    let toks = rwg_css::tokenizer::tokenize(src);
    let mut toks = toks.iter().peekable();
    while let Some(t) = toks.next() {
        match t {
            rwg_css::tokenizer::Token::Url(s) => return Some(s.to_string()),
            rwg_css::tokenizer::Token::Function(name) if name.eq_ignore_ascii_case(ident::URL) => {
                if let Some(rwg_css::tokenizer::Token::QuotedString(s)) = toks.peek() {
                    return Some(s.to_string());
                }
            }
            _ => {}
        }
    }
    None
}

/// The gradient from a `background-image: linear-gradient(...)` /
/// `radial-gradient(...)` raw value - same longhand-then-shorthand lookup
/// as [`parse_background_image_url`].
fn parse_background_gradient(cs: &ComputedStyle) -> Option<Gradient> {
    cs.raw_get(ident::BACKGROUND_IMAGE)
        .and_then(extract_gradient)
        .or_else(|| cs.raw_get(ident::BACKGROUND).and_then(extract_gradient))
}

/// `linear-gradient(...)` / `radial-gradient(...)` anywhere in `src` (lenient
/// like [`extract_url`] - anything before the function call is skipped) -> a
/// resolved [`Gradient`]. `None` if there's no such function call, or its
/// argument list doesn't parse to at least one color stop.
fn extract_gradient(src: &str) -> Option<Gradient> {
    use rwg_css::tokenizer::Token;
    let toks = rwg_css::tokenizer::tokenize(src);
    let mut p = ValueParser::new(&toks);
    while !p.at_end() {
        match p.peek().cloned() {
            Some(Token::Function(name)) if name.eq_ignore_ascii_case("linear-gradient") => {
                p.next();
                return parse_linear_gradient(&mut p);
            }
            Some(Token::Function(name)) if name.eq_ignore_ascii_case("radial-gradient") => {
                p.next();
                return parse_radial_gradient(&mut p);
            }
            _ => {
                p.next();
            }
        }
    }
    None
}

/// Already past the opening `linear-gradient(` - an optional direction
/// (`<angle>` or `to <side>`; a corner like `to top left` isn't modelled,
/// see [`Gradient`]'s doc), then a comma-separated stop list.
fn parse_linear_gradient(p: &mut ValueParser) -> Option<Gradient> {
    let mut corner = None;
    let angle_deg = if let Some(a) = try_angle_deg(p) {
        p.try_comma();
        a
    } else if p.try_keyword("to") {
        let side = try_side_deg(p)?;
        // a second side, across the first: a corner (ADR-0236)
        if let Some(other) = try_side_deg(p) {
            let vertical = |d: f32| d == 0.0 || d == 180.0;
            if vertical(side) == vertical(other) {
                return None;
            }
            let (h, v) = if vertical(side) {
                (other, side)
            } else {
                (side, other)
            };
            corner = Some(ToCorner {
                right: h == 90.0,
                bottom: v == 180.0,
            });
        }
        p.try_comma();
        side
    } else {
        180.0 // CSS's own default direction: "to bottom"
    };
    let stops = parse_color_stops(p)?;
    Some(Gradient::Linear {
        angle_deg,
        corner,
        stops,
    })
}

/// Already past the opening `radial-gradient(`: `[<shape> || <size>]?
/// [at <position>]?`, a comma, the stops (ADR-0234). A shape is `circle`
/// or `ellipse`; a size a keyword (`closest-side`, ...), a circle's radius
/// in px, or an ellipse's two radii in px or %. A position is one or two
/// keywords, px or %. Anything else (another unit, a four-value
/// position) fails to parse and paints nothing.
fn parse_radial_gradient(p: &mut ValueParser) -> Option<Gradient> {
    let mut circle = None;
    let mut extent = None;
    let mut lengths = Vec::new();
    let mut prelude = false;
    loop {
        let shape = if p.try_keyword("circle") {
            Some(true)
        } else if p.try_keyword("ellipse") {
            Some(false)
        } else {
            None
        };
        if let Some(s) = shape {
            if circle.is_some() {
                return None;
            }
            circle = Some(s);
        } else if let Some(e) = try_extent(p) {
            if extent.is_some() || !lengths.is_empty() {
                return None;
            }
            extent = Some(e);
        } else if lengths.len() < 2
            && extent.is_none()
            && let Some(l) = try_box_length(p)
        {
            lengths.push(l);
        } else {
            break;
        }
        prelude = true;
    }
    let center = if p.try_keyword("at") {
        prelude = true;
        try_position(p)?
    } else {
        (BoxLength::Fraction(0.5), BoxLength::Fraction(0.5))
    };
    if prelude && !p.try_comma() {
        return None;
    }
    let size = match (circle, lengths.as_slice()) {
        // a circle's radius is a length, not a percentage
        (Some(true) | None, [BoxLength::Px(r)]) => RadialSize::Radius(*r),
        (Some(false) | None, [x, y]) => RadialSize::Radii(*x, *y),
        (_, []) => extent.unwrap_or(RadialSize::FarthestCorner),
        _ => return None,
    };
    let stops = parse_color_stops(p)?;
    Some(Gradient::Radial(Box::new(Radial {
        circle: circle.unwrap_or(lengths.len() == 1),
        size,
        center,
        stops,
    })))
}

/// `closest-side` / `closest-corner` / `farthest-side` / `farthest-corner`.
fn try_extent(p: &mut ValueParser) -> Option<RadialSize> {
    [
        ("closest-side", RadialSize::ClosestSide),
        ("closest-corner", RadialSize::ClosestCorner),
        ("farthest-side", RadialSize::FarthestSide),
        ("farthest-corner", RadialSize::FarthestCorner),
    ]
    .into_iter()
    .find_map(|(kw, size)| p.try_keyword(kw).then_some(size))
}

/// A px length (a bare 0 too) or a percentage.
fn try_box_length(p: &mut ValueParser) -> Option<BoxLength> {
    use rwg_css::tokenizer::Token;
    p.skip_ws();
    let l = match p.peek()? {
        Token::Dimension { value, unit } if unit.eq_ignore_ascii_case("px") => {
            BoxLength::Px(*value as f32)
        }
        Token::Percentage(v) => BoxLength::Fraction(*v as f32 / 100.0),
        Token::Number { value, .. } if *value == 0.0 => BoxLength::Px(0.0),
        _ => return None,
    };
    p.next();
    Some(l)
}

/// A `<position>` of one or two values: `left` / `center` / `right` /
/// `top` / `bottom`, px or %. One value leaves the other axis centred;
/// keywords may come in either order (`top left`).
fn try_position(p: &mut ValueParser) -> Option<(BoxLength, BoxLength)> {
    #[derive(Clone, Copy)]
    enum V {
        X(BoxLength),
        Y(BoxLength),
        Either(BoxLength),
    }
    let one = |p: &mut ValueParser| -> Option<V> {
        let f = BoxLength::Fraction;
        Some(if p.try_keyword("left") {
            V::X(f(0.0))
        } else if p.try_keyword("right") {
            V::X(f(1.0))
        } else if p.try_keyword("top") {
            V::Y(f(0.0))
        } else if p.try_keyword("bottom") {
            V::Y(f(1.0))
        } else if p.try_keyword("center") {
            V::Either(f(0.5))
        } else {
            V::Either(try_box_length(p)?)
        })
    };
    let mid = BoxLength::Fraction(0.5);
    let a = one(p)?;
    let b = one(p);
    Some(match (a, b) {
        (V::X(x) | V::Either(x), None) => (x, mid),
        (V::Y(y), None) => (mid, y),
        (V::Y(y), Some(V::X(x) | V::Either(x))) => (x, y),
        (V::X(x) | V::Either(x), Some(V::Y(y) | V::Either(y))) => (x, y),
        _ => return None,
    })
}

/// `<angle>` (`deg` / `rad` / `grad` / `turn`), normalised to degrees.
fn try_angle_deg(p: &mut ValueParser) -> Option<f32> {
    p.skip_ws();
    match p.peek()?.clone() {
        rwg_css::tokenizer::Token::Dimension { value, unit } => {
            let deg = match unit.to_ascii_lowercase().as_str() {
                "deg" => value as f32,
                "rad" => (value as f32).to_degrees(),
                "grad" => value as f32 * 0.9,
                "turn" => value as f32 * 360.0,
                _ => return None,
            };
            p.next();
            Some(deg)
        }
        _ => None,
    }
}

/// `top` / `right` / `bottom` / `left` -> the matching `Gradient::Linear`
/// angle (0 / 90 / 180 / 270, clockwise from "to top"); `None` for any
/// other keyword. A corner is two of them (`parse_linear_gradient`).
fn try_side_deg(p: &mut ValueParser) -> Option<f32> {
    if p.try_keyword("top") {
        Some(0.0)
    } else if p.try_keyword("right") {
        Some(90.0)
    } else if p.try_keyword("bottom") {
        Some(180.0)
    } else if p.try_keyword("left") {
        Some(270.0)
    } else {
        None
    }
}

/// A comma-separated `<color> [<percentage>]?` list, at least one stop.
/// Percentage-less stops are auto-positioned CSS's own way: the first
/// defaults to 0%, the last to 100%, and any run of unpositioned stops in
/// between is spaced evenly across its two positioned neighbours.
fn parse_color_stops(p: &mut ValueParser) -> Option<Vec<GradientStop>> {
    let mut raw: Vec<(Color, Option<f32>)> = Vec::new();
    loop {
        let color = p.try_color()?;
        p.skip_ws();
        let pos = match p.peek() {
            Some(rwg_css::tokenizer::Token::Percentage(v)) => {
                let v = *v as f32 / 100.0;
                p.next();
                Some(v)
            }
            _ => None,
        };
        raw.push((color, pos));
        if !p.try_comma() {
            break;
        }
    }
    if raw.is_empty() {
        return None;
    }
    Some(resolve_stop_positions(raw))
}

/// The auto-positioning half of [`parse_color_stops`] - split out so it's
/// independently testable against exact offsets.
fn resolve_stop_positions(mut stops: Vec<(Color, Option<f32>)>) -> Vec<GradientStop> {
    let n = stops.len();
    if stops[0].1.is_none() {
        stops[0].1 = Some(0.0);
    }
    if stops[n - 1].1.is_none() {
        stops[n - 1].1 = Some(1.0);
    }
    let mut i = 1;
    while i < n {
        if stops[i].1.is_some() {
            i += 1;
            continue;
        }
        let start = i - 1;
        let mut j = i;
        while stops[j].1.is_none() {
            j += 1;
        }
        let start_pos = stops[start].1.unwrap();
        let end_pos = stops[j].1.unwrap();
        let steps = (j - start) as f32;
        for (k, item) in stops.iter_mut().enumerate().take(j).skip(i) {
            let t = (k - start) as f32 / steps;
            item.1 = Some(start_pos + (end_pos - start_pos) * t);
        }
        i = j;
    }
    stops
        .into_iter()
        .map(|(color, pos)| GradientStop {
            offset: pos.unwrap(),
            color,
        })
        .collect()
}

/// `transform: <function-list>` -> the composed matrix (ADR-0046). `none`,
/// an empty value, or a list where *any* function isn't one of the ones
/// modelled here (`skew*`, `matrix`, 3D transforms) -> `None`, same as an
/// unset property - an all-or-nothing choice like `extract_gradient`'s, not
/// a partial best-effort apply.
///
/// Composition follows CSS's own rule: functions apply in list order to the
/// *coordinate system*, which means (via `Affine::then`'s "self happens
/// first" semantics) the **last** function in the list transforms a point
/// first and the **first** function transforms it last - `translateX(50px)
/// rotate(45deg)` rotates in place, then shifts the rotated result along
/// the page's own (unrotated) x-axis, not the rotated one.
fn parse_transform(src: &str) -> Option<Affine> {
    // typed in `rwg-css` (ADR-0095), shared with transitions
    let list = rwg_css::transform::parse(src)?;
    (!list.is_empty()).then(|| rwg_css::transform::to_affine(&list))
}

/// `transform-origin: <x> <y>` as fractions of the border box (0.5, 0.5 =
/// the CSS default, 50% 50%). Each component is a `<percentage>` or one of
/// `left`/`top` (0.0), `center` (0.5), `right`/`bottom` (1.0); anything
/// else, or a missing/unparseable value, falls back to the default for
/// *both* axes - CSS's own single-value expansion rules (`transform-origin:
/// top` alone means "50% top") aren't modelled.
fn parse_transform_origin(raw: Option<&str>) -> (f32, f32) {
    let Some(raw) = raw else {
        return (0.5, 0.5);
    };
    let toks = rwg_css::tokenizer::tokenize(raw);
    let mut p = ValueParser::new(&toks);
    match (origin_component(&mut p), origin_component(&mut p)) {
        (Some(x), Some(y)) => (x, y),
        _ => (0.5, 0.5),
    }
}

fn origin_component(p: &mut ValueParser) -> Option<f32> {
    p.skip_ws();
    match p.peek()?.clone() {
        rwg_css::tokenizer::Token::Percentage(v) => {
            p.next();
            Some(v as f32 / 100.0)
        }
        rwg_css::tokenizer::Token::Ident(s) => {
            let v = match s.to_ascii_lowercase().as_str() {
                "center" => Some(0.5),
                "left" | "top" => Some(0.0),
                "right" | "bottom" => Some(1.0),
                _ => None,
            };
            if v.is_some() {
                p.next();
            }
            v
        }
        _ => None,
    }
}

fn parse_first_shadow(src: &str) -> Option<Shadow> {
    // typed in `rwg-css` (ADR-0095), shared with transitions; paint draws
    // the first shadow
    let s = *rwg_css::shadow::parse(src)?.first()?;
    Some(Shadow {
        offset: Point::new(s.x, s.y),
        blur: s.blur,
        spread: s.spread,
        color: s.color,
        inset: s.inset,
    })
}

#[cfg(test)]
mod tests;
