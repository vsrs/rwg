//! Keep RandR geometry and X resources out of the frame and motion paths.
//! The desktop's logical DPI is authoritative. Physical millimetres from
//! EDID do not account for compositor scaling, including under XWayland.
use crate::surface::Connection;
use rwg_geom::Rect;
use std::ffi::{CStr, CString};
use x11_dl::{xlib as x, xrandr as rr};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Monitor {
    pub bounds: Rect,
    pub scale: f32,
    primary: bool,
}

fn choose(monitors: &[Monitor], anchor: Option<Rect>) -> Monitor {
    *monitors
        .iter()
        .max_by_key(|m| {
            let overlap = anchor.and_then(|r| r.intersection(m.bounds));
            (overlap.map_or(0, |r| (r.w * r.h) as u64), m.primary)
        })
        .expect("at least the default screen")
}

fn dpi(value: &CStr) -> Option<f32> {
    let n = value.to_str().ok()?.trim().parse::<f32>().ok()?;
    (48.0..=384.0).contains(&n).then_some(n / 96.)
}

#[derive(Default)]
pub(crate) struct Monitors {
    outputs: Vec<Monitor>,
    event: Option<i32>,
}

impl Connection {
    pub fn output(&self, anchor: Option<Rect>) -> Monitor {
        choose(&self.monitors.borrow().outputs, anchor)
    }

    pub fn monitor_event(&self, event: &x::XEvent) -> bool {
        let ty = event.get_type();
        if self
            .monitors
            .borrow()
            .event
            .is_some_and(|base| ty == base || ty == base + rr::RRNotify)
        {
            return true;
        }
        // SAFETY: check the tag before reading XPropertyEvent.
        ty == x::PropertyNotify
            && unsafe {
                event.property.window == self.root()
                    && event.property.atom == x::XA_RESOURCE_MANAGER
            }
    }

    pub fn refresh_monitors(&self) {
        self.read_monitors(self.root());
    }

    pub(crate) fn read_monitors(&self, resources: x::Window) {
        let mut next = Monitors::default();
        let fixed = crate::scale_override();
        let root = self.root();
        // SAFETY: this connection owns the root event subscription. All
        // returned Xlib data is copied before freeing the parent allocation.
        unsafe {
            let first = self.monitors.borrow().outputs.is_empty();
            if first {
                (self.x.XrmInitialize)();
                (self.x.XSelectInput)(self.d, root, x::PropertyChangeMask);
            }
            // XGetDefault caches its database. Read the current property on
            // subsequent changes, including deletion by xrdb -remove.
            let (mut ty, mut bits, mut count, mut left, mut data) =
                (0, 0, 0, 0, std::ptr::null_mut());
            let rc = (self.x.XGetWindowProperty)(
                self.d,
                resources,
                x::XA_RESOURCE_MANAGER,
                0,
                262144,
                0,
                x::XA_STRING,
                &mut ty,
                &mut bits,
                &mut count,
                &mut left,
                &mut data,
            );
            let db = if rc == 0 && !data.is_null() && ty == x::XA_STRING && bits == 8 && left == 0 {
                (self.x.XrmGetStringDatabase)(data.cast())
            } else {
                std::ptr::null_mut()
            };
            if !data.is_null() {
                (self.x.XFree)(data.cast());
            }
            let resource = |name: &CStr, class: &CStr| {
                let mut value: x::XrmValue = std::mem::zeroed();
                let mut kind = std::ptr::null_mut();
                if !db.is_null()
                    && (self.x.XrmGetResource)(
                        db,
                        name.as_ptr(),
                        class.as_ptr(),
                        &mut kind,
                        &mut value,
                    ) != 0
                    && !value.addr.is_null()
                {
                    return dpi(CStr::from_ptr(value.addr));
                }
                None
            };
            let scale = fixed
                .or_else(|| resource(c"Xft.dpi", c"Xft.Dpi"))
                .or_else(|| {
                    if !first {
                        return None;
                    }
                    let p = (self.x.XGetDefault)(self.d, c"Xft".as_ptr(), c"dpi".as_ptr());
                    if p.is_null() {
                        None
                    } else {
                        dpi(CStr::from_ptr(p))
                    }
                })
                .unwrap_or(1.);
            if let Ok(api) = rr::Xrandr::open() {
                let (mut base, mut error, mut major, mut minor, mut count) = (0, 0, 0, 0, 0);
                if (api.XRRQueryExtension)(self.d, &mut base, &mut error) != 0
                    && (api.XRRQueryVersion)(self.d, &mut major, &mut minor) != 0
                    && (major, minor) >= (1, 5)
                {
                    next.event = Some(base);
                    if first {
                        (api.XRRSelectInput)(
                            self.d,
                            root,
                            rr::RRScreenChangeNotifyMask
                                | rr::RRCrtcChangeNotifyMask
                                | rr::RROutputChangeNotifyMask
                                | rr::RRResourceChangeNotifyMask,
                        );
                    }
                    let list = (api.XRRGetMonitors)(self.d, root, 1, &mut count);
                    if !list.is_null() {
                        for m in std::slice::from_raw_parts(list, count.max(0) as usize) {
                            if m.width <= 0 || m.height <= 0 {
                                continue;
                            }
                            let per_output = fixed.or_else(|| {
                                if db.is_null() {
                                    return None;
                                }
                                let name = self.atom_name(m.name)?;
                                let key = CString::new(format!("rwg.dpi.{name}")).ok()?;
                                resource(&key, c"Rwg.Dpi.Monitor")
                            });
                            next.outputs.push(Monitor {
                                bounds: Rect::new(m.x as _, m.y as _, m.width as _, m.height as _),
                                scale: per_output.unwrap_or(scale),
                                primary: m.primary != 0,
                            });
                        }
                        (api.XRRFreeMonitors)(list);
                    }
                }
            }
            if !db.is_null() {
                (self.x.XrmDestroyDatabase)(db);
            }
            if next.outputs.is_empty() {
                let n = (self.x.XDefaultScreen)(self.d);
                next.outputs.push(Monitor {
                    bounds: Rect::new(
                        0.,
                        0.,
                        (self.x.XDisplayWidth)(self.d, n) as _,
                        (self.x.XDisplayHeight)(self.d, n) as _,
                    ),
                    scale,
                    primary: true,
                });
            }
        }
        self.monitors.replace(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn use_largest_overlap_and_primary_for_ties() {
        let left = Monitor {
            bounds: Rect::new(-1600., 0., 1600., 900.),
            scale: 1.5,
            primary: false,
        };
        let right = Monitor {
            bounds: Rect::new(0., 0., 1920., 1080.),
            scale: 1.,
            primary: true,
        };
        let outputs = [left, right];
        assert_eq!(choose(&outputs, None), right);
        assert_eq!(
            choose(&outputs, Some(Rect::new(-101., 100., 200., 200.))),
            left
        );
        assert_eq!(
            choose(&outputs, Some(Rect::new(-100., 100., 200., 200.))),
            right
        );
        assert_eq!(dpi(c"144"), Some(1.5));
        assert_eq!(dpi(c"NaN"), None);
        assert_eq!(dpi(c"0"), None);
    }
}
