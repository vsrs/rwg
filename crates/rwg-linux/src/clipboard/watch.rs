use super::*;
use std::cell::Cell;
use x11_dl::xfixes;

pub struct Watch {
    event: Option<i32>,
    last: Cell<Window>,
    next: Cell<Instant>,
}
impl Watch {
    pub fn new(selection: &Selection) -> Self {
        let s = &selection.0;
        let c = &s.conn;
        let event = xfixes::Xlib::open().ok().and_then(|fixes| {
            let (mut base, mut error) = (0, 0);
            // SAFETY: query this live display before selecting ownership,
            // window destruction and client close events on our private XID.
            unsafe {
                if (fixes.XFixesQueryExtension)(c.d, &mut base, &mut error) == 0 {
                    return None;
                }
                (fixes.XFixesSelectSelectionInput)(c.d, s.window, s.clipboard, 7);
            }
            Some(base)
        });
        // SAFETY: query the current owner without converting clipboard data.
        let owner = unsafe { (c.x.XGetSelectionOwner)(c.d, s.clipboard) };
        Self {
            event,
            last: Cell::new(owner),
            next: Cell::new(Instant::now()),
        }
    }
    fn changed() {
        rwg_clipboard::ClipboardVersion::changed();
        rwg_engine::window::clipboard_changed();
    }
    pub fn event(&self, ty: i32) -> bool {
        if self.event != Some(ty) {
            return false;
        }
        Self::changed();
        true
    }
    pub fn timeout(&self, selection: &Selection) -> i32 {
        if self.event.is_some() {
            return i32::MAX;
        }
        let now = Instant::now();
        if self.next.get() <= now {
            let s = &selection.0;
            // SAFETY: polling is only needed on displays without XFixes.
            let owner = unsafe { (s.conn.x.XGetSelectionOwner)(s.conn.d, s.clipboard) };
            if self.last.replace(owner) != owner {
                Self::changed()
            }
            self.next.set(now + Duration::from_millis(250));
        }
        self.next.get().saturating_duration_since(now).as_millis() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_clipboard::ClipboardVersion;
    #[test]
    #[ignore = "requires X11 with XFixes"]
    fn same_owner_new_selection_changes_version() {
        let c = Connection::open().unwrap();
        let mut selection = Selection::new(c.clone());
        Rc::get_mut(&mut selection.0).unwrap().clipboard = c.atom(c"RWG_TEST_WATCH_PRIVATE");
        let watch = Watch::new(&selection);
        for text in ["first", "second"] {
            let version = ClipboardVersion::current();
            selection.set_text(text).unwrap();
            let event = selection
                .wait(watch.event.expect("XFixes"), Instant::now() + WAIT)
                .unwrap();
            assert!(watch.event(event.get_type()));
            assert_ne!(version, ClipboardVersion::current());
        }
    }
}
