//! X Present MSC notifications drive the engine's frame clock without
//! blocking the UI thread in a wait for vertical blank.
use crate::surface::Connection;
use std::rc::Rc;
use x11_dl::{xlib as x, xpresent as p};

pub(crate) struct Present {
    api: p::Xpresent,
    opcode: i32,
}
impl Present {
    pub fn open(c: &Connection) -> Option<Self> {
        let api = p::Xpresent::open().ok()?;
        let (mut opcode, mut base, mut error) = (0, 0, 0);
        // SAFETY: QueryExtension installs the cookie decoder on this Display.
        if unsafe { (api.XPresentQueryExtension)(c.d, &mut opcode, &mut base, &mut error) } == 0 {
            return None;
        }
        Some(Self { api, opcode })
    }
    pub fn completion(
        &self,
        c: &Connection,
        e: &mut x::XEvent,
    ) -> Option<p::XPresentCompleteNotifyEvent> {
        if e.get_type() != x::GenericEvent {
            return None;
        }
        // SAFETY: match the extension and subtype before claiming the cookie.
        // Copy the fixed-size event before releasing its backing storage.
        unsafe {
            let cookie = &mut e.generic_event_cookie;
            if cookie.extension != self.opcode
                || cookie.evtype != p::PresentCompleteNotify
                || (c.x.XGetEventData)(c.d, cookie) == 0
            {
                return None;
            }
            let event = cookie
                .data
                .cast::<p::XPresentCompleteNotifyEvent>()
                .as_ref()
                .copied();
            (c.x.XFreeEventData)(c.d, cookie);
            event.filter(|v| v.kind == p::PresentCompleteKindNotifyMSC as u8)
        }
    }
}

pub(crate) struct Subscription {
    conn: Rc<Connection>,
    window: x::Window,
    id: x::XID,
    serial: u32,
    pub pending: bool,
}
impl Subscription {
    pub fn new(c: &Rc<Connection>, window: x::Window) -> Option<Self> {
        let present = c.present.get_or_init(|| Present::open(c)).as_ref()?;
        // SAFETY: this subscription is dropped before its window.
        let id = unsafe {
            (present.api.XPresentSelectInput)(c.d, window, p::PresentCompleteNotifyMask as _)
        };
        (id != 0).then(|| Self {
            conn: c.clone(),
            window,
            id,
            serial: 0,
            pending: false,
        })
    }
    fn api(&self) -> &p::Xpresent {
        &self.conn.present.get().unwrap().as_ref().unwrap().api
    }
    pub fn request(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.pending = true;
        // SAFETY: divisor one selects the next MSC, including after idle
        // or a monitor switch. XPending flushes before the host polls.
        unsafe {
            (self.api().XPresentNotifyMSC)(self.conn.d, self.window, self.serial, 0, 1, 0);
        }
    }
    pub fn complete(&mut self, e: &p::XPresentCompleteNotifyEvent) -> bool {
        if self.pending
            && e.window == self.window
            && x::XID::from(e.eid) == self.id
            && e.serial_number == self.serial
        {
            self.pending = false;
            return true;
        }
        false
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        // SAFETY: this subscription owns the event id on the live window.
        unsafe {
            (self.api().XPresentFreeInput)(self.conn.d, self.window, self.id);
        }
    }
}
