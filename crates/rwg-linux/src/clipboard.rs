//! X11 selections. The engine requests paste synchronously. Restrict its
//! nested wait to our hidden window, with a deadline and a total byte cap.
//! Outgoing INCR transfers advance on the peer's PropertyDelete events.
use super::surface::Connection;
use rwg_clipboard::{Clipboard, ClipboardError};
use std::{
    cell::RefCell,
    ptr,
    rc::Rc,
    time::{Duration, Instant},
};
use x11_dl::xlib::*;

const LIMIT: usize = 64 * 1024 * 1024;
const WAIT: Duration = Duration::from_millis(500);
#[derive(Clone)]
pub struct Selection(Rc<Owner>);
struct Transfer {
    window: Window,
    prop: Atom,
    target: Atom,
    bytes: Rc<[u8]>,
    offset: usize,
    expires: Instant,
    mask: libc::c_long,
}
struct Owner {
    conn: Rc<Connection>,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    mime: Atom,
    plain: Atom,
    property: Atom,
    incr: Atom,
    text: RefCell<Rc<[u8]>>,
    primary: RefCell<Rc<[u8]>>,
    sending: RefCell<Vec<Transfer>>,
    chunk: usize,
}
impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: this connection outlives its hidden window.
        unsafe {
            (self.conn.x.XDestroyWindow)(self.conn.d, self.window);
        }
    }
}
impl Selection {
    pub fn new(c: Rc<Connection>) -> Self {
        // SAFETY: a private child of the root receives only selection properties.
        let (window, chunk) = unsafe {
            let w = (c.x.XCreateSimpleWindow)(c.d, c.root(), 0, 0, 1, 1, 0, 0, 0);
            (c.x.XSelectInput)(c.d, w, PropertyChangeMask);
            (
                w,
                ((c.x.XMaxRequestSize)(c.d) as usize).saturating_sub(32) * 4,
            )
        };
        Self(Rc::new(Owner {
            window,
            chunk,
            clipboard: c.atom(c"CLIPBOARD"),
            targets: c.atom(c"TARGETS"),
            utf8: c.atom(c"UTF8_STRING"),
            mime: c.atom(c"text/plain;charset=utf-8"),
            plain: c.atom(c"text/plain"),
            property: c.atom(c"RWG_PASTE"),
            incr: c.atom(c"INCR"),
            text: Default::default(),
            primary: Default::default(),
            sending: Default::default(),
            conn: c,
        }))
    }
    fn data(&self, which: Atom) -> &RefCell<Rc<[u8]>> {
        if which == XA_PRIMARY {
            &self.0.primary
        } else {
            &self.0.text
        }
    }
    fn own(&self, which: Atom, text: &str) -> Result<(), ClipboardError> {
        if text.len() > LIMIT {
            return Err(ClipboardError("selection exceeds 64 MiB".into()));
        }
        let s = &self.0;
        let c = &s.conn;
        // SAFETY: s.window is owned by this connection.
        unsafe {
            (c.x.XSetSelectionOwner)(c.d, which, s.window, CurrentTime);
            if (c.x.XGetSelectionOwner)(c.d, which) != s.window {
                return Err(ClipboardError("clipboard ownership denied".into()));
            }
        }
        *self.data(which).borrow_mut() = Rc::from(text.as_bytes());
        Ok(())
    }
    pub fn primary(&self, text: &str) {
        let _ = self.own(XA_PRIMARY, text);
    }
    pub fn read_primary(&self) -> Option<String> {
        self.read(XA_PRIMARY).ok().flatten()
    }
    pub fn clear(&self, which: Atom) {
        let s = &self.0;
        // SAFETY: a late SelectionClear must not erase newly acquired text.
        if unsafe { (s.conn.x.XGetSelectionOwner)(s.conn.d, which) } != s.window {
            *self.data(which).borrow_mut() = Default::default();
        }
    }
    fn put(&self, w: Window, p: Atom, t: Atom, b: &[u8]) {
        let c = &self.0.conn;
        // SAFETY: format 8 takes exactly this many bytes, always below the X limit.
        unsafe {
            (c.x.XChangeProperty)(c.d, w, p, t, 8, PropModeReplace, b.as_ptr(), b.len() as i32);
        }
    }
    pub fn respond(&self, r: XSelectionRequestEvent) {
        let s = &self.0;
        let c = &s.conn;
        if r.owner != s.window || (r.selection != s.clipboard && r.selection != XA_PRIMARY) {
            return;
        }
        let mut prop = if r.property == 0 {
            r.target
        } else {
            r.property
        };
        let text = self.data(r.selection).borrow().clone();
        if r.target == s.targets {
            c.property32(
                r.requestor,
                prop,
                XA_ATOM,
                &[s.targets, s.utf8, s.mime, s.plain],
            );
        } else if [s.utf8, s.mime, s.plain].contains(&r.target) {
            if text.len() <= s.chunk {
                self.put(r.requestor, prop, r.target, &text);
            } else {
                let mut queue = s.sending.borrow_mut();
                // SAFETY: Xlib initializes attributes on success. Preserve
                // this client's event mask when monitoring a peer.
                unsafe {
                    let mut a = std::mem::zeroed();
                    if queue.len() >= 16
                        || queue.iter().any(|t| t.window == r.requestor)
                        || (c.x.XGetWindowAttributes)(c.d, r.requestor, &mut a) == 0
                    {
                        prop = 0;
                    } else {
                        (c.x.XSelectInput)(
                            c.d,
                            r.requestor,
                            a.your_event_mask | PropertyChangeMask | StructureNotifyMask,
                        );
                        c.property32(r.requestor, prop, s.incr, &[text.len() as _]);
                        queue.push(Transfer {
                            window: r.requestor,
                            prop,
                            target: r.target,
                            bytes: text,
                            offset: 0,
                            expires: Instant::now() + Duration::from_secs(5),
                            mask: a.your_event_mask,
                        });
                    }
                }
            }
        } else {
            prop = 0;
        }
        let mut reply = XEvent {
            selection: XSelectionEvent {
                type_: SelectionNotify,
                serial: 0,
                send_event: 1,
                display: c.d,
                requestor: r.requestor,
                selection: r.selection,
                target: r.target,
                property: prop,
                time: r.time,
            },
        };
        // SAFETY: the reply is copied by XSendEvent.
        unsafe {
            (c.x.XSendEvent)(c.d, r.requestor, 0, 0, &mut reply);
            (c.x.XFlush)(c.d);
        }
    }
    /// Hand off to a running clipboard manager on orderly exit. Answer
    /// only selection traffic during the bounded ICCCM save handshake.
    pub fn persist(&self) {
        let s = &self.0;
        let c = &s.conn;
        let manager = c.atom(c"CLIPBOARD_MANAGER");
        let save = c.atom(c"SAVE_TARGETS");
        // SAFETY: all event fields are accessed under matching tags.
        unsafe {
            if (c.x.XGetSelectionOwner)(c.d, s.clipboard) != s.window
                || (c.x.XGetSelectionOwner)(c.d, manager) == 0
            {
                return;
            }
            (c.x.XConvertSelection)(c.d, manager, save, 0, s.window, CurrentTime);
            let end = Instant::now() + WAIT;
            while Instant::now() < end {
                let mut e = std::mem::zeroed();
                if (c.x.XPending)(c.d) > 0 {
                    (c.x.XNextEvent)(c.d, &mut e);
                    match e.get_type() {
                        x11_dl::xlib::SelectionRequest => self.respond(e.selection_request),
                        x11_dl::xlib::PropertyNotify => self.advance(e.property),
                        x11_dl::xlib::DestroyNotify => self.destroyed(e.destroy_window.window),
                        x11_dl::xlib::SelectionNotify if e.selection.selection == manager => break,
                        _ => {}
                    }
                } else {
                    let mut fd = libc::pollfd {
                        fd: c.fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    libc::poll(&mut fd, 1, 10);
                }
            }
        }
    }
    pub fn destroyed(&self, w: Window) {
        self.0.sending.borrow_mut().retain(|t| t.window != w);
    }
    pub fn advance(&self, e: XPropertyEvent) {
        if e.state != PropertyDelete {
            return;
        }
        let s = &self.0;
        s.sending.borrow_mut().retain_mut(|t| {
            if t.window != e.window || t.prop != e.atom {
                return true;
            }
            let end = (t.offset + s.chunk).min(t.bytes.len());
            self.put(t.window, t.prop, t.target, &t.bytes[t.offset..end]);
            let more = end > t.offset;
            t.offset = end;
            t.expires = Instant::now() + Duration::from_secs(5);
            if !more {
                // SAFETY: restore the original client mask on completion.
                unsafe {
                    (s.conn.x.XSelectInput)(s.conn.d, t.window, t.mask);
                }
            }
            more
        });
    }
    pub fn timeout(&self) -> i32 {
        let mut pending = self.0.sending.borrow_mut();
        let now = Instant::now();
        pending.retain(|t| {
            if t.expires > now {
                return true;
            }
            // SAFETY: DestroyNotify removes dead requestors before timeout.
            unsafe {
                (self.0.conn.x.XSelectInput)(self.0.conn.d, t.window, t.mask);
            }
            false
        });
        if pending.is_empty() { i32::MAX } else { 500 }
    }
    fn wait(&self, kind: i32, deadline: Instant) -> Result<XEvent, ClipboardError> {
        let s = &self.0;
        let c = &s.conn;
        // SAFETY: only dequeue events for the hidden owner, never dispatch input.
        unsafe {
            let mut e = std::mem::zeroed();
            loop {
                if Instant::now() >= deadline {
                    return Err(ClipboardError("selection timeout".into()));
                }
                if (c.x.XCheckTypedWindowEvent)(c.d, s.window, kind, &mut e) != 0 {
                    return Ok(e);
                }
                let mut fd = libc::pollfd {
                    fd: c.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                libc::poll(&mut fd, 1, 10);
            }
        }
    }
    fn read(&self, which: Atom) -> Result<Option<String>, ClipboardError> {
        let s = &self.0;
        let c = &s.conn;
        // SAFETY: the hidden window owns the property and all the event reads
        // are guarded by XCheckTypedWindowEvent.
        unsafe {
            let owner = (c.x.XGetSelectionOwner)(c.d, which);
            if owner == 0 {
                return Ok(None);
            }
            if owner == s.window {
                return Ok(Some(
                    String::from_utf8_lossy(&self.data(which).borrow()).into_owned(),
                ));
            }
            let deadline = Instant::now() + WAIT;
            for target in [s.utf8, s.mime, s.plain, XA_STRING] {
                let mut stale = std::mem::zeroed();
                while (c.x.XCheckTypedWindowEvent)(c.d, s.window, SelectionNotify, &mut stale) != 0
                {
                }
                (c.x.XConvertSelection)(c.d, which, target, s.property, s.window, CurrentTime);
                let e = self.wait(SelectionNotify, deadline)?.selection;
                if e.selection != which || e.target != target || e.property != s.property {
                    continue;
                }
                while (c.x.XCheckTypedWindowEvent)(c.d, s.window, PropertyNotify, &mut stale) != 0 {
                }
                let mut bytes = Vec::new();
                let limit = Instant::now() + Duration::from_secs(5);
                let mut incr = false;
                loop {
                    let (ty, chunk) = property(c, s.window, s.property, LIMIT - bytes.len())?;
                    if !incr && ty == s.incr {
                        incr = true;
                    } else {
                        if ![s.utf8, s.mime, s.plain, XA_STRING].contains(&ty) {
                            return Ok(None);
                        }
                        bytes.extend_from_slice(&chunk);
                        if !incr || chunk.is_empty() {
                            return Ok(Some(if ty == XA_STRING {
                                bytes.into_iter().map(char::from).collect()
                            } else {
                                String::from_utf8_lossy(&bytes).into_owned()
                            }));
                        }
                    }
                    let end = limit.min(Instant::now() + WAIT);
                    loop {
                        let property = self.wait(PropertyNotify, end)?.property;
                        if property.atom == s.property && property.state == PropertyNewValue {
                            break;
                        }
                    }
                }
            }
        }
        Ok(None)
    }
}
pub fn property(
    c: &Connection,
    w: Window,
    p: Atom,
    max: usize,
) -> Result<(Atom, Vec<u8>), ClipboardError> {
    let (mut ty, mut format, mut count, mut left, mut data) = (0, 0, 0, 0, ptr::null_mut());
    // SAFETY: validate count, format and pointer before reading. Format 32
    // INCR is only a marker. Its untrusted advertised size is never allocated.
    unsafe {
        let status = (c.x.XGetWindowProperty)(
            c.d,
            w,
            p,
            0,
            max.div_ceil(4) as _,
            1,
            AnyPropertyType as _,
            &mut ty,
            &mut format,
            &mut count,
            &mut left,
            &mut data,
        );
        let result = if status != 0 || left != 0 || data.is_null() || count as usize > max {
            Err(ClipboardError("invalid or oversized property".into()))
        } else if format == 8 {
            Ok((
                ty,
                std::slice::from_raw_parts(data, count as usize).to_vec(),
            ))
        } else if format == 32 && ty == c.atom(c"INCR") {
            Ok((ty, vec![]))
        } else {
            Err(ClipboardError("unexpected property format".into()))
        };
        if !data.is_null() {
            (c.x.XFree)(data.cast());
        }
        result
    }
}
impl Clipboard for Selection {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.own(self.0.clipboard, text)
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        self.read(self.0.clipboard)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires X11"]
    fn incremental_roundtrip() {
        let c = Connection::open().unwrap();
        let mut a = Selection::new(c.clone());
        let atom = c.atom(c"RWG_TEST_LARGE_PRIVATE_SELECTION");
        let owner = Rc::get_mut(&mut a.0).unwrap();
        owner.clipboard = atom;
        owner.chunk = 32001;
        let text = "a\u{3042}".repeat(180_000);
        a.set_text(&text).unwrap();
        let reader = std::thread::spawn(move || {
            let b = Selection::new(Connection::open().unwrap());
            b.read(atom)
        });
        let until = Instant::now() + Duration::from_secs(8);
        let mut chunks = 0;
        while !reader.is_finished() {
            assert!(Instant::now() < until);
            // SAFETY: dispatch only tagged events on the owner's display.
            unsafe {
                if (c.x.XPending)(c.d) == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let mut e = std::mem::zeroed();
                (c.x.XNextEvent)(c.d, &mut e);
                match e.get_type() {
                    x11_dl::xlib::SelectionRequest => a.respond(e.selection_request),
                    x11_dl::xlib::PropertyNotify => {
                        if e.property.state == PropertyDelete {
                            chunks += 1;
                        }
                        a.advance(e.property)
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(reader.join().unwrap().unwrap().unwrap(), text);
        assert!(chunks > 20);
        assert!(a.0.sending.borrow().is_empty());
    }
    #[test]
    #[ignore = "requires X11"]
    fn selection_request() {
        let c = Connection::open().unwrap();
        let mut a = Selection::new(c.clone());
        let atom = c.atom(c"RWG_TEST_PRIVATE_SELECTION");
        Rc::get_mut(&mut a.0).unwrap().clipboard = atom;
        let text = "Привет from rwg";
        a.set_text(text).unwrap();
        assert_eq!(a.text().unwrap().as_deref(), Some(text));
        let b = Selection::new(c.clone());
        let (x, d) = (&c.x, c.d);
        // SAFETY: exercise the wire protocol on test-owned hidden windows.
        unsafe {
            (x.XConvertSelection)(d, atom, b.0.utf8, b.0.property, b.0.window, CurrentTime);
            (x.XSync)(d, 0);
            let mut e: XEvent = std::mem::zeroed();
            assert_ne!((x.XCheckTypedEvent)(d, SelectionRequest, &mut e), 0);
            a.respond(e.selection_request);
            (x.XSync)(d, 0);
            assert_ne!((x.XCheckTypedEvent)(d, SelectionNotify, &mut e), 0);
            assert_eq!(e.selection.property, b.0.property);
            let (mut ty, mut format, mut count, mut left, mut p) = (0, 0, 0, 0, ptr::null_mut());
            assert_eq!(
                (x.XGetWindowProperty)(
                    d,
                    b.0.window,
                    b.0.property,
                    0,
                    100,
                    1,
                    b.0.utf8,
                    &mut ty,
                    &mut format,
                    &mut count,
                    &mut left,
                    &mut p
                ),
                0
            );
            assert_eq!((ty, format, count), (b.0.utf8, 8, text.len() as u64));
            assert_eq!(
                std::slice::from_raw_parts(p, count as usize),
                text.as_bytes()
            );
            (x.XFree)(p.cast());
        }
    }
}
