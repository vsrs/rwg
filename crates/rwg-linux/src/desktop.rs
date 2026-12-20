use std::ffi::{CString, c_char};
unsafe extern "C" {
    fn rwg_desktop_preferences(dark: *mut i32, motion: *mut i32, blink: *mut i32) -> i32;
    fn rwg_desktop_notify(app: *const c_char, title: *const c_char, body: *const c_char) -> u32;
}
pub fn apply(doc: &mut rwg_engine::Document) -> bool {
    let (mut dark, mut motion, mut blink) = (-1, -1, -1);
    // SAFETY: all three outputs are writable for the duration of this call.
    unsafe {
        rwg_desktop_preferences(&mut dark, &mut motion, &mut blink);
    }
    if dark >= 0 {
        doc.set_dark_mode(dark == 1);
    }
    if motion >= 0 {
        doc.set_reduced_motion(motion == 0);
    }
    if blink >= 0 {
        doc.set_system_caret_blink(
            (blink > 0).then(|| std::time::Duration::from_millis(blink as u64)),
        );
    }
    dark > 0
}
/// Submit a desktop notification, returning its server ID. This is a
/// synchronous D-Bus call. Call from a worker, outside document callbacks.
pub fn notify(app: &str, title: &str, body: &str) -> Result<u32, String> {
    let text = |s: &str| CString::new(s).map_err(|e| e.to_string());
    let (app, title, body) = (text(app)?, text(title)?, text(body)?);
    // SAFETY: the strings remain live through the synchronous D-Bus call.
    let id = unsafe { rwg_desktop_notify(app.as_ptr(), title.as_ptr(), body.as_ptr()) };
    if id == 0 {
        Err("desktop notification unavailable".into())
    } else {
        Ok(id)
    }
}
