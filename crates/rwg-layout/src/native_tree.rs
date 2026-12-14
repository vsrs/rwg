//! Anonymous caption boxes preserve the authored DOM and its selectors.
use super::*;
use rwg_css::ident;

fn erased<'a, 'b>(
    f: &'b impl Fn(DomId) -> &'a ComputedStyle,
) -> &'b dyn Fn(DomId) -> &'a ComputedStyle {
    f
}

pub(crate) struct RowBuild {
    row: taffy::NodeId,
    content: taffy::NodeId,
    expander: taffy::NodeId,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build<'s, S, C>(
    dom: &Dom,
    id: DomId,
    style_of: S,
    vp: Size,
    container: Option<(f32, f32)>,
    container_box_of: C,
    measure: &mut dyn TextMeasure,
    arena: &mut LayoutArena<Leaf>,
    calcs: &CalcTable,
    rcs: &StyleRcs,
    map: &mut NodeMap<taffy::NodeId>,
    text_boxes: &mut Vec<(taffy::NodeId, DomId)>,
    natural: Option<NaturalSizeOf<'_>>,
    atoms: &mut NodeMap<LayoutTree>,
) -> Option<taffy::NodeId>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
    C: Fn(DomId) -> Option<(f32, f32)> + Copy,
{
    let cs = style_of(id);
    let fmt = cs.tree.as_ref()?;
    let group = dom.tree_group(id);
    let authored = dom.tree_role_with(id, ident::EXPANDER, |n| {
        style_of(n).rare().behavior.is_empty()
    });
    let mut content = fmt.content.clone();
    content.list_item = false;
    content.tree = None;
    let mut hidden = ComputedStyle::initial();
    hidden.display = CssDisplay::None;
    let resolve = |n| {
        if n == id {
            &content
        } else if Some(n) == group || Some(n) == authored {
            &hidden
        } else {
            style_of(n)
        }
    };
    let resolve = erased(&resolve);
    let previous = rcs.2.tree_building.replace(Some(id));
    let body = build_node(
        dom,
        id,
        resolve,
        vp,
        container,
        container_box_of,
        measure,
        arena,
        calcs,
        rcs,
        map,
        text_boxes,
        natural,
        atoms,
    );
    rcs.2.tree_building.set(previous);
    rcs.0.borrow_mut().remove(&std::ptr::from_ref(&content));
    rcs.0.borrow_mut().remove(&std::ptr::from_ref(&hidden));
    let body = body?;
    let lc = taffy_adapter::LenCtx {
        vp,
        container,
        calcs,
    };
    let glyph = if let Some(n) = authored {
        match build_node(
            dom,
            n,
            style_of,
            vp,
            container,
            container_box_of,
            measure,
            arena,
            calcs,
            rcs,
            map,
            text_boxes,
            natural,
            atoms,
        ) {
            Some(glyph) => glyph,
            None => arena.new_with_children(
                Style {
                    display: Display::None,
                    ..Default::default()
                },
                &[],
            ),
        }
    } else {
        arena.new_with_children(taffy_adapter::to_taffy_style(&fmt.expander, lc), &[])
    };
    let row_style = taffy_adapter::to_taffy_style(&fmt.row, lc);
    let row = arena.new_with_children(row_style, &[glyph, body]);
    let mut outer_style = taffy_adapter::to_taffy_style(cs, lc);
    outer_style.display = Display::Block;
    let mut children = vec![row];
    if let Some(n) = group.filter(|n| dom.tree_item_shown(*n))
        && let Some(t) = build_node(
            dom,
            n,
            style_of,
            vp,
            container,
            container_box_of,
            measure,
            arena,
            calcs,
            rcs,
            map,
            text_boxes,
            natural,
            atoms,
        )
    {
        children.push(t);
    }
    let outer = arena.new_with_children(outer_style, &children);
    map.insert(id, outer);
    for n in dom.box_children(id).filter(|n| Some(*n) != group) {
        if let Some(t) = map.get(&n)
            && let Some(parent) = arena.parent(*t)
        {
            rcs.2.tree_parents.borrow_mut().insert(n, (id, parent));
        }
    }
    if let Some(n) = authored {
        rcs.2.tree_parents.borrow_mut().insert(n, (id, row));
    }
    rcs.2.tree_rows.borrow_mut().insert(
        id,
        RowBuild {
            row,
            content: body,
            expander: glyph,
        },
    );
    Some(outer)
}

pub(crate) fn parent_origin(
    taffy: &LayoutArena<Leaf>,
    map: &NodeMap<taffy::NodeId>,
    oof: &OutOfFlow,
    out: &LayoutTree,
    id: DomId,
) -> Option<TafPoint<f32>> {
    let &(owner, mut parent) = oof.tree_parents.borrow().get(&id)?;
    let root = *map.get(&owner)?;
    let b = out.get(owner)?.border_box;
    let (mut x, mut y) = (b.x, b.y);
    while parent != root {
        let l = taffy.layout(parent);
        x += l.location.x;
        y += l.location.y;
        parent = taffy.parent(parent)?;
    }
    Some(TafPoint { x, y })
}

pub(crate) fn collect_row(
    arena: &LayoutArena<Leaf>,
    oof: &OutOfFlow,
    out: &mut LayoutTree,
    id: DomId,
    outer: Rect,
) {
    let rows = oof.tree_rows.borrow();
    let Some(r) = rows.get(&id) else { return };
    let rect = |t, origin: Rect| {
        let l = arena.layout(t);
        Rect::new(
            origin.x + l.location.x,
            origin.y + l.location.y,
            l.size.width,
            l.size.height,
        )
    };
    let row = rect(r.row, outer);
    let content = rect(r.content, row);
    let c = taffy_adapter::read(arena.layout(r.content));
    out.native_rows.insert(
        id,
        NativeRow {
            row,
            content,
            inner: content
                .deflate(c.padding)
                .deflate(c.border)
                .deflate(c.scrollbar),
            expander: rect(r.expander, row),
        },
    );
}
