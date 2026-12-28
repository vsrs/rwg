use super::*;
use rwg_clipboard::{ClipboardVersion, DataFormat, DataObject, SelectionData};
use std::ffi::CStr;

impl Connection {
    fn atom_name(&self, id: Atom) -> Option<String> {
        if id == 0 {
            return None;
        }
        // SAFETY: Xlib returns a NUL-terminated allocation or null.
        unsafe {
            let name = (self.x.XGetAtomName)(self.d, id);
            if name.is_null() {
                return None;
            }
            let text = CStr::from_ptr(name).to_string_lossy().into_owned();
            (self.x.XFree)(name.cast());
            Some(text)
        }
    }
}
impl Selection {
    pub fn install(&self) {
        let weak = Rc::downgrade(&self.0);
        ClipboardVersion::install_owner(move || {
            weak.upgrade().map_or(0, |s| {
                let atom = s.clipboard;
                Selection(s).owner(atom)
            })
        });
        let weak = Rc::downgrade(&self.0);
        rwg_clipboard::install_selection(move || {
            let owner = weak
                .upgrade()
                .ok_or_else(|| ClipboardError("X11 host closed".into()))?;
            let atom = owner.clipboard;
            Selection(owner).offer(atom, None)
        });
    }
    pub fn owner(&self, which: Atom) -> Window {
        let c = &self.0.conn;
        // SAFETY: the display remains live for the duration of this query.
        unsafe { (c.x.XGetSelectionOwner)(c.d, which) }
    }
    pub fn offer(
        &self,
        which: Atom,
        targets: Option<Vec<Atom>>,
    ) -> Result<DataObject, ClipboardError> {
        let s = &self.0;
        let owner = self.owner(which);
        let version = (which == s.clipboard).then(ClipboardVersion::current);
        let c = &s.conn;
        let targets = if let Some(list) = targets {
            list
        } else if owner == 0 {
            vec![]
        } else if owner == s.window {
            vec![s.utf8, s.mime, s.plain]
        } else {
            let Some((XA_ATOM, 32, raw)) =
                self.convert(which, s.targets, Instant::now() + WAIT, 4096)?
            else {
                return Err(ClipboardError(
                    "clipboard owner did not supply TARGETS".into(),
                ));
            };
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|v| u32::from_ne_bytes(*v) as Atom)
                .collect()
        };
        let formats = targets
            .into_iter()
            .filter_map(|id| {
                let target = c.atom_name(id)?;
                // Never issue a destructive or protocol-control conversion as a data read.
                if matches!(
                    target.as_str(),
                    "TARGETS"
                        | "MULTIPLE"
                        | "SAVE_TARGETS"
                        | "DELETE"
                        | "INSERT_SELECTION"
                        | "INSERT_PROPERTY"
                        | "INCR"
                ) {
                    return None;
                }
                Some(DataFormat {
                    atom: id as u32,
                    target,
                })
            })
            .collect();
        let selection = self.clone();
        Ok(DataObject::delayed(formats, move |f, max| {
            let s = &selection.0;
            let valid = || {
                owner != 0
                    && version.map_or_else(
                        || selection.owner(which) == owner,
                        |v| v == ClipboardVersion::current(),
                    )
            };
            if !valid() {
                return Err(ClipboardError("selection owner changed".into()));
            }
            if owner == s.window {
                return Ok(SelectionData {
                    ty: f.target.clone(),
                    bits: 8,
                    bytes: s.text.borrow().clone(),
                });
            }
            let (ty, bits, bytes) = selection
                .convert(which, f.atom.into(), Instant::now() + WAIT, max)?
                .filter(|_| valid())
                .ok_or_else(|| ClipboardError("selection conversion failed".into()))?;
            Ok(SelectionData {
                ty: s.conn.atom_name(ty).unwrap_or_default(),
                bits,
                bytes: bytes.into(),
            })
        }))
    }
    #[cfg(feature = "system-drag-drop")]
    pub fn start_drag(&self, id: Window, object: &DataObject) -> Result<Vec<Atom>, ClipboardError> {
        let c = &self.0.conn;
        let mut items = Vec::new();
        for f in object.formats()? {
            let name = std::ffi::CString::new(f.target.as_str())
                .map_err(|_| ClipboardError("invalid target".into()))?;
            items.push((c.atom(&name), object.read(&f)?.bytes));
        }
        let targets = items.iter().map(|i| i.0).collect();
        let which = c.atom(c"XdndSelection");
        // SAFETY: the host owns id until the source is closed.
        unsafe {
            (c.x.XSetSelectionOwner)(c.d, which, id, CurrentTime);
        }
        if self.owner(which) != id {
            return Err(ClipboardError("cannot own XdndSelection".into()));
        }
        self.0.drag.replace(Some((id, items)));
        Ok(targets)
    }
    #[cfg(feature = "system-drag-drop")]
    pub fn end_drag(&self) {
        let c = &self.0.conn;
        let which = c.atom(c"XdndSelection");
        if let Some((id, _)) = self.0.drag.take()
            && self.owner(which) == id
        {
            // SAFETY: release only the selection still owned by this drag.
            unsafe {
                (c.x.XSetSelectionOwner)(c.d, which, 0, CurrentTime);
            }
        }
    }
}
