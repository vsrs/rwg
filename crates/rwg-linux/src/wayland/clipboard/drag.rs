//! One implicit pointer grab per seat. Never invoke application code while
//! borrowing a view or the clipboard (drop handlers may read either).
use super::*;
use rwg_engine::drag_drop::{
    Drag, DragResult, DropError, NativeDropSession,
    source::{LocalOffer, Request},
};
use rwg_geom::Point;
use wl_data_device_manager::DndAction;
mod icon;

#[derive(Default)]
pub(crate) struct Drags {
    incoming: Option<Incoming>,
    outgoing: Option<Outgoing>,
}
struct Incoming {
    window: Window,
    surface: WlSurface,
    serial: u32,
    offer: WlDataOffer,
    mime: String,
    object: DataObject,
    session: NativeDropSession,
    pos: Point,
    accepted: Option<bool>,
}
struct Outgoing {
    window: Window,
    source: WlDataSource,
    drag: Drag,
    object: DataObject,
    local: Option<LocalOffer>,
    marker: String,
    formats: Vec<DataFormat>,
    icon: Option<icon::Icon>,
    awaiting_grab: bool,
    deadline: Option<Instant>,
    local_result: Option<bool>,
}
impl Drags {
    pub(super) fn is_source(&self, source: &WlDataSource) -> bool {
        self.outgoing.as_ref().is_some_and(|o| &o.source == source)
    }
    fn finish(&mut self, result: DragResult) {
        if let Some(o) = self.outgoing.take() {
            o.source.destroy();
            drop(o.icon);
            o.drag.complete(result);
        }
    }
    // A successful start_drag takes the implicit pointer grab and sends
    // leave. A fast release can instead invalidate the serial before the
    // compositor sees start_drag. It may silently ignore the request.
    pub(in crate::wayland) fn pointer_left(&mut self) {
        if let Some(o) = &mut self.outgoing {
            o.awaiting_grab = false;
        }
    }
    pub(in crate::wayland) fn button_released(&mut self) {
        if self.outgoing.as_ref().is_some_and(|o| o.awaiting_grab) {
            self.finish(DragResult::Cancelled);
        }
    }
    pub(in crate::wayland) fn cancel(&mut self) {
        self.incoming = None;
        self.finish(DragResult::Cancelled);
    }
    pub(in crate::wayland) fn prepare(&mut self, wait: &mut crate::event_loop::Wait) {
        if self.incoming.as_ref().is_some_and(|i| !i.window.is_open()) {
            self.incoming = None;
        }
        let Some(o) = &self.outgoing else { return };
        if !o.window.is_open() {
            self.cancel();
        } else if let Some(end) = o.deadline {
            if end <= Instant::now() {
                self.finish(DragResult::Cancelled);
            } else {
                wait.deadline(end.saturating_duration_since(Instant::now()).as_millis() as i32);
            }
        }
    }
}
impl Drop for Drags {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn freeze(drag: &mut Drag) -> Result<(DataObject, Option<LocalOffer>, Vec<DataFormat>), DropError> {
    let (object, local) = drag.materialize()?;
    let formats = object.formats()?;
    if formats.is_empty() && local.is_none() {
        return Err(DropError::Rejected);
    }
    if formats.len() > 1023
        || formats
            .iter()
            .any(|f| !valid_type(&f.target) || f.target.starts_with("application/x-rwg-local-"))
    {
        return Err(DropError::Data("invalid drag formats".into()));
    }
    // Freeze the public bytes before the grab. A delayed clipboard
    // object may expire while the pointer is over another client.
    let frozen = object.snapshot();
    for f in &formats {
        frozen.read(f)?;
    }
    Ok((frozen, local, formats))
}

impl State {
    pub(in crate::wayland) fn start_drag(
        &mut self,
        window: Window,
        origin: WlSurface,
        serial: u32,
        mut request: Request,
    ) {
        let _guard = window::platform_enter();
        let endpoints = {
            let d = self.clipboard.0.borrow();
            d.manager.clone().zip(d.device.clone())
        };
        let Some((manager, device)) = endpoints.filter(|(m, _)| m.version() >= 3) else {
            request.drag.complete(DragResult::Failed(DropError::Data(
                "Wayland drag source requires data device v3".into(),
            )));
            return;
        };
        if self.drags.outgoing.is_some() || !window.is_open() {
            request.drag.complete(DragResult::Cancelled);
            return;
        }
        let (object, local, formats) = match freeze(&mut request.drag) {
            Ok(v) => v,
            Err(e) => {
                request.drag.complete(DragResult::Failed(e));
                return;
            }
        };
        let icon = icon::Icon::new(self, window, &mut request);
        let source = manager.create_data_source(&self.host.qh, ());
        // Match only the active grab on this seat. No local value goes
        // down a pipe, including for a drag with no public representation.
        use std::hash::{BuildHasher, RandomState};
        let marker = format!(
            "application/x-rwg-local-{:016x}",
            RandomState::new().hash_one(serial)
        );
        source.offer(marker.clone());
        for f in &formats {
            source.offer(f.target.clone());
        }
        source.set_actions(DndAction::Copy);
        device.start_drag(
            Some(&source),
            &origin,
            icon.as_ref().map(|i| &i.surface),
            serial,
        );
        if let Some(icon) = &icon {
            icon.show();
        }
        self.drags.outgoing = Some(Outgoing {
            window,
            source,
            drag: request.drag,
            object,
            local,
            marker,
            formats,
            icon,
            awaiting_grab: true,
            deadline: None,
            local_result: None,
        });
    }

    pub(super) fn source_event(&mut self, e: wl_data_source::Event) {
        let _guard = window::platform_enter();
        let Some(o) = &mut self.drags.outgoing else {
            return;
        };
        use wl_data_source::Event::*;
        match e {
            Send { mime_type, fd } => {
                if let Some(f) = o.formats.iter().find(|f| f.target == mime_type)
                    && let Ok(data) = o.object.read(f)
                    && let Ok(t) = Transfer::new(File::from(fd), data.bytes)
                {
                    self.clipboard.0.borrow_mut().writes.push(t);
                }
            }
            DndDropPerformed => {
                o.icon = None;
                o.deadline = Some(Instant::now() + Duration::from_secs(12));
            }
            DndFinished => {
                let copied = o.local_result.unwrap_or(true);
                self.drags.finish(if copied {
                    DragResult::Copy
                } else {
                    DragResult::Cancelled
                });
            }
            Cancelled => self.drags.finish(DragResult::Cancelled),
            _ => (),
        }
    }

    pub(super) fn enter_drag(
        &mut self,
        offer: Option<WlDataOffer>,
        serial: u32,
        surface: WlSurface,
        x: f64,
        y: f64,
    ) {
        let _guard = window::platform_enter();
        self.drags.incoming = None;
        let Some(offer) = offer else { return };
        let mut target = None;
        self.host
            .with_surface(&surface, true, |w, _| target = Some(w));
        let Some(window) = target else { return };
        let (mime, own) = {
            let d = self.clipboard.0.borrow();
            let Some(info) = d.offers.get(&offer) else {
                return;
            };

            let own = self
                .drags
                .outgoing
                .as_ref()
                .filter(|o| o.deadline.is_none() && info.types.contains(&o.marker));
            let mime = info
                .types
                .iter()
                .find(|m| !m.starts_with("application/x-rwg-local-"))
                .or_else(|| own.map(|o| &o.marker));
            let Some(mime) = mime else { return };
            (mime.clone(), own)
        };
        let object = match own {
            Some(o) => o.object.clone(),
            None => match self.clipboard.object(&offer) {
                Ok(o) => o,
                Err(_) => return,
            },
        };
        let session = match own.and_then(|o| o.local.clone()) {
            Some(local) => local.enter(window, object.clone()),
            None => NativeDropSession::prepare(window, object.clone()),
        };
        let Ok(session) = session else {
            offer.accept(serial, None);
            return;
        };
        if offer.version() >= 3 {
            offer.set_actions(DndAction::Copy, DndAction::Copy);
        }
        self.drags.incoming = Some(Incoming {
            window,
            surface,
            offer,
            serial,
            mime,
            object,
            session,
            pos: Point::new(0., 0.),
            accepted: None,
        });
        self.drag_motion(x, y);
    }

    pub(super) fn drag_motion(&mut self, x: f64, y: f64) {
        let _guard = window::platform_enter();
        let Some(i) = &mut self.drags.incoming else {
            return;
        };
        let mut pos = None;
        self.host.with_surface(&i.surface, true, |_, v| {
            let scale = v.factor as f32 / v.scale;
            pos = Some(Point::new(
                x as f32 * scale,
                y as f32 * scale - v.chrome.inset(),
            ));
        });
        let accepted = pos.is_some_and(|p| {
            i.pos = p;
            i.session.over(p, self.input.mods)
        });
        if i.accepted != Some(accepted) {
            i.offer.accept(i.serial, accepted.then(|| i.mime.clone()));
            i.accepted = Some(accepted);
        }
    }

    pub(super) fn end_drop(&mut self, drop: bool) {
        let _guard = window::platform_enter();
        let Some(i) = self.drags.incoming.take() else {
            return;
        };
        if !drop || i.accepted != Some(true) {
            return;
        }
        let v3 = i.offer.version() >= 3;
        if v3
            && !self
                .clipboard
                .0
                .borrow()
                .offers
                .get(&i.offer)
                .is_some_and(|o| o.copy)
        {
            return;
        }
        let own = self
            .drags
            .outgoing
            .as_mut()
            .filter(|o| o.object.native() == i.object.native());
        let accepted = i.session.drop_at(i.object, i.pos, self.input.mods);
        if let Some(o) = own {
            o.local_result = Some(accepted);
        }
        if accepted && v3 {
            i.offer.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_preserves_public_bytes_but_keeps_local_values_private() {
        let obj = DataObject::empty().unwrap();
        obj.set_bytes("application/x-test", &[0, 255]).unwrap();
        let mut drag = Drag::new()
            .data_object(obj.clone())
            .local(42u32)
            .html("<b>test</b>");
        let (saved, local, formats) = freeze(&mut drag).unwrap();
        assert!(local.is_some());
        assert_eq!(formats.len(), 2);
        obj.set_bytes("application/x-test", &[1]).unwrap();
        assert_eq!(&*saved.read(&formats[0]).unwrap().bytes, &[0, 255]);
        assert_eq!(&*saved.read(&formats[1]).unwrap().bytes, b"<b>test</b>");
    }
    #[test]
    fn local_only_is_valid_but_empty_or_control_offers_are_rejected() {
        let (_, local, formats) = freeze(&mut Drag::new().local(5)).unwrap();
        assert!(local.is_some() && formats.is_empty());
        assert!(matches!(freeze(&mut Drag::new()), Err(DropError::Rejected)));
        let o = DataObject::empty().unwrap();
        o.set_bytes("DELETE", b"").unwrap();
        assert!(freeze(&mut Drag::new().data_object(o)).is_err());
    }
}
