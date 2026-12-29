//! Text selection on the UI connection. Outgoing pipes participate in the
//! display wait set. A local paste never waits for our own Send callback.
use super::*;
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
    text: Rc<str>,
    offset: usize,
    deadline: Instant,
}
impl Transfer {
    fn new(file: File, text: Rc<str>) -> io::Result<Self> {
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
            text,
            offset: 0,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }
    fn pending(&mut self) -> bool {
        if Instant::now() >= self.deadline {
            return false;
        }
        match self.file.write(&self.text.as_bytes()[self.offset..]) {
            Ok(n) => {
                self.offset += n;
                n != 0 && self.offset < self.text.len()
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
struct Data {
    conn: Connection,
    q: Q,
    manager: Option<WlDataDeviceManager>,
    device: Option<WlDataDevice>,
    serial: Option<u32>,
    local: Option<(WlDataSource, Rc<str>)>,
    offers: HashMap<WlDataOffer, usize>,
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
        let source = manager.create_data_source(&d.q, ());
        for mime in TYPES {
            source.offer(mime.into())
        }
        device.set_selection(Some(&source), serial);
        if let Some((old, _)) = d.local.replace((source, Rc::from(text))) {
            old.destroy()
        }
        Ok(())
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        let d = self.0.borrow();
        if let Some((_, text)) = &d.local {
            return Ok(Some(text.to_string()));
        }
        let Some(offer) = &d.current else {
            return Ok(None);
        };
        let Some(&mime) = d.offers.get(offer).and_then(|i| TYPES.get(*i)) else {
            return Ok(None);
        };
        let (reader, writer) = io::pipe().map_err(|e| ClipboardError(err(e)))?;
        offer.receive(mime.into(), writer.as_fd());
        drop(writer);
        d.conn.flush().map_err(|e| ClipboardError(err(e)))?;
        read_text(reader)
            .map(Some)
            .map_err(|e| ClipboardError(err(e)))
    }
}
fn read_text(mut reader: io::PipeReader) -> io::Result<String> {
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
            return String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into());
        }
        if bytes.len() + n > LIMIT {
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
        let mut d = s.clipboard.0.borrow_mut();
        if d.device.as_ref() != Some(device) {
            return;
        }
        use wl_data_device::Event::*;
        match e {
            DataOffer { id } => {
                d.offers.insert(id, TYPES.len());
            }
            Selection { id } => {
                let old = std::mem::replace(&mut d.current, id);
                d.remove(old)
            }
            Enter { id, .. } => d.drag = id,
            Leave | Drop => {
                let old = d.drag.take();
                d.remove(old)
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
        if let wl_data_offer::Event::Offer { mime_type } = e
            && let Some(i) = TYPES.iter().position(|t| *t == mime_type)
            && let Some(best) = s.clipboard.0.borrow_mut().offers.get_mut(o)
        {
            *best = (*best).min(i)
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
                d.local = None
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;

    #[test]
    fn large_nonblocking_send_resumes_after_backpressure() {
        let (reader, writer) = io::pipe().unwrap();
        let text: Rc<str> = "rwg\u{e9}".repeat(300_000).into();
        let mut transfer = Transfer::new(File::from(OwnedFd::from(writer)), text.clone()).unwrap();
        assert!(transfer.pending());
        let offset = transfer.offset;
        assert!(offset > 0);
        assert!(transfer.pending());
        assert_eq!(transfer.offset, offset);
        let worker = std::thread::spawn(move || read_text(reader).unwrap());
        while transfer.pending() {
            std::thread::yield_now();
        }
        drop(transfer);
        assert_eq!(worker.join().unwrap(), &*text);
    }

    #[test]
    fn invalid_utf8_is_not_a_partial_paste() {
        let (reader, mut writer) = io::pipe().unwrap();
        writer.write_all(b"hello\xff").unwrap();
        drop(writer);
        assert_eq!(
            read_text(reader).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
