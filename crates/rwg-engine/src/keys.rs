//! Keyboard key values (ADR-0190): what a key event's `key`, `code` and
//! `location` are, as types - W3C UI Events' values, not strings.
//!
//! [`NamedKey`] and [`Code`] are generated from `keys.txt` with the
//! Windows host's tables and the script's `kbd` constants
//! (`cargo run -p xtask -- gen-keys`); this module adds [`Key`] - a named
//! key or the text the layout gives - and [`Location`].

use crate::events::Modifiers;
use crate::{Code, NamedKey};
use byteyarn::Yarn;

/// `KeyboardEvent.location`: one of a left / right pair, the numeric
/// keypad, or neither. The number is the W3C one.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Location {
    #[default]
    Standard = 0,
    Left = 1,
    Right = 2,
    Numpad = 3,
}

/// `KeyboardEvent.key`: a key that names itself (Enter, an arrow, Shift),
/// or the text it types under the keyboard layout and the modifiers.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Named(NamedKey),
    /// usually one character; more for some layouts' keys
    Character(Yarn),
}

impl Key {
    /// The key that types `c`.
    pub fn char(c: char) -> Key {
        Key::Character(Yarn::copy(c.encode_utf8(&mut [0; 4])))
    }

    /// The key that types `text`.
    pub fn text(text: &str) -> Key {
        Key::Character(Yarn::copy(text))
    }

    /// The W3C string: the name, or the text.
    pub fn as_str(&self) -> &str {
        match self {
            Key::Named(n) => n.as_str(),
            Key::Character(t) => t.as_str(),
        }
    }

    /// The named key, if it is one.
    pub fn named(&self) -> Option<NamedKey> {
        match self {
            Key::Named(n) => Some(*n),
            Key::Character(_) => None,
        }
    }

    /// It's the named key `n`.
    pub fn is(&self, n: NamedKey) -> bool {
        self.named() == Some(n)
    }

    /// The one character it types, if it types one.
    pub fn ch(&self) -> Option<char> {
        let Key::Character(t) = self else { return None };
        let mut cs = t.as_str().chars();
        match (cs.next(), cs.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    }

    /// It types character `c`, ignoring ASCII case: `Ctrl+A` is the `a`
    /// key whether Shift is held or not.
    pub fn is_char_ignore_case(&self, c: char) -> bool {
        self.ch().is_some_and(|k| k.eq_ignore_ascii_case(&c))
    }

    /// It types a character: one that isn't a control character, with no
    /// shortcut modifier held. AltGr (Ctrl+Alt) still types.
    pub fn is_printable(&self, mods: Modifiers) -> bool {
        self.ch().is_some_and(|c| !c.is_control()) && !((mods.ctrl && !mods.alt) || mods.meta)
    }
}

impl From<NamedKey> for Key {
    fn from(n: NamedKey) -> Key {
        Key::Named(n)
    }
}

impl From<char> for Key {
    fn from(c: char) -> Key {
        Key::char(c)
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Display for NamedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Code {
    /// On the numeric keypad.
    pub const fn is_numpad(self) -> bool {
        matches!(self.location(), Location::Numpad)
    }

    /// Shift, Control, Alt or Meta, either side.
    pub const fn is_modifier(self) -> bool {
        matches!(
            self,
            Code::ShiftLeft
                | Code::ShiftRight
                | Code::ControlLeft
                | Code::ControlRight
                | Code::AltLeft
                | Code::AltRight
                | Code::MetaLeft
                | Code::MetaRight
        )
    }

    /// The Latin letter or digit printed on a `KeyA`...`KeyZ` / `Digit0`...
    /// `Digit9` key, lowercase - what an access key matches whatever the
    /// layout (ADR-0133).
    pub const fn latin(self) -> Option<char> {
        match (self.letter(), self.digit()) {
            (Some(c), _) => Some(c),
            (None, Some(d)) => Some((b'0' + d) as char),
            (None, None) => None,
        }
    }
}

/// Which platform's conventions the text-editing keys follow (ADR-0243).
/// A host sets it ([`Document::set_key_bindings`](crate::Document::set_key_bindings));
/// the page's key events carry the keys as pressed either way - only the
/// editors' reading of them changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum KeyBindings {
    /// Ctrl is the shortcut key, Ctrl+arrows move by words, Home / End to
    /// the line's ends.
    #[default]
    Windows,
    /// Command is the shortcut key; Option+arrows move by words,
    /// Command+arrows to the line's / text's ends, Option+Backspace deletes
    /// a word; Control+A / E / B / F / D / H / P / N are the Emacs moves
    /// and deletions; Control+Option+I is Insert (overwrite mode, which a
    /// Mac keyboard has no key for); Control+other letters are no shortcut.
    /// A letter is the key's, or its physical key's on a layout that
    /// doesn't type Latin letters.
    Mac,
}

/// The Latin letter `key` is - its own, or `code`'s on a layout typing
/// another script (Control+I on a Russian layout gives `ш`), lower case.
fn letter(key: &Key, code: Code) -> Option<char> {
    match key.ch() {
        Some(c) if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
        _ => code.letter(),
    }
}

impl KeyBindings {
    /// The key and modifiers an editor reads `key` / `mods` as: on a Mac,
    /// the Windows chord with the same meaning, which the editors know;
    /// on Windows, as they are.
    pub fn edit_chord(self, key: &Key, code: Code, mods: Modifiers) -> (Key, Modifiers) {
        if self == KeyBindings::Windows {
            return (key.clone(), mods);
        }
        let plain = Modifiers {
            shift: mods.shift,
            ..Modifiers::default()
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..plain
        };
        let named = |n: NamedKey, m: Modifiers| (Key::Named(n), m);
        let only = |a: bool, b: bool| a && !b;
        match key.named() {
            // Option+arrow / Backspace / Delete: by words
            Some(
                n @ (NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::Backspace
                | NamedKey::Delete),
            ) if mods.alt && !mods.ctrl && !mods.meta => named(n, ctrl),
            // Command+Left / Right: the line's ends; Up / Down: the text's
            Some(NamedKey::ArrowLeft) if only(mods.meta, mods.ctrl || mods.alt) => {
                named(NamedKey::Home, plain)
            }
            Some(NamedKey::ArrowRight) if only(mods.meta, mods.ctrl || mods.alt) => {
                named(NamedKey::End, plain)
            }
            Some(NamedKey::ArrowUp) if only(mods.meta, mods.ctrl || mods.alt) => {
                named(NamedKey::Home, ctrl)
            }
            Some(NamedKey::ArrowDown) if only(mods.meta, mods.ctrl || mods.alt) => {
                named(NamedKey::End, ctrl)
            }
            Some(_) => (key.clone(), mods),
            // Control+Option+I: Insert
            None if mods.ctrl && mods.alt && !mods.meta && letter(key, code) == Some('i') => {
                named(NamedKey::Insert, plain)
            }
            // Control+letter: Emacs, or nothing
            None if mods.ctrl && !mods.meta && !mods.alt => {
                let n = match letter(key, code) {
                    Some('a') => NamedKey::Home,
                    Some('e') => NamedKey::End,
                    Some('b') => NamedKey::ArrowLeft,
                    Some('f') => NamedKey::ArrowRight,
                    Some('p') => NamedKey::ArrowUp,
                    Some('n') => NamedKey::ArrowDown,
                    Some('d') => NamedKey::Delete,
                    Some('h') => NamedKey::Backspace,
                    _ => return (key.clone(), plain),
                };
                named(n, plain)
            }
            // Command+letter: the shortcut, as Control+letter on Windows
            None if mods.meta && !mods.ctrl => (
                key.clone(),
                Modifiers {
                    ctrl: true,
                    meta: false,
                    ..mods
                },
            ),
            None => (key.clone(), mods),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_code_knows_its_place() {
        for &k in NamedKey::ALL {
            assert_eq!(NamedKey::parse(k.as_str()), Some(k));
        }
        for &c in Code::ALL {
            assert_eq!(Code::parse(c.as_str()), Some(c));
        }
        assert_eq!(Code::parse("Keya"), None);
        assert_eq!(Code::ShiftLeft.location(), Location::Left);
        assert_eq!(Code::MetaRight.location(), Location::Right);
        assert_eq!(Code::NumpadEnter.location(), Location::Numpad);
        assert_eq!(Code::Enter.location(), Location::Standard);
        assert_eq!(Code::NumLock.location(), Location::Standard);
        assert_eq!(Code::Digit7.digit(), Some(7));
        assert_eq!(Code::KeyQ.letter(), Some('q'));
        assert_eq!(Code::Digit0.latin(), Some('0'));
        assert_eq!(Code::Numpad1.latin(), None);
        assert!(Code::AltRight.is_modifier() && !Code::CapsLock.is_modifier());
    }

    #[test]
    fn a_key_is_named_or_types_text() {
        assert_eq!(Key::from(NamedKey::Enter).as_str(), "Enter");
        assert_eq!(Key::char('ж').as_str(), "ж");
        assert_eq!(Key::char('a').ch(), Some('a'));
        assert!(Key::char('A').is_char_ignore_case('a'));
        assert_eq!(Key::text("ab").ch(), None);
        assert!(Key::char('x').is_printable(Modifiers::default()));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert!(!Key::char('x').is_printable(ctrl), "a shortcut");
        let altgr = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        };
        assert!(Key::char('@').is_printable(altgr), "AltGr types");
        assert!(!Key::from(NamedKey::Tab).is_printable(Modifiers::default()));
    }

    #[test]
    fn mac_bindings_read_mac_chords_as_the_windows_ones() {
        let m = |shift, ctrl, alt, meta| Modifiers {
            shift,
            ctrl,
            alt,
            meta,
            alt_graph: false,
        };
        let none = m(false, false, false, false);
        let mac = |k: Key, mods| KeyBindings::Mac.edit_chord(&k, Code::Unidentified, mods);
        let left = Key::Named(NamedKey::ArrowLeft);
        // Option+Left: a word; Shift kept
        assert_eq!(
            mac(left.clone(), m(true, false, true, false)),
            (left.clone(), m(true, true, false, false))
        );
        // Command+Left / Right: the line's ends; Up / Down: the text's
        assert_eq!(
            mac(left.clone(), m(false, false, false, true)),
            (Key::Named(NamedKey::Home), none)
        );
        assert_eq!(
            mac(Key::Named(NamedKey::ArrowDown), m(true, false, false, true)),
            (Key::Named(NamedKey::End), m(true, true, false, false))
        );
        // Option+Backspace: a word
        assert_eq!(
            mac(
                Key::Named(NamedKey::Backspace),
                m(false, false, true, false)
            ),
            (
                Key::Named(NamedKey::Backspace),
                m(false, true, false, false)
            )
        );
        // Control+A / E / D: Emacs; Control+C: nothing
        assert_eq!(
            mac(Key::char('a'), m(false, true, false, false)),
            (Key::Named(NamedKey::Home), none)
        );
        assert_eq!(
            mac(Key::char('d'), m(false, true, false, false)),
            (Key::Named(NamedKey::Delete), none)
        );
        assert_eq!(
            mac(Key::char('c'), m(false, true, false, false)),
            (Key::char('c'), none)
        );
        // Command+C: the shortcut, as Control+C; Command+Shift+Z keeps Shift
        assert_eq!(
            mac(Key::char('c'), m(false, false, false, true)),
            (Key::char('c'), m(false, true, false, false))
        );
        assert_eq!(
            mac(Key::char('z'), m(true, false, false, true)),
            (Key::char('z'), m(true, true, false, false))
        );
        // Control+Option+I: Insert - by the physical key on a Russian layout
        assert_eq!(
            mac(Key::char('i'), m(false, true, true, false)),
            (Key::Named(NamedKey::Insert), none)
        );
        assert_eq!(
            KeyBindings::Mac.edit_chord(
                &Key::char('\u{448}'),
                Code::KeyI,
                m(false, true, true, false)
            ),
            (Key::Named(NamedKey::Insert), none)
        );
        assert_eq!(
            KeyBindings::Mac.edit_chord(
                &Key::char('\u{444}'),
                Code::KeyA,
                m(false, true, false, false)
            ),
            (Key::Named(NamedKey::Home), none),
            "Control+A on a Russian layout"
        );
        // plain keys and Windows: as they are
        assert_eq!(mac(left.clone(), none), (left.clone(), none));
        let ctrl_left = m(false, true, false, false);
        assert_eq!(
            KeyBindings::Windows.edit_chord(&left, Code::Unidentified, ctrl_left),
            (left, ctrl_left)
        );
    }
}
