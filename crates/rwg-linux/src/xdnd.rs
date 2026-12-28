//! XDND v3-v5 copy sessions. Enumerate on enter and convert only when requested.
mod source;
use crate::{clipboard::Selection, surface::Connection};
use rwg_engine::{
    Window,
    drag_drop::{DataObject, NativeDropSession},
};
use rwg_geom::Point;
pub use source::Source;
use x11_dl::xlib as x;
pub struct Drag {
    source: x::Window,
    version: u8,
    target: x::Window,
    targets: Option<Vec<x::Atom>>,
    pos: Point,
    session: Option<(NativeDropSession, DataObject)>,
}
impl Drag {
    fn reply(&self, c: &Connection, accepted: bool, finished: bool) {
        let action = if accepted {
            c.atom(c"XdndActionCopy") as _
        } else {
            0
        };
        let mut words = [self.target as _, accepted.into(), 0, 0, 0];
        let message = if finished {
            if self.version >= 5 {
                words[2] = action;
            } else {
                words[1] = 0;
            }
            c"XdndFinished"
        } else {
            words[1] |= 2;
            words[4] = action;
            c"XdndStatus"
        };
        c.message(self.source, self.source, message, words);
    }
    fn position(&mut self, c: &Connection) {
        let accepted = self
            .session
            .as_mut()
            .is_some_and(|(s, _)| s.over(self.pos, Default::default()));
        self.reply(c, accepted, false);
    }
}
#[derive(Default)]
pub struct Receiver(Option<Drag>);
impl Receiver {
    pub fn close(&mut self, id: x::Window) {
        if self
            .0
            .as_ref()
            .is_some_and(|s| s.target == id || s.source == id)
        {
            self.0 = None;
        }
    }
    pub fn event(
        &mut self,
        c: &Connection,
        w: Window,
        scale: f32,
        e: &x::XEvent,
        selection: &Selection,
        outgoing: &Source,
    ) {
        if e.get_type() != x::ClientMessage {
            return;
        }
        // SAFETY: read the client message only after checking its tag.
        let msg = unsafe { e.client_message };
        if msg.format != 32 {
            return;
        }
        let target = msg.window;
        let ty = msg.message_type;
        let data = msg.data.as_longs();
        let source = data[0] as x::Window;
        if ty == c.atom(c"XdndEnter") {
            let version = (data[1] >> 24) as u8;
            if source == 0 || !(3..=5).contains(&version) {
                return;
            }
            let targets = if data[1] & 1 == 0 {
                data[2..]
                    .iter()
                    .filter(|v| **v != 0)
                    .map(|v| *v as x::Atom)
                    .collect()
            } else {
                c.read32(source, c.atom(c"XdndTypeList"), x::XA_ATOM)
            };
            self.0 = Some(Drag {
                source,
                version,
                target,
                targets: Some(targets),
                pos: Point::new(0., 0.),
                session: None,
            });
            return;
        }
        let Some(d) = &mut self.0 else { return };
        if source != d.source || target != d.target {
            return;
        }
        if ty == c.atom(c"XdndLeave") {
            self.0 = None;
        } else if ty == c.atom(c"XdndPosition") {
            let (x, y) = c.origin(target);
            d.pos = Point::new(
                ((data[2] >> 16) as i16 as i32 - x) as f32 / scale,
                (data[2] as i16 as i32 - y) as f32 / scale,
            );
            if let Some(targets) = d.targets.take() {
                let local = outgoing.local(source, target);
                let object = local.as_ref().map(|(obj, _)| obj.clone()).or_else(|| {
                    selection
                        .offer(c.atom(c"XdndSelection"), Some(targets))
                        .ok()
                });
                if let Some(obj) = object {
                    let session = match local {
                        Some((_, Some(payload))) => payload.enter(w, obj.clone()),
                        _ => NativeDropSession::prepare(w, obj.clone()),
                    };
                    if let Ok(session) = session {
                        d.session = Some((session, obj));
                    }
                }
            }
            d.position(c);
        } else if ty == c.atom(c"XdndDrop") {
            let accepted = d
                .session
                .take()
                .is_some_and(|(s, obj)| s.drop_at(obj, d.pos, Default::default()));
            d.reply(c, accepted, true);
            self.0 = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn paths(data: &[u8]) -> Option<DataObject> {
        let obj = DataObject::empty().ok()?;
        obj.set_bytes("text/uri-list", data).ok()?;
        obj.files().ok()?;
        Some(obj)
    }
    #[test]
    fn local_only() {
        let files = paths(b"# test\r\nfile:///tmp/a%20b\r\nfile:///tmp/%D1%8F\r\n")
            .unwrap()
            .files()
            .unwrap();
        assert_eq!(files[0].name, "a b");
        assert_eq!(files[1].name, "\u{44f}");
        for data in [
            "file://server/path",
            "https://example.org",
            "file:///tmp/%00",
            "relative",
        ] {
            assert!(paths(data.as_bytes()).is_none());
        }
    }
}
