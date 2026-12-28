//! An override-redirect X11 picker. The owner retains keyboard focus.
//! Only the visible slice is materialized even for very large option lists.
use crate::Surface;
use rwg_engine::{
    Document,
    behavior::{PendingSelectPopup, SelectOption},
    window::SelectPopupPlacement,
};
use rwg_geom::Size;
use rwg_linux_text::Text;
use x11_dl::{keysym as k, xlib as x};

const POINTER: libc::c_long = x::ButtonPressMask | x::ButtonReleaseMask | x::PointerMotionMask;

const ROW_HEIGHT: f32 = 28.;

// Round each edge from the top of the list. Rounding individual row
// heights would accumulate an offset at fractional display scales.
fn row_edge(index: usize, scale: f32) -> i32 {
    (index as f32 * ROW_HEIGHT * scale).round() as i32
}

fn row_at(y: i32, count: usize, scale: f32) -> Option<usize> {
    if y < 0 {
        return None;
    }
    (0..count).find(|i| y < row_edge(i + 1, scale))
}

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
    scale: f32,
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
        let mut count = req.options.len().min(12);
        while row_edge(count, scale) > sh {
            count -= 1;
        }
        if count == 0 {
            return Ok(None);
        }
        let height = row_edge(count, scale);
        let width = ((anchor.w.max(160.) * scale).round() as i32).min(sw);
        let current = req.selected.unwrap_or(0);
        let first = current
            .saturating_sub(count / 2)
            .min(req.options.len() - count);
        let x = (left + (anchor.x * scale) as i32).clamp(0, sw - width);
        let y = top + (anchor.y * scale) as i32;
        let below = top + (anchor.bottom() * scale) as i32;
        let y = match placement {
            SelectPopupPlacement::Centered => y - row_edge(current - first, scale),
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
            scale,
            width,
            count,
            first,
            current,
        };
        p.draw()?;
        Ok(Some(p))
    }
    fn draw(&mut self) -> Result<(), String> {
        self.present(false)
    }
    fn present(&mut self, expose: bool) -> Result<(), String> {
        let options = &self.request.options[self.first..self.first + self.count];
        self.surface.retained(|surface, reset| {
            if !expose || reset {
                surface.draw(|r| {
                    let mut d = picker_document(r.size().w, options, self.current - self.first);
                    d.pump(&mut Text::default());
                    r.replay(d.display_list(), None, d.background())?;
                    Ok(())
                })?;
            }
            surface.swap()
        })
    }
    pub fn owns(&self, id: x::Window) -> bool {
        self.surface.window == id
    }
    fn at(&self, x: i32, y: i32) -> Option<usize> {
        if !(0..self.width).contains(&x) {
            return None;
        }
        row_at(y, self.count, self.scale).map(|i| self.first + i)
    }
    pub fn event(&mut self, e: x::XEvent, doc: &mut Document) -> Result<bool, String> {
        let old = self.current;
        let last = self.request.options.len() - 1;
        // SAFETY: each union field is accessed under its corresponding type.
        unsafe {
            match e.get_type() {
                x::Expose => self.present(true)?,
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

fn picker_document(width: f32, options: &[SelectOption], picked: usize) -> Document {
    // Keep the viewport in CSS pixels. Converting the rounded X11 height
    // back to CSS pixels can leave the last row overflowing the viewport.
    let size = Size::new(width, ROW_HEIGHT * options.len() as f32);
    let mut html = format!(
        "<style>body{{background:white;color:#111;padding:0;margin:0}}\
         div{{box-sizing:border-box;height:{ROW_HEIGHT}px;padding:4px 8px;white-space:nowrap;overflow:hidden}}\
         .picked{{background:#2064b0;color:white}}</style>"
    );
    for (i, option) in options.iter().enumerate() {
        html.push_str(if i == picked {
            "<div class=picked>"
        } else {
            "<div>"
        });
        html.push_str(&option.label.replace('&', "&amp;").replace('<', "&lt;"));
        html.push_str("</div>");
    }
    let mut doc = Document::new();
    doc.load_html(&html);
    doc.set_viewport(size);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_boxes_match_pixel_rows_through_the_last_item() {
        let options = ["Friends", "Work", "Family"].map(|label| SelectOption {
            value: label.into(),
            label: label.into(),
        });
        let mut doc = picker_document(300., &options, 2);
        doc.pump(&mut rwg_engine::CrudeText);
        let items = doc.query_all("div");
        let count = items.len();
        assert_eq!(count, options.len());
        for (i, item) in items.into_iter().enumerate() {
            let b = doc.box_of(item).unwrap();
            assert_eq!(b.w, 300., "unexpected scrollbar");
            assert_eq!(b.h, 28.);
            for scale in [1., 1.1, 1.25, 1.5, 2.] {
                let top = (b.y * scale).round() as i32;
                let bottom = (b.bottom() * scale).round() as i32;
                assert_eq!(row_at(top, count, scale), Some(i));
                assert_eq!(row_at(bottom - 1, count, scale), Some(i));
                assert_eq!(bottom, row_edge(i + 1, scale));
                if i + 1 == count {
                    assert_eq!(row_at(bottom, count, scale), None);
                }
            }
        }
    }
}
