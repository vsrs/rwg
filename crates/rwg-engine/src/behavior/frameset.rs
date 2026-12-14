//! The `frameset` behavior (ADR-0184): drags a `<splitter>` between two
//! panes of a `<frameset>`, with the mouse or the arrow keys, and writes
//! the new sizes back to `cols` / `rows`, which layout reads
//! (`rwg_layout::frameset`). A pane keeps its unit: a `px` track stays
//! px, a `%` track stays a percentage, a `*` track takes what the other
//! leaves; two `*` neighbours trade weight. Each pane's `min-` / `max-`
//! size along the axis holds.

use crate::NamedKey;
use crate::behavior::{Behavior, BehaviorCtx};
use crate::events::{Event, EventKind, EventType};
use rwg_css::values::LengthValue;
use rwg_dom::NodeId;
use rwg_layout::frameset::{self as fs, Track};
use rwg_value::names::ident;

/// A splitter step for the arrow keys, and with Shift.
const KEY_STEP: f32 = 10.0;
const KEY_STEP_BIG: f32 = 50.0;

#[derive(Default)]
pub(crate) struct Frameset {
    drag: Option<Drag>,
}

/// A splitter drag in progress: where it started along the axis, and the
/// two panes' sizes then.
struct Drag {
    splitter: NodeId,
    start: f32,
    sizes: (f32, f32),
}

impl Frameset {
    /// The panes on each side of `splitter`, a child of `frameset`.
    fn neighbours(ctx: &BehaviorCtx<'_>, splitter: NodeId) -> Option<(NodeId, NodeId)> {
        let dom = ctx.dom();
        let pane = |n: &NodeId| dom.node(*n).is_element() && !fs::is_splitter(dom, *n);
        let parent = dom.parent(splitter)?;
        let kids: Vec<NodeId> = dom.children(parent).collect();
        let at = kids.iter().position(|&k| k == splitter)?;
        let prev = kids[..at].iter().rev().find(|n| pane(n))?;
        let next = kids[at + 1..].iter().find(|n| pane(n))?;
        Some((*prev, *next))
    }

    /// `node`'s splitter `target` (a direct child), if it is one.
    fn splitter_of(ctx: &BehaviorCtx<'_>, node: NodeId, target: NodeId) -> Option<NodeId> {
        let dom = ctx.dom();
        (fs::is_splitter(dom, target) && dom.parent(target) == Some(node)).then_some(target)
    }

    /// The two panes' sizes along the axis, now.
    fn sizes(
        ctx: &BehaviorCtx<'_>,
        (prev, next): (NodeId, NodeId),
        cols: bool,
    ) -> Option<(f32, f32)> {
        let len = |n| ctx.layout_rect(n).map(|r| if cols { r.w } else { r.h });
        Some((len(prev)?, len(next)?))
    }

    /// Move the boundary between `splitter`'s panes so the first is
    /// `from.0 + delta` (within both panes' limits), and write the tracks.
    /// `false` when nothing moved.
    fn resize(
        &self,
        node: NodeId,
        splitter: NodeId,
        from: (f32, f32),
        delta: f32,
        ctx: &mut BehaviorCtx<'_>,
    ) -> bool {
        let Some((attr, cols)) =
            fs::frameset_tracks(ctx.dom(), node).map(|(a, c)| (a.to_string(), c))
        else {
            return false;
        };
        let Some((prev, next)) = Self::neighbours(ctx, splitter) else {
            return false;
        };
        let axis = ctx
            .content_box(node)
            .map_or(0.0, |r| if cols { r.w } else { r.h });
        let limits = |n: NodeId| {
            let px = |l: LengthValue| match l {
                LengthValue::Dip(v) => Some(v),
                LengthValue::Percent(p) => Some(p / 100.0 * axis),
                LengthValue::Calc { px, centipercent } => {
                    Some(px + centipercent as f32 / 10_000.0 * axis)
                }
                _ => None,
            };
            ctx.style(n).map_or((0.0, f32::INFINITY), |s| {
                let (min, max) = if cols {
                    (s.min_width, s.max_width)
                } else {
                    (s.min_height, s.max_height)
                };
                (
                    px(min).unwrap_or(0.0).max(0.0),
                    px(max).unwrap_or(f32::INFINITY),
                )
            })
        };
        let ((pmin, pmax), (nmin, nmax)) = (limits(prev), limits(next));
        let total = from.0 + from.1;
        let lo = pmin.max(total - nmax).max(0.0);
        let hi = pmax.min(total - nmin).min(total);
        let a = if lo <= hi {
            (from.0 + delta).clamp(lo, hi)
        } else {
            from.0
        };
        let b = total - a;

        let dom = ctx.dom();
        let panes: Vec<NodeId> = fs::panes(dom, node).collect();
        let (Some(i), Some(j)) = (
            panes.iter().position(|&p| p == prev),
            panes.iter().position(|&p| p == next),
        ) else {
            return false;
        };
        let mut tracks = fs::parse_tracks(&attr);
        tracks.resize(panes.len().max(tracks.len()), Track::Flex(1.0));
        let to_unit = |t: Track, size: f32| match t {
            Track::Px(_) => Track::Px(size),
            Track::Percent(_) if axis > 0.0 => Track::Percent(size / axis * 100.0),
            other => other,
        };
        match (tracks[i], tracks[j]) {
            // two shares: the weight follows the sizes
            (Track::Flex(wi), Track::Flex(wj)) if total > 0.0 => {
                let w = wi + wj;
                tracks[i] = Track::Flex(w * a / total);
                tracks[j] = Track::Flex(w * b / total);
            }
            // a share takes what the other leaves
            (ti, tj) => {
                tracks[i] = to_unit(ti, a);
                tracks[j] = to_unit(tj, b);
            }
        }
        let text = fs::format_tracks(&tracks);
        if text == attr {
            return false;
        }
        ctx.set_attribute(node, if cols { ident::COLS } else { ident::ROWS }, &text);
        ctx.request_relayout();
        true
    }

    /// Tell listeners the sizes changed (once per drag or key press).
    fn changed(node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.post(move |doc| {
            doc.dispatch_event(Event::new(EventKind::Change, node));
        });
    }
}

impl Behavior for Frameset {
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::KeyDown
                    | EventKind::LostPointerCapture
            )
        )
    }

    fn attribute_changed(
        &mut self,
        _node: NodeId,
        name: &str,
        _old: Option<&str>,
        _new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        // the panes' sizes come from these (`rwg_layout::frameset`)
        if name == ident::COLS || name == ident::ROWS {
            ctx.request_relayout();
        }
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let cols = fs::frameset_tracks(ctx.dom(), node).is_none_or(|(_, c)| c);
        let along = |p: rwg_geom::Point| if cols { p.x } else { p.y };
        match event.kind() {
            Some(EventKind::MouseDown) => {
                let Some(m) = event.mouse() else { return };
                if m.button != crate::events::MouseButton::Left {
                    return;
                }
                let Some(s) = Self::splitter_of(ctx, node, event.target) else {
                    return;
                };
                let Some(sizes) = Self::neighbours(ctx, s).and_then(|p| Self::sizes(ctx, p, cols))
                else {
                    return;
                };
                self.drag = Some(Drag {
                    splitter: s,
                    start: along(m.pos),
                    sizes,
                });
                // no text selection, and focus stays where it is: a drag
                // beside an editor keeps its caret (Tab reaches the splitter
                // for the keys); the moves past the splitter are ours
                event.prevent_default();
                ctx.post(move |doc| {
                    doc.set_pointer_capture(s);
                });
            }
            Some(EventKind::MouseMove) => {
                let Some(d) = &self.drag else { return };
                let Some(m) = event.mouse() else { return };
                if m.buttons & crate::events::buttons::LEFT == 0 {
                    self.drag = None;
                    return;
                }
                let (s, from, delta) = (d.splitter, d.sizes, along(m.pos) - d.start);
                self.resize(node, s, from, delta, ctx);
            }
            Some(EventKind::MouseUp | EventKind::LostPointerCapture) => {
                let Some(d) = self.drag.take() else { return };
                let s = d.splitter;
                ctx.post(move |doc| {
                    doc.release_pointer_capture(s);
                });
                Self::changed(node, ctx);
            }
            Some(EventKind::KeyDown) => {
                let Some(k) = event.key() else { return };
                let Some(s) = Self::splitter_of(ctx, node, event.target) else {
                    return;
                };
                let step = if k.mods.shift { KEY_STEP_BIG } else { KEY_STEP };
                let delta = match (k.key.named(), cols) {
                    (Some(NamedKey::ArrowLeft), true) | (Some(NamedKey::ArrowUp), false) => -step,
                    (Some(NamedKey::ArrowRight), true) | (Some(NamedKey::ArrowDown), false) => step,
                    _ => return,
                };
                event.prevent_default();
                let Some(from) = Self::neighbours(ctx, s).and_then(|p| Self::sizes(ctx, p, cols))
                else {
                    return;
                };
                if self.resize(node, s, from, delta, ctx) {
                    Self::changed(node, ctx);
                }
            }
            _ => {}
        }
    }
}
