//! Text input for a window (ADR-0244): what `NSTextInputClient` hands the
//! view - typed text, an input method's marked (composing) text, its
//! commit - as the engine's text input and composition (ADR-0083).
//!
//! The document is told the host delivers text (`set_host_text_input`), so
//! a key isn't typed twice: `keyDown:` gives the page its `keydown`, then
//! `interpretKeyEvents:` gives this the text. Marked text is a composition:
//! the first update starts it, an empty one or a commit ends it. A
//! composition still open when the focus moves away is dropped, as AppKit
//! is told (`discardMarkedText`).
//!
//! A password field is what `NSSecureTextField` is (ADR-0255): while it has
//! the focus only Roman input sources type into it (no input method sees
//! the password), and while its window is also key, secure event input
//! is on - no other process reads the keys ([`SecureInput`]).

use rwg_dom::NodeId;
use rwg_engine::{Composition, CompositionData, Document};

/// The byte offset of UTF-16 offset `u` in `s` (clamped to its end).
pub(crate) fn utf16_to_byte(s: &str, u: usize) -> usize {
    let mut units = 0;
    for (b, c) in s.char_indices() {
        if units >= u {
            return b;
        }
        units += c.len_utf16();
    }
    s.len()
}

/// What the input method needs told after a pump.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ImeOps {
    /// drop its marked text: the focus moved away from the composition
    pub(crate) discard: bool,
    /// ask for the caret again: it moved
    pub(crate) caret_moved: bool,
    /// a password field took the focus (`Some(true)`) or lost it: Roman
    /// input sources only, or any again
    pub(crate) password: Option<bool>,
}

#[derive(Default)]
pub(crate) struct Ime {
    /// the marked text, while a composition is open
    marked: Option<String>,
    /// the focused text control at the last pump
    focus: Option<NodeId>,
    /// its caret then (DIP)
    caret: Option<(i32, i32, i32, i32)>,
    /// it is a password field
    password: bool,
}

impl Ime {
    pub(crate) fn has_marked(&self) -> bool {
        self.marked.is_some()
    }

    /// The marked text's length in UTF-16 units.
    pub(crate) fn marked_len(&self) -> usize {
        self.marked
            .as_deref()
            .map_or(0, |m| m.encode_utf16().count())
    }

    /// `insertText:`: typed text, or the commit of the marked text.
    pub(crate) fn insert(&mut self, doc: &mut Document, text: &str) -> bool {
        // control characters are commands, handled as keys
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        let mut pump = false;
        if !text.is_empty() {
            pump |= doc.text_input(&text);
        }
        if self.marked.take().is_some() {
            pump |= doc.composition(Composition::End);
        }
        pump
    }

    /// `setMarkedText:selectedRange:`: the composition so far, its caret or
    /// selected clause in UTF-16 units. Empty text ends it (cancelled).
    pub(crate) fn set_marked(
        &mut self,
        doc: &mut Document,
        text: &str,
        sel: (usize, usize),
    ) -> bool {
        if text.is_empty() {
            return self.marked.take().is_some() && doc.composition(Composition::End);
        }
        let mut pump = false;
        if self.marked.is_none() {
            pump |= doc.composition(Composition::Start);
        }
        let (start, len) = sel;
        let caret = utf16_to_byte(text, start + len);
        let target = (len > 0).then(|| (utf16_to_byte(text, start), caret));
        pump |= doc.composition(Composition::Update(CompositionData {
            text: text.to_string(),
            caret,
            target,
        }));
        self.marked = Some(text.to_string());
        pump
    }

    /// `unmarkText`: the marked text is committed as it is.
    pub(crate) fn unmark(&mut self, doc: &mut Document) -> bool {
        match self.marked.clone() {
            Some(m) => self.insert(doc, &m),
            None => false,
        }
    }

    /// After a pump: a composition whose field lost the focus ends; the
    /// caret's place is noted.
    pub(crate) fn after_pump(&mut self, doc: &mut Document) -> ImeOps {
        let state = doc.text_input_state();
        let focus = state.map(|s| s.node);
        let mut ops = ImeOps::default();
        if focus != self.focus && self.marked.take().is_some() {
            doc.composition(Composition::End);
            ops.discard = true;
        }
        self.focus = focus;
        let caret = state.and_then(|s| s.caret).map(|c| {
            (
                c.x.round() as i32,
                c.y.round() as i32,
                c.w.round() as i32,
                c.h.round() as i32,
            )
        });
        if caret != self.caret {
            self.caret = caret;
            ops.caret_moved = caret.is_some();
        }
        let password = state.is_some_and(|s| s.password);
        if password != self.password {
            self.password = password;
            ops.password = Some(password);
        }
        ops
    }

    /// A password field has the focus.
    pub(crate) fn password(&self) -> bool {
        self.password
    }
}

/// Secure event input (`EnableSecureEventInput`), on while a password
/// field has the focus in a key window - as `NSSecureTextField` turns it
/// on. The system counts the calls: this makes one of each, and turns it
/// off when dropped.
#[derive(Default)]
pub(crate) struct SecureInput {
    on: bool,
}

impl SecureInput {
    pub(crate) fn set(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.on = on;
        // SAFETY: plain calls, balanced by `on`
        unsafe {
            if on {
                EnableSecureEventInput();
            } else {
                DisableSecureEventInput();
            }
        }
    }
}

impl Drop for SecureInput {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn EnableSecureEventInput() -> i32;
    fn DisableSecureEventInput() -> i32;
    #[cfg(test)]
    fn IsSecureEventInputEnabled() -> u8;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::EventKind;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn field() -> (Document, NodeId) {
        let mut d = Document::new();
        d.set_host_text_input(true);
        d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
        d.load_html("<input id=f><input id=g>");
        d.pump(&mut rwg_layout::CrudeText);
        let f = d.query("#f").unwrap();
        d.set_focus(Some(f), true);
        d.pump(&mut rwg_layout::CrudeText);
        (d, f)
    }

    #[test]
    fn utf16_offsets_become_bytes() {
        assert_eq!(utf16_to_byte("a\u{e9}b", 2), 3);
        assert_eq!(utf16_to_byte("\u{1F600}x", 2), 4);
        assert_eq!(utf16_to_byte("ab", 9), 2);
    }

    #[test]
    fn typed_text_goes_in_and_control_characters_dont() {
        let (mut d, f) = field();
        let mut ime = Ime::default();
        ime.insert(&mut d, "h\u{7f}i\r");
        assert_eq!(d.dom().get_attribute(f, "value"), Some("hi"));
    }

    #[test]
    fn marked_text_is_a_composition_that_commits() {
        let (mut d, f) = field();
        let log = Rc::new(RefCell::new(Vec::<String>::new()));
        for ev in [
            EventKind::CompositionStart,
            EventKind::CompositionUpdate,
            EventKind::CompositionEnd,
        ] {
            let l = log.clone();
            d.on(f, ev, move |_, e| {
                l.borrow_mut().push(e.type_().to_string())
            });
        }
        let mut ime = Ime::default();
        ime.set_marked(&mut d, "k", (1, 0));
        ime.set_marked(&mut d, "\u{304b}", (1, 0));
        assert!(ime.has_marked());
        assert_eq!(ime.marked_len(), 1);
        ime.insert(&mut d, "\u{304b}");
        assert!(!ime.has_marked());
        assert_eq!(d.dom().get_attribute(f, "value"), Some("\u{304b}"));
        assert_eq!(
            *log.borrow(),
            [
                "compositionstart",
                "compositionupdate",
                "compositionupdate",
                "compositionend"
            ]
        );
    }

    #[test]
    fn unmark_commits_and_empty_marked_text_cancels() {
        let (mut d, f) = field();
        let mut ime = Ime::default();
        ime.set_marked(&mut d, "\u{b4}", (1, 0));
        ime.unmark(&mut d);
        assert_eq!(d.dom().get_attribute(f, "value"), Some("\u{b4}"));
        ime.set_marked(&mut d, "x", (1, 0));
        ime.set_marked(&mut d, "", (0, 0));
        assert!(!ime.has_marked());
        assert_eq!(d.dom().get_attribute(f, "value"), Some("\u{b4}"));
    }

    #[test]
    fn a_composition_ends_when_the_focus_moves_away() {
        let (mut d, _) = field();
        let mut ime = Ime::default();
        assert!(ime.after_pump(&mut d).caret_moved, "the caret is noted");
        ime.set_marked(&mut d, "x", (1, 0));
        let g = d.query("#g").unwrap();
        d.set_focus(Some(g), true);
        d.pump(&mut rwg_layout::CrudeText);
        let ops = ime.after_pump(&mut d);
        assert!(ops.discard);
        assert!(!ime.has_marked());
    }

    /// A password field taking the focus asks for Roman input sources
    /// only, once; leaving it, for any again (ADR-0255).
    #[test]
    fn a_password_field_says_so_once() {
        let mut d = Document::new();
        d.set_host_text_input(true);
        d.set_viewport(rwg_geom::Size::new(300.0, 100.0));
        d.load_html("<input id=t><input id=p type=password>");
        d.pump(&mut rwg_layout::CrudeText);
        let (t, p) = (d.query("#t").unwrap(), d.query("#p").unwrap());
        let mut ime = Ime::default();
        let focus = |d: &mut Document, ime: &mut Ime, n| {
            d.set_focus(Some(n), true);
            d.pump(&mut rwg_layout::CrudeText);
            ime.after_pump(d).password
        };
        assert_eq!(focus(&mut d, &mut ime, t), None);
        assert_eq!(focus(&mut d, &mut ime, p), Some(true));
        assert!(ime.password());
        assert_eq!(focus(&mut d, &mut ime, p), None, "no change");
        assert_eq!(focus(&mut d, &mut ime, t), Some(false));
    }

    /// Secure event input goes on and off once per change, and off when
    /// dropped. System-wide: another app may hold it on too.
    #[test]
    fn secure_input_is_balanced() {
        // SAFETY: a plain query
        let on = || unsafe { IsSecureEventInputEnabled() != 0 };
        let before = on();
        let mut s = SecureInput::default();
        s.set(true);
        s.set(true);
        assert!(on());
        s.set(false);
        assert_eq!(on(), before);
        s.set(true);
        drop(s);
        assert_eq!(on(), before, "off when dropped");
    }
}
