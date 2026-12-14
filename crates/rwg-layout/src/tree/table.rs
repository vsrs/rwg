//! Direct row layout for flat tables. The ordinary grid projection remains
//! intact when any track, envelope or cell needs the full grid algorithm.
use super::*;
use crate::{Leaf, NodeMap, TextMeasure, build::inline_measure_cached, table::Topology};
use taffy::{
    AlignContent, AlignItems, GridTemplateComponent, LengthPercentage, LengthPercentageAuto, Point,
    Rect,
};

#[derive(Clone, Copy)]
struct Column {
    min: f32,
    preferred: f32,
    fixed: bool,
}

struct Cell {
    node: NodeId,
    leaf: Option<NodeId>,
    column: usize,
    row: usize,
    padding: Rect<f32>,
    border: Rect<f32>,
    min_width: f32,
    natural: Size<f32>,
    baseline: Option<f32>,
}

pub(crate) struct Plan {
    columns: Vec<Column>,
    cells: Vec<Cell>,
    // The row, group and gap boxes all share the table's coordinate space.
    envelopes: Vec<(NodeId, std::ops::Range<usize>)>,
    heights: Vec<f32>,
}

fn flat(style: &Style) -> bool {
    style.position == taffy::Position::Relative
        && style.inset == Rect::auto()
        && style.margin == Rect::zero()
        && style.size.height.is_auto()
        && style.min_size.height.is_auto()
        && style.max_size.height.is_auto()
        && style.aspect_ratio.is_none()
        && style.align_self.is_none_or(|a| a == AlignItems::STRETCH)
        && style.justify_self.is_none_or(|a| a == AlignItems::STRETCH)
        && style.overflow.x == taffy::Overflow::Visible
        && style.overflow.y == taffy::Overflow::Visible
}

fn pixels(v: LengthPercentage) -> Option<f32> {
    let n = v.into_raw().value();
    (v == LengthPercentage::length(n)).then_some(n)
}

fn edges(r: Rect<LengthPercentage>) -> Option<Rect<f32>> {
    Some(Rect {
        left: pixels(r.left)?,
        right: pixels(r.right)?,
        top: pixels(r.top)?,
        bottom: pixels(r.bottom)?,
    })
}

impl Column {
    fn new(track: &GridTemplateComponent<String>) -> Option<Self> {
        let GridTemplateComponent::Single(t) = track else {
            return None;
        };
        if t.min.is_auto() && t.max.is_auto() {
            return Some(Self {
                min: 0.0,
                preferred: 0.0,
                fixed: false,
            });
        }
        let width = t.min.definite_value(None, |_, _| 0.0)?;
        (*track == taffy::prelude::length(width as f64)).then_some(Self {
            min: width,
            preferred: width,
            fixed: true,
        })
    }
}

impl LayoutArena<Leaf> {
    pub(crate) fn prepare_table(
        &mut self,
        root: NodeId,
        topology: &Topology,
        map: &NodeMap<NodeId>,
        measure: &mut dyn TextMeasure,
    ) {
        if let Some(plan) = self.table_plan(root, topology, map, measure) {
            self.nodes[ix(root)].context = Some(Leaf::Table(Box::new(plan)));
        }
    }

    fn table_plan(
        &mut self,
        root: NodeId,
        t: &Topology,
        map: &NodeMap<NodeId>,
        measure: &mut dyn TextMeasure,
    ) -> Option<Plan> {
        let s = self.style(root);
        if t.cells.is_empty()
            || !t.captions.is_empty()
            || t.cells.iter().any(|c| c.rows != 1 || c.columns != 1)
            || s.direction == taffy::Direction::Rtl
            || s.aspect_ratio.is_some()
            || s.justify_items.is_some_and(|a| a != AlignItems::STRETCH)
            || !s.grid_template_rows.is_empty()
            || s.grid_template_columns.len() != t.columns
            || s.gap != Size::zero()
            || s.size.width.is_sizing_keyword()
            || !s.size.height.is_auto()
            || !s.min_size.height.is_auto()
            || !s.max_size.height.is_auto()
            || s.overflow.x != taffy::Overflow::Visible
            || s.overflow.y != taffy::Overflow::Visible
            || s.align_content.is_some_and(|a| a != AlignContent::STRETCH)
            || s.justify_content != Some(AlignContent::STRETCH)
            || s.align_items.is_some_and(|a| a != AlignItems::STRETCH)
        {
            return None;
        }
        let mut columns = s
            .grid_template_columns
            .iter()
            .map(Column::new)
            .collect::<Option<Vec<_>>>()?;
        let mut envelopes = Vec::with_capacity(t.rows.len() + t.groups.len() + t.gaps.len());
        for (dom, range) in t
            .rows
            .iter()
            .zip(&t.row_tracks)
            .map(|(n, &r)| (n, r..r + 1))
            .chain(
                t.groups
                    .iter()
                    .filter(|g| !g.rows.is_empty())
                    .map(|g| (&g.node, g.rows.clone())),
            )
        {
            let node = *map.get(dom)?;
            let s = self.style(node);
            if !flat(s)
                || !s.size.width.is_auto()
                || !s.min_size.width.is_auto()
                || !s.max_size.width.is_auto()
                || s.padding != Rect::zero()
                || s.border != Rect::zero()
            {
                return None;
            }
            envelopes.push((node, range));
        }
        let mut heights = vec![0.0; t.track_rows];
        let gaps = self.children(root).len().checked_sub(t.gaps.len())?;
        for (&node, &(r, h)) in self.children(root)[gaps..].iter().zip(&t.gaps) {
            heights[r] = h.max(0.0) as f32;
            envelopes.push((node, r..r + 1));
        }
        let mut cells = Vec::with_capacity(t.cells.len());
        for cell in &t.cells {
            let node = *map.get(&cell.node)?;
            let style = self.style(node);
            if !flat(style)
                || style.direction == taffy::Direction::Rtl
                || !style.size.width.is_auto()
                || !style.max_size.width.is_auto()
            {
                return None;
            }
            let padding = edges(style.padding)?;
            let border = edges(style.border)?;
            let extra = padding.left + padding.right + border.left + border.right;
            let min = style.min_size.width;
            let floor = if min.is_auto() {
                0.0
            } else {
                let value = min.into_raw().value();
                if min != LengthPercentageAuto::length(value) {
                    return None;
                }
                if style.box_sizing == taffy::BoxSizing::ContentBox {
                    value + extra
                } else {
                    value
                }
            };
            let (leaf, natural, baseline) = match self.children(node) {
                [] if self.get_node_context(node).is_none() => (None, Size::ZERO, None),
                &[leaf] => {
                    let Some(Leaf::Inline {
                        items, cache, base, ..
                    }) = &mut self.nodes[ix(leaf)].context
                    else {
                        return None;
                    };
                    // Inline boxes with percentage edges and atomic children
                    // need Grid's full intrinsic sizing and alignment rules.
                    if items.iter().any(|item| {
                        !matches!(
                            item,
                            crate::inline::InlineItem::Text { .. }
                                | crate::inline::InlineItem::Break { .. }
                        )
                    }) {
                        return None;
                    }
                    let size = inline_measure_cached(items, cache, None, measure, *base);
                    let baseline = cache.iter().find(|x| x.0 == i32::MAX).and_then(|x| x.2);
                    (
                        Some(leaf),
                        Size {
                            width: size.w,
                            height: size.h,
                        },
                        baseline,
                    )
                }
                _ => return None,
            };
            let column = &mut columns[cell.column];
            if !column.fixed {
                column.min = column.min.max(floor.max(extra));
                column.preferred = column.preferred.max(natural.width + extra).max(column.min);
            }
            cells.push(Cell {
                node,
                leaf,
                column: cell.column,
                row: cell.row,
                padding,
                border,
                min_width: floor.max(extra),
                natural,
                baseline,
            });
        }
        Some(Plan {
            columns,
            cells,
            envelopes,
            heights,
        })
    }
}

// Grow all auto tracks equally up to their preferred widths. Once every
// intrinsic contribution fits, stretch just the automatic columns.
fn widths(columns: &[Column], space: AvailableSpace) -> Vec<f32> {
    let mut widths = Vec::with_capacity(columns.len() + 1);
    let preferred = columns.iter().map(|c| c.preferred).sum::<f32>();
    let target = match space {
        AvailableSpace::MaxContent => preferred,
        AvailableSpace::MinContent => 0.0,
        AvailableSpace::Definite(v) => v,
    };
    if target >= preferred {
        let count = columns.iter().filter(|c| !c.fixed).count().max(1);
        let extra = (target - preferred) / count as f32;
        widths.extend(
            columns
                .iter()
                .map(|c| if c.fixed { c.min } else { c.preferred + extra }),
        );
        return widths;
    }
    widths.extend(columns.iter().map(|c| c.min));
    let mut free = target - widths.iter().sum::<f32>();
    if free <= 0.0 {
        return widths;
    }
    let mut limits = columns
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.fixed)
        .map(|(i, c)| (i, c.preferred - c.min))
        .collect::<Vec<_>>();
    limits.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    for (i, &(track, limit)) in limits.iter().enumerate() {
        let take = limit.min(free / (limits.len() - i) as f32);
        widths[track] += take;
        free -= take;
    }
    widths
}

fn offsets(values: &mut Vec<f32>, origin: f32) {
    let mut cursor = origin;
    for v in values.iter_mut() {
        let start = cursor;
        cursor += *v;
        *v = start;
    }
    values.push(cursor);
}

impl<Ctx: LeafBaseline, M> View<'_, Ctx, M>
where
    M: FnMut(Size<Option<f32>>, Size<AvailableSpace>, Option<&mut Ctx>) -> Size<f32>,
{
    pub(super) fn layout_table(&mut self, id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        // Postorder construction places every cell and its text before the
        // table. Taffy still owns outer constraints, caching and rounding.
        let (children, tail) = self.arena.nodes.split_at_mut(ix(id));
        let plan = tail[0]
            .context
            .as_ref()
            .and_then(LeafBaseline::table_plan)
            .unwrap();
        let style = self.arena.styles.get(tail[0].style);
        let resolve = |h, b| self.calcs.resolve(h, b);
        let border = style
            .border
            .resolve_or_zero(inputs.parent_size.width, resolve);
        let inset = style
            .padding
            .resolve_or_zero(inputs.parent_size.width, resolve)
            + border;
        let mut overflow = 0.0f32;
        let place = inputs.run_mode == RunMode::PerformLayout;
        let mut baseline = None;
        let mut result = compute_leaf_layout(inputs, style, resolve, |_, space| {
            let mut tracks = widths(&plan.columns, space.width);
            let mut rows = Vec::with_capacity(plan.heights.len() + 1);
            rows.extend_from_slice(&plan.heights);
            for cell in &plan.cells {
                let edge = cell.padding + cell.border;
                let width =
                    (tracks[cell.column].max(cell.min_width) - edge.left - edge.right).max(0.0);
                let mut size = cell.natural;
                let mut first = cell.baseline;
                if let Some(leaf) = cell.leaf {
                    let child = &mut children[ix(leaf)];
                    if width < cell.natural.width {
                        size = (self.measure)(
                            Size::NONE,
                            Size {
                                width: AvailableSpace::Definite(width),
                                height: AvailableSpace::MaxContent,
                            },
                            child.context.as_mut(),
                        );
                        first = child
                            .context
                            .as_ref()
                            .and_then(|c| c.first_baseline(Size { width, ..size }));
                    }
                    if place {
                        child.unrounded = Layout {
                            location: Point {
                                x: edge.left,
                                y: edge.top,
                            },
                            size: Size {
                                width,
                                height: size.height,
                            },
                            ..Layout::new()
                        };
                    }
                }
                if cell.row == 0 && cell.column == 0 {
                    baseline = first.map(|y| y + edge.top + inset.top);
                }
                rows[cell.row] = rows[cell.row].max(size.height + edge.top + edge.bottom);
                if place {
                    children[ix(cell.node)].unrounded = Layout {
                        scrollable_overflow_rect: Rect {
                            left: 0.0,
                            top: 0.0,
                            right: cell.padding.left + size.width,
                            bottom: cell.padding.top + size.height,
                        },
                        ..Layout::new()
                    };
                }
            }
            offsets(&mut tracks, inset.left);
            offsets(&mut rows, inset.top);
            let total = Size {
                width: tracks[tracks.len() - 1] - inset.left,
                height: rows[rows.len() - 1] - inset.top,
            };
            if place {
                for (i, cell) in plan.cells.iter().enumerate() {
                    let (x, y) = (tracks[cell.column], rows[cell.row]);
                    let size = Size {
                        width: (tracks[cell.column + 1] - x).max(cell.min_width),
                        height: rows[cell.row + 1] - y,
                    };
                    let layout = &mut children[ix(cell.node)].unrounded;
                    // Visible overflow can extend beyond a fixed track. It
                    // contributes to scrolling without moving the next column.
                    overflow = overflow.max(
                        x - border.left + size.width.max(layout.scrollable_overflow_rect.right),
                    );
                    *layout = Layout {
                        order: i as u32,
                        location: Point { x, y },
                        size,
                        padding: cell.padding,
                        border: cell.border,
                        ..*layout
                    };
                }
                for (i, (node, range)) in plan.envelopes.iter().enumerate() {
                    children[ix(*node)].unrounded = Layout {
                        order: (plan.cells.len() + i) as u32,
                        location: Point {
                            x: inset.left,
                            y: rows[range.start],
                        },
                        size: Size {
                            width: total.width,
                            height: rows[range.end] - rows[range.start],
                        },
                        ..Layout::new()
                    };
                }
            }
            total
        });
        result.scrollable_overflow_rect.right = result.scrollable_overflow_rect.right.max(overflow);
        result.baselines.first = baseline;
        result
    }
}
