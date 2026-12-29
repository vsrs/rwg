//! DOM geometry uses the last completed layout. Only hit testing needs
//! viewport translations. Offsets stay in the unscrolled coordinate space.
use super::*;
use rwg_css::properties::{Display, Position};

impl DocInner {
    pub(super) fn script_scroller(&self, node: u64) -> NodeId {
        let n = u64_to_node(node);
        if node == 0
            || self
                .dom
                .get(n)
                .and_then(|n| n.as_element())
                .is_some_and(|e| e.name == ident::HTML)
                && self.html_element() == Some(n)
        {
            self.root
        } else {
            n
        }
    }

    pub(super) fn related_element(&self, n: NodeId, name: &str) -> Option<NodeId> {
        self.dom.get(n)?;
        match name {
            "last" => self
                .dom
                .children_rev(n)
                .find(|&c| self.dom.node(c).is_element()),
            "previous" => self.dom.prev_element_sibling(n),
            "next" => {
                std::iter::successors(self.dom.next_sibling(n), |&c| self.dom.next_sibling(c))
                    .find(|&c| self.dom.node(c).is_element())
            }
            "offsetParent" => self.offset_parent(n),
            _ => None,
        }
    }

    fn offset_parent(&self, n: NodeId) -> Option<NodeId> {
        self.layout.get(n)?;
        let position = self.styles.get(&n)?.position;
        let body = self.body();
        if n == body || Some(n) == self.html_element() {
            return None;
        }
        self.dom.ancestors(n).find(|&a| {
            let Some(style) = self.styles.get(&a) else {
                return false;
            };
            if self.layout.get(a).is_none() {
                return false;
            }
            if style.contains_fixed() {
                return true;
            }
            if position == Position::Fixed {
                return false;
            }
            a == body
                || style.position != Position::Static
                || (position == Position::Static
                    && self
                        .dom
                        .node(a)
                        .as_element()
                        .is_some_and(|el| matches!(&*el.name, "td" | "th" | "table")))
        })
    }

    pub(super) fn dom_metric(&self, node: u64, name: &str) -> f64 {
        if node == 0 {
            return match name {
                "innerWidth" => self.viewport.w as f64,
                "innerHeight" => self.viewport.h as f64,
                _ => 0.,
            };
        }
        let n = u64_to_node(node);
        let Some(el) = self.dom.get(n).and_then(|n| n.as_element()) else {
            return 0.;
        };
        match name {
            "children" => return self.dom.child_elements(n).count() as f64,
            "connected" => return f64::from(crate::popup::connected(&self.dom, n)),
            "tabIndex" => {
                return el
                    .attr(ident::TABINDEX)
                    .and_then(|s| s.trim().parse::<i32>().ok())
                    .unwrap_or_else(|| {
                        if events::input::native_tab_stop(&self.dom, n) {
                            0
                        } else {
                            -1
                        }
                    }) as f64;
            }
            "naturalWidth" | "naturalHeight" | "complete" => {
                if el.name != ident::IMG {
                    return 0.;
                }
                let state = self
                    .source_url(n)
                    .map_or(Some((0, 0)), |url| host::image_size(&url));
                return match name {
                    "complete" => f64::from(state.is_some()),
                    "naturalWidth" => state.unwrap_or_default().0 as f64,
                    _ => state.unwrap_or_default().1 as f64,
                };
            }
            _ => {}
        }
        if el.name == ident::HTML && self.html_element() == Some(n) {
            let w = (self.viewport.w - self.page_sb).max(0.);
            let h = (self.viewport.h - self.page_sb_h).max(0.);
            return match name {
                "clientWidth" => w,
                "clientHeight" => h,
                "scrollWidth" => w + self.scroll_range(self.root).x,
                "scrollHeight" => h + self.scroll_range(self.root).y,
                _ => 0.,
            } as f64;
        }
        let Some(b) = self.layout.get(n) else {
            return 0.;
        };
        if matches!(name, "offsetLeft" | "offsetTop") {
            if n == self.body() {
                return 0.;
            }
            let parent = self
                .offset_parent(n)
                .and_then(|a| self.layout.get(a))
                .map(|p| p.border_box.deflate(p.border))
                .unwrap_or_default();
            return if name == "offsetLeft" {
                b.border_box.x - parent.x
            } else {
                b.border_box.y - parent.y
            } as f64;
        }
        if self
            .styles
            .get(&n)
            .is_some_and(|s| s.display == Display::Inline)
            && !matches!(
                &*el.name,
                "img" | "input" | "textarea" | "select" | "button" | "canvas"
            )
        {
            return 0.;
        }
        // Padding is part of both dimensions. Use the same overflow as
        // clamping so the difference also works for RTL and overlay bars.
        let port = b.border_box.deflate(b.border).deflate(b.scrollbar);
        match name {
            "clientWidth" => port.w as f64,
            "clientHeight" => port.h as f64,
            "clientLeft" => (b.border.left + b.scrollbar.left) as f64,
            "clientTop" => (b.border.top + b.scrollbar.top) as f64,
            "scrollWidth" => (port.w + self.scroll_range(n).x) as f64,
            "scrollHeight" => (port.h + self.scroll_range(n).y) as f64,
            _ => 0.,
        }
    }
}
