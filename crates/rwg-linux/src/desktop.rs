use std::ffi::{CString, c_char};
unsafe extern "C" {
    fn rwg_desktop_notify(app: *const c_char, title: *const c_char, body: *const c_char) -> u32;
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

#[cfg(feature = "x11")]
pub(crate) use settings::*;
#[cfg(feature = "x11")]
mod settings {
    unsafe extern "C" {
        fn rwg_settings_new() -> *mut libc::c_void;
        fn rwg_settings_drop(s: *mut libc::c_void);
        fn rwg_settings_read(
            s: *mut libc::c_void,
            dark: *mut i32,
            motion: *mut i32,
            blink: *mut i32,
        );
        fn rwg_settings_poll(s: *mut libc::c_void, host: *mut libc::pollfd, timeout: i32) -> i32;
    }
    pub(crate) struct Settings(*mut libc::c_void);
    impl Settings {
        pub fn new() -> Self {
            // SAFETY: a private context owned and polled on this thread. A
            // missing schema gives a null handle supported by all operations.
            Self(unsafe { rwg_settings_new() })
        }
        pub fn poll(&self, host: &mut [libc::pollfd; 2], timeout: i32) -> i32 {
            // SAFETY: both descriptors stay live until the poll returns.
            unsafe { rwg_settings_poll(self.0, host.as_mut_ptr(), timeout) }
        }
        pub fn read(&self) -> Preferences {
            let mut p = Preferences::default();
            // SAFETY: each output points to a distinct writable integer.
            unsafe {
                rwg_settings_read(self.0, &mut p.dark, &mut p.motion, &mut p.blink);
            }
            p
        }
    }
    impl Drop for Settings {
        fn drop(&mut self) {
            // SAFETY: sole owner, outside dispatch.
            unsafe { rwg_settings_drop(self.0) }
        }
    }

    #[derive(Clone, Copy)]
    pub(crate) struct Preferences {
        dark: i32,
        motion: i32,
        blink: i32,
    }
    impl Default for Preferences {
        fn default() -> Self {
            Self {
                dark: -1,
                motion: -1,
                blink: -1,
            }
        }
    }
    impl Preferences {
        pub fn dark(self) -> bool {
            self.dark > 0
        }
        // An unrelated settings change must preserve application overrides.
        pub fn apply(
            self,
            old: Self,
            doc: &mut rwg_engine::Document,
            chrome: Option<&mut crate::chrome::Chrome>,
        ) {
            if self.dark >= 0 && old.dark != self.dark {
                if let Some(chrome) = chrome {
                    chrome.desktop_theme(doc, self.dark());
                } else {
                    doc.set_dark_mode(self.dark());
                }
            }
            if self.motion >= 0 && old.motion != self.motion {
                doc.set_reduced_motion(self.motion == 0);
            }
            if self.blink >= 0 && old.blink != self.blink {
                doc.set_system_caret_blink(
                    (self.blink > 0).then(|| std::time::Duration::from_millis(self.blink as u64)),
                );
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rwg_engine::Document;
        use std::os::{fd::AsRawFd, unix::net::UnixDatagram};

        #[test]
        fn changing_one_preference_preserves_others_and_forced_chrome() {
            let mut doc = Document::new();
            doc.load_html("<title type=system-light><span>Example</span></title>");
            let mut chrome = crate::chrome::Chrome::new(&mut doc, false);
            let light = Preferences {
                dark: 0,
                motion: 1,
                blink: 500,
            };
            let dark = Preferences { dark: 1, ..light };
            dark.apply(light, &mut doc, Some(&mut chrome));
            assert!(!doc.dark_mode());
            doc.set_dark_mode(true);
            Preferences { blink: 0, ..dark }.apply(dark, &mut doc, Some(&mut chrome));
            assert!(doc.dark_mode());
        }

        #[test]
        fn desktop_poll_preserves_host_readiness() {
            let settings = Settings::new();
            let _prefs = settings.read();
            let (a, b) = UnixDatagram::pair().unwrap();
            let mut fds = [&a, &b].map(|s| libc::pollfd {
                fd: s.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            a.send(&[1]).unwrap();
            assert!(settings.poll(&mut fds, 50) >= 0);
            assert_eq!(fds[0].revents, 0);
            assert_ne!(fds[1].revents & libc::POLLIN, 0);
        }
    }
}
