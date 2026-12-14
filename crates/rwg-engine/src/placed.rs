//! Child elements placed by a control (ADR-0140): ordinary elements -
//! styled, laid out inside, painted, hit, focused, scripted - whose
//! position only their host's behavior knows (a widget in a textarea's
//! text). Each is laid out on its own (`rwg_layout::layout_detached`,
//! shrink-to-fit up to the host's content width); the behavior reads its
//! size and puts it at a point of the host's content box, or hides it.
//! Its boxes then sit in the document's layout like any others.

use super::*;

/// A placed child: its host, where it stands (content-box relative; `None`
/// = hidden) and its own layout, at the origin.
pub(crate) struct Placed {
    pub(crate) host: NodeId,
    pub(crate) pos: Option<Point>,
    pub(crate) layout: Option<rwg_layout::DetachedLayout>,
}

impl DocInner {
    /// Make `child` a placed child of `host`, moving it under `host` first.
    pub(crate) fn adopt_placed(&mut self, host: NodeId, child: NodeId) {
        if self.dom.get(child).is_none() || self.placed.contains_key(&child) {
            return;
        }
        if self.dom.parent(child) != Some(host) {
            self.el_append_child(host, child);
        }
        self.placed.insert(
            child,
            Placed {
                host,
                pos: None,
                layout: None,
            },
        );
    }

    /// End `child`'s placement; with `remove`, drop it from the document.
    pub(crate) fn release_placed(&mut self, child: NodeId, remove: bool) {
        if let Some(p) = self.placed.remove(&child) {
            self.unplace(&p);
        }
        if remove && self.dom.get(child).is_some() {
            self.el_remove_node(child);
        }
    }

    /// `child`'s margin-box size and baseline, laying it out if it hasn't
    /// been since the last layout.
    pub(crate) fn placed_size(
        &mut self,
        child: NodeId,
        measure: &mut dyn TextMeasure,
    ) -> Option<(Size, Option<f32>)> {
        let p = self.placed.get(&child)?;
        if p.layout.is_none() {
            let host = p.host;
            let l = self.lay_out_placed(host, child, measure);
            self.placed.get_mut(&child)?.layout = l;
        }
        let l = self.placed.get(&child)?.layout.as_ref()?;
        Some((l.size, l.baseline))
    }

    /// Put `child` at `pos` of its host's content box (its margin box's
    /// top-left), or hide it (`None`).
    pub(crate) fn place(&mut self, child: NodeId, pos: Option<Point>) {
        let Some(p) = self.placed.get(&child) else {
            return;
        };
        // laid out and absorbed into the document's layout
        let shown = p.layout.is_some() && self.layout.get(child).is_some();
        if p.pos == pos && (shown || pos.is_none()) {
            return;
        }
        let host = p.host;
        let old = self.placed.remove(&child);
        if let Some(old) = &old {
            self.unplace(old);
        }
        let mut entry = old.unwrap_or(Placed {
            host,
            pos: None,
            layout: None,
        });
        entry.pos = pos;
        if let (Some(at), Some(l), Some(cb)) = (
            pos,
            entry.layout.as_ref(),
            self.layout.get(host).map(|b| b.content_box),
        ) {
            self.absorb_placed(child, l, cb, at);
        }
        self.placed.insert(child, entry);
        *self.hit_bounds.get_mut() = None;
    }

    /// After a relayout (which drops every placed box): lay the placed
    /// children out again and put them back; a host whose child changed
    /// size is told (`placed_resized`).
    pub(crate) fn relayout_placed(&mut self, measure: &mut dyn TextMeasure) {
        if self.placed.is_empty() {
            return;
        }
        let ids: Vec<NodeId> = self.placed.keys().copied().collect();
        for child in ids {
            if self.dom.get(child).is_none() {
                self.placed.remove(&child);
                continue;
            }
            let host = self.placed[&child].host;
            let l = self.lay_out_placed(host, child, measure);
            let p = self.placed.get_mut(&child).expect("listed");
            let resized = p.layout.as_ref().map(|o| o.size) != l.as_ref().map(|n| n.size);
            p.layout = l;
            let pos = p.pos;
            if resized {
                self.placed_resized.insert(host);
                if !self.paint_dirty.contains(&host) {
                    self.paint_dirty.push(host);
                }
            }
            if let (Some(at), Some(cb)) = (pos, self.layout.get(host).map(|b| b.content_box)) {
                let l = self.placed.get_mut(&child).and_then(|p| p.layout.take());
                if let Some(l) = &l {
                    self.absorb_placed(child, l, cb, at);
                }
                if let Some(p) = self.placed.get_mut(&child) {
                    p.layout = l;
                }
            }
        }
        *self.hit_bounds.get_mut() = None;
    }

    fn lay_out_placed(
        &self,
        host: NodeId,
        child: NodeId,
        measure: &mut dyn TextMeasure,
    ) -> Option<rwg_layout::DetachedLayout> {
        let fallback = ComputedStyle::initial();
        let styles = &self.styles;
        let style_of = |id: NodeId| styles.get(&id).map(|r| &**r).unwrap_or(&fallback);
        let max_w = self
            .layout
            .get(host)
            .map_or(self.viewport.w, |b| b.content_box.w);
        let natural_size_of = |url: &str| {
            self.natural_image(url)
                .map(|h| Size::new(h.0.width as f32, h.0.height as f32))
        };
        rwg_layout::layout_detached(
            &self.dom,
            child,
            style_of,
            self.viewport,
            max_w,
            measure,
            Some(&natural_size_of),
        )
    }

    /// Copy a placed child's boxes into the document's layout at `at` of
    /// the host's content box `cb`.
    fn absorb_placed(
        &mut self,
        child: NodeId,
        l: &rwg_layout::DetachedLayout,
        cb: Rect,
        at: Point,
    ) {
        let mut t = l.tree.clone();
        let Some(b) = t.get(child).copied() else {
            return;
        };
        t.translate(
            cb.x + at.x + b.margin.left - b.border_box.x,
            cb.y + at.y + b.margin.top - b.border_box.y,
        );
        self.layout.absorb(t);
    }

    /// Take a placed child's boxes out of the document's layout.
    fn unplace(&mut self, p: &Placed) {
        if let Some(l) = &p.layout {
            self.layout.remove_all_of(&l.tree);
        }
        *self.hit_bounds.get_mut() = None;
    }
}
