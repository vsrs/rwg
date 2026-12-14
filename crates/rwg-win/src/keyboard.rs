//! Win32 key message -> W3C `KeyboardEvent` `key` / `code` (ADR-0190).
//!
//! * **`code`** - the *physical* key, from the message's scan code (plus the
//!   extended-key bit): layout-independent. `Code::KeyA`, `Code::Digit1`,
//!   `Code::NumpadEnter`, `Code::ShiftLeft`.
//! * **`key`** - what the key *produces*: a named key (`Enter`, `ArrowUp`,
//!   `F5`, `Backspace`) for non-text keys, otherwise the character the
//!   active keyboard layout + shift state yields - via a *non-mutating*
//!   `ToUnicodeEx` (so it can't eat dead-key composition state). `Dead`
//!   while a dead key is pending.
//!
//! Text entry (`WM_CHAR`) and IME are a separate seam (for `<input>`); this
//! only feeds `Document::key_down` / `key_up`.
//!
//! The virtual key -> named key and scan code -> `code` tables are generated
//! from `rwg-engine/keys.txt` (`keyboard_gen.rs`), following the W3C UI
//! Events `code` values' Windows mapping.

use crate::keyboard_gen::{named_key, scan_to_code};
use rwg_engine::{Code, Key, NamedKey};
use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardState, MAPVK_VK_TO_CHAR, MapVirtualKeyExW, ToUnicodeEx,
};

// keyboard-state array indices (`GetKeyboardState` - high bit = down)
const VK_CONTROL: usize = 0x11;
const VK_MENU: usize = 0x12;
const VK_LCONTROL: usize = 0xA2;
const VK_RCONTROL: usize = 0xA3;
const VK_LMENU: usize = 0xA4;
const VK_RMENU: usize = 0xA5;

/// `(key, code)` for a `WM_KEYDOWN` / `WM_KEYUP` (or the `WM_SYS*` variants).
/// `key` is `Unidentified` only for genuinely unknown keys, `code` for
/// a scan code the table doesn't have.
pub(crate) fn translate(vk: u16, lparam: LPARAM) -> (Key, Code) {
    let l = lparam.0 as u32;
    let scan_raw = (l >> 16) & 0xFF;
    let extended = (l >> 24) & 1 != 0;
    let scan = if extended { 0x100 | scan_raw } else { scan_raw };

    let code = scan_to_code(scan);
    let key = named_key(vk).map_or_else(|| char_key(vk, scan), Key::Named);
    (key, code)
}

/// The character `vk` yields under the current layout + live modifier state
/// (Ctrl / plain-Alt masked out - W3C `key` is the text meaning, not the
/// shortcut). `Dead` for a pending dead key, `code_unit_to_key` fallback
/// otherwise.
fn char_key(vk: u16, scan: u32) -> Key {
    // SAFETY: keyboard-state queries into live local buffers whose lengths are passed with them
    unsafe {
        let hkl = GetKeyboardLayout(0);
        let mut state = [0u8; 256];
        if GetKeyboardState(&mut state).is_err() {
            return Key::Named(NamedKey::Unidentified);
        }
        // AltGr = Ctrl+Alt both held (Windows fakes left-Ctrl for it) - keep
        // those so `@` etc. resolve; otherwise a bare Ctrl/Alt must not turn
        // the char into a control code / nothing.
        let altgr = state[VK_CONTROL] & 0x80 != 0 && state[VK_MENU] & 0x80 != 0;
        if !altgr {
            // Shift stays as-is (it selects the character); Ctrl / plain-Alt
            // must not turn the key into a control code / nothing.
            for i in [
                VK_CONTROL,
                VK_LCONTROL,
                VK_RCONTROL,
                VK_MENU,
                VK_LMENU,
                VK_RMENU,
            ] {
                state[i] = 0;
            }
        }

        let mut buf = [0u16; 8];
        // wFlags bit 2 (0x4): do not change kernel keyboard state (Win 10 1607+;
        // ignored, harmlessly, on older Windows).
        let n = ToUnicodeEx(vk as u32, scan & 0xFF, &state, &mut buf, 0x4, Some(hkl));
        if n > 0 {
            if let Ok(s) = String::from_utf16(&buf[..n as usize])
                && !s.is_empty()
            {
                return Key::text(&s);
            }
        } else if n < 0 {
            return Key::Named(NamedKey::Dead);
        }
        // nothing from the layout - last resort: VK -> char
        let cu = MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_CHAR, Some(hkl));
        code_unit_to_key(cu)
    }
}

/// A low code unit (from `MapVirtualKeyExW` or a failed `ToUnicodeEx`) -> `key`.
fn code_unit_to_key(cu: u32) -> Key {
    match cu {
        0x08 | 0x7F => Key::Named(NamedKey::Backspace),
        0x09 => Key::Named(NamedKey::Tab),
        0x0A | 0x0D => Key::Named(NamedKey::Enter),
        0x1B => Key::Named(NamedKey::Escape),
        cu if cu >= 0x20 => {
            char::from_u32(cu).map_or(Key::Named(NamedKey::Unidentified), Key::char)
        }
        _ => Key::Named(NamedKey::Unidentified),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// build an lparam with a given scan code + extended bit, as a key message
    fn lp(scan: u32, extended: bool) -> LPARAM {
        LPARAM((((scan & 0xFF) << 16) | ((extended as u32) << 24)) as isize)
    }

    /// The generated scan code table (`keys.txt`): physical, layout-free,
    /// the extended bit telling the two Enters / Controls / arrow pads apart.
    #[test]
    fn code_from_scan_is_physical_and_layout_free() {
        assert_eq!(scan_to_code(0x1E), Code::KeyA);
        assert_eq!(scan_to_code(0x02), Code::Digit1);
        assert_eq!(scan_to_code(0x1C), Code::Enter);
        assert_eq!(scan_to_code(0x11C), Code::NumpadEnter); // extended
        assert_eq!(scan_to_code(0x2A), Code::ShiftLeft);
        assert_eq!(scan_to_code(0x36), Code::ShiftRight);
        assert_eq!(scan_to_code(0x1D), Code::ControlLeft);
        assert_eq!(scan_to_code(0x11D), Code::ControlRight);
        assert_eq!(scan_to_code(0x14B), Code::ArrowLeft);
        assert_eq!(
            scan_to_code(0x4B),
            Code::Numpad4,
            "the same key, not extended"
        );
        assert_eq!(scan_to_code(0x52), Code::Numpad0);
        assert_eq!(scan_to_code(0x54), Code::PrintScreen);
        assert_eq!(scan_to_code(0x137), Code::PrintScreen);
        assert_eq!(scan_to_code(0x999), Code::Unidentified);
    }

    /// The generated virtual key table: a named key for a non-text key, the
    /// layout for the rest.
    #[test]
    fn virtual_keys_name_the_keys_that_type_nothing() {
        assert_eq!(named_key(0x0D), Some(NamedKey::Enter));
        assert_eq!(named_key(0x25), Some(NamedKey::ArrowLeft));
        assert_eq!(named_key(0x74), Some(NamedKey::F5));
        assert_eq!(named_key(0x87), Some(NamedKey::F24));
        for vk in [0x10, 0xA0, 0xA1] {
            assert_eq!(named_key(vk), Some(NamedKey::Shift), "vk {vk:#04x}");
        }
        assert_eq!(named_key(0x5C), Some(NamedKey::Meta));
        assert_eq!(named_key(0xE5), Some(NamedKey::Process), "an IME's key");
        // printables resolve via the layout, not here
        assert_eq!(named_key(0x41), None); // 'A'
        assert_eq!(named_key(0x30), None); // '0'
        assert_eq!(named_key(0x20), None); // Space -> key " " from the layout
    }

    #[test]
    fn translate_fills_both_for_a_named_key_without_touching_the_layout() {
        // VK_RETURN + Enter's scan code
        let (key, code) = translate(0x0D, lp(0x1C, false));
        assert_eq!((key, code), (Key::Named(NamedKey::Enter), Code::Enter));

        let (key, code) = translate(0x25, lp(0x4B, true)); // VK_LEFT, extended
        assert_eq!(
            (key, code),
            (Key::Named(NamedKey::ArrowLeft), Code::ArrowLeft)
        );
    }

    #[test]
    fn code_unit_fallback() {
        assert_eq!(code_unit_to_key(0x08), Key::Named(NamedKey::Backspace));
        assert_eq!(code_unit_to_key(0x0D), Key::Named(NamedKey::Enter));
        assert_eq!(code_unit_to_key(b'q' as u32), Key::char('q'));
        assert_eq!(code_unit_to_key(0x01), Key::Named(NamedKey::Unidentified));
    }
}
