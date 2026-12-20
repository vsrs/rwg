//! Authored SplitButton panels share their document, keyboard and XIC.
//! One pointer grab on the outer panel covers the entire popup chain.
use crate::{Surface, Text, clipboard::Selection, input, surface::Connection};
use rwg_dom::NodeId;
use rwg_engine::{Document, ViewRequest, popup_placement};
use rwg_geom::{Point, Rect, Size};
use x11_dl::xlib as x;

struct Panel {
    root: NodeId,
    serial: u64,
    area: Rect,
    page_offset: (i32, i32),
    surface: Surface,
    #[cfg(feature = "a11y")]
    access: crate::a11y::Accessibility,
}

#[derive(Default)]
pub(crate) struct Menus(Vec<Panel>);

fn work_area(c: &Connection, anchor: Rect) -> Rect {
    let center = anchor.center();
    let (x, y, w, h) = c.monitor(Some((center.x as i32, center.y as i32)));
    let monitor = Rect::new(x as _, y as _, w as _, h as _);
    // EWMH work areas cover the virtual desktop. Also constrain placement
    // to the monitor containing the button. Bare X servers have neither hint.
    let read = |atom| c.read32(c.root(), c.atom(atom), x::XA_CARDINAL);
    let desk = read(c"_NET_CURRENT_DESKTOP").first().copied().unwrap_or(0);
    let areas = read(c"_NET_WORKAREA");
    let Some(&[left, top, width, height]) = areas.as_chunks::<4>().0.get(desk as usize) else {
        return monitor;
    };
    monitor
        .intersection(Rect::new(
            left as i32 as f32,
            top as i32 as f32,
            width as _,
            height as _,
        ))
        .unwrap_or(monitor)
}

impl Menus {
    pub fn cursor(&self, icon: rwg_engine::CursorIcon) {
        for panel in &self.0 {
            panel.surface.conn.cursor(panel.surface.window, icon);
        }
    }

    // The XIC belongs to the page, while a field's caret is view-local.
    pub fn input_offset(&self, doc: &Document, field: NodeId) -> (i32, i32) {
        if !self.0.is_empty()
            && let Some(view) = doc.view_of(field)
            && let Some(p) = self.0.iter().find(|p| p.root == view)
        {
            return p.page_offset;
        }
        (0, 0)
    }

    pub fn parent<'a>(&'a self, page: &'a Surface, root: Option<NodeId>) -> Option<&'a Surface> {
        match root {
            None => Some(page),
            Some(id) => self.0.iter().find(|p| p.root == id).map(|p| &p.surface),
        }
    }

    pub fn restore_grab(&self, doc: &mut Document) {
        if let Some(first) = self.0.first()
            && !first.surface.grab_popup()
        {
            doc.close_popups();
        }
    }

    pub fn sync(
        &mut self,
        page: &Surface,
        doc: &mut Document,
        text: &mut Text,
        scale: f32,
    ) -> bool {
        let requests = doc.take_view_requests();
        if requests.is_empty() {
            return false;
        }
        for request in requests {
            match request {
                ViewRequest::Popup {
                    root,
                    anchor,
                    serial,
                } if doc.is_popup_instance(root, serial) => {
                    let result = self.open(page, doc, text, scale, (root, anchor, serial));
                    match result {
                        Ok(Some(panel)) => {
                            if doc.popup_opened(root, serial) {
                                self.0.push(panel);
                            }
                        }
                        failure => {
                            if let Err(error) = failure {
                                eprintln!("X11 popup: {error}");
                            }
                            doc.popup_failed(root, serial);
                        }
                    }
                }
                ViewRequest::PopupClose { root, serial } => {
                    self.0.retain(|p| (p.root, p.serial) != (root, serial));
                    doc.popup_closed(root, serial);
                }
                // X11 only opts into SplitButton views.
                _ => {}
            }
        }
        // Measurement pumps the document. Replay the latest lists and poll
        // once more for requests posted by lifecycle callbacks.
        true
    }

    fn open(
        &self,
        page: &Surface,
        doc: &mut Document,
        text: &mut Text,
        scale: f32,
        (root, anchor, serial): (NodeId, NodeId, u64),
    ) -> Result<Option<Panel>, String> {
        let Some(parent) = self.parent(page, doc.view_of(anchor)) else {
            return Ok(None);
        };
        let Some(rect) = doc.viewport_rect_of(anchor) else {
            return Ok(None);
        };
        let c = &page.conn;
        let page_origin = c.origin(page.window);
        let (left, top) = if parent.window == page.window {
            page_origin
        } else {
            c.origin(parent.window)
        };
        let at = Rect::new(
            left as f32 + rect.x * scale,
            top as f32 + rect.y * scale,
            rect.w * scale,
            rect.h * scale,
        );
        let work = work_area(c, at);
        let rtl = doc
            .computed_style(anchor)
            .is_some_and(|s| s.direction.is_rtl());
        let size = doc.view_content_size(text, root, Size::new(work.w / scale, work.h / scale));
        if !doc.is_popup_instance(root, serial) || size.w <= 0. || size.h <= 0. {
            return Ok(None);
        }
        let desired = Size::new((size.w * scale).ceil(), (size.h * scale).ceil());
        let placed = popup_placement(at, desired, work, rtl);
        let (w, h) = (placed.w.round() as i32, placed.h.round() as i32);
        let (x, y) = (placed.x.round() as i32, placed.y.round() as i32);
        doc.set_view_surface_size(root, Size::new(w as f32 / scale, h as f32 / scale));
        doc.pump(text);
        if !doc.is_popup_instance(root, serial) || doc.view_display_list(root).is_none() {
            return Ok(None);
        }
        let mut surface = Surface::create(c.clone(), "rwg popup", w, h, scale)?;
        surface.draw(|r| {
            r.set_fonts(Box::<Text>::default());
            Ok(())
        })?;
        surface.map_popup(parent.window, x, y);
        if self.0.is_empty() && !surface.grab_popup() {
            return Ok(None);
        }
        #[cfg(feature = "a11y")]
        let access = {
            let mut a = crate::a11y::Accessibility::new(doc);
            a.bounds((x, y), w, h, [0; 4]);
            a
        };
        Ok(Some(Panel {
            root,
            serial,
            area: Rect::new(x as _, y as _, w as _, h as _),
            page_offset: (x - page_origin.0, y - page_origin.1),
            surface,
            #[cfg(feature = "a11y")]
            access,
        }))
    }

    #[cfg(feature = "a11y")]
    pub fn update_accessibility(
        &mut self,
        doc: &Document,
        scale: f32,
        active: bool,
        page: &mut crate::a11y::Accessibility,
    ) {
        // X11 focus stays with the page. AT-SPI focus follows the DOM
        // control into the corresponding view's separate accessibility tree.
        let focused = if self.0.is_empty() {
            None
        } else {
            doc.focused().and_then(|node| doc.view_of(node))
        };
        page.update(doc, scale, None);
        page.focus(active && focused.is_none());
        for p in &mut self.0 {
            if doc.is_popup_instance(p.root, p.serial) {
                p.access.update(doc, scale, Some(p.root));
                p.access.focus(active && focused == Some(p.root));
            }
        }
    }

    pub fn draw(&mut self, doc: &Document) -> Result<(), String> {
        for p in &mut self.0 {
            if doc.is_popup_instance(p.root, p.serial)
                && let Some(list) = doc.view_display_list(p.root)
            {
                p.surface.draw(|r| r.replay(list, None, doc.background()))?;
                p.surface.swap()?;
            }
        }
        Ok(())
    }

    pub fn event(
        &mut self,
        id: x::Window,
        event: x::XEvent,
        doc: &mut Document,
        scale: f32,
        selection: &Selection,
    ) -> Result<bool, String> {
        let Some(panel) = self.0.iter_mut().find(|p| p.surface.window == id) else {
            return Ok(false);
        };
        let kind = event.get_type();
        // SAFETY: the event type selects the matching XEvent union member.
        let (x, y) = unsafe {
            match kind {
                x::Expose => {
                    panel.surface.swap()?;
                    return Ok(true);
                }
                x::MotionNotify => (event.motion.x_root, event.motion.y_root),
                x::ButtonPress | x::ButtonRelease => (event.button.x_root, event.button.y_root),
                _ => return Ok(true),
            }
        };
        let pos = Point::new(x as _, y as _);
        let capture = doc.pointer_capture_element().and_then(|n| doc.view_of(n));
        let target = self
            .0
            .iter()
            .rev()
            .find(|p| capture.map_or_else(|| p.area.contains(pos), |root| p.root == root))
            // End an active press even when the pointer left the popup.
            .or_else(|| {
                if kind == x::ButtonRelease {
                    self.0.last()
                } else {
                    None
                }
            });
        let Some(p) = target.filter(|p| doc.is_popup_instance(p.root, p.serial)) else {
            if doc.pointer_view().is_some() {
                doc.pointer_left();
                doc.set_pointer_view(None);
            }
            if kind == x::ButtonPress {
                doc.popup_outside(None);
            }
            return Ok(true);
        };
        doc.set_pointer_view(Some(p.root));
        // SAFETY: only motion and button events reach this point.
        unsafe {
            if kind == x::MotionNotify {
                let mut m = event.motion;
                m.x = x - p.area.x as i32;
                m.y = y - p.area.y as i32;
                input::motion(doc, m, scale);
            } else {
                let mut b = event.button;
                b.x = x - p.area.x as i32;
                b.y = y - p.area.y as i32;
                input::button(doc, b, scale, selection);
                if kind == x::ButtonRelease
                    && b.button == 1
                    && let Some(text) = doc.primary_selection()
                {
                    selection.primary(&text);
                }
            }
        }
        Ok(true)
    }
}
