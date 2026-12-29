//! Clipboard and drag offers on the UI connection. Outgoing pipes participate in the
//! display wait set. A local paste never waits for our own Send callback.
use super::*;
#[cfg(feature = "data-object")]
use rwg_clipboard::{DataFormat, DataObject, SelectionData};
#[cfg(feature = "system-drag-drop")]
mod drag;
#[cfg(feature = "system-drag-drop")]
pub(super) use drag::Drags;
use std::{
    fs::File,
    io::{self, Read, Write},
};
use wl_data_device::WlDataDevice;
use wl_data_device_manager::WlDataDeviceManager;
use wl_data_offer::WlDataOffer;
use wl_data_source::WlDataSource;
const TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
const LIMIT: usize = 64 * 1024 * 1024;
type Q = QueueHandle<State>;
struct Transfer {
    file: File,
    bytes: Rc<[u8]>,
    offset: usize,
    deadline: Instant,
}
impl Transfer {
    fn new(file: File, bytes: Rc<[u8]>) -> io::Result<Self> {
        let fd = file.as_raw_fd();
        // SAFETY: this transfer owns the live descriptor. Preserve existing flags.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self {
            file,
            bytes,
            offset: 0,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }
    fn pending(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            return false;
        }
        match self.file.write(&self.bytes[self.offset..]) {
            Ok(n) => {
                self.offset += n;
                n != 0 && self.offset < self.bytes.len()
            }
            Err(e) => matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ),
        }
    }
}
#[derive(Clone)]
pub(super) struct Selection(Rc<RefCell<Data>>);
#[derive(Default)]
struct Offer {
    text: Option<usize>,
    #[cfg(feature = "data-object")]
    types: Vec<String>,
    #[cfg(feature = "system-drag-drop")]
    copy: bool,
}
impl Offer {
    fn add(&mut self, mime: String) {
        if let Some(i) = TYPES.iter().position(|&t| t == mime) {
            self.text = Some(self.text.map_or(i, |old| old.min(i)));
        }
        #[cfg(feature = "data-object")]
        if self.types.len() < 1024 && valid_type(&mime) && !self.types.contains(&mime) {
            self.types.push(mime);
        }
    }
}

#[cfg(feature = "data-object")]
fn valid_type(name: &str) -> bool {
    // GTK and XWayland may advertise control requests next to real
    // representations. In particular, never read DELETE while snapshotting.
    !name.is_empty()
        && name.len() <= 1024
        && !name.contains('\0')
        && !matches!(
            name,
            "DELETE"
                | "TARGETS"
                | "MULTIPLE"
                | "SAVE_TARGETS"
                | "INSERT_SELECTION"
                | "INSERT_PROPERTY"
                | "INCR"
        )
}

struct Data {
    conn: Connection,
    q: Q,
    manager: Option<WlDataDeviceManager>,
    device: Option<WlDataDevice>,
    serial: Option<u32>,
    local: Option<(WlDataSource, Rc<[u8]>)>,
    offers: HashMap<WlDataOffer, Offer>,
    current: Option<WlDataOffer>,
    drag: Option<WlDataOffer>,
    writes: Vec<Transfer>,
}
impl Data {
    fn remove(&mut self, o: Option<WlDataOffer>) {
        if let Some(o) = o {
            self.offers.remove(&o);
            o.destroy()
        }
    }
}
impl Selection {
    pub fn new(conn: Connection, q: Q, manager: Option<WlDataDeviceManager>) -> Self {
        Self(Rc::new(RefCell::new(Data {
            conn,
            q,
            manager,
            device: None,
            serial: None,
            local: None,
            offers: Default::default(),
            current: None,
            drag: None,
            writes: vec![],
        })))
    }
    #[cfg(feature = "data-object")]
    pub fn install(&self) {
        let weak = Rc::downgrade(&self.0);
        rwg_clipboard::install_selection(move || {
            let state = weak
                .upgrade()
                .ok_or_else(|| ClipboardError("Wayland host closed".into()))?;
            let selection = Selection(state);
            let d = selection.0.borrow();
            if let Some((source, _)) = &d.local {
                // A pipe here would wait for a Send event on this very thread.
                let source = source.clone();
                let weak = Rc::downgrade(&selection.0);
                return Ok(DataObject::delayed(
                    TYPES
                        .map(|name| DataFormat {
                            atom: 0,
                            target: name.into(),
                        })
                        .into(),
                    move |f, max| {
                        let owner = weak.upgrade().ok_or_else(expired)?;
                        let d = owner.borrow();
                        let (_, bytes) = d
                            .local
                            .as_ref()
                            .filter(|(s, _)| s == &source)
                            .ok_or_else(expired)?;
                        if bytes.len() > max {
                            return Err(ClipboardError("selection exceeds read limit".into()));
                        }
                        Ok(SelectionData {
                            ty: f.target.clone(),
                            bits: 8,
                            bytes: bytes.clone(),
                        })
                    },
                ));
            }
            match &d.current {
                Some(offer) => selection.object(offer),
                None => DataObject::empty(),
            }
        });
    }

    #[cfg(feature = "data-object")]
    fn object(&self, offer: &WlDataOffer) -> Result<DataObject, ClipboardError> {
        let d = self.0.borrow();
        let formats = d
            .offers
            .get(offer)
            .ok_or_else(expired)?
            .types
            .iter()
            .filter(|name| !name.starts_with("application/x-rwg-local-"))
            .map(|name| DataFormat {
                atom: 0,
                target: name.clone(),
            })
            .collect();
        let weak = Rc::downgrade(&self.0);
        let offer = offer.clone();
        Ok(DataObject::delayed(formats, move |f, max| {
            let owner = weak.upgrade().ok_or_else(expired)?;
            let d = owner.borrow();
            if !d.offers.contains_key(&offer) {
                return Err(expired());
            }
            let bytes = receive(&d.conn, &offer, &f.target, max)?;
            Ok(SelectionData {
                ty: f.target.clone(),
                bits: 8,
                bytes: bytes.into(),
            })
        }))
    }

    pub fn seat(&self, seat: &wl_seat::WlSeat) {
        let mut d = self.0.borrow_mut();
        d.device = d
            .manager
            .as_ref()
            .map(|m| m.get_data_device(seat, &d.q, ()));
    }
    pub fn serial(&self, serial: u32) {
        self.0.borrow_mut().serial = Some(serial)
    }
    pub fn lost_focus(&self) {
        let mut d = self.0.borrow_mut();
        if let Some(offer) = d.current.take() {
            d.remove(Some(offer));
            if d.local.is_none() {
                // Invalidate delayed reads. Focus loss alone is not a copy.
                #[cfg(any(feature = "data-object", feature = "clipboard-watch"))]
                rwg_clipboard::ClipboardVersion::changed();
            }
        }
        d.serial = None;
    }
    pub fn disconnect(&self) {
        let mut d = self.0.borrow_mut();
        if let Some(device) = d.device.take()
            && device.version() >= 2
        {
            device.release()
        }
        if let Some((source, _)) = d.local.take() {
            source.destroy()
        }
        for (o, _) in d.offers.drain() {
            o.destroy()
        }
        d.serial = None;
        d.current = None;
        d.drag = None;
        d.writes.clear();
        changed();
    }
    pub fn prepare(&self, wait: &mut crate::event_loop::Wait) {
        let mut d = self.0.borrow_mut();
        d.writes.retain_mut(Transfer::pending);
        for transfer in &d.writes {
            wait.writers.push(transfer.file.as_raw_fd());
            wait.deadline(
                transfer
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as i32,
            );
        }
    }
}
impl Clipboard for Selection {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let mut d = self.0.borrow_mut();
        let (Some(manager), Some(device), Some(serial)) = (&d.manager, &d.device, d.serial) else {
            return Err(ClipboardError(
                "Wayland selection needs a seat and input serial".into(),
            ));
        };
        if text.len() > LIMIT {
            return Err(ClipboardError("selection exceeds 64 MiB".into()));
        }
        let source = manager.create_data_source(&d.q, ());
        for mime in TYPES {
            source.offer(mime.into())
        }
        device.set_selection(Some(&source), serial);
        if let Some((old, _)) = d.local.replace((source, Rc::from(text.as_bytes()))) {
            old.destroy()
        }
        let old = d.current.take();
        d.remove(old);
        changed();
        Ok(())
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        let d = self.0.borrow();
        if let Some((_, text)) = &d.local {
            return Ok(Some(String::from_utf8_lossy(text).into_owned()));
        }
        let Some(offer) = &d.current else {
            return Ok(None);
        };
        let Some(mime) = d.offers.get(offer).and_then(|o| o.text) else {
            return Ok(None);
        };
        String::from_utf8(receive(&d.conn, offer, TYPES[mime], LIMIT)?)
            .map(Some)
            .map_err(|e| ClipboardError(err(e)))
    }
}
#[cfg(feature = "data-object")]
fn expired() -> ClipboardError {
    ClipboardError("Wayland offer expired".into())
}

fn changed() {
    #[cfg(any(feature = "data-object", feature = "clipboard-watch"))]
    rwg_clipboard::ClipboardVersion::changed();
    #[cfg(feature = "clipboard-watch")]
    window::clipboard_changed();
}

fn receive(
    conn: &Connection,
    offer: &WlDataOffer,
    mime: &str,
    max: usize,
) -> Result<Vec<u8>, ClipboardError> {
    let (reader, writer) = io::pipe().map_err(|e| ClipboardError(err(e)))?;
    offer.receive(mime.into(), writer.as_fd());
    drop(writer);
    conn.flush().map_err(|e| ClipboardError(err(e)))?;
    read_bytes(reader, max.min(LIMIT)).map_err(|e| ClipboardError(err(e)))
}

fn read_bytes(mut reader: io::PipeReader, max: usize) -> io::Result<Vec<u8>> {
    let end = Instant::now() + Duration::from_secs(2);
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let ms = end.saturating_duration_since(Instant::now()).as_millis() as i32;
        let mut fd = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: a single borrowed pipe, with no competing reader.
        let rc = unsafe { libc::poll(&mut fd, 1, ms) };
        if rc == 0 || ms == 0 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if rc < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(bytes);
        }
        if bytes.len() + n > max {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        bytes.extend_from_slice(&buf[..n])
    }
}
wayland_client::delegate_noop!(State:ignore WlDataDeviceManager);
impl Dispatch<WlDataDevice, ()> for State {
    wayland_client::event_created_child!(State,WlDataDevice,[0=>(WlDataOffer,())]);
    fn event(
        s: &mut Self,
        device: &WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        if s.clipboard.0.borrow().device.as_ref() != Some(device) {
            return;
        }
        use wl_data_device::Event::*;
        match e {
            DataOffer { id } => {
                s.clipboard
                    .0
                    .borrow_mut()
                    .offers
                    .insert(id, Offer::default());
            }
            Selection { id } => {
                let mut d = s.clipboard.0.borrow_mut();
                let old = std::mem::replace(&mut d.current, id);
                d.remove(old);
                if d.local.is_none() {
                    changed();
                }
            }
            Enter {
                id,
                serial,
                surface,
                x,
                y,
            } => {
                {
                    let mut d = s.clipboard.0.borrow_mut();
                    let old = std::mem::replace(&mut d.drag, id.clone());
                    d.remove(old);
                }
                #[cfg(feature = "system-drag-drop")]
                s.enter_drag(id, serial, surface, x, y);
                #[cfg(not(feature = "system-drag-drop"))]
                let _ = (serial, surface, x, y);
            }
            #[cfg(feature = "system-drag-drop")]
            Motion { x, y, .. } => s.drag_motion(x, y),
            Leave | Drop => {
                #[cfg(feature = "system-drag-drop")]
                s.end_drop(matches!(e, Drop));
                let mut d = s.clipboard.0.borrow_mut();
                let old = d.drag.take();
                d.remove(old);
            }
            _ => {}
        }
    }
}
impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        s: &mut Self,
        o: &WlDataOffer,
        e: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        let mut d = s.clipboard.0.borrow_mut();
        let Some(offer) = d.offers.get_mut(o) else {
            return;
        };
        match e {
            wl_data_offer::Event::Offer { mime_type } => offer.add(mime_type),
            #[cfg(feature = "system-drag-drop")]
            wl_data_offer::Event::Action { dnd_action } => {
                offer.copy = dnd_action
                    == wayland_client::WEnum::Value(wl_data_device_manager::DndAction::Copy)
            }
            _ => (),
        }
    }
}
impl Dispatch<WlDataSource, ()> for State {
    fn event(
        s: &mut Self,
        source: &WlDataSource,
        e: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        #[cfg(feature = "system-drag-drop")]
        if s.drags.is_source(source) {
            s.source_event(e);
            return;
        }
        let mut d = s.clipboard.0.borrow_mut();
        let Some((current, text)) = &d.local else {
            return;
        };
        if source != current {
            return;
        }
        match e {
            wl_data_source::Event::Send { mime_type, fd }
                if TYPES.contains(&mime_type.as_str()) =>
            {
                if let Ok(t) = Transfer::new(File::from(fd), text.clone()) {
                    d.writes.push(t)
                }
            }
            wl_data_source::Event::Cancelled => {
                source.destroy();
                d.local = None;
                #[cfg(any(feature = "data-object", feature = "clipboard-watch"))]
                rwg_clipboard::ClipboardVersion::changed();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;

    #[cfg(all(feature = "data-object", feature = "clipboard-watch"))]
    #[test]
    #[ignore = "requires an isolated Wayland compositor with a keyboard seat"]
    fn clipboard_versions_expire_and_local_reads_do_not_wait_for_send() {
        if std::env::var("RWG_CI_DISPLAY").as_deref() != Ok("isolated") {
            return;
        }
        use rwg_clipboard::ClipboardVersion;
        let mut session = super::super::Session::connect().unwrap();
        let host = session.state.host.clone();
        let mut selection = session.state.clipboard.clone();
        selection.install();
        let changes = Rc::new(Cell::new(0));
        let seen = changes.clone();
        let id = Window::builder()
            .size(260., 160.)
            .html("<div>Clipboard</div>")
            .on_ready(move |_, doc| {
                doc.on(
                    doc.body(),
                    rwg_engine::EventKind::ClipboardChange,
                    move |_, _| seen.set(seen.get() + 1),
                );
            })
            .open();
        assert!(window::start_loop());
        window::set_platform(host.clone());
        let tick = || {
            let _guard = window::platform_enter();
            host.views.borrow()[&id]
                .borrow_mut()
                .tick(&host, id)
                .unwrap();
        };
        for _ in 0..100 {
            session.events.roundtrip(&mut session.state).unwrap();
            tick();
            if selection.0.borrow().serial.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let count = changes.get();
        selection.set_text("one").unwrap();
        let first = DataObject::from_clipboard().unwrap();
        let f = first.formats().unwrap().remove(0);
        let version = ClipboardVersion::current();
        assert_eq!(&*first.read(&f).unwrap().bytes, b"one");
        tick();
        assert!(changes.get() > count);
        selection.set_text("two").unwrap();
        assert_ne!(version, ClipboardVersion::current());
        assert!(first.read(&f).is_err());
        assert_eq!(selection.text().unwrap().as_deref(), Some("two"));
        id.close();
    }

    #[test]
    fn large_nonblocking_send_resumes_after_backpressure() {
        let (reader, writer) = io::pipe().unwrap();
        let text: Rc<[u8]> = "rwg\u{e9}".repeat(300_000).into_bytes().into();
        let mut transfer = Transfer::new(File::from(OwnedFd::from(writer)), text.clone()).unwrap();
        assert!(transfer.pending());
        let offset = transfer.offset;
        assert!(offset > 0);
        assert!(transfer.pending());
        assert_eq!(transfer.offset, offset);
        let worker = std::thread::spawn(move || read_bytes(reader, LIMIT).unwrap());
        while transfer.pending() {
            std::thread::yield_now();
        }
        drop(transfer);
        assert_eq!(worker.join().unwrap(), &*text);
    }

    #[test]
    fn binary_transfers_are_bounded_and_lossless() {
        for n in [5, 6] {
            let (reader, mut writer) = io::pipe().unwrap();
            writer.write_all(b"hello\xff").unwrap();
            drop(writer);
            let result = read_bytes(reader, n);
            if n == 5 {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::FileTooLarge);
            } else {
                assert_eq!(result.unwrap(), b"hello\xff");
            }
        }
    }
    #[cfg(feature = "data-object")]
    #[test]
    fn enumeration_omits_control_requests_and_duplicates() {
        let mut o = Offer::default();
        for mime in [
            "text/html",
            "DELETE",
            "image/png",
            "image/png",
            "INCR",
            "text/uri-list",
            "application/x-test",
            "",
        ] {
            o.add(mime.into());
        }
        assert_eq!(
            o.types,
            [
                "text/html",
                "image/png",
                "text/uri-list",
                "application/x-test"
            ]
        );
        assert!(o.text.is_none());
    }

    #[test]
    fn text_preference_is_independent_of_offer_order() {
        let mut o = Offer::default();
        for t in [
            "text/plain",
            "image/png",
            "image/png",
            TYPES[0],
            "UTF8_STRING",
        ] {
            o.add(t.into());
        }
        assert_eq!(o.text, Some(0));
        #[cfg(feature = "data-object")]
        assert_eq!(o.types.len(), 4);
    }
}
