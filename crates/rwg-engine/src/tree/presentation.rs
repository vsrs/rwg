//! Native row formatting and decoration, shared by authored and virtual items.
use super::*;
use rwg_css::properties::{ComputedStyle, TreeFormatting};
use rwg_css::properties::{Display, Visibility};
use rwg_geom::Point;
use rwg_value::names::ident;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Row,
    Content,
    Expander,
}

pub(crate) struct Visual {
    base: Rc<ComputedStyle>,
    geometry: rwg_layout::NativeRow,
    pub row: Rect,
    label: Rect,
    joint_y: f32,
    selection: Option<ComputedStyle>,
    current: Option<ComputedStyle>,
    extent: Rect,
    pub expander: ComputedStyle,
    glyph: Option<(Point, rwg_gfx::TextRun)>,
    authored: bool,
    lines: Vec<(Rect, ComputedStyle)>,
    focused: bool,
    active: bool,
    selected: bool,
}

impl Visual {
    fn hit(&self, p: Point) -> Option<Part> {
        if !self.row.contains(p) {
            return None;
        }
        let mut ep = p;
        if let Some(t) = rwg_paint::transform_matrix(&self.expander, self.geometry.expander) {
            ep = t.inverse()?.transform_point(p);
        }
        if self.expander.visibility == Visibility::Visible
            && self.expander.display != Display::None
            && self.expander.pointer_events != rwg_css::properties::PointerEvents::None
            && self.geometry.expander.contains(ep)
        {
            return Some(Part::Expander);
        }
        Some(if self.geometry.content.contains(p) {
            Part::Content
        } else {
            Part::Row
        })
    }
    pub(super) fn paint_underlay(
        &self,
        c: &mut dyn rwg_gfx::Canvas,
        images: Option<rwg_paint::ImageOf<'_>>,
    ) {
        let formatting = self.base.tree.as_ref().unwrap();
        rwg_paint::paint_native_part(c, &formatting.row, self.row, images);
        rwg_paint::paint_native_part(c, &formatting.content, self.geometry.content, images);
        if let Some(s) = &self.selection {
            rwg_paint::paint_native_part(c, s, self.extent, images);
        }
        for (r, s) in &self.lines {
            rwg_paint::paint_native_part(c, s, *r, images);
        }
        if !self.authored {
            rwg_paint::paint_native_part(c, &self.expander, self.geometry.expander, images);
            if self.expander.visibility == Visibility::Visible
                && self.expander.display != Display::None
                && let Some((p, run)) = &self.glyph
            {
                let t = rwg_paint::transform_matrix(&self.expander, self.geometry.expander);
                if let Some(t) = t {
                    c.push_transform(t);
                }
                c.push_opacity(self.expander.opacity);
                c.draw_text(*p, run);
                c.pop_opacity();
                if t.is_some() {
                    c.pop_transform();
                }
            }
        }
    }
    pub(super) fn paint_overlay(&self, c: &mut dyn rwg_gfx::Canvas) {
        if let Some(s) = &self.current {
            rwg_paint::paint_native_part(c, s, self.extent, None);
        }
    }
}

fn bounds(d: &DocInner, item: NodeId, node: NodeId) -> Option<Rect> {
    if let Some(b) = d.layout.get(node) {
        return Some(b.border_box);
    }
    let il = d.layout.inline_of(item)?;
    let origin = d.layout.native_rows.get(&item)?.inner;
    il.boxes
        .iter()
        .filter(|b| b.node == node)
        .map(|b| b.rect.translate(Point::new(origin.x, origin.y)))
        .reduce(|a, b| a.union(b))
}

// A description or wrapping increases the caption height, not the branch joint.
fn caption_center(
    d: &DocInner,
    item: NodeId,
    g: rwg_layout::NativeRow,
    label: Option<NodeId>,
    expander: Option<NodeId>,
) -> f32 {
    if let Some(il) = d.layout.inline_of(item) {
        let line = label
            .and_then(|label| {
                il.fragments.iter().find(|f| {
                    f.node
                        .is_some_and(|n| n == label || d.dom.ancestors(n).any(|p| p == label))
                })
            })
            .and_then(|f| il.rows.get(f.row as usize))
            .or_else(|| il.rows.first());
        if let Some(line) = line {
            return g.inner.y + line.top + line.height * 0.5;
        }
    }
    let start = label.unwrap_or(item);
    let group = d.dom.tree_group(item);
    let mut caption: smallvec::SmallVec<[NodeId; 8]> = smallvec::smallvec![start];
    while let Some(n) = caption.pop() {
        // Prune child groups: even an empty caption must not walk its tree.
        if Some(n) == group || Some(n) == expander || (n != start && d.dom.is_tree_root(n)) {
            continue;
        }
        if let (Some(b), Some(line)) = (
            d.layout.get(n),
            d.layout.inline_of(n).and_then(|il| il.rows.first()),
        ) {
            return b.content_box.y + line.top + line.height * 0.5;
        }
        caption.extend(d.dom.children_rev(n));
    }
    let height = d.styles[&item]
        .tree
        .as_ref()
        .unwrap()
        .content
        .line_height_px();
    g.inner.y + height.min(g.inner.h) * 0.5
}

fn line_offset(d: &DocInner, style: &ComputedStyle, height: f32) -> f32 {
    style
        .calc_expr(style.inset.top)
        .map(|e| e.resolve(height))
        .or_else(|| {
            style.inset.top.resolve(&rwg_css::values::ResolveCtx {
                font_size: style.font_size,
                root_font_size: style.inh().root_font_size,
                viewport_w: d.viewport.w,
                viewport_h: d.viewport.h,
                percent_basis: height,
                container_size: None,
            })
        })
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

// Remove the disclosure box, rather than relying on an opaque background to
// cover a rail. Native chevrons and authored expanders can be transparent.
fn push_line(
    lines: &mut Vec<(Rect, ComputedStyle)>,
    rect: Rect,
    style: ComputedStyle,
    gap: Option<Rect>,
    vertical: bool,
) {
    let Some(cut) = gap.and_then(|g| rect.intersection(g)) else {
        if rect.w > 0.0 && rect.h > 0.0 {
            lines.push((rect, style));
        }
        return;
    };
    let pieces = if vertical {
        [
            Rect::new(rect.x, rect.y, rect.w, cut.y - rect.y),
            Rect::new(rect.x, cut.bottom(), rect.w, rect.bottom() - cut.bottom()),
        ]
    } else {
        [
            Rect::new(rect.x, rect.y, cut.x - rect.x, rect.h),
            Rect::new(cut.right(), rect.y, rect.right() - cut.right(), rect.h),
        ]
    };
    for piece in pieces {
        if piece.w > 0.0 && piece.h > 0.0 {
            lines.push((piece, style.clone()));
        }
    }
}

pub(crate) fn frame(ctx: &mut BehaviorFrameCtx<'_>) {
    let root = ctx.node;
    let Some(mut tree) = ctx.d.trees.remove(&root) else {
        return;
    };
    let Some(port) = ctx
        .d
        .layout
        .get(root)
        .map(|b| b.border_box.deflate(b.border).deflate(b.scrollbar))
    else {
        ctx.d.trees.insert(root, tree);
        return;
    };
    if tree.pressed.as_ref().is_some_and(|(node, key)| {
        ctx.dom().is_disabled(root)
            || ctx.dom().is_disabled(*node)
            || !tree
                .rows
                .iter()
                .any(|r| r.node == *node && r.key == *key && r.shown)
    }) {
        let (node, _) = tree.pressed.take().unwrap();
        ctx.post(move |doc| {
            let mut d = doc.inner.borrow_mut();
            if d.dom.get(node).is_some() {
                d.el_set_state(node, rwg_dom::StateKind::TreeExpanderActive, false);
            }
        });
    }
    let focused = ctx
        .d
        .focused
        .is_some_and(|n| n == root || ctx.dom().tree_root(n) == Some(root));
    let root_style = ctx.d.styles.get(&root).cloned().unwrap();
    let row_left = port.x + ctx.d.scroll_at(root).x;
    let mut previous = std::mem::take(&mut tree.visuals);
    let mut changed = !tree
        .presentation_style
        .as_ref()
        .is_some_and(|s| Rc::ptr_eq(s, &root_style));
    tree.presentation_style = Some(root_style.clone());
    for row in &tree.rows {
        if !row.shown {
            continue;
        }
        let Some(g) = ctx.d.layout.native_rows.get(&row.node).copied() else {
            continue;
        };
        let Some(base) = ctx.d.styles.get(&row.node).cloned() else {
            continue;
        };
        let Some(fmt) = base.tree.as_ref() else {
            continue;
        };
        let selected = tree.is_selected(&row.key);
        let active = ctx.d.focused == Some(root) && tree.active.as_ref() == Some(&row.key);
        if let Some(v) = previous.remove(&row.node)
            && v.geometry.row == g.row
            && v.geometry.content == g.content
            && v.geometry.expander == g.expander
            && Rc::ptr_eq(&v.base, &base)
            && v.focused == focused
            && v.active == active
            && v.selected == selected
            && v.row.x == row_left
            && v.row.w == port.w
        {
            tree.visuals.insert(row.node, v);
            continue;
        }
        changed = true;
        let classes = row_classes(ctx.d, row.node, selected, active);
        let outer = Some((ident::ROW, classes.as_slice()));
        let mut row_rect = g.row;
        row_rect.x = row_left;
        row_rect.w = port.w;
        let mut selection_classes = vec![];
        if focused {
            selection_classes.push(ident::FOCUSED);
        }
        let selection = selected.then(|| {
            ctx.d.tree_part_style(
                row.node,
                &fmt.content,
                &ctx.d.styles,
                outer,
                ident::SELECTION,
                &selection_classes,
            )
        });
        let current = active.then(|| {
            ctx.d
                .tree_part_style(row.node, &base, &ctx.d.styles, outer, ident::CURRENT, &[])
        });
        let label_node = owned_role(ctx.d, row.node, ident::LABEL);
        let label = label_node
            .and_then(|n| bounds(ctx.d, row.node, n))
            .or_else(|| {
                ctx.d
                    .layout
                    .inline_of(row.node)
                    .map(|il| Rect::new(g.inner.x, g.inner.y, il.size.w, il.size.h))
            })
            .unwrap_or(g.content);
        let extent = match root_style.raw_get(ident::TREE_SELECTION_AREA) {
            Some(ident::ROW) => row_rect,
            Some(ident::LABEL) => label,
            _ => g.content,
        };
        let expander_node = owned_role(ctx.d, row.node, ident::EXPANDER);
        let authored = expander_node.is_some();
        let expander = if let Some(n) = expander_node {
            ctx.d
                .styles
                .get(&n)
                .map(|s| (**s).clone())
                .unwrap_or_else(|| fmt.expander.clone())
        } else {
            fmt.expander.clone()
        };
        // Share the measured first line between glyph and connector painting.
        // Hover-only line rebuilds must not walk unchanged captions again.
        let joint_y = caption_center(ctx.d, row.node, g, label_node, expander_node);
        let text = expander.raw_get(ident::CONTENT).and_then(|s| {
            rwg_css::tokenizer::tokenize(s)
                .into_iter()
                .find_map(|t| match t {
                    rwg_css::tokenizer::Token::QuotedString(s) => Some(s.to_string()),
                    _ => None,
                })
        });
        let glyph = text.filter(|_| !authored).map(|text| {
            let width = ctx.measure.label_width(&text, &expander);
            let center = if expander.height == rwg_css::values::LengthValue::Auto {
                joint_y
            } else {
                g.expander.y + g.expander.h * 0.5
            };
            let p = Point::new(
                g.expander.x + (g.expander.w - width) * 0.5,
                center - expander.line_height_px() * 0.5,
            );
            (
                p,
                rwg_gfx::TextRun {
                    text: text.into(),
                    font_family: expander.font_family.to_string().into(),
                    font_size: expander.font_size,
                    font_weight: expander.font_weight,
                    italic: expander.font_style != rwg_css::properties::FontStyle::Normal,
                    color: expander.color,
                    letter_spacing: expander.inh().letter_spacing,
                    wrap_width: None,
                    align: 0,
                    line_height: expander.line_height_px(),
                    underline: false,
                    line_through: false,
                },
            )
        });
        tree.visuals.insert(
            row.node,
            Visual {
                base: base.clone(),
                geometry: g,
                row: row_rect,
                label,
                joint_y,
                selection,
                current,
                extent,
                expander,
                glyph,
                authored,
                lines: Vec::new(),
                focused,
                active,
                selected,
            },
        );
    }
    changed |= !previous.is_empty();
    if changed {
        build_lines(ctx.d, &root_style, &mut tree);
        ctx.request_paint_subtree();
    }
    ctx.d.trees.insert(root, tree);
    // Rebuilding rows under a captured thumb must not restore row hover.
    if ctx.d.animations.scroll_drag.is_none() {
        ctx.post(|doc| {
            let over = !doc.interaction.hover_chain.is_empty();
            doc.tree_hover_at(over.then_some(doc.interaction.mouse));
        });
    }
}

fn build_lines(d: &DocInner, style: &ComputedStyle, tree: &mut State) {
    for v in tree.visuals.values_mut() {
        v.lines.clear();
    }
    let mode = style.raw_get(ident::TREE_LINES).unwrap_or(ident::NONE);
    if mode == ident::NONE {
        return;
    }
    let mut topology = StaticTopology::default();
    #[cfg(feature = "vtree")]
    let source = tree.source.is_some();
    #[cfg(not(feature = "vtree"))]
    let source = false;
    let mut parents = HashSet::new();
    for row in tree.rows.iter().rev().filter(|r| r.shown) {
        topology.by_key.insert(&row.key, row);
        if !source {
            topology.by_node.insert(row.node, row);
            topology.last.insert(row.node, parents.insert(row.parent));
        }
    }
    let active = tree
        .active
        .as_ref()
        .map(|k| ancestry(tree, k, &topology))
        .unwrap_or_default();
    // The path includes the active item. Match the parent's identity so
    // siblings in another branch at the same depth keep their normal lines.
    let active_parent = active.iter().rev().nth(1);
    let hovered = tree
        .hovered
        .and_then(|(n, _)| tree.rows.iter().find(|r| r.node == n))
        .map(|r| ancestry(tree, &r.key, &topology))
        .unwrap_or_default();
    // Each realized row carries only its bounded ancestry continuation.
    for row in &tree.rows {
        let Some(v) = tree.visuals.get(&row.node) else {
            continue;
        };
        let geometry = v.geometry;
        let rowrect = v.row;
        let rtl = style.direction.is_rtl();
        let mut classes = vec![if mode == "guides" { "guide" } else { "branch" }];
        let (depth, last, path) = continuation(row, tree, &topology);
        if last == Some(true) {
            classes.push(ident::LAST);
        }
        if last.is_none() {
            classes.push(ident::PENDING);
        }
        if active.contains(&row.key) {
            classes.push(ident::ACTIVE_PATH);
        }
        if hovered.contains(&row.key) {
            classes.push(ident::HOVER_PATH);
        }
        let keys = ancestry(tree, &row.key, &topology);
        if depth == 1 {
            classes.push(ident::ROOT);
        }
        // Use resolved layout lengths, including relative units and calc(). A
        // source row's leading padding carries its projected depth offset.
        let indent = d.layout.get(row.node).map_or(20.0, |b| {
            let padding = if rtl { b.padding.right } else { b.padding.left };
            padding / depth.saturating_sub(1).max(1) as f32
        });
        let x = geometry.expander.x + geometry.expander.w * 0.5;
        let horizontal = (mode == ident::BRANCHES).then(|| {
            let mut c = classes.clone();
            c.push(ident::HORIZONTAL);
            d.tree_part_style(row.node, &v.base, &d.styles, None, ident::LINE, &c)
        });
        let center = horizontal
            .as_ref()
            .map_or(0.0, |s| v.joint_y + line_offset(d, s, geometry.row.h));
        let gap = (v.expander.visibility == Visibility::Visible
            && v.expander.display != Display::None
            && v.expander.opacity > 0.0)
            .then(|| {
                rwg_paint::transform_matrix(&v.expander, geometry.expander)
                    .map_or(geometry.expander, |t| {
                        t.transform_rect_bounds(geometry.expander)
                    })
            });
        let mut lines = vec![];
        for level in 0..depth {
            if mode == ident::BRANCHES
                && level + 1 < depth
                && path.get(level as usize).copied().flatten() == Some(false)
            {
                continue;
            }
            let lx = keys
                .get(level as usize)
                .and_then(|key| topology.by_key.get(key))
                .and_then(|r| d.layout.native_rows.get(&r.node))
                .map_or_else(
                    || x + if rtl { 1.0 } else { -1.0 } * indent * (depth - level - 1) as f32,
                    |g| g.expander.x + g.expander.w * 0.5,
                );
            let end = if mode == ident::BRANCHES && level + 1 == depth && last == Some(true) {
                center
            } else {
                rowrect.bottom()
            };
            let mut vertical =
                d.tree_part_style(row.node, &v.base, &d.styles, None, ident::LINE, &{
                    let mut c = classes.clone();
                    c.retain(|c| !matches!(*c, ident::ROOT | ident::LAST | ident::PENDING));
                    match path.get(level as usize).copied().flatten() {
                        Some(false) => c.push(ident::LAST),
                        None => c.push(ident::PENDING),
                        _ => {}
                    }
                    if level == 0 {
                        c.push(ident::ROOT);
                    }
                    c.retain(|c| !matches!(*c, ident::ACTIVE_PATH | ident::HOVER_PATH));
                    if let Some(key) = keys.get(level as usize) {
                        if active.contains(key) {
                            c.push(ident::ACTIVE_PATH);
                            if Some(key) == active_parent {
                                c.push(ident::ACTIVE_PARENT);
                            }
                        }
                        if hovered.contains(key) {
                            c.push(ident::HOVER_PATH);
                        }
                    }
                    c.push(ident::VERTICAL);
                    c
                });
            vertical.border_width.top = 0.0;
            vertical.border_width.bottom = 0.0;
            vertical.border_width.right = 0.0;
            push_line(
                &mut lines,
                Rect::new(
                    lx - vertical.border_width.left.max(1.0) * 0.5,
                    rowrect.y,
                    vertical.border_width.left.max(1.0),
                    (end - rowrect.y).max(0.0),
                ),
                vertical,
                gap,
                true,
            );
        }
        if let Some(mut horizontal) = horizontal {
            horizontal.border_width.left = 0.0;
            horizontal.border_width.right = 0.0;
            horizontal.border_width.bottom = 0.0;
            push_line(
                &mut lines,
                Rect::new(
                    x.min(if rtl {
                        geometry.content.right()
                    } else {
                        geometry.content.x
                    }),
                    center - horizontal.border_width.top.max(1.0) * 0.5,
                    ((if rtl {
                        geometry.content.right()
                    } else {
                        geometry.content.x
                    }) - x)
                        .abs(),
                    horizontal.border_width.top.max(1.0),
                ),
                horizontal,
                gap,
                false,
            );
        }
        tree.visuals.get_mut(&row.node).unwrap().lines = lines;
    }
}

#[derive(Default)]
struct StaticTopology<'a> {
    by_key: HashMap<&'a Key, &'a Row>,
    by_node: HashMap<NodeId, &'a Row>,
    last: HashMap<NodeId, bool>,
}

fn ancestry(_tree: &State, key: &Key, topology: &StaticTopology<'_>) -> Vec<Key> {
    let mut keys = vec![];
    let mut key = Some(key.clone());
    while let Some(k) = key {
        if keys.len() >= 128 {
            break;
        }
        keys.push(k.clone());
        #[cfg(feature = "vtree")]
        if let (Key::Source(id), Some(s)) = (&k, &_tree.source) {
            key = s.metadata(*id).and_then(|(p, _, _)| match p {
                source::Parent::Root => None,
                source::Parent::Item(id) => Some(Key::Source(id)),
            });
            continue;
        }
        key = topology
            .by_key
            .get(&k)
            .and_then(|r| r.parent)
            .and_then(|p| topology.by_node.get(&p))
            .map(|r| r.key.clone());
    }
    keys.reverse();
    keys
}

fn continuation(
    row: &Row,
    _tree: &State,
    topology: &StaticTopology<'_>,
) -> (u32, Option<bool>, Vec<Option<bool>>) {
    #[cfg(feature = "vtree")]
    if let (Key::Source(id), Some(s)) = (&row.key, &_tree.source) {
        let mut parent = source::Parent::Item(*id);
        let mut path = vec![];
        let mut last = None;
        while let source::Parent::Item(id) = parent {
            let Some((p, _index, _)) = s.metadata(id) else {
                break;
            };
            let more = s.last_sibling(id).map(|last| !last);
            if path.is_empty() {
                last = more.map(|x| !x);
            }
            path.push(more);
            parent = p;
            if path.len() >= 128 {
                break;
            }
        }
        path.reverse();
        return (path.len() as u32, last, path);
    }
    let mut node = row.node;
    let mut path = vec![];
    while let Some(row) = topology.by_node.get(&node) {
        path.push(topology.last.get(&node).copied().map(|last| !last));
        let Some(parent) = row.parent else {
            break;
        };
        node = parent;
        if path.len() >= 128 {
            break;
        }
    }
    let last = path.first().copied().flatten().map(|x| !x);
    path.reverse();
    (path.len() as u32, last, path)
}

fn hit(d: &DocInner, root: NodeId, pos: Point) -> Option<(NodeId, Part)> {
    let b = d.layout.get(root)?;
    let port = b.border_box.deflate(b.border).deflate(b.scrollbar);
    if !port.contains(local(d, root, pos)?) {
        return None;
    }
    let tree = d.trees.get(&root)?;
    tree.rows.iter().rev().filter(|r| r.shown).find_map(|r| {
        let p = local(d, r.node, pos)?;
        Some((r.node, tree.visuals.get(&r.node)?.hit(p)?))
    })
}

// Match the normal hit walk: undo each transform before applying its scroll.
fn local(d: &DocInner, node: NodeId, pos: Point) -> Option<Point> {
    let p = if d.unscrolled.contains(&node) {
        pos
    } else if let Some(parent) = d.dom.parent(node) {
        let p = local(d, parent, pos)?;
        if let (Some(style), Some(b)) = (d.styles.get(&parent), d.layout.get(parent))
            && (style.overflow_x.is_scroll_frame() || style.overflow_y.is_scroll_frame())
            && !b
                .border_box
                .deflate(b.border)
                .deflate(b.scrollbar)
                .contains(p)
        {
            return None;
        }
        let s = d.scroll_at(parent);
        Point::new(p.x + s.x, p.y + s.y)
    } else {
        pos
    };
    match d.transform_of(node) {
        Some(t) => Some(t.invert()?.transform_point(p)),
        None => Some(p),
    }
}

pub(super) fn input(root: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) -> bool {
    if event.is(EventKind::LostPointerCapture) {
        if let Some((node, _)) = ctx.d.trees.get_mut(&root).and_then(|s| s.pressed.take()) {
            ctx.set_state(node, rwg_dom::StateKind::TreeExpanderActive, false);
        }
        return true;
    }
    let Some(mouse) = event
        .mouse()
        .filter(|m| m.button == MouseButton::Left)
        .cloned()
    else {
        return false;
    };
    let found = hit(ctx.d, root, mouse.pos);
    if found.is_some_and(|(n, _)| ctx.dom().is_disabled(n)) {
        return true;
    }
    let expander_target = found.filter(|(_, p)| *p == Part::Expander);
    if event.is(EventKind::MouseDown) {
        ctx.d.trees.get_mut(&root).unwrap().consumed_click = false;
        if let Some((item, _)) = expander_target {
            if ctx
                .dom()
                .get_attribute(item, ident::ARIA_EXPANDED)
                .is_none()
            {
                return true;
            }
            let key = ctx.d.trees[&root]
                .rows
                .iter()
                .find(|r| r.node == item)
                .unwrap()
                .key
                .clone();
            let target = event.target;
            ctx.post_default_action(move |doc| {
                let mut d = doc.inner.borrow_mut();
                if let Some(tree) = d.trees.get_mut(&root) {
                    tree.pressed = Some((item, key));
                }
                d.el_set_state(item, rwg_dom::StateKind::TreeExpanderActive, true);
                drop(d);
                doc.set_pointer_capture(target);
            });
            return true;
        }
        return false;
    }
    if event.is(EventKind::MouseUp) {
        if let Some((item, key)) = ctx.d.trees.get_mut(&root).unwrap().pressed.take() {
            ctx.d.trees.get_mut(&root).unwrap().consumed_click = true;
            ctx.set_state(item, rwg_dom::StateKind::TreeExpanderActive, false);
            let valid = expander_target.is_some_and(|(n, _)| n == item)
                && ctx.d.trees[&root]
                    .rows
                    .iter()
                    .any(|r| r.node == item && r.key == key);
            if valid {
                ctx.post_default_action(move |doc| {
                    let expanded = doc.dom().get_attribute(item, ident::EXPANDED).is_none();
                    let _ = doc.tree_set_expanded(root, item, expanded);
                    doc.set_focus(Some(root), false);
                });
            }
            return true;
        }
        return false;
    }
    if !event.is(EventKind::Click) {
        return false;
    }
    if std::mem::take(&mut ctx.d.trees.get_mut(&root).unwrap().consumed_click) {
        return true;
    }
    let Some((item, part)) = found else {
        return true;
    };
    // Disclosure requires the completed down/up gesture; click can still arrive
    // after a canceled press or capture loss.
    if part == Part::Expander {
        return true;
    }
    if part != Part::Expander
        && owned_item(ctx.d, root, event.target).is_none()
        && event.target != root
    {
        return true;
    }
    let style = ctx.d.styles.get(&root).unwrap();
    let mode = style
        .raw_get(ident::TREE_HIT_AREA)
        .unwrap_or(ident::CONTENT);
    let Some(p) = local(ctx.d, item, mouse.pos) else {
        return true;
    };
    if part == Part::Row && mode != ident::ROW {
        return true;
    }
    if mode == ident::LABEL
        && part != Part::Expander
        && !ctx.d.trees[&root].visuals[&item].label.contains(p)
    {
        return true;
    }
    let trigger = style
        .raw_get(ident::TREE_EXPAND_TRIGGER)
        .unwrap_or(ident::CONTENT_DOUBLE_CLICK);
    let modified = mouse.mods.ctrl || mouse.mods.meta || mouse.mods.shift;
    let toggle = part == Part::Content
        && !modified
        && ((trigger == ident::CONTENT_CLICK && mouse.detail == 1)
            || (trigger == ident::CONTENT_DOUBLE_CLICK && mouse.detail == 2));
    let branch = ctx
        .dom()
        .get_attribute(item, ident::ARIA_EXPANDED)
        .is_some();
    let mods = mouse.mods;
    ctx.post_default_action(move |doc| {
        let _ = doc.tree_select(root, item, mods, false);
        if toggle && branch {
            let expanded = doc.dom().get_attribute(item, ident::EXPANDED).is_none();
            let _ = doc.tree_set_expanded(root, item, expanded);
        } else if mouse.detail == 2 && !branch {
            doc.dispatch_event(Event::new(EventKind::Activate, item));
        }
        doc.set_focus(Some(root), false);
    });
    true
}

impl Document {
    pub(crate) fn tree_hover_at(&mut self, pos: Option<Point>) {
        let roots: Vec<_> = self.inner.borrow().trees.keys().copied().collect();
        let owner = {
            let d = self.inner.borrow();
            pos.and_then(|p| d.hit_viewport(p))
                .and_then(|n| d.dom.tree_root(n))
        };
        for root in roots {
            let next = {
                let d = self.inner.borrow();
                if owner == Some(root) {
                    pos.and_then(|p| hit(&d, root, p))
                } else {
                    None
                }
            };
            let mut d = self.inner.borrow_mut();
            let old = d.trees[&root].hovered;
            if old == next {
                continue;
            }
            d.trees.get_mut(&root).unwrap().hovered = next;
            for (hit, on) in [(old, false), (next, true)] {
                if let Some((n, p)) = hit {
                    for (name, yes) in [
                        (rwg_dom::StateKind::TreeRowHover, true),
                        (rwg_dom::StateKind::TreeContentHover, p == Part::Content),
                        (rwg_dom::StateKind::TreeExpanderHover, p == Part::Expander),
                    ] {
                        if d.dom.get(n).is_some() {
                            d.el_set_state(n, name, on && yes);
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn formatting(
    d: &DocInner,
    item: NodeId,
    base: &ComputedStyle,
    styles: &rwg_dom::NodeMap<Rc<ComputedStyle>>,
) -> TreeFormatting {
    let root = d.dom.tree_root(item).unwrap();
    let content_hover = d.dom.has_state(item, rwg_dom::StateKind::TreeContentHover);
    let expander_hover = d.dom.has_state(item, rwg_dom::StateKind::TreeExpanderHover);
    let pressed = d
        .dom
        .has_state(item, rwg_dom::StateKind::TreeExpanderActive);
    let selected = d.dom.get_attribute(item, ident::ARIA_SELECTED) == Some(ident::TRUE)
        || d.dom.get_attribute(item, ident::SELECTED).is_some();
    let focused = d
        .focused
        .is_some_and(|n| n == root || d.dom.tree_root(n) == Some(root));
    let row = row_classes(
        d,
        item,
        selected,
        d.focused == Some(root) && d.dom.has_state(item, rwg_dom::StateKind::Current),
    );
    let row_style = d.tree_part_style(item, base, styles, None, ident::ROW, &row);
    let mut content_classes = vec![];
    if content_hover {
        content_classes.push("\0hover");
    }
    let mut content = d.tree_part_style(
        item,
        &row_style,
        styles,
        Some((ident::ROW, &row)),
        ident::CONTENT,
        &content_classes,
    );
    if selected {
        let mut classes = vec![];
        if focused {
            classes.push(ident::FOCUSED);
        }
        let selection = d.tree_part_style(
            item,
            &content,
            styles,
            Some((ident::ROW, &row)),
            ident::SELECTION,
            &classes,
        );
        content.color = selection.color;
    }
    let mut exp = vec![];
    if base.direction.is_rtl() {
        exp.push(ident::RTL);
    }
    exp.push(if d.dom.get_attribute(item, ident::EXPANDED).is_some() {
        ident::EXPANDED
    } else {
        ident::COLLAPSED
    });
    if d.dom.get_attribute(item, ident::ARIA_EXPANDED).is_none() && d.dom.tree_group(item).is_none()
    {
        exp.push(ident::LEAF);
    }
    if expander_hover {
        exp.push("\0hover");
    }
    if pressed {
        exp.push("\0active");
    }
    let expander = d.tree_part_style(
        item,
        &row_style,
        styles,
        Some((ident::ROW, &row)),
        ident::EXPANDER,
        &exp,
    );
    TreeFormatting {
        expanded: d.dom.get_attribute(item, ident::EXPANDED).is_some(),
        row: row_style,
        content,
        expander,
    }
}

fn row_classes(d: &DocInner, item: NodeId, selected: bool, current: bool) -> Vec<&'static str> {
    let mut classes = vec![];
    if d.dom.has_state(item, rwg_dom::StateKind::TreeRowHover) {
        classes.push("\0hover");
    }
    if selected {
        classes.push(ident::SELECTED);
    }
    if current {
        classes.push(ident::CURRENT);
    }
    if d.dom.is_disabled(item) {
        classes.push(ident::DISABLED);
    }
    for (attr, class, state) in [
        (
            ident::ARIA_BUSY,
            ident::LOADING,
            rwg_dom::StateKind::TreeLoading,
        ),
        (
            ident::ARIA_INVALID,
            ident::ERROR,
            rwg_dom::StateKind::TreeError,
        ),
    ] {
        if d.dom.get_attribute(item, attr) == Some(ident::TRUE) || d.dom.has_state(item, state) {
            classes.push(class);
        }
    }
    if owned_role(d, item, ident::LABEL)
        .is_some_and(|n| d.dom.has_state(n, rwg_dom::StateKind::TreeEditing))
    {
        classes.push(ident::EDITING);
    }
    classes
}
