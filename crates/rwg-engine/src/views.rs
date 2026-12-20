//! Views (ADR-0188): an element shown in a window of its own - a
//! `<dialog>` opened with `showModal({ window: true })` - while it stays in
//! the one document. The element is laid out apart from the page, at the
//! window's size in its own coordinates, painted into its own display list,
//! and hit in it; the host makes the window, renders the list and routes
//! the window's input back here (`set_pointer_view`).

use crate::layout_phase::MeasureAdapter;
use crate::{DocInner, Document, TextMeasure};
use rwg_dom::{NodeId, StateKind};
use rwg_geom::{Rect, Size};
use rwg_gfx::{DisplayList, RecordingCanvas};

/// An element shown in its own window.
pub(crate) struct View {
    pub(crate) root: NodeId,
    /// the window's client size (DIP); laid out to it
    pub(crate) size: Size,
    /// A frameless host surface has a visual frame at its exact client edge.
    pub(crate) surface_frame: bool,
    pub(crate) resized: bool,
    /// the window's title, which names its accessibility tree (ADR-0211)
    #[cfg(feature = "a11y")]
    pub(crate) title: String,
}

/// What the host is asked to do with a view's window.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewRequest {
    /// Make a window for `root`: titled `title`, modal over the page's
    /// window or not. Its size: [`Document::view_content_size`].
    Open {
        root: NodeId,
        title: String,
        modal: bool,
    },
    /// Make a dropdown window for `root`, a `<select>`'s `<rwg-picker>`
    /// (ADR-0222): placed against `anchor`, the `<select>`, at least as
    /// wide; never activated, so the `<select>` keeps the keyboard; its
    /// capture of the pointer ends it (`Document::close_select_picker`).
    /// Its size: [`Document::view_content_size`]. The host acknowledges native
    /// setup/closure by serial, as for Popup (ADR-0291).
    Picker {
        root: NodeId,
        anchor: NodeId,
        serial: u64,
    },
    /// A SplitButton's interactive, focusable popup (ADR-0288).
    /// The host acknowledges setup with Document::popup_opened.
    Popup {
        root: NodeId,
        anchor: NodeId,
        serial: u64,
    },
    /// Close one popup instance, then acknowledge with Document::popup_closed.
    PopupClose { root: NodeId, serial: u64 },
    /// Make a hover tip's window for `root`, a `<rwg-tip>` (ADR-0223),
    /// under the pointer: never activated, transparent to the mouse. The
    /// host closes it with [`Document::close_tip`].
    Tip { root: NodeId },
    /// Close `root`'s window.
    Close { root: NodeId },
}

impl DocInner {
    /// `n` is the root of a view (shown in its own window).
    pub(crate) fn is_view_root(&self, n: NodeId) -> bool {
        !self.views.is_empty() && self.views.iter().any(|v| v.root == n)
    }

    /// The view `n` is in, if any.
    pub(crate) fn view_of(&self, n: NodeId) -> Option<NodeId> {
        if self.views.is_empty() {
            return None;
        }
        std::iter::once(n)
            .chain(self.dom.ancestors(n))
            .find(|&a| self.is_view_root(a))
    }

    /// Show `root` in a window of its own: the host is asked for one.
    pub(crate) fn open_view(&mut self, root: NodeId, title: String, modal: bool) {
        if self.is_view_root(root) {
            return;
        }
        self.views.push(View {
            root,
            surface_frame: false,
            resized: false,
            size: Size::new(400.0, 300.0),
            #[cfg(feature = "a11y")]
            title: title.clone(),
        });
        self.el_set_state(root, StateKind::Window, true);
        self.view_requests
            .push(ViewRequest::Open { root, title, modal });
        self.needs_layout = true;
        self.needs_paint = true;
    }

    /// Take `root` out of its window, if it has one.
    pub(crate) fn close_view(&mut self, root: NodeId) {
        let Some(at) = self.views.iter().position(|v| v.root == root) else {
            return;
        };
        self.views.remove(at);
        self.el_set_state(root, StateKind::Window, false);
        self.view_requests.push(ViewRequest::Close { root });
        self.needs_layout = true;
        self.needs_paint = true;
    }

    /// Every view's display list.
    pub(crate) fn paint_views(&self) -> Vec<(NodeId, DisplayList)> {
        self.views
            .iter()
            .map(|v| (v.root, self.paint_view(v.root, v.size)))
            .collect()
    }

    /// The display list of the view at `root`: its subtree on its root's
    /// background.
    fn paint_view(&self, root: NodeId, size: Size) -> DisplayList {
        let mut canvas = RecordingCanvas::new(size);
        let bg = self
            .styles
            .get(&root)
            .map(|s| s.background_color)
            .filter(|c| c.a > 0)
            .unwrap_or(rwg_value::Color::WHITE);
        rwg_gfx::Canvas::fill_rect(&mut canvas, Rect::new(0.0, 0.0, size.w, size.h), bg);
        let fallback = rwg_css::ComputedStyle::initial();
        let styles = &self.styles;
        let scroll = &self.scroll;
        let overlay = self.behavior_overlay();
        let image_of = |url: &str| self.resolve_image(url);
        // a view in it (a dialog's `<select>`'s dropdown) is its own window's
        let nested: Vec<NodeId> = self
            .views
            .iter()
            .map(|v| v.root)
            .filter(|&v| v != root && self.dom.ancestors(v).any(|a| a == root))
            .collect();
        rwg_paint::paint_subtree_skipping_with_hooks(
            &mut canvas,
            &self.dom,
            &self.layout,
            root,
            |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback),
            |id| scroll.get(&id).copied().unwrap_or(rwg_geom::Point::ZERO),
            self.thumb_hooks(rwg_paint::PaintHooks::new(Some(&overlay))),
            Some(&image_of),
            &nested,
        );
        canvas.finish()
    }
}

impl Document {
    /// Whether this host shows views in windows of their own (ADR-0188);
    /// without it, `showModal({ window: true })` opens the dialog in the
    /// page. A host that makes the windows says so once.
    pub fn set_window_views(&mut self, on: bool) {
        self.inner.borrow_mut().window_views = on;
    }

    /// Enable native HTML dialog windows independently of picker and tip views.
    /// Hosts using [`Self::set_window_views`] already receive these requests.
    pub fn set_dialog_views(&mut self, on: bool) {
        self.inner.borrow_mut().dialog_views = on;
    }

    /// Opt in to SplitButton windows alone. Hosts that already enable
    /// [`Self::set_window_views`] receive these requests automatically.
    /// This leaves the select and dialog presentation policies unchanged.
    pub fn set_split_popup_views(&mut self, on: bool) {
        self.inner.borrow_mut().split_popup_views = on;
    }

    /// The windows to open or close since the last call.
    pub fn take_view_requests(&mut self) -> Vec<ViewRequest> {
        std::mem::take(&mut self.inner.borrow_mut().view_requests)
    }

    /// The elements shown in windows of their own now.
    pub fn views(&self) -> Vec<NodeId> {
        self.inner.borrow().views.iter().map(|v| v.root).collect()
    }

    /// The client size (DIP) the view at `root` asks for, `limits` its
    /// most: its content's width (`fit-content`) and its height at that
    /// width.
    pub fn view_content_size(
        &mut self,
        measure: &mut dyn TextMeasure,
        root: NodeId,
        limits: Size,
    ) -> Size {
        self.pump(measure);
        // A queued worker/timer may close and remove this root while pumping
        // the frame that precedes native creation (ADR-0308).
        if self.inner.borrow().dom.get(root).is_none() {
            return Size::new(0.0, 0.0);
        }
        let width = {
            let d = self.inner.borrow();
            let fallback = rwg_css::ComputedStyle::initial();
            let styles = &d.styles;
            let style_of = |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback);
            let natural = |url: &str| {
                d.natural_image(url)
                    .map(|h| Size::new(h.0.width as f32, h.0.height as f32))
            };
            rwg_layout::content_widths_of(
                &d.dom,
                root,
                limits,
                style_of,
                MeasureAdapter(measure, &d.label_widths),
                Some(&natural),
            )
            .map_or(limits.w, |(min, max, _)| max.min(limits.w).max(min))
        };
        self.set_view_size(root, Size::new(width, limits.h));
        self.pump(measure);
        let d = self.inner.borrow();
        if d.dom.get(root).is_none() {
            return Size::new(0.0, 0.0);
        }
        let height = d.layout.get(root).map_or(limits.h, |b| b.border_box.h);
        Size::new(width.min(limits.w), height.min(limits.h).max(1.0))
    }

    /// The window of the view at `root` is `size` (DIP) now: it lays out
    /// to it.
    pub fn set_view_size(&mut self, root: NodeId, size: Size) {
        let mut d = self.inner.borrow_mut();
        if let Some(v) = d.views.iter_mut().find(|v| v.root == root)
            && (v.size != size || v.surface_frame)
        {
            v.size = size;
            v.surface_frame = false;
            v.resized = true;
            d.dirty_flag.set(true);
        }
    }

    /// Final client size of a frameless popup, after intrinsic measurement.
    /// Its CSS frame reaches the surface edge without discarding text-fitting
    /// slack or reflowing descendants. A tip frames its content element too.
    /// Use [`Self::set_view_size`] for ordinary sizing and measurement.
    pub fn set_view_surface_size(&mut self, root: NodeId, size: Size) {
        if !size.w.is_finite() || !size.h.is_finite() || size.w <= 0.0 || size.h <= 0.0 {
            return;
        }
        let mut d = self.inner.borrow_mut();
        if let Some(v) = d.views.iter_mut().find(|v| v.root == root)
            && (v.size != size || !v.surface_frame)
        {
            v.size = size;
            v.surface_frame = true;
            v.resized = true;
            d.dirty_flag.set(true);
        }
    }

    /// The view `n` is shown in: the root of the view it's in, if any.
    pub fn view_of(&self, n: NodeId) -> Option<NodeId> {
        self.inner.borrow().view_of(n)
    }

    /// Which window the pointer events come from now: a view's root, or
    /// `None` for the page's ([`Self::set_pointer_view`]).
    pub fn pointer_view(&self) -> Option<NodeId> {
        self.inner.borrow().pointer_view
    }

    /// The pointer events that follow come from the window of the view at
    /// `root` (its client coordinates, DIP), or from the page's (`None`).
    pub fn set_pointer_view(&mut self, root: Option<NodeId>) {
        self.inner.borrow_mut().pointer_view = root;
    }

    /// The display list of the view at `root`, as of the last pump.
    pub fn view_display_list(&self, root: NodeId) -> Option<&DisplayList> {
        self.view_lists
            .iter()
            .find(|(r, _)| *r == root)
            .map(|(_, l)| l)
    }

    /// The user asked to close the window of the view at `root` (its close
    /// button, Alt+F4): like Esc in it - its `role=cancel` button pressed,
    /// or without one `cancel`, then closed unless cancelled (ADR-0189).
    pub fn view_close_requested(&mut self, root: NodeId) {
        self.dialog_escape(root);
    }
}
