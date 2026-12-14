//! A hover tip as a view (ADR-0223). When the host shows views in windows
//! of their own (ADR-0188), it shows a tip ([`Tooltip`]) by asking the
//! document for one: a `<rwg-tip>` element, the last child of `<body>`,
//! holding the tip's root - a rich tip's markup (ADR-0169), or
//! the text in a `<popup role=tooltip class=rwg-text>`. The element is a
//! view the host shows in a window under the pointer
//! ([`ViewRequest::Tip`]); the page's CSS styles it
//! as any element (`popup[role=tooltip]`). Closing it removes the element.
//! It's added and removed as the host's, not the page's: no mutation
//! record, no event.

use crate::views::{View, ViewRequest};
use crate::{DocInner, Document, Tooltip};
use rwg_dom::NodeId;
use rwg_geom::Size;
use rwg_value::names::ident;

impl DocInner {
    /// Close the open tip, if any: its window, then its element.
    pub(crate) fn close_tip_view(&mut self) {
        let Some(root) = self.tip.take() else { return };
        if let Some(at) = self.views.iter().position(|v| v.root == root) {
            self.views.remove(at);
        }
        if self.pointer_view == Some(root) {
            self.pointer_view = None;
        }
        self.view_requests.push(ViewRequest::Close { root });
        let mut doomed = self.dom.descendants(root);
        doomed.push(root);
        self.reap_nodes(&doomed);
        self.dom.remove(root);
        self.needs_layout = true;
        self.needs_paint = true;
        self.dirty_flag.set(true);
    }
}

impl Document {
    /// Show `tip` as a view (ADR-0223): a `<rwg-tip>` element with the
    /// tip's root in it, and a request for its window
    /// ([`ViewRequest::Tip`]). A tip open already
    /// closes first. The element.
    pub fn open_tip(&mut self, tip: &Tooltip) -> NodeId {
        let mut d = self.inner.borrow_mut();
        d.close_tip_view();
        let body = d.body();
        let root = d.dom.create_element(ident::RWG_TIP);
        match &tip.html {
            Some(markup) => {
                let frag = rwg_dom::html::parse_fragment(&mut d.dom, markup, None);
                let kids: Vec<NodeId> = d.dom.children(frag).collect();
                for k in kids {
                    d.dom.append_child(root, k);
                }
                d.dom.remove(frag);
            }
            None => {
                let popup = d.dom.create_element(ident::POPUP);
                d.dom.set_attribute(popup, ident::ROLE, ident::TOOLTIP);
                d.dom.set_attribute(popup, ident::CLASS, ident::RWG_TEXT);
                let text = d.dom.create_text(tip.text.clone());
                d.dom.append_child(popup, text);
                d.dom.append_child(root, popup);
            }
        }
        d.dom.append_child(body, root);
        d.dom.mark_restyle_subtree(root);
        d.views.push(View {
            root,
            surface_frame: false,
            resized: false,
            size: Size::new(400.0, 100.0),
            #[cfg(feature = "a11y")]
            title: String::new(),
        });
        d.view_requests.push(ViewRequest::Tip { root });
        d.tip = Some(root);
        d.needs_layout = true;
        d.needs_paint = true;
        d.dirty_flag.set(true);
        root
    }

    /// Close the tip at `root` (ADR-0223), if it's the one open: another
    /// window's tip may have taken its place.
    pub fn close_tip(&mut self, root: NodeId) {
        let mut d = self.inner.borrow_mut();
        if d.tip == Some(root) {
            d.close_tip_view();
        }
    }

    /// The open tip's `<rwg-tip>`, if any (ADR-0223).
    pub fn tip_view(&self) -> Option<NodeId> {
        self.inner.borrow().tip
    }

    /// The size a tip's window takes (ADR-0223): the `<rwg-tip>` `root`
    /// laid out at most [`TIP_MAX_WIDTH`] wide, then grown until the tip's
    /// box fits - a box comes back rounded to whole px and can be a hair
    /// smaller than its text, which fed back as the view's size would wrap
    /// it. Leaves the view laid out at that size. For every host
    /// (`rwg-win`, `rwg-mac`).
    pub fn fit_tip(&mut self, measure: &mut dyn rwg_layout::TextMeasure, root: NodeId) -> Size {
        let fit = |w: f32, h: f32| {
            Size::new(
                w.ceil().max(1.0) + TIP_FIT_SLACK,
                h.ceil().max(1.0) + TIP_FIT_SLACK,
            )
        };
        let content = self.view_content_size(measure, root, Size::new(TIP_MAX_WIDTH, 2000.0));
        let mut size = fit(content.w, content.h);
        let tip = self
            .dom()
            .children(root)
            .find(|&c| self.dom().node(c).is_element())
            .unwrap_or(root);
        for _ in 0..3 {
            self.set_view_size(root, size);
            self.pump(measure);
            let Some(b) = self.box_of(tip) else { break };
            if b.right() <= size.w && b.bottom() <= size.h {
                break;
            }
            let grown = fit(b.right(), b.bottom());
            size = Size::new(size.w.max(grown.w), size.h.max(grown.h));
        }
        size
    }
}

/// Widest a tip's window gets, engine px: the UA's `max-width` for the
/// tip, and a little room.
pub const TIP_MAX_WIDTH: f32 = 402.0;
/// Extra px on a tip's measured size ([`Document::fit_tip`]).
pub const TIP_FIT_SLACK: f32 = 1.0;
