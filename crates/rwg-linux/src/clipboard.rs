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
#[cfg(feature = "system-drag-drop")]
type DragOffer = (Window, Vec<(Atom, Rc<[u8]>)>);
struct Owner {
    #[cfg(feature = "system-drag-drop")]
    drag: RefCell<Option<DragOffer>>,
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
            #[cfg(feature = "system-drag-drop")]
            drag: Default::default(),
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
        if (which == s.clipboard || which == XA_PRIMARY)
            && unsafe { (s.conn.x.XGetSelectionOwner)(s.conn.d, which) } != s.window
        {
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
        #[cfg(feature = "system-drag-drop")]
        let c = &s.conn;
        if r.owner == s.window && (r.selection == s.clipboard || r.selection == XA_PRIMARY) {
            let targets = [s.utf8, s.mime, s.plain];
            self.reply(
                r,
                &targets,
                targets
                    .contains(&r.target)
                    .then(|| self.data(r.selection).borrow().clone()),
            );
        }
        #[cfg(feature = "system-drag-drop")]
        if r.selection == c.atom(c"XdndSelection")
            && let Some((id, items)) = &*s.drag.borrow()
            && r.owner == *id
        {
            let targets = items.iter().map(|i| i.0).collect::<Vec<_>>();
            self.reply(
                r,
                &targets,
                items.iter().find(|i| i.0 == r.target).map(|i| i.1.clone()),
            );
        }
    }
    fn reply(&self, r: XSelectionRequestEvent, targets: &[Atom], text: Option<Rc<[u8]>>) {
        let s = &self.0;
        let c = &s.conn;
        let mut prop = if r.property == 0 {
            r.target
        } else {
            r.property
        };
        if r.target == s.targets {
            let mut list = vec![s.targets];
            list.extend_from_slice(targets);
            c.property32(r.requestor, prop, XA_ATOM, &list);
        } else if let Some(text) = text {
            if text.len() <= s.chunk {
                self.put(r.requestor, prop, r.target, &text);
            } else {
                let mut queue = s.sending.borrow_mut();
                // SAFETY: Xlib initializes attributes on success. Preserve
                // this client's event mask when monitoring a peer.
                unsafe {
                    let mut a = std::mem::zeroed();
                    if queue.len() >= 16
                        || queue
                            .iter()
                            .any(|t| t.window == r.requestor && t.prop == prop)
                        || (c.x.XGetWindowAttributes)(c.d, r.requestor, &mut a) == 0
                    {
                        prop = 0;
                    } else {
                        // Parallel formats share one event mask until the last
                        // INCR stream on this requestor has terminated.
                        let mask =
                            if let Some(first) = queue.iter().find(|t| t.window == r.requestor) {
                                first.mask
                            } else {
                                (c.x.XSelectInput)(
                                    c.d,
                                    r.requestor,
                                    a.your_event_mask | PropertyChangeMask | StructureNotifyMask,
                                );
                                a.your_event_mask
                            };
                        c.property32(r.requestor, prop, s.incr, &[text.len() as _]);
                        queue.push(Transfer {
                            window: r.requestor,
                            prop,
                            target: r.target,
                            bytes: text,
                            offset: 0,
                            expires: Instant::now() + Duration::from_secs(5),
                            mask,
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
        let mut pending = s.sending.borrow_mut();
        let Some(i) = pending
            .iter()
            .position(|t| t.window == e.window && t.prop == e.atom)
        else {
            return;
        };
        let t = &mut pending[i];
        let end = (t.offset + s.chunk).min(t.bytes.len());
        self.put(t.window, t.prop, t.target, &t.bytes[t.offset..end]);
        if end == t.offset {
            self.complete(&mut pending, i);
        } else {
            t.offset = end;
            t.expires = Instant::now() + Duration::from_secs(5);
        }
    }
    fn complete(&self, pending: &mut Vec<Transfer>, i: usize) {
        let t = pending.swap_remove(i);
        if !pending.iter().any(|p| p.window == t.window) {
            // SAFETY: restore only our client's previous event subscription.
            unsafe {
                (self.0.conn.x.XSelectInput)(self.0.conn.d, t.window, t.mask);
            }
        }
    }
    pub fn timeout(&self) -> i32 {
        let mut pending = self.0.sending.borrow_mut();
        let now = Instant::now();
        for i in (0..pending.len()).rev() {
            if pending[i].expires <= now {
                self.complete(&mut pending, i);
            }
        }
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
                if let Some((ty, 8, bytes)) = self.convert(which, target, deadline, LIMIT)?
                    && [s.utf8, s.mime, s.plain, XA_STRING].contains(&ty)
                {
                    return Ok(Some(if ty == XA_STRING {
                        bytes.into_iter().map(char::from).collect()
                    } else {
                        String::from_utf8_lossy(&bytes).into_owned()
                    }));
                }
            }
        }
        Ok(None)
    }
    fn convert(
        &self,
        which: Atom,
        target: Atom,
        deadline: Instant,
        max: usize,
    ) -> Result<Option<Property>, ClipboardError> {
        let s = &self.0;
        let c = &s.conn;
        // SAFETY: conversions are serialized on this hidden UI-thread window.
        // wait checks both XID and event tag before a union field is read.
        unsafe {
            let mut stale = std::mem::zeroed();
            while (c.x.XCheckTypedWindowEvent)(c.d, s.window, SelectionNotify, &mut stale) != 0 {}
            (c.x.XDeleteProperty)(c.d, s.window, s.property);
            (c.x.XConvertSelection)(c.d, which, target, s.property, s.window, CurrentTime);
            let e = self.wait(SelectionNotify, deadline)?.selection;
            if e.selection != which || e.target != target || e.property != s.property {
                return Ok(None);
            }
            while (c.x.XCheckTypedWindowEvent)(c.d, s.window, PropertyNotify, &mut stale) != 0 {}
            let first = property(c, s.window, s.property, max)?;
            if first.0 != s.incr {
                return Ok(Some(first));
            }
            let mut bytes = Vec::new();
            let limit = Instant::now() + Duration::from_secs(5);
            let mut kind = None;
            loop {
                let end = limit.min(Instant::now() + WAIT);
                loop {
                    let p = self.wait(PropertyNotify, end)?.property;
                    if p.atom == s.property && p.state == PropertyNewValue {
                        break;
                    }
                }
                let (ty, bits, chunk) = property(c, s.window, s.property, max - bytes.len())?;
                if kind.replace((ty, bits)).is_some_and(|k| k != (ty, bits)) {
                    return Err(ClipboardError("inconsistent INCR property".into()));
                }
                if chunk.is_empty() {
                    return Ok(Some((ty, bits, bytes)));
                }
                bytes.extend_from_slice(&chunk);
            }
        }
    }
}
type Property = (Atom, u8, Vec<u8>);
pub fn property(
    c: &Connection,
    w: Window,
    p: Atom,
    max: usize,
) -> Result<Property, ClipboardError> {
    let (mut ty, mut format, mut count, mut left, mut data) = (0, 0, 0, 0, ptr::null_mut());
    // SAFETY: validate count, format and pointer before reading. Format 32
    // INCR is only a marker. Its untrusted advertised size is never allocated.
    unsafe {
        let status = (c.x.XGetWindowProperty)(
            c.d,
            w,
            p,
            0,
            max.div_ceil(4).max(1) as _,
            1,
            AnyPropertyType as _,
            &mut ty,
            &mut format,
            &mut count,
            &mut left,
            &mut data,
        );
        let n = count as usize;
        let result = if status != 0 || left != 0 || data.is_null() {
            Err(ClipboardError("invalid or oversized property".into()))
        } else if format == 32 && ty == c.atom(c"INCR") {
            Ok((ty, 32, vec![]))
        } else if !matches!(format, 8 | 16 | 32) || n > max / (format as usize / 8) {
            Err(ClipboardError("unexpected property format or size".into()))
        } else {
            // Xlib expands format 32 to native longs even on LP64.
            let bytes = if format == 32 {
                std::slice::from_raw_parts(data.cast::<libc::c_ulong>(), n)
                    .iter()
                    .flat_map(|v| (*v as u32).to_ne_bytes())
                    .collect()
            } else {
                std::slice::from_raw_parts(data, n * (format as usize / 8)).to_vec()
            };
            Ok((ty, format as u8, bytes))
        };
        if !data.is_null() {
            (c.x.XFree)(data.cast());
        }
        result
    }
}
#[cfg(feature = "data-object")]
mod offers;
#[cfg(feature = "clipboard-watch")]
mod watch;
#[cfg(feature = "clipboard-watch")]
pub use watch::Watch;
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
    fn parallel_streams_restore_mask_after_last_property() {
        let c = Connection::open().unwrap();
        let mut a = Selection::new(c.clone());
        Rc::get_mut(&mut a.0).unwrap().chunk = 4;
        let s = &a.0;
        // SAFETY: the test owns the requestor and all event fields.
        unsafe {
            let w = (c.x.XCreateSimpleWindow)(c.d, c.root(), 0, 0, 1, 1, 0, 0, 0);
            let mask = || {
                let mut attr = std::mem::zeroed();
                assert_ne!((c.x.XGetWindowAttributes)(c.d, w, &mut attr), 0);
                attr.your_event_mask
            };
            for prop in [s.utf8, s.mime] {
                let mut e: XSelectionRequestEvent = std::mem::zeroed();
                e.requestor = w;
                e.selection = s.clipboard;
                e.target = prop;
                e.property = prop;
                a.reply(e, &[], Some(Rc::from(&b"abcdefgh"[..])));
            }
            assert_eq!(s.sending.borrow().len(), 2);
            let mut e: XPropertyEvent = std::mem::zeroed();
            e.state = PropertyDelete;
            e.window = w;
            e.atom = s.mime;
            for expected in [b"abcd".as_slice(), b"efgh", b""] {
                a.advance(e);
                assert_eq!(property(&c, w, s.mime, 4).unwrap().2, expected);
            }
            assert_eq!(s.sending.borrow().len(), 1);
            assert_ne!(mask() & PropertyChangeMask, 0);
            s.sending.borrow_mut()[0].expires = Instant::now();
            assert_eq!(a.timeout(), i32::MAX);
            assert_eq!(mask(), 0);
            (c.x.XDestroyWindow)(c.d, w);
        }
    }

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
            #[cfg(feature = "system-drag-drop")]
            {
                let object = b.offer(atom, None)?;
                let formats = object.formats()?;
                assert_eq!(formats.len(), 3);
                let data = object.read(&formats[0])?;
                assert_eq!((data.ty.as_str(), data.bits), ("UTF8_STRING", 8));
                Ok::<_, ClipboardError>(Some(String::from_utf8(data.bytes.to_vec()).unwrap()))
            }
            #[cfg(not(feature = "system-drag-drop"))]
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
