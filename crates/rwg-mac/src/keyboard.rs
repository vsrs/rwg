//! `NSEvent` key events -> W3C `KeyboardEvent` `key` / `code` (ADR-0190,
//! ADR-0243).
//!
//! * **`code`** - the physical key, from `keyCode` (Carbon's kVK_* codes),
//!   whatever the layout; the table is generated from
//!   `rwg-engine/keys.txt` (`keyboard_gen.rs`).
//! * **`key`** - a named key (`Enter`, `ArrowUp`, `F5`) for a non-text key;
//!   otherwise what the layout types: `characters`, the modifiers applied
//!   (Option+E is `Dead`, Option+A `å`) - but with Command or Control held,
//!   the character without them (`charactersIgnoringModifiers`, Shift
//!   kept), as Command+C's `key` is `c`.
//!
//! Text itself arrives through `NSTextInputClient` (`ime`), not from keys.

use objc2_app_kit::{NSEvent, NSEventModifierFlags};
use rwg_engine::{Code, Key, NamedKey};

use crate::keyboard_gen::{key_code_to_code, named_key};

/// `(key, code)` of a `keyDown:` / `keyUp:` / `flagsChanged:` event.
pub(crate) fn translate(event: &NSEvent) -> (Key, Code) {
    let kc = event.keyCode();
    let code = key_code_to_code(kc);
    let key = named_key(kc).map_or_else(|| char_key(event), Key::Named);
    (key, code)
}

fn char_key(event: &NSEvent) -> Key {
    let flags = event.modifierFlags();
    let shortcut = flags.contains(NSEventModifierFlags::Command)
        || flags.contains(NSEventModifierFlags::Control);
    let text = |s: Option<objc2::rc::Retained<objc2_foundation::NSString>>| {
        s.map(|s| s.to_string()).unwrap_or_default()
    };
    let mut s = if shortcut {
        text(event.charactersIgnoringModifiers())
    } else {
        text(event.characters())
    };
    // a control character is the shortcut's, not the key's
    if s.chars().any(|c| c.is_control()) {
        s = text(event.charactersIgnoringModifiers());
    }
    match s.as_str() {
        // a dead key waiting for the next one
        "" => Key::Named(NamedKey::Dead),
        s if s.chars().any(|c| c.is_control()) => Key::Named(NamedKey::Unidentified),
        s => Key::text(s),
    }
}

/// The named modifier key `code` is, and whether `flags` now hold it down
/// (a `flagsChanged:` event: a modifier went down or up).
pub(crate) fn modifier_state(code: Code, flags: NSEventModifierFlags) -> Option<bool> {
    let flag = match code {
        Code::ShiftLeft | Code::ShiftRight => NSEventModifierFlags::Shift,
        Code::ControlLeft | Code::ControlRight => NSEventModifierFlags::Control,
        Code::AltLeft | Code::AltRight => NSEventModifierFlags::Option,
        Code::MetaLeft | Code::MetaRight => NSEventModifierFlags::Command,
        Code::CapsLock => NSEventModifierFlags::CapsLock,
        Code::Fn => NSEventModifierFlags::Function,
        _ => return None,
    };
    Some(flags.contains(flag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_tables_know_the_mac_keys() {
        assert_eq!(key_code_to_code(0x00), Code::KeyA);
        assert_eq!(key_code_to_code(0x7B), Code::ArrowLeft);
        assert_eq!(key_code_to_code(0x37), Code::MetaLeft);
        assert_eq!(key_code_to_code(0x4C), Code::NumpadEnter);
        assert_eq!(key_code_to_code(0xFF), Code::Unidentified);
        assert_eq!(named_key(0x24), Some(NamedKey::Enter));
        assert_eq!(named_key(0x7A), Some(NamedKey::F1));
        assert_eq!(named_key(0x00), None, "a letter: the layout decides");
        assert_eq!(
            modifier_state(Code::AltRight, NSEventModifierFlags::Option),
            Some(true)
        );
        assert_eq!(
            modifier_state(Code::ShiftLeft, NSEventModifierFlags::empty()),
            Some(false)
        );
        assert_eq!(
            modifier_state(Code::KeyA, NSEventModifierFlags::Shift),
            None
        );
    }

    /// A key event as AppKit would make it: `chars` with the modifiers
    /// applied, `bare` without.
    fn key(code: u16, flags: NSEventModifierFlags, chars: &str, bare: &str) -> (Key, Code) {
        use objc2_foundation::{NSPoint, NSString};
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            objc2_app_kit::NSEventType::KeyDown,
            NSPoint::new(0.0, 0.0),
            flags,
            0.0,
            0,
            None,
            &NSString::from_str(chars),
            &NSString::from_str(bare),
            false,
            code,
        )
        .expect("an event");
        translate(&event)
    }

    /// What the layout types, but a shortcut's own character with Command
    /// or Control; a dead key; a control character; a named key.
    #[test]
    fn a_key_event_is_its_key_and_code() {
        let none = NSEventModifierFlags::empty();
        assert_eq!(key(0x00, none, "a", "a"), (Key::text("a"), Code::KeyA));
        // Option+A types the layout's character
        assert_eq!(
            key(0x00, NSEventModifierFlags::Option, "\u{e5}", "a").0,
            Key::text("\u{e5}")
        );
        // Command+Option+A is the shortcut's `a`
        let cmd_opt = NSEventModifierFlags::Command | NSEventModifierFlags::Option;
        assert_eq!(key(0x00, cmd_opt, "\u{e5}", "a").0, Key::text("a"));
        // Control+C types U+0003: the key is `c`
        assert_eq!(
            key(0x08, NSEventModifierFlags::Control, "\u{3}", "c"),
            (Key::text("c"), Code::KeyC)
        );
        // Option+E waits for the next key
        assert_eq!(
            key(0x0E, NSEventModifierFlags::Option, "", "e").0,
            Key::Named(NamedKey::Dead)
        );
        // a control character with nothing behind it
        assert_eq!(
            key(0x00, none, "\u{1b}", "\u{1b}").0,
            Key::Named(NamedKey::Unidentified)
        );
        // Return is named whatever it types
        assert_eq!(
            key(0x24, none, "\r", "\r"),
            (Key::Named(NamedKey::Enter), Code::Enter)
        );
    }
}
