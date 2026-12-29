//! Runtime XKB binding. Resolve the whole table before installing a host,
//! so an ordered backend preference can still fall back to X11.
use super::*;
use std::{
    ffi::{CString, c_char, c_int, c_void},
    fs::File,
    os::fd::OwnedFd,
    os::unix::fs::FileExt,
    ptr::null_mut,
};
type Handle = *mut c_void;
macro_rules! bindings {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)+) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
            _lib: libloading::Library,
        }
        impl Api {
            fn load() -> Result<Self, String> {
                // SAFETY: signatures match the XKB and compose C ABIs. The
                // library stays loaded through destruction of every object.
                unsafe {
                    let lib = libloading::Library::new("libxkbcommon.so.0").map_err(err)?;
                    Ok(Self {
                        $($name: *lib.get(concat!("xkb_", stringify!($name), "\0").as_bytes())
                            .map_err(err)?,)+
                        _lib: lib,
                    })
                }
            }
        }
    }
}
bindings! {
    context_new(c_int) -> Handle;
    context_unref(Handle);
    keymap_new_from_buffer(Handle, *const c_char, usize, c_int, c_int) -> Handle;
    keymap_unref(Handle);
    keymap_key_repeats(Handle, u32) -> c_int;
    state_new(Handle) -> Handle;
    state_unref(Handle);
    state_update_mask(Handle, u32, u32, u32, u32, u32, u32) -> u32;
    state_mod_name_is_active(Handle, *const c_char, u32) -> c_int;
    state_key_get_one_sym(Handle, u32) -> u32;
    state_key_get_utf8(Handle, u32, *mut c_char, usize) -> c_int;
    compose_table_new_from_locale(Handle, *const c_char, c_int) -> Handle;
    compose_table_unref(Handle);
    compose_state_new(Handle, c_int) -> Handle;
    compose_state_unref(Handle);
    compose_state_feed(Handle, u32) -> c_int;
    compose_state_get_status(Handle) -> c_int;
    compose_state_get_utf8(Handle, *mut c_char, usize) -> c_int;
    compose_state_reset(Handle);
}
pub(super) struct Keyboard {
    api: Api,
    context: Handle,
    map: Handle,
    state: Handle,
    compose: Handle,
}
impl Keyboard {
    pub fn new() -> Result<Self, String> {
        let api = Api::load()?;
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "C".into());
        let locale = CString::new(locale).map_err(err)?;
        // SAFETY: zero flags, live context and locale. A compose state takes
        // its own table reference. A missing locale still allows plain input.
        unsafe {
            let context = (api.context_new)(0);
            if context.is_null() {
                return Err("XKB context unavailable".into());
            }
            let table = (api.compose_table_new_from_locale)(context, locale.as_ptr(), 0);
            let mut compose = null_mut();
            if !table.is_null() {
                compose = (api.compose_state_new)(table, 0);
                (api.compose_table_unref)(table);
            }
            Ok(Self {
                api,
                context,
                map: null_mut(),
                state: null_mut(),
                compose,
            })
        }
    }
    pub fn keymap(&mut self, fd: OwnedFd, size: u32) -> Result<(), String> {
        self.clear();
        if size == 0 || size > 16 * 1024 * 1024 {
            return Err("invalid XKB keymap size".into());
        }
        let mut bytes = vec![0; size as usize];
        // The compositor can pass a descriptor with its offset at EOF.
        File::from(fd).read_exact_at(&mut bytes, 0).map_err(err)?;
        let data = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
        // SAFETY: the buffer lives through parsing and the keymap outlives the state.
        unsafe {
            self.map = (self.api.keymap_new_from_buffer)(
                self.context,
                data.as_ptr().cast(),
                data.len(),
                1,
                0,
            );
            if !self.map.is_null() {
                self.state = (self.api.state_new)(self.map);
            }
        }
        if self.state.is_null() {
            return Err("invalid Wayland keymap".into());
        }
        Ok(())
    }
    pub fn modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) -> Modifiers {
        if self.state.is_null() {
            return Modifiers::default();
        }
        // SAFETY: live state, NUL-terminated names, XKB_STATE_MODS_EFFECTIVE.
        unsafe {
            (self.api.state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
            let active = |name: &std::ffi::CStr| {
                (self.api.state_mod_name_is_active)(self.state, name.as_ptr(), 8) > 0
            };
            Modifiers {
                ctrl: active(c"Control"),
                shift: active(c"Shift"),
                alt: active(c"Mod1"),
                meta: active(c"Mod4"),
                alt_graph: active(c"Mod5"),
            }
        }
    }
    pub fn key(&self, raw: u32, down: bool, repeat: bool) -> Option<(u32, String, bool)> {
        if self.state.is_null() {
            return None;
        }
        let code = raw.checked_add(8)?;
        let mut buf = [0u8; 128];
        let ptr = buf.as_mut_ptr().cast();
        // SAFETY: the state and map are initialized together. Both UTF-8
        // writers receive the full capacity and report length excluding NUL.
        unsafe {
            let sym = (self.api.state_key_get_one_sym)(self.state, code);
            let repeats = (self.api.keymap_key_repeats)(self.map, code) != 0;
            let n = if !down {
                0
            } else if !repeat
                && !self.compose.is_null()
                && (self.api.compose_state_feed)(self.compose, sym) == 1
            {
                match (self.api.compose_state_get_status)(self.compose) {
                    1 => 0,
                    2 => {
                        let n = (self.api.compose_state_get_utf8)(self.compose, ptr, buf.len());
                        self.reset();
                        n
                    }
                    3 => {
                        self.reset();
                        0
                    }
                    _ => (self.api.state_key_get_utf8)(self.state, code, ptr, buf.len()),
                }
            } else {
                (self.api.state_key_get_utf8)(self.state, code, ptr, buf.len())
            };
            let text = if n > 0 && (n as usize) < buf.len() {
                String::from_utf8_lossy(&buf[..n as usize]).into_owned()
            } else {
                String::new()
            };
            Some((sym, text, repeats))
        }
    }
    pub fn reset(&self) {
        // SAFETY: only reset an initialized compose state.
        if !self.compose.is_null() {
            unsafe { (self.api.compose_state_reset)(self.compose) }
        }
    }
    pub fn clear(&mut self) {
        self.reset();
        // SAFETY: each owned reference is released once, in dependency order.
        unsafe {
            if !self.state.is_null() {
                (self.api.state_unref)(self.state);
                self.state = null_mut()
            }
            if !self.map.is_null() {
                (self.api.keymap_unref)(self.map);
                self.map = null_mut()
            }
        }
    }
}
impl Drop for Keyboard {
    fn drop(&mut self) {
        self.clear();
        // SAFETY: these references were created in new and remain owned here.
        unsafe {
            if !self.compose.is_null() {
                (self.api.compose_state_unref)(self.compose)
            }
            (self.api.context_unref)(self.context)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Write, pipe};

    #[test]
    fn keymap_modifiers_repeat_and_replacement() {
        let Ok(mut keyboard) = Keyboard::new() else {
            // An X11-only system can run the dual-backend tests.
            return;
        };
        if !std::path::Path::new("/usr/share/X11/xkb/symbols/us").exists() {
            return;
        }
        let map = br#"xkb_keymap {
            xkb_keycodes { include "evdev+aliases(qwerty)" };
            xkb_types { include "complete" };
            xkb_compatibility { include "complete" };
            xkb_symbols { include "pc+us(intl)" };
        };"#;
        // SAFETY: a static name and no inherited descriptor.
        let fd = unsafe { libc::memfd_create(c"keymap".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0);
        use std::os::fd::FromRawFd;
        // SAFETY: unique descriptor returned by memfd_create.
        let mut writer = unsafe { File::from_raw_fd(fd) };
        writer.write_all(map).unwrap();
        writer.write_all(&[0]).unwrap();
        keyboard
            .keymap(writer.into(), map.len() as u32 + 1)
            .unwrap();
        assert!(keyboard.modifiers(1, 0, 0, 0).shift);
        let (_, text, repeat) = keyboard.key(30, true, false).unwrap();
        assert_eq!(text, "A");
        assert!(repeat);
        assert!(!keyboard.key(42, true, false).unwrap().2);
        assert!(!keyboard.modifiers(0, 0, 0, 0).shift);
        if !keyboard.compose.is_null() {
            assert_eq!(keyboard.key(40, true, false).unwrap().1, "");
            assert_eq!(keyboard.key(18, true, false).unwrap().1, "\u{e9}");
        }
        assert!(keyboard.keymap(pipe().unwrap().0.into(), 0).is_err());
        assert!(keyboard.key(30, true, false).is_none());
    }
}
