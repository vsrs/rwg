//! `position: sticky` (ADR-0174): a box laid out where it falls (as
//! `relative`, its insets not applied), then moved while its nearest
//! scroller scrolls, so that it keeps the inset distance from that
//! scroller's edge - never leaving its containing block (its parent's
//! content box, extended over its scroll range when that parent is the
//! scroller itself).
//!
//! The offsets live on the [`LayoutTree`](rwg_layout::LayoutTree)
//! (`sticky_offset`): paint and hit-testing move the box by them, as they
//! do by a `transform` (`rwg_paint::box_matrix`). The list of sticky boxes
//! is rebuilt after each layout; the offsets before each paint, from the
//! scroll state.

use super::*;
use rwg_css::properties::Position;
use rwg_css::values::LengthValue;

impl DocInner {
    /// Rebuild the list of laid-out sticky boxes, after a layout.
    pub(crate) fn collect_sticky(&mut self) {
        self.sticky_nodes.clear();
        for (&n, cs) in &self.styles {
            if cs.position == Position::Sticky && self.layout.get(n).is_some() {
                self.sticky_nodes.push(n);
            }
        }
    }

    /// Recompute every sticky box's offset from the scroll state. `true`
    /// when one stuck to the page moved: the page-scroll patch (ADR-0065)
    /// moves the whole page alike and can't follow it.
    pub(crate) fn update_sticky(&mut self) -> bool {
        if self.sticky_nodes.is_empty() {
            return false;
        }
        let mut page_moved = false;
        let nodes = std::mem::take(&mut self.sticky_nodes);
        for &n in &nodes {
            let (d, on_page) = self.sticky_shift(n);
            if self.layout.set_sticky_offset(n, d) {
                *self.hit_bounds.get_mut() = None;
                page_moved |= on_page;
            }
        }
        self.sticky_nodes = nodes;
        page_moved
    }

    /// How far `n` moves now, and whether it sticks to the page.
    fn sticky_shift(&self, n: NodeId) -> (Point, bool) {
        let (Some(cs), Some(b)) = (self.styles.get(&n), self.layout.get(n)) else {
            return (Point::ZERO, false);
        };
        let e = b.border_box;
        // the nearest scroller: its scroll offset and scrollport, in the
        // coordinates `e` minus that offset is in
        let scroller = self.dom.ancestors(n).find(|a| {
            self.styles
                .get(a)
                .is_some_and(|s| s.overflow_x.is_scroll_frame() || s.overflow_y.is_scroll_frame())
                && self.layout.get(*a).is_some()
        });
        let (s, port, on_page) = match scroller {
            Some(a) => {
                let sb = self.layout.get(a).expect("checked");
                let port = sb.border_box.deflate(sb.border).deflate(sb.scrollbar);
                (self.scroll_at(a), port, false)
            }
            None => {
                let top = self.pinned.map_or(0.0, |(_, h)| h);
                let w = self.viewport.w - self.layout.page_gutter;
                let port = Rect::new(0.0, top, w, self.viewport.h - top);
                (self.scroll_at(self.root), port, true)
            }
        };
        let cb = self.dom.parent(n).and_then(|p| {
            let mut c = self.layout.get(p)?.content_box;
            // A direct child's containing block travels over the parent's
            // full scrollable content, not just its visible viewport.
            // Preserve ordinary section ends; scroll_bounds also accounts
            // for a right-to-left scroller's negative horizontal range.
            if Some(p) == scroller {
                let (lo, hi) = self.scroll_bounds(p);
                c.x += lo.x;
                c.y += lo.y;
                c.w += hi.x - lo.x;
                c.h += hi.y - lo.y;
            }
            Some(c)
        });
        let px = |l: LengthValue, basis: f32| match l {
            LengthValue::Dip(v) => Some(v),
            LengthValue::Percent(p) => Some(p / 100.0 * basis),
            LengthValue::Calc { px, centipercent } => {
                Some(px + centipercent as f32 / 10_000.0 * basis)
            }
            _ => None,
        };
        // where it is now, scrolled
        let (top, bottom) = (e.y - s.y, e.bottom() - s.y);
        let (left, right) = (e.x - s.x, e.right() - s.x);
        let mut d = Point::ZERO;
        if let Some(t) = px(cs.inset.top, port.h) {
            d.y = (port.y + t - top).max(0.0);
            if let Some(c) = cb {
                d.y = d.y.min((c.bottom() - e.bottom()).max(0.0));
            }
        } else if let Some(bo) = px(cs.inset.bottom, port.h) {
            d.y = (port.bottom() - bo - bottom).min(0.0);
            if let Some(c) = cb {
                d.y = d.y.max((c.y - e.y).min(0.0));
            }
        }
        if let Some(l) = px(cs.inset.left, port.w) {
            d.x = (port.x + l - left).max(0.0);
            if let Some(c) = cb {
                d.x = d.x.min((c.right() - e.right()).max(0.0));
            }
        } else if let Some(r) = px(cs.inset.right, port.w) {
            d.x = (port.right() - r - right).min(0.0);
            if let Some(c) = cb {
                d.x = d.x.max((c.x - e.x).min(0.0));
            }
        }
        (d, on_page)
    }
}
