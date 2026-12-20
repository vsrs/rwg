//! An override-redirect X11 picker. The owner retains keyboard focus.
//! Only the visible slice is materialized even for very large option lists.
use crate::Surface;
use rwg_engine::{Document, behavior::PendingSelectPopup, window::SelectPopupPlacement};
use rwg_linux_text::Text;
use x11_dl::{keysym as k, xlib as x};

const POINTER: libc::c_long = x::ButtonPressMask | x::ButtonReleaseMask | x::PointerMotionMask;

impl Surface {
    pub(crate) fn map_popup(&self, parent: x::Window, left: i32, top: i32) {
        let c = &self.conn;
        let id = self.window;
        // SAFETY: set override_redirect before mapping a live, owned XID.
        unsafe {
            let mut a: x::XSetWindowAttributes = std::mem::zeroed();
            a.override_redirect = 1;
            (c.x.XChangeWindowAttributes)(c.d, id, x::CWOverrideRedirect, &mut a);
            (c.x.XSetTransientForHint)(c.d, id, parent);
            (c.x.XSelectInput)(c.d, id, POINTER | x::ExposureMask);
            (c.x.XMoveWindow)(c.d, id, left, top);
            (c.x.XMapRaised)(c.d, id);
        }
    }

    pub(crate) fn grab_popup(&self) -> bool {
        let c = &self.conn;
        // SAFETY: mapping precedes the request. Destroying the grab window
        // releases the pointer. The page keeps keyboard focus and its XIC.
        unsafe {
            (c.x.XGrabPointer)(
                c.d,
                self.window,
                0,
                POINTER as _,
                x::GrabModeAsync,
                x::GrabModeAsync,
                0,
                0,
                x::CurrentTime,
            ) == x::GrabSuccess
        }
    }
}

pub struct Popup {
    surface: Surface,
    request: PendingSelectPopup,
    row: i32,
    width: i32,
    count: usize,
    first: usize,
    current: usize,
}
impl Popup {
    pub fn open(
        parent: &Surface,
        doc: &Document,
        req: PendingSelectPopup,
        scale: f32,
        placement: SelectPopupPlacement,
    ) -> Result<Option<Self>, String> {
        let Some(anchor) = doc.viewport_rect_of(req.anchor) else {
            return Ok(None);
        };
        let c = &parent.conn;
        let (left, top) = c.origin(parent.window);
        // SAFETY: the display and default screen are live.
        let (sw, sh) = unsafe {
            let n = (c.x.XDefaultScreen)(c.d);
            ((c.x.XDisplayWidth)(c.d, n), (c.x.XDisplayHeight)(c.d, n))
        };
        let row = (28. * scale).round() as i32;
        let count = req.options.len().min(12).min((sh / row) as usize);
        if count == 0 {
            return Ok(None);
        }
        let height = row * count as i32;
        let width = ((anchor.w.max(160.) * scale).round() as i32).min(sw);
        let current = req.selected.unwrap_or(0);
        let first = current
            .saturating_sub(count / 2)
            .min(req.options.len() - count);
        let x = (left + (anchor.x * scale) as i32).clamp(0, sw - width);
        let y = top + (anchor.y * scale) as i32;
        let below = top + (anchor.bottom() * scale) as i32;
        let y = match placement {
            SelectPopupPlacement::Centered => y - (current - first) as i32 * row,
            _ if below + height <= sh => below,
            _ => y - height,
        }
        .clamp(0, sh - height);
        let mut surface = Surface::create(c.clone(), "rwg picker", width, height, scale)?;
        surface.draw(|r| {
            r.set_fonts(Box::<Text>::default());
            Ok(())
        })?;
        surface.map_popup(parent.window, x, y);
        if !surface.grab_popup() {
            return Ok(None);
        }
        let mut p = Self {
            surface,
            request: req,
            row,
            width,
            count,
            first,
            current,
        };
        p.draw()?;
        Ok(Some(p))
    }
    fn draw(&mut self) -> Result<(), String> {
        let mut html = String::from(
            "<style>body{background:white;color:#111;padding:0;margin:0}div{height:28px;padding:4px 8px;white-space:nowrap;overflow:hidden} .picked{background:#2064b0;color:white}</style>",
        );
        for i in self.first..self.first + self.count {
            html.push_str(if i == self.current {
                "<div class=picked>"
            } else {
                "<div>"
            });
            html.push_str(
                &self.request.options[i]
                    .label
                    .replace('&', "&amp;")
                    .replace('<', "&lt;"),
            );
            html.push_str("</div>");
        }
        let mut d = Document::new();
        d.load_html(&html);
        self.surface.draw(|r| {
            d.set_viewport(r.size());
            d.pump(&mut Text::default());
            r.replay(d.display_list(), None, d.background())?;
            Ok(())
        })?;
        self.surface.swap()
    }
    pub fn owns(&self, id: x::Window) -> bool {
        self.surface.window == id
    }
    fn at(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && x < self.width && y >= 0 && y < self.row * self.count as i32)
            .then(|| self.first + (y / self.row) as usize)
    }
    pub fn event(&mut self, e: x::XEvent, doc: &mut Document) -> Result<bool, String> {
        let old = self.current;
        let last = self.request.options.len() - 1;
        // SAFETY: each union field is accessed under its corresponding type.
        unsafe {
            match e.get_type() {
                x::Expose => self.surface.swap()?,
                x::FocusOut | x::UnmapNotify => return Ok(true),
                x::MotionNotify => {
                    if let Some(row) = self.at(e.motion.x, e.motion.y) {
                        self.current = row;
                    }
                }
                x::ButtonPress => {
                    let b = e.button;
                    match b.button {
                        4 => self.current = self.current.saturating_sub(1),
                        5 => self.current = (self.current + 1).min(last),
                        _ => {
                            doc.resolve_select_popup(&self.request, self.at(b.x, b.y));
                            return Ok(true);
                        }
                    }
                }
                x::KeyPress => {
                    let mut key = e.key;
                    match (self.surface.conn.x.XLookupKeysym)(&mut key, 0) as u32 {
                        k::XK_Escape | k::XK_Tab => return Ok(true),
                        k::XK_Return | k::XK_KP_Enter | k::XK_space => {
                            doc.resolve_select_popup(&self.request, Some(self.current));
                            return Ok(true);
                        }
                        k::XK_Down => self.current = (self.current + 1).min(last),
                        k::XK_Up => self.current = self.current.saturating_sub(1),
                        k::XK_Home => self.current = 0,
                        k::XK_End => self.current = last,
                        k::XK_Page_Up => self.current = self.current.saturating_sub(self.count),
                        k::XK_Page_Down => self.current = (self.current + self.count).min(last),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if self.current != old {
            self.first = self
                .first
                .min(self.current)
                .max((self.current + 1).saturating_sub(self.count));
            self.draw()?;
        }
        Ok(false)
    }
}
