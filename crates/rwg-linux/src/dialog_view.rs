//! A managed X11 window for one HTML dialog. The document and keyboard
//! state stay in the page, while each focus window needs its own XIC.
use crate::{Surface, Text, ime, menus::work_area};
use rwg_dom::NodeId;
use rwg_engine::Document;
use rwg_geom::{Rect, Size};
use std::ffi::CString;
use x11_dl::xlib as x;

pub(crate) struct Dialog {
    pub root: NodeId,
    pub modal: bool,
    pub ime: ime::Input,
    pub surface: Surface,
    frame_dark: bool,
    #[cfg(feature = "a11y")]
    pub access: crate::a11y::Accessibility,
}

impl Dialog {
    pub fn open(
        owner: &Surface,
        doc: &mut Document,
        text: &mut Text,
        chrome: &crate::chrome::Chrome,
        scale: f32,
        (root, title, modal): (NodeId, String, bool),
    ) -> Result<Option<Self>, String> {
        if doc.view_of(root) != Some(root) {
            return Ok(None);
        }
        let c = &owner.conn;
        let (left, top) = c.origin(owner.window);
        // SAFETY: the owner is live. XGetWindowAttributes initializes attrs on success.
        let mut attrs: x::XWindowAttributes = unsafe { std::mem::zeroed() };
        if unsafe { (c.x.XGetWindowAttributes)(c.d, owner.window, &mut attrs) } == 0 {
            return Err("cannot read dialog owner geometry".into());
        }
        let bounds = Rect::new(left as _, top as _, attrs.width as _, attrs.height as _);
        let work = work_area(c, bounds);
        let size = doc.view_content_size(text, root, Size::new(work.w / scale, work.h / scale));
        // Measurement can run script that removes this dialog (ADR-0308).
        if doc.view_of(root) != Some(root) {
            return Ok(None);
        }
        let w = (size.w * scale).ceil().max(1.);
        let h = (size.h * scale).ceil().max(1.);
        let center = bounds.center();
        let pos = (
            (center.x - w / 2.)
                .clamp(work.x, (work.right() - w).max(work.x))
                .round() as i32,
            (center.y - h / 2.)
                .clamp(work.y, (work.bottom() - h).max(work.y))
                .round() as i32,
        );
        doc.set_view_size(root, Size::new(w / scale, h / scale));
        doc.pump(text);
        if doc.view_of(root) != Some(root) || doc.view_display_list(root).is_none() {
            return Ok(None);
        }
        let title = title.replace('\0', "");
        let mut surface = Surface::create(c.clone(), &title, w as _, h as _, scale)?;
        surface.draw(|r| {
            r.set_fonts(Box::<Text>::default());
            Ok(())
        })?;
        let id = surface.window;
        c.title(id, &CString::new(title).unwrap());
        c.hints(id, Some(owner.window), modal, false);
        // Each new frame needs the owner's current theme before mapping,
        // even if the owner has not changed since its last pump (ADR-0306).
        let frame_dark = chrome.frame_dark(doc);
        Self::set_theme(&surface, frame_dark);
        c.map_toplevel(id, pos);
        let mut result = Self {
            frame_dark,
            root,
            modal,
            ime: ime::Input::new(c.d, id),
            surface,
            #[cfg(feature = "a11y")]
            access: crate::a11y::Accessibility::new(doc),
        };
        result.bounds(w as _, h as _);
        Ok(Some(result))
    }

    fn set_theme(surface: &Surface, dark: bool) {
        surface.conn.utf8(
            surface.window,
            c"_GTK_THEME_VARIANT",
            if dark { b"dark" } else { b"light" },
        );
    }

    pub fn sync_theme(&mut self, dark: bool) {
        if self.frame_dark != dark {
            Self::set_theme(&self.surface, dark);
            self.frame_dark = dark;
        }
    }

    pub fn bounds(&mut self, _width: i32, _height: i32) {
        #[cfg(feature = "a11y")]
        {
            let c = &self.surface.conn;
            let id = self.surface.window;
            self.access
                .bounds(c.origin(id), _width, _height, c.frame_extents(id));
        }
    }
}
