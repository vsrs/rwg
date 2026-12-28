//! Non-modal XDND source. Keep pumping SelectionRequest and INCR while a
//! peer decides. There is at most one unanswered Position per target.
use crate::{clipboard::Selection, surface::Connection};
use rwg_engine::{
    Window,
    drag_drop::{
        DataObject, Drag, DragResult, DropError,
        source::{DragImage, LocalOffer, Request},
    },
};
use rwg_geom::Point;
use std::rc::Rc;
use std::time::{Duration, Instant};
use x11_dl::{xcursor, xlib as x};

#[derive(Default)]
pub struct Source(Option<Active>);
// XDND addresses the original window even when a proxy handles delivery.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Target {
    window: x::Window,
    recipient: x::Window,
    version: u8,
}

struct Active {
    id: x::Window,
    target: Target,
    drag: Drag,
    object: DataObject,
    local: Option<LocalOffer>,
    targets: Vec<x::Atom>,
    waiting: bool,
    queued: Option<(i32, i32, x::Time)>,
    accepted: bool,
    release: Option<x::Time>,
    dropped: bool,
    deadline: Option<Instant>,
}

impl Active {
    fn send(&self, c: &Connection, name: &std::ffi::CStr, words: [libc::c_long; 4]) {
        c.message(
            self.target.recipient,
            self.target.window,
            name,
            [self.id as _, words[0], words[1], words[2], words[3]],
        );
    }
    fn leave(&self, c: &Connection) {
        if self.target.window != 0 && !self.dropped {
            self.send(c, c"XdndLeave", [0; 4]);
        }
    }
    fn motion(&mut self, c: &Connection, px: i32, py: i32, time: x::Time) {
        let target = find_target(c, px, py);
        if target != self.target {
            self.leave(c);
            self.target = target;
            self.accepted = false;
            self.waiting = false;
            self.queued = None;
            if target.window != 0 {
                let mut words = [
                    (libc::c_long::from(target.version) << 24)
                        | libc::c_long::from(self.targets.len() > 3),
                    0,
                    0,
                    0,
                ];
                for (word, atom) in words[1..].iter_mut().zip(&self.targets) {
                    *word = *atom as _;
                }
                self.send(c, c"XdndEnter", words);
            }
        }
        if target.window == 0 {
            return;
        }
        if self.waiting {
            self.queued = Some((px, py, time));
            return;
        }
        self.waiting = true;
        self.send(
            c,
            c"XdndPosition",
            [
                0,
                ((px << 16) | (py & 0xffff)) as _,
                time as _,
                c.atom(c"XdndActionCopy") as _,
            ],
        );
    }
    fn release(&mut self, c: &Connection, time: x::Time) -> Option<DragResult> {
        self.release = Some(time);
        self.deadline = Some(Instant::now() + Duration::from_secs(2));
        if self.waiting {
            return None;
        }
        if !self.accepted {
            return Some(DragResult::Cancelled);
        }
        self.send(c, c"XdndDrop", [0, time as _, 0, 0]);
        self.dropped = true;
        self.deadline = Some(Instant::now() + Duration::from_secs(12));
        None
    }
}

impl Source {
    pub fn is_active(&self) -> bool {
        self.0.is_some()
    }
    pub fn local(
        &self,
        id: x::Window,
        target: x::Window,
    ) -> Option<(DataObject, Option<LocalOffer>)> {
        let a = self
            .0
            .as_ref()
            .filter(|a| a.id == id && a.target.window == target && a.target.recipient == target)?;
        Some((a.object.clone(), a.local.clone()))
    }
    pub fn start(
        &mut self,
        c: &Rc<Connection>,
        s: &Selection,
        w: Window,
        e: x::XMotionEvent,
        scale: f32,
        mut request: Request,
    ) {
        if self.0.is_some() {
            request.drag.complete(DragResult::Cancelled);
            return;
        }
        let id = e.window;
        let result = (|| {
            let (object, local) = request.drag.materialize()?;
            let mut targets = s.start_drag(id, &object)?;
            if targets.is_empty() {
                targets.push(c.atom(c"application/x-rwg-local"));
            }
            c.property32(
                id,
                c.atom(c"XdndActionList"),
                x::XA_ATOM,
                &[c.atom(c"XdndActionCopy")],
            );
            if targets.len() > 3 {
                c.property32(id, c.atom(c"XdndTypeList"), x::XA_ATOM, &targets)
            }
            let cursor = cursor(c, w, scale, &mut request);
            // SAFETY: grab on the live source. XGrabPointer retains the cursor.
            unsafe {
                let result = (c.x.XGrabPointer)(
                    c.d,
                    id,
                    0,
                    (x::ButtonReleaseMask | x::PointerMotionMask) as _,
                    x::GrabModeAsync,
                    x::GrabModeAsync,
                    0,
                    cursor,
                    x::CurrentTime,
                );
                if cursor != 0 {
                    (c.x.XFreeCursor)(c.d, cursor);
                }
                if result != x::GrabSuccess {
                    return Err(DropError::Data("pointer grab failed".into()));
                }
                if (c.x.XGrabKeyboard)(
                    c.d,
                    id,
                    0,
                    x::GrabModeAsync,
                    x::GrabModeAsync,
                    x::CurrentTime,
                ) != x::GrabSuccess
                {
                    (c.x.XUngrabPointer)(c.d, x::CurrentTime);
                    return Err(DropError::Data("keyboard grab failed".into()));
                }
            }
            Ok((object, local, targets))
        })();
        match result {
            Err(err) => {
                s.end_drag();
                request.drag.complete(DragResult::Failed(err));
            }
            Ok((object, local, targets)) => {
                let mut a = Active {
                    id,
                    target: Target::default(),
                    object,
                    local,
                    targets,
                    drag: request.drag,
                    waiting: false,
                    queued: None,
                    accepted: false,
                    release: None,
                    dropped: false,
                    deadline: None,
                };
                a.motion(c, e.x_root, e.y_root, e.time);
                self.0 = Some(a);
            }
        }
    }
    fn ungrab(c: &Connection) {
        // SAFETY: called only after this source acquired both grabs.
        unsafe {
            (c.x.XUngrabPointer)(c.d, x::CurrentTime);
            (c.x.XUngrabKeyboard)(c.d, x::CurrentTime);
        }
    }
    fn finish(&mut self, c: &Connection, s: &Selection, result: DragResult) {
        if let Some(a) = self.0.take() {
            if a.release.is_none() {
                Self::ungrab(c)
            }
            a.leave(c);
            s.end_drag();
            a.drag.complete(result);
        }
    }
    pub fn close(&mut self, c: &Connection, s: &Selection, id: x::Window) {
        if self
            .0
            .as_ref()
            .is_some_and(|a| a.id == id || a.target.window == id || a.target.recipient == id)
        {
            self.finish(c, s, DragResult::Cancelled)
        }
    }
    pub fn timeout(&mut self, c: &Connection, s: &Selection) -> i32 {
        if let Some(end) = self.0.as_ref().and_then(|a| a.deadline) {
            if end > Instant::now() {
                return end.saturating_duration_since(Instant::now()).as_millis() as i32;
            }
            self.finish(c, s, DragResult::Cancelled);
        }
        i32::MAX
    }
    pub fn event(&mut self, c: &Connection, s: &Selection, e: &x::XEvent) -> bool {
        let Some(a) = &mut self.0 else { return false };
        // SAFETY: each union read is guarded by its X event type.
        let result = unsafe {
            match e.get_type() {
                x::MotionNotify if a.release.is_none() => {
                    a.motion(c, e.motion.x_root, e.motion.y_root, e.motion.time);
                    None
                }
                x::ButtonRelease if a.release.is_none() && e.button.button == 1 => {
                    Self::ungrab(c);
                    a.release(c, e.button.time)
                }
                x::KeyPress if a.release.is_none() => {
                    let mut key = e.key;
                    if (c.x.XLookupKeysym)(&mut key, 0) == 0xff1b {
                        Some(DragResult::Cancelled)
                    } else {
                        None
                    }
                }
                x::SelectionClear
                    if e.selection_clear.selection == c.atom(c"XdndSelection")
                        && s.owner(e.selection_clear.selection) != a.id =>
                {
                    Some(DragResult::Cancelled)
                }
                x::ClientMessage
                    if e.client_message.window == a.id && e.client_message.format == 32 =>
                {
                    let msg = e.client_message;
                    let data = msg.data.as_longs();
                    if data[0] as x::Window != a.target.window {
                        return false;
                    }
                    if msg.message_type == c.atom(c"XdndStatus") && a.waiting {
                        a.waiting = false;
                        a.accepted =
                            data[1] & 1 != 0 && data[4] as x::Atom == c.atom(c"XdndActionCopy");
                        if let Some((px, py, t)) = a.queued.take() {
                            a.motion(c, px, py, t)
                        }
                        a.release.and_then(|time| a.release(c, time))
                    } else if msg.message_type == c.atom(c"XdndFinished") && a.dropped {
                        Some(
                            // Before v5 Finished has no status or action fields.
                            if a.target.version < 5
                                || data[1] & 1 != 0
                                    && data[2] as x::Atom == c.atom(c"XdndActionCopy")
                            {
                                DragResult::Copy
                            } else {
                                DragResult::Cancelled
                            },
                        )
                    } else {
                        return false;
                    }
                }
                _ => return false,
            }
        };
        if let Some(result) = result {
            self.finish(c, s, result)
        }
        true
    }
}

fn resolve(c: &Connection, window: x::Window) -> Option<Target> {
    let proxy = c.atom(c"XdndProxy");
    // A stale XID may have been reused. Only trust a self-referencing proxy.
    let recipient = match c.read32(window, proxy, x::XA_WINDOW).as_slice() {
        &[id] if id != 0 && c.read32(id, proxy, x::XA_WINDOW) == [id] => id,
        _ => window,
    };
    let version = *c
        .read32(recipient, c.atom(c"XdndAware"), x::XA_ATOM)
        .first()?;
    (version >= 3).then_some(Target {
        window,
        recipient,
        version: version.min(5) as u8,
    })
}

fn find_target(c: &Connection, px: i32, py: i32) -> Target {
    let root = c.root();
    let mut parent = root;

    for _ in 0..32 {
        let (mut child, mut x, mut y) = (0, 0, 0);
        // SAFETY: Xlib writes the immediate child at the root coordinates.
        if unsafe {
            (c.x.XTranslateCoordinates)(c.d, root, parent, px, py, &mut x, &mut y, &mut child)
        } == 0
            || child == 0
        {
            break;
        }
        if let Some(target) = resolve(c, child) {
            return target;
        }
        parent = child;
    }
    Target::default()
}

fn cursor(c: &Rc<Connection>, w: Window, scale: f32, request: &mut Request) -> x::Cursor {
    let (width, height, rgba, hot) = match request.drag.take_image(request.target) {
        DragImage::Bitmap(img, hot) => (img.width, img.height, img.rgba, hot),
        DragImage::Element(node) => {
            let Ok(Some(image)) = w.with_document(|doc| {
                // Replay only this element's span. Neighbouring content must
                // never become part of a public drag image.
                use rwg_gfx::{Canvas, RecordingCanvas};
                let rect = doc.box_of(node)?;
                let origin = doc.viewport_rect_of(node)?;
                let scale = scale.min(512.0 / rect.w.max(rect.h));
                if !(rect.w > 0. && rect.h > 0. && scale >= 0.01) {
                    return None;
                }
                let list = doc
                    .pointer_view()
                    .and_then(|v| doc.view_display_list(v))
                    .unwrap_or_else(|| doc.display_list());
                let span = list
                    .spans()
                    .iter()
                    .find(|s| s.owner == rwg_dom::node_key(node) && s.start != s.end)?;
                let mut canvas = RecordingCanvas::new(rwg_geom::Size::new(rect.w, rect.h));
                canvas.push_transform(rwg_geom::Affine::translate(-rect.x, -rect.y));
                list.replay_span(&mut canvas, *span);
                canvas.pop_transform();
                let (width, height) = (
                    (rect.w * scale).ceil() as u32,
                    (rect.h * scale).ceil() as u32,
                );
                let mut surface =
                    crate::Surface::create(c.clone(), "rwg drag", width as _, height as _, scale)
                        .ok()?;
                let rgba = surface
                    .draw(|r| {
                        r.set_fonts(Box::<crate::Text>::default());
                        r.replay(&canvas.finish(), None, rwg_value::Color::TRANSPARENT)?;
                        r.pixels()
                    })
                    .ok()?;
                Some((
                    width,
                    height,
                    rgba,
                    Point::new(
                        (request.start.x - origin.x) * scale,
                        (request.start.y - origin.y) * scale,
                    ),
                ))
            }) else {
                return 0;
            };
            image
        }
    };
    if !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
        || rgba.len() != (width * height * 4) as usize
    {
        return 0;
    }
    let Ok(api) = xcursor::Xcursor::open() else {
        return 0;
    };
    let step = width.max(height).div_ceil(128);
    let (cw, ch) = (width.div_ceil(step), height.div_ceil(step));
    // SAFETY: Xcursor allocates cw*ch pixels. Sample only validated RGBA
    // coordinates and convert to translucent premultiplied ARGB.
    unsafe {
        let img = (api.XcursorImageCreate)(cw as _, ch as _);
        if img.is_null() {
            return 0;
        }
        (*img).xhot = (hot.x as u32 / step).min(cw - 1);
        (*img).yhot = (hot.y as u32 / step).min(ch - 1);
        for i in 0..cw * ch {
            let offset = (((i / cw) * width + i % cw) * step * 4) as usize;
            let p = &rgba[offset..offset + 4];
            let a = u32::from(p[3]) * 3 / 4;
            let channel = |i: usize| u32::from(p[i]) * a / 255;
            *(*img).pixels.add(i as usize) =
                (a << 24) | (channel(0) << 16) | (channel(1) << 8) | channel(2);
        }
        let cursor = (api.XcursorImageLoadCursor)(c.d, img);
        (api.XcursorImageDestroy)(img);
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires X11"]
    fn proxy_must_confirm_its_own_identity() {
        let c = Connection::open().unwrap();
        // SAFETY: both unmapped windows belong to the test connection.
        let make = || unsafe { (c.x.XCreateSimpleWindow)(c.d, c.root(), 0, 0, 1, 1, 0, 0, 0) };
        let (window, recipient) = (make(), make());
        let proxy = c.atom(c"XdndProxy");
        let aware = c.atom(c"XdndAware");
        c.property32(window, proxy, x::XA_WINDOW, &[recipient]);
        c.property32(recipient, aware, x::XA_ATOM, &[4]);
        assert_eq!(resolve(&c, window), None);
        c.property32(recipient, proxy, x::XA_WINDOW, &[recipient]);
        assert_eq!(
            resolve(&c, window),
            Some(Target {
                window,
                recipient,
                version: 4
            })
        );
        c.property32(window, aware, x::XA_ATOM, &[6]);
        // SAFETY: simulate a proxy exiting during a drag.
        unsafe {
            (c.x.XDestroyWindow)(c.d, recipient);
        }
        assert_eq!(
            resolve(&c, window),
            Some(Target {
                window,
                recipient: window,
                version: 5
            })
        );
    }
}
