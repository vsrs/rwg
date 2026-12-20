//! XDND v5 copy target. The built-in handler needs a preview on enter, so
//! request the URI list on the first position and reply when it arrives.
//! Never claim a move or ask the sender to delete its source.
use crate::{clipboard::property, surface::Connection};
use rwg_engine::{
    Url, Window,
    drag_drop::{DataObject, NativeDropSession},
};
use rwg_geom::Point;
use std::time::{Duration, Instant};
use x11_dl::xlib as x;

fn paths(bytes: &[u8]) -> Option<DataObject> {
    let list = std::str::from_utf8(bytes).ok()?;
    let paths = list
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let url = Url::parse(l).ok()?;
            if url.scheme() != "file"
                || url.host().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            url.to_file_path().ok()
        })
        .take(4097)
        .collect::<Option<Vec<_>>>()?;
    if paths.is_empty() || paths.len() > 4096 {
        return None;
    }
    DataObject::from_local_paths(paths).ok()
}
pub struct Drag {
    source: x::Window,
    target: x::Window,
    supported: bool,
    pending: Option<Instant>,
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
            words[2] = action;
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
    pub fn timeout(&mut self, c: &Connection) -> i32 {
        if let Some(d) = &mut self.0
            && let Some(start) = d.pending
        {
            if start.elapsed() < Duration::from_secs(2) {
                return 100;
            }
            d.reply(c, false, false);
            self.0 = None;
        }
        i32::MAX
    }
    pub fn event(
        &mut self,
        c: &Connection,
        w: Window,
        target: x::Window,
        scale: f32,
        e: &x::XEvent,
    ) {
        if e.get_type() == x::SelectionNotify {
            // SAFETY: this is a SelectionNotify event for our target.
            let ev = unsafe { e.selection };
            if let Some(d) = &mut self.0
                && d.target == target
                && ev.selection == c.atom(c"XdndSelection")
                && ev.target == c.atom(c"text/uri-list")
                && d.pending.take().is_some()
            {
                if ev.property == c.atom(c"RWG_DROP")
                    && let Ok((kind, data)) = property(c, target, ev.property, 4 * 1024 * 1024)
                    && kind == ev.target
                    && let Some(obj) = paths(&data)
                    && let Ok(session) = NativeDropSession::prepare(w, obj.clone())
                {
                    d.session = Some((session, obj));
                }
                d.supported = false;
                d.position(c);
            }
            return;
        }
        if e.get_type() != x::ClientMessage {
            return;
        }
        // SAFETY: read the client message only after checking its tag.
        let msg = unsafe { e.client_message };
        if msg.format != 32 {
            return;
        }
        let ty = msg.message_type;
        let data = msg.data.as_longs();
        let source = data[0] as x::Window;
        if ty == c.atom(c"XdndEnter") {
            let uri = c.atom(c"text/uri-list");
            let supported = if data[1] & 1 == 0 {
                data[2..].contains(&(uri as _))
            } else {
                c.read32(source, c.atom(c"XdndTypeList"), x::XA_ATOM)
                    .contains(&uri)
            };
            self.0 = Some(Drag {
                source,
                target,
                supported,
                pending: None,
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
            if d.pending.is_some() {
                return;
            }
            if d.supported {
                d.pending = Some(Instant::now());
                // SAFETY: request conversion to a private property on our own window.
                unsafe {
                    (c.x.XConvertSelection)(
                        c.d,
                        c.atom(c"XdndSelection"),
                        c.atom(c"text/uri-list"),
                        c.atom(c"RWG_DROP"),
                        target,
                        data[3] as _,
                    );
                    (c.x.XFlush)(c.d);
                }
            } else {
                d.position(c);
            }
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
