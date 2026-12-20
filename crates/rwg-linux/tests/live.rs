#[cfg(not(target_os = "linux"))]
fn main() {}
#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    linux::run()
}
#[cfg(target_os = "linux")]
mod linux {
    //! Main-thread X11 integration test. Only send events to our PID-specific title.
    use rwg_engine::Window;
    use std::{ffi::CStr, ptr, time::Duration};
    use x11_dl::xlib as x;

    fn target(
        x: &x::Xlib,
        d: *mut x::Display,
        w: x::Window,
        name: &str,
        depth: u8,
    ) -> Option<x::Window> {
        // SAFETY: Xlib supplies the name and child list. Release both with XFree.
        unsafe {
            let mut title = ptr::null_mut();
            if (x.XFetchName)(d, w, &mut title) != 0 && !title.is_null() {
                let found = CStr::from_ptr(title).to_bytes() == name.as_bytes();
                (x.XFree)(title.cast());
                if found {
                    return Some(w);
                }
            }
            let (mut root, mut parent, mut kids, mut n) = (0, 0, ptr::null_mut(), 0);
            if depth == 0
                || (x.XQueryTree)(d, w, &mut root, &mut parent, &mut kids, &mut n) == 0
                || kids.is_null()
            {
                return None;
            }
            let result = std::slice::from_raw_parts(kids, n as usize)
                .iter()
                .find_map(|&id| target(x, d, id, name, depth - 1));
            (x.XFree)(kids.cast());
            result
        }
    }
    fn drive(name: &str, cx: i32, cy: i32) {
        let x = x::Xlib::open().unwrap();
        // SAFETY: synthetic events are addressed to the test XID only.
        unsafe {
            let d = (x.XOpenDisplay)(ptr::null());
            assert!(!d.is_null());
            let w = target(&x, d, (x.XDefaultRootWindow)(d), name, 4).expect("live test window");
            let mut ev: x::XEvent = std::mem::zeroed();
            for ty in [x::ButtonPress, x::ButtonRelease] {
                ev.button.type_ = ty;
                ev.button.display = d;
                ev.button.window = w;
                ev.button.x = cx;
                ev.button.y = cy;
                ev.button.button = 1;
                ev.button.same_screen = 1;
                (x.XSendEvent)(d, w, 0, 0, &mut ev);
            }
            for sym in [0x61, 0x62, 0xff51, 0x63] {
                for ty in [x::KeyPress, x::KeyRelease] {
                    ev.key.type_ = ty;
                    ev.key.display = d;
                    ev.key.window = w;
                    ev.key.keycode = (x.XKeysymToKeycode)(d, sym) as u32;
                    (x.XSendEvent)(d, w, 0, 0, &mut ev);
                }
            }
            (x.XResizeWindow)(d, w, 414, 246);
            (x.XSync)(d, 0);
            (x.XCloseDisplay)(d);
        }
    }
    pub fn run() -> Result<(), String> {
        if std::env::var_os("RWG_LIVE_X11").is_none() {
            return Ok(());
        }
        let name = format!("rwg-live-{}", std::process::id());
        let scale = std::env::var("RWG_SCALE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(1.);
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Window::builder()
            .size(360., 240.)
            .title(&name)
            .html("<style>input{width:140px;height:40px}</style><input id='field'>")
            .on_ready(move |win, d| tx.send((win, d.remote())).unwrap())
            .on_close_requested(|_, doc| {
                let field = doc.query("#field").unwrap();
                assert_eq!(doc.focused(), Some(field));
                assert_eq!(doc.dom().get_attribute(field, "value"), Some("acb"));
                true
            })
            .open();
        let (win, remote) = rx.recv().unwrap();
        let worker = std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                let (tx, rx) = std::sync::mpsc::channel();
                let title = name.clone();
                assert!(remote.post(move |d| {
                    let id = d.query("#field").unwrap();
                    if let Some(rc) = d.viewport_rect_of(id) {
                        let pos = rc.center();
                        drive(&title, (pos.x * scale) as i32, (pos.y * scale) as i32);
                        tx.send(true).unwrap();
                    } else {
                        tx.send(false).unwrap()
                    }
                }));
                if rx.recv_timeout(Duration::from_secs(8)).unwrap() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(600));
            assert!(remote.post(move |d| {
                assert!((d.viewport().w * scale - 414.).abs() < 1.);
                win.request_close();
            }));
        });
        rwg_linux::run()?;
        worker.join().unwrap();
        assert!(!w.is_open());
        Ok(())
    }
}
